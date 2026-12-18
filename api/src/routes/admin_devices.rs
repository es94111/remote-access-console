//! 管理端點 — 設備管理。

use crate::datetime::DatabaseDateTime;
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::Row;

use super::{AppState, Session};
use crate::error::ApiError;

/// 設備列表查詢參數。`q` 支援 % 萬用字元（官方：名稱/ID 模糊搜尋）。
#[derive(Deserialize)]
pub struct DeviceListQuery {
    #[serde(default)]
    pub q: Option<String>,
}

#[derive(Serialize)]
pub struct DeviceOut {
    pub guid: String,
    pub name: String,
    pub owner_user_id: Option<i64>,
    pub os: String,
    pub platform: String,
    pub last_online: Option<String>,
    pub note: Option<String>,
    pub status: i8,
    pub device_group_id: Option<i64>,
    pub device_group_name: Option<String>,
    pub device_username: String,
    pub managed: bool,
    pub managed_strategy_applied: bool,
}

#[derive(Serialize)]
pub struct DeviceList {
    pub devices: Vec<DeviceOut>,
}

pub async fn list_devices(
    State(state): State<AppState>,
    session: Session,
    Query(query): Query<DeviceListQuery>,
) -> Result<Json<DeviceList>, ApiError> {
    let _ = session.require_perm(&state.pool, "devices:list").await?;
    // 依 Admin Role 範圍過濾：global 全看；individual 只看自己的設備；
    // group_scoped 看所選設備群組 + 所選使用者群組成員的設備 +（若開）未指派設備。
    let scope = super::load_scope(&state.pool, session.sub, session.is_admin).await;
    let mut sql = String::from(
        "SELECT d.guid, d.name, d.owner_user_id, d.os, d.platform, d.last_online,
                d.note, d.status, d.device_group_id, g.name AS device_group_name,
                d.device_username, md.device_id IS NOT NULL,
                COALESCE(md.strategy_expected = md.strategy_applied, FALSE)
         FROM devices d
         LEFT JOIN device_groups g ON g.id = d.device_group_id
         LEFT JOIN managed_devices md ON md.device_id = d.id",
    );
    // 範圍條件彼此是 OR（任一範圍命中即可見）；搜尋條件與範圍是 AND。
    let mut scope_conds: Vec<String> = Vec::new();
    let mut binds: Vec<Value> = Vec::new();
    if !scope.has_global {
        if scope.has_individual {
            scope_conds.push("d.owner_user_id = ?".to_string());
            binds.push(json!(session.sub));
        }
        if !scope.device_group_ids.is_empty() {
            scope_conds.push(format!(
                "d.device_group_id IN ({})",
                vec!["?"; scope.device_group_ids.len()].join(",")
            ));
            for g in &scope.device_group_ids {
                binds.push(json!(g));
            }
        }
        if !scope.user_group_ids.is_empty() {
            // 所選使用者群組成員的設備
            scope_conds.push(format!(
                "d.owner_user_id IN (SELECT id FROM users WHERE group_id IN ({}))",
                vec!["?"; scope.user_group_ids.len()].join(",")
            ));
            for g in &scope.user_group_ids {
                binds.push(json!(g));
            }
        }
        if scope.include_unassigned {
            scope_conds.push("d.owner_user_id IS NULL".to_string());
        }
    }
    // 空的 delegated scope 不得退化成「看全部」；回退只看自己的設備。
    if !scope.has_global && scope_conds.is_empty() {
        scope_conds.push("d.owner_user_id = ?".to_string());
        binds.push(json!(session.sub));
    }
    let mut where_clause: Option<String> = None;
    if !scope_conds.is_empty() {
        where_clause = Some(format!("({})", scope_conds.join(" OR ")));
    }
    // 名稱/ID 模糊搜尋（支援 % 萬用字元）
    if let Some(q) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let search = "(d.name LIKE ? OR d.guid LIKE ?)".to_string();
        where_clause = Some(match where_clause {
            Some(w) => format!("{w} AND {search}"),
            None => search,
        });
        binds.push(json!(q));
        binds.push(json!(q));
    }
    if let Some(w) = where_clause {
        sql.push_str(" WHERE ");
        sql.push_str(&w);
    }
    sql.push_str(" ORDER BY d.id");
    let mut q = sqlx::query_as::<
        _,
        (
            String,
            String,
            Option<i64>,
            String,
            String,
            Option<DatabaseDateTime>,
            Option<String>,
            i8,
            Option<i64>,
            Option<String>,
            String,
            bool,
            bool,
        ),
    >(sqlx::AssertSqlSafe(sql));
    for b in &binds {
        if let Some(i) = b.as_i64() {
            q = q.bind(i);
        } else {
            q = q.bind(b.as_str().unwrap_or(""));
        }
    }
    let rows = q.fetch_all(&state.pool).await?;
    let devices: Vec<DeviceOut> = rows
        .into_iter()
        .map(
            |(
                guid,
                name,
                owner_user_id,
                os,
                platform,
                last_online,
                note,
                status,
                device_group_id,
                device_group_name,
                device_username,
                managed,
                managed_strategy_applied,
            )| {
                // 與對外 /peers 一致：os 缺省時退回 platform。
                // --assign / --deploy 註冊的設備只寫 platform（'cli'/'deploy'），os 為空。
                let os = if os.is_empty() { platform.clone() } else { os };
                DeviceOut {
                    guid,
                    name,
                    owner_user_id,
                    os,
                    platform,
                    last_online: last_online.map(|t| t.to_string()),
                    note,
                    status,
                    device_group_id,
                    device_group_name,
                    device_username,
                    managed,
                    managed_strategy_applied,
                }
            },
        )
        .collect();
    Ok(Json(DeviceList { devices }))
}

/// 管理員查看 heartbeat/sysinfo 發現、尚未正式註冊的設備 ID。
pub async fn list_device_sightings(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "devices:list").await?;
    if !session.is_admin {
        return Err(ApiError::forbidden("只有管理員可檢視待核准設備"));
    }
    let rows = sqlx::query(
        "SELECT guid, reporter_ip, name, os, platform, first_seen, last_seen, count
         FROM device_sightings
         WHERE last_seen >= DATE_SUB(NOW(), INTERVAL ? DAY)
         ORDER BY last_seen DESC LIMIT 500",
    )
    .bind(super::DEVICE_SIGHTING_RETENTION_DAYS)
    .fetch_all(&state.pool)
    .await?;
    let sightings: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "guid": row.get::<String, _>("guid"),
                "reporter_ip": row.get::<String, _>("reporter_ip"),
                "name": row.get::<String, _>("name"),
                "os": row.get::<String, _>("os"),
                "platform": row.get::<String, _>("platform"),
                "first_seen": row.get::<DatabaseDateTime, _>("first_seen").to_string(),
                "last_seen": row.get::<DatabaseDateTime, _>("last_seen").to_string(),
                "count": row.get::<u64, _>("count"),
            })
        })
        .collect();
    Ok(Json(json!({ "sightings": sightings })))
}

pub async fn approve_device_sighting(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "devices:list").await?;
    if !session.is_admin {
        return Err(ApiError::forbidden("只有管理員可核准新設備"));
    }
    if guid.is_empty()
        || guid.len() > 64
        || !guid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err(ApiError::bad_request("設備 ID 格式無效"));
    }
    let mut tx = state.pool.begin().await?;
    let row = sqlx::query(
        "SELECT name, os, platform FROM device_sightings
         WHERE guid=? AND last_seen >= DATE_SUB(NOW(), INTERVAL ? DAY)
         ORDER BY last_seen DESC LIMIT 1 FOR UPDATE",
    )
    .bind(&guid)
    .bind(super::DEVICE_SIGHTING_RETENTION_DAYS)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::not_found("找不到待核准設備"))?;
    let name: String = row.get("name");
    let os: String = row.get("os");
    let platform: String = row.get("platform");
    sqlx::query("INSERT INTO devices (guid,name,os,platform,status) VALUES (?,?,?,?,1) ON DUPLICATE KEY UPDATE guid=guid")
        .bind(&guid).bind(if name.is_empty() { &guid } else { &name }).bind(os).bind(platform).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM device_sightings WHERE guid=?")
        .bind(&guid)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    super::log_console(
        &state.pool,
        session.sub,
        "device_sighting_approved",
        &format!("核准新設備 {guid}"),
    )
    .await;
    Ok(Json(json!({ "guid": guid, "approved": true })))
}

pub async fn delete_device(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "devices:delete").await?;
    session.require_device_in_scope(&state.pool, &guid).await?;
    let res = sqlx::query("DELETE FROM devices WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("設備不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "device_delete",
        &format!("刪除設備 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

async fn set_device_status(state: &AppState, guid: &str, status: i8) -> Result<(), ApiError> {
    let res = sqlx::query("UPDATE devices SET status = ? WHERE guid = ?")
        .bind(status)
        .bind(guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("設備不存在"));
    }
    Ok(())
}

pub async fn disable_device(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "devices:enable_disable")
        .await?;
    session.require_device_in_scope(&state.pool, &guid).await?;
    set_device_status(&state, &guid, 0).await?;
    super::managed::stop_for_device(&state, &guid).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "device_disable",
        &format!("停用設備 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

pub async fn enable_device(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "devices:enable_disable")
        .await?;
    session.require_device_in_scope(&state.pool, &guid).await?;
    set_device_status(&state, &guid, 1).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "device_enable",
        &format!("啟用設備 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

#[derive(serde::Deserialize)]
pub struct AssignDeviceGroupReq {
    /// 設備群組 guid；空字串表示移除群組
    #[serde(default)]
    pub group_guid: String,
}

/// 指派設備到設備群組（group_guid 為空則移除）。
pub async fn assign_device_group(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<AssignDeviceGroupReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session
        .require_perm(&state.pool, "devices:update_group")
        .await?;
    session.require_device_in_scope(&state.pool, &guid).await?;
    // E-09：目標群組須在管理範圍內（舊版只驗設備範圍，範圍外管理員
    // 可把任意設備移進自己管不到的群組，藉此脫離管轄或混入他人群組）。
    let group_id: Option<i64> = if body.group_guid.is_empty() {
        None
    } else {
        Some(
            session
                .require_device_group_in_scope(&state.pool, &body.group_guid)
                .await?,
        )
    };
    let res = sqlx::query("UPDATE devices SET device_group_id = ? WHERE guid = ?")
        .bind(group_id)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("設備不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "device_update_group",
        &format!("變更設備 {guid} 的設備群組"),
    )
    .await;
    Ok(Json(json!({})))
}

// ---------- 設備連線歷史 ----------

/// 查詢限制：上限避免一次回傳過多。
const HISTORY_MAX_LIMIT: i64 = 500;

/// `/api/devices/:guid/history` — 該設備的審計紀錄時間軸（conn/file/alarm/console）。
/// `?limit=&offset=` 分頁；依時間倒序。
#[allow(clippy::type_complexity)]
pub async fn device_history(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    axum::extract::Query(query): axum::extract::Query<HistoryQuery>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "devices:list").await?;
    // E-11：不存在與範圍外統一回 404（舊版不存在回 200 空陣列、範圍外回
    // 403，狀態碼差異會洩漏設備是否存在）。
    let device_id: Option<i64> =
        sqlx::query_as::<_, (i64,)>("SELECT id FROM devices WHERE guid = ?")
            .bind(&guid)
            .fetch_optional(&state.pool)
            .await?
            .map(|(id,)| id);
    let Some(device_id) = device_id else {
        return Err(ApiError::not_found("設備不存在"));
    };

    // 安全：非管理員只能看自己範圍內的設備歷史（與 list_devices 相同的範圍條件）。
    // 否則具 devices:list 權限的委派使用者可越權讀取任意設備的審計日誌（IDOR）。
    let scope = super::load_scope(&state.pool, session.sub, session.is_admin).await;
    if !scope.has_global {
        let mut conds: Vec<String> = Vec::new();
        let mut binds: Vec<i64> = Vec::new();
        if scope.has_individual {
            conds.push("owner_user_id = ?".to_string());
            binds.push(session.sub);
        }
        if !scope.device_group_ids.is_empty() {
            conds.push(format!(
                "device_group_id IN ({})",
                vec!["?"; scope.device_group_ids.len()].join(",")
            ));
            binds.extend(scope.device_group_ids.iter().copied());
        }
        if !scope.user_group_ids.is_empty() {
            conds.push(format!(
                "owner_user_id IN (SELECT id FROM users WHERE group_id IN ({}))",
                vec!["?"; scope.user_group_ids.len()].join(",")
            ));
            binds.extend(scope.user_group_ids.iter().copied());
        }
        if scope.include_unassigned {
            conds.push("owner_user_id IS NULL".to_string());
        }
        if conds.is_empty() {
            // 只有 individual（或無範圍）：只看自己的設備
            conds.push("owner_user_id = ?".to_string());
            binds.push(session.sub);
        }
        let sql = format!(
            "SELECT id FROM devices WHERE guid = ? AND ({})",
            conds.join(" OR ")
        );
        let mut q = sqlx::query_as::<_, (i64,)>(sqlx::AssertSqlSafe(sql)).bind(&guid);
        for b in &binds {
            q = q.bind(*b);
        }
        if q.fetch_optional(&state.pool).await?.is_none() {
            return Err(ApiError::not_found("設備不存在"));
        }
    }
    let limit = query.limit.unwrap_or(100).clamp(1, HISTORY_MAX_LIMIT);
    let offset = query.offset.unwrap_or(0).max(0);
    let rows: Vec<(
        i64,
        DatabaseDateTime,
        String,
        String,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT id, created_at, kind, action, detail, note
         FROM audit_logs
         WHERE device_id = ?
         ORDER BY created_at DESC, id DESC
         LIMIT ? OFFSET ?",
    )
    .bind(device_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let logs: Vec<Value> = rows
        .into_iter()
        .map(|(id, created_at, kind, action, detail, note)| {
            json!({
                "id": id,
                "created_at": created_at.to_string(),
                "kind": kind,
                "action": action,
                "detail": detail,
                "note": note,
            })
        })
        .collect();
    Ok(Json(json!({ "logs": logs })))
}

#[derive(serde::Deserialize)]
pub struct HistoryQuery {
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}
