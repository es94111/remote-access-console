//! 通訊錄端點 — 同時相容舊版 blob API、新版 RustDesk 用戶端及管理後台。

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::{MySql, Transaction};
use std::collections::BTreeSet;

use super::{AppState, AuthUser, Session};
use crate::error::ApiError;

#[derive(Serialize, sqlx::FromRow)]
pub struct AbProfileOut {
    pub guid: String,
    pub name: String,
    pub owner_user_id: Option<i64>,
    pub is_shared: bool,
    pub is_named_shared: bool,
}

#[derive(Default, Deserialize)]
pub struct PageQuery {
    pub current: Option<usize>,
    #[serde(rename = "pageSize")]
    pub page_size: Option<usize>,
    pub ab: Option<String>,
}

/// 管理後台／舊測試使用的個人通訊錄列表（GET）。
pub async fn personal(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<AbProfileOut>>, ApiError> {
    let rows = sqlx::query_as::<_, AbProfileOut>(
        "SELECT guid, name, owner_user_id, is_shared, is_named_shared
         FROM address_books WHERE owner_user_id = ? AND NOT is_named_shared ORDER BY id",
    )
    .bind(auth.0.sub)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

/// 新版 RustDesk 用戶端使用 POST，且只接受 `{ "guid": ... }`。
pub async fn personal_guid(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Value>, ApiError> {
    let (_, guid) = ensure_personal_ab(&state, auth.0.sub).await?;
    Ok(Json(json!({ "guid": guid })))
}

pub async fn settings(_auth: AuthUser) -> Json<Value> {
    Json(json!({ "max_peer_one_ab": 0 }))
}

/// GET 相容舊管理介面；僅列出目前使用者確實有權讀取的共享通訊錄。
pub async fn shared_profiles(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<AbProfileOut>>, ApiError> {
    let values = accessible_shared_profiles(&state, auth.0.sub).await?;
    Ok(Json(
        values
            .into_iter()
            .map(|v| AbProfileOut {
                guid: v["guid"].as_str().unwrap_or_default().to_owned(),
                name: v["name"].as_str().unwrap_or_default().to_owned(),
                owner_user_id: v["owner_user_id"].as_i64(),
                is_shared: true,
                is_named_shared: v["is_named_shared"].as_bool().unwrap_or(false),
            })
            .collect(),
    ))
}

/// 新版 RustDesk 用戶端使用 POST + 分頁信封 `{total,data}`。
pub async fn shared_profiles_client(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<PageQuery>,
) -> Result<Json<Value>, ApiError> {
    let rows = accessible_shared_profiles(&state, auth.0.sub).await?;
    let total = rows.len();
    let (start, page_size) = page_bounds(&query, total);
    let data: Vec<Value> = rows.into_iter().skip(start).take(page_size).collect();
    Ok(Json(json!({ "total": total, "data": data })))
}

/// 管理後台總覽：所有使用者的通訊錄清單。
/// 安全：非管理員只能看到自己擁有或共享給自己的通訊錄，
/// 避免具 ab:list 權限的委派使用者枚舉全系統的通訊錄。
pub async fn all_profiles(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<AbProfileOut>>, ApiError> {
    let _ = session.require_perm(&state.pool, "ab:list").await?;

    if !session.is_admin {
        let mut rows: Vec<AbProfileOut> = sqlx::query_as(
            "SELECT guid, name, owner_user_id, is_shared, is_named_shared
                 FROM address_books WHERE owner_user_id = ? ORDER BY id",
        )
        .bind(session.sub)
        .fetch_all(&state.pool)
        .await?;
        for v in accessible_shared_profiles(&state, session.sub).await? {
            if v["owner_user_id"].as_i64() != Some(session.sub) {
                rows.push(AbProfileOut {
                    guid: v["guid"].as_str().unwrap_or_default().to_owned(),
                    name: v["name"].as_str().unwrap_or_default().to_owned(),
                    owner_user_id: v["owner_user_id"].as_i64(),
                    is_shared: true,
                    is_named_shared: v["is_named_shared"].as_bool().unwrap_or(false),
                });
            }
        }
        return Ok(Json(rows));
    }

    let rows = sqlx::query_as::<_, AbProfileOut>(
        "SELECT guid, name, owner_user_id, is_shared, is_named_shared FROM address_books ORDER BY id",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct SharedBookReq {
    name: String,
    note: Option<String>,
    password: Option<String>,
}

fn shared_book_name(name: &str) -> Result<&str, ApiError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 128 {
        return Err(ApiError::bad_request("通訊錄名稱須介於 1 至 128 字"));
    }
    Ok(name)
}

pub async fn create_shared(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<SharedBookReq>,
) -> Result<(StatusCode, Json<AbProfileOut>), ApiError> {
    session
        .require_explicit_perm(&state.pool, "ab:edit")
        .await?;
    let name = shared_book_name(&body.name)?;
    let guid = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO address_books
                  (guid, name, owner_user_id, note, password, is_shared, is_named_shared)
                 VALUES (?, ?, ?, ?, ?, TRUE, TRUE)",
    )
    .bind(&guid)
    .bind(name)
    .bind(session.sub)
    .bind(body.note)
    .bind({
        let pw = body.password.unwrap_or_default();
        if pw.is_empty() {
            pw
        } else {
            crate::secret::encrypt_stored(&pw)?
        }
    })
    .execute(&state.pool)
    .await?;
    super::log_console(&state.pool, session.sub, "ab_create", &guid).await;
    Ok((
        StatusCode::CREATED,
        Json(AbProfileOut {
            guid,
            name: name.to_owned(),
            owner_user_id: Some(session.sub),
            is_shared: true,
            is_named_shared: true,
        }),
    ))
}

pub async fn update_shared(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<SharedBookReq>,
) -> Result<StatusCode, ApiError> {
    require_book_access(&state, &session, &guid, 3).await?;
    let name = shared_book_name(&body.name)?;
    let result = sqlx::query(
        "UPDATE address_books SET name = ?, note = COALESCE(?, note),
                  password = COALESCE(?, password) WHERE guid = ? AND is_named_shared",
    )
    .bind(name)
    .bind(body.note)
    .bind(match body.password {
        Some(pw) if !pw.is_empty() => Some(crate::secret::encrypt_stored(&pw)?),
        other => other,
    })
    .bind(&guid)
    .execute(&state.pool)
    .await?;
    if result.rows_affected() == 0 {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM address_books WHERE guid = ? AND is_named_shared)",
        )
        .bind(&guid)
        .fetch_one(&state.pool)
        .await?;
        if !exists {
            return Err(ApiError::not_found("共用通訊錄不存在"));
        }
    }
    super::log_console(&state.pool, session.sub, "ab_update", &guid).await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_shared(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<StatusCode, ApiError> {
    require_book_access(&state, &session, &guid, 3).await?;
    let result = sqlx::query("DELETE FROM address_books WHERE guid = ? AND is_named_shared")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::not_found("共用通訊錄不存在"));
    }
    super::log_console(&state.pool, session.sub, "ab_delete", &guid).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct ImportDevicesReq {
    device_ids: Vec<String>,
}

pub async fn import_devices(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<ImportDevicesReq>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, "devices:list")
        .await?;
    require_book_access(&state, &session, &guid, 2).await?;
    if body.device_ids.is_empty() || body.device_ids.len() > 200 {
        return Err(ApiError::bad_request("一次可匯入 1 至 200 台設備"));
    }
    let ids: BTreeSet<_> = body.device_ids.iter().map(|value| value.trim()).collect();
    let mut additions = Vec::with_capacity(ids.len());
    for id in ids {
        session.require_device_in_scope(&state.pool, id).await?;
        let (name, platform): (String, String) =
            sqlx::query_as("SELECT name, platform FROM devices WHERE guid = ?")
                .bind(id)
                .fetch_optional(&state.pool)
                .await?
                .ok_or_else(|| ApiError::not_found("設備不存在"))?;
        additions.push((id, name, platform));
    }
    let (tx, ab_id, mut blob) = lock_ab_blob(&state, &guid).await?;
    let items = blob["peers"].as_array_mut().expect("normalized peers");
    let mut imported = 0;
    let total = additions.len();
    for (id, name, platform) in additions {
        if !items.iter().any(|peer| peer["id"] == id) {
            items.push(json!({ "id": id, "alias": name, "platform": platform, "tags": [] }));
            imported += 1;
        }
    }
    save_ab_blob(tx, ab_id, &blob).await?;
    if imported > 0 {
        super::log_console(
            &state.pool,
            session.sub,
            "ab_import_devices",
            &format!("{guid}: {imported}"),
        )
        .await;
    }
    Ok(Json(
        json!({ "imported": imported, "skipped": total - imported }),
    ))
}

async fn require_book_access(
    state: &AppState,
    session: &Session,
    guid: &str,
    minimum: i8,
) -> Result<(), ApiError> {
    session
        .require_explicit_perm(&state.pool, "ab:edit")
        .await?;
    if ab_access_level(state, session.sub, session.is_admin, guid).await? < minimum {
        return Err(ApiError::forbidden("通訊錄權限不足"));
    }
    Ok(())
}

/// R2-N4（E-06）：level < 2（唯讀）的回傳必須移除設備級連線密碼。
/// RustDesk 用戶端連線時需用 `password`/`hash`，故 level ≥ 2（可寫入／管理）
/// 才回傳；唯讀者只能看到設備清單，不能拿連線密碼。
/// 注意：`peers.data` JSON 內仍為明文儲存（見下方註解），本修復只堵讀取端；
/// 靜態加密需遷移既有 blob，列為後續工作。
fn strip_peer_credentials_from_blob(blob: &mut Value) {
    for key in ["peers", "trash"] {
        if let Some(peers) = blob.get_mut(key).and_then(|value| value.as_array_mut()) {
            for peer in peers.iter_mut() {
                if let Value::Object(map) = peer {
                    map.remove("password");
                    map.remove("hash");
                }
            }
        }
    }
}

/// 舊 GET 端點：回傳可讀通訊錄的 blob，保留既有整合相容性。
pub async fn peers(State(state): State<AppState>, auth: AuthUser) -> Result<Json<Value>, ApiError> {
    let rows = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT ab.guid, p.data FROM address_books ab
         LEFT JOIN peers p ON p.ab_id = ab.id ORDER BY ab.id",
    )
    .fetch_all(&state.pool)
    .await?;
    let mut profiles = Vec::new();
    for (guid, data) in rows {
        let level = ab_access_level(&state, auth.0.sub, auth.0.is_admin, &guid).await?;
        if level > 0 {
            let mut parsed = parse_ab_data(data.as_deref().unwrap_or(""));
            if level < 2 {
                strip_peer_credentials_from_blob(&mut parsed);
            }
            profiles.push(json!({
                "ab_guid": guid,
                "data": parsed,
            }));
        }
    }
    Ok(Json(json!({ "profiles": profiles })))
}

/// 新版 POST `/api/ab/peers?ab=<guid>`。
pub async fn client_peers(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<PageQuery>,
) -> Result<Json<Value>, ApiError> {
    let guid = query
        .ab
        .as_deref()
        .filter(|guid| !guid.is_empty())
        .ok_or_else(|| ApiError::bad_request("ab 不能為空"))?;
    let (_, blob) = load_authorized_blob(&state, guid, &auth, false).await?;
    let level = ab_access_level(&state, auth.0.sub, auth.0.is_admin, guid).await?;
    let mut rows = blob["peers"].as_array().cloned().unwrap_or_default();
    // R2-N4：唯讀（level < 2）不回設備連線密碼。
    if level < 2 {
        let mut blob_peers = json!({ "peers": rows });
        strip_peer_credentials_from_blob(&mut blob_peers);
        rows = blob_peers["peers"].as_array().cloned().unwrap_or_default();
    }
    let total = rows.len();
    let (start, page_size) = page_bounds(&query, total);
    let data: Vec<Value> = rows.into_iter().skip(start).take(page_size).collect();
    Ok(Json(json!({ "total": total, "data": data })))
}

async fn accessible_shared_profiles(
    state: &AppState,
    user_id: i64,
) -> Result<Vec<Value>, ApiError> {
    // 先取所有符合規則的 (ab, share_type, perm)，再依官方優先序（個人>群組>所有人）計算有效權限。
    let rows = sqlx::query_as::<
        _,
        (
            String,
            String,
            Option<i64>,
            String,
            Option<String>,
            bool,
            Option<String>,
            Option<String>,
        ),
    >(
        "SELECT ab.guid, ab.name, ab.owner_user_id, owner.name, ab.note,
                ab.is_named_shared, abp.share_type, abp.perm
         FROM address_books ab
         JOIN users owner ON owner.id = ab.owner_user_id
         LEFT JOIN address_book_permissions abp ON abp.ab_id = ab.id
         WHERE (ab.owner_user_id = ? AND ab.is_named_shared)
            OR (ab.owner_user_id <> ?
                AND (abp.share_type = 'everyone'
                     OR (abp.share_type = 'user' AND abp.target_id = ?)
                     OR (abp.share_type = 'group' AND abp.target_id =
                         (SELECT group_id FROM users WHERE id = ?))))
         ORDER BY ab.id",
    )
    .bind(user_id)
    .bind(user_id)
    .bind(user_id)
    .bind(user_id)
    .fetch_all(&state.pool)
    .await?;
    let rank = |share_type: &str| match share_type {
        "user" => 3,
        "group" => 2,
        _ => 1,
    };
    let level_of = |perm: &str| match perm {
        "control" => 3,
        "write" => 2,
        _ => 1,
    };
    // 依 ab.guid 分組，計算每本通訊錄的有效權限。
    // 值為 (name, owner_user_id, owner, note, share*10+level)。
    type AbAgg = (String, Option<i64>, String, Option<String>, i64, bool);
    let mut map: std::collections::BTreeMap<String, AbAgg> = std::collections::BTreeMap::new();
    for (guid, name, owner_user_id, owner, note, named, share_type, perm) in rows {
        let entry = map
            .entry(guid.clone())
            .or_insert_with(|| (name, owner_user_id, owner, note, 0, named));
        let (share, level) = if owner_user_id == Some(user_id) {
            (3, 3)
        } else {
            (
                rank(share_type.as_deref().unwrap_or_default()),
                level_of(perm.as_deref().unwrap_or_default()),
            )
        };
        if share > entry.4 / 10 || (share == entry.4 / 10 && level > entry.4 % 10) {
            entry.4 = share * 10 + level;
        }
    }
    // 補上每本通訊錄的通訊錄級密碼（供用戶端連線時自動套用）。
    // E-06：唯讀權限（rule=1）不回密碼；密碼以部署金鑰加密儲存
    // （見 set_ab_password），此處解密後回傳。peers.data JSON 內的
    // 設備級密碼仍為明文儲存（格式遷移，見 CONSOLIDATED-FIXES.md 未修項）。
    let mut out = Vec::new();
    for (guid, (name, owner_user_id, owner, note, rule, named)) in map {
        // E-06: see comment above the loop.
        let level = rule % 10;
        let password = if level < 2 {
            String::new()
        } else {
            let stored: Option<(String,)> =
                sqlx::query_as("SELECT password FROM address_books WHERE guid = ?")
                    .bind(&guid)
                    .fetch_optional(&state.pool)
                    .await?;
            stored
                .map(|(v,)| crate::secret::decrypt_stored(&v))
                .unwrap_or_default()
        };
        out.push(json!({
            "guid": guid,
            "name": name,
            "owner": owner,
            "owner_user_id": owner_user_id,
            "is_named_shared": named,
            "note": note,
            // 上游 AbProfile.rule 為權限等級：1=read、2=readWrite、3=fullControl
            // （hbbs.dart）。舊版誤回分享來源排名（everyone/group/user），
            // 會讓用戶端誤判可寫權限。
            "rule": rule % 10,
            "password": password,
            "info": { "password": password },
        }));
    }
    Ok(out)
}

// ---------- 共享通訊錄權限管理 ----------

#[derive(Deserialize)]
pub struct ShareReq {
    #[serde(default)]
    pub share_type: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub perm: String,
}

#[derive(Deserialize)]
pub struct SetAbPasswordReq {
    /// 通訊錄級密碼；空字串表示清除
    #[serde(default)]
    pub password: String,
}

/// 設定通訊錄級密碼（共享通訊錄用）。設備級密碼優先於通訊錄級密碼。
pub async fn set_ab_password(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<SetAbPasswordReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "ab:share").await?;
    // 安全：非管理員只能管理自己擁有（或有 control 權限）的通訊錄，
    // 避免具 ab:share 權限的委派使用者改動他人的通訊錄密碼/共享設定。
    if !session.is_admin {
        let level = ab_access_level(&state, session.sub, false, &guid).await?;
        if level < 3 {
            return Err(ApiError::forbidden("Insufficient permission"));
        }
    }
    let stored = if body.password.is_empty() {
        body.password.clone()
    } else {
        crate::secret::encrypt_stored(&body.password)?
    };
    let res = sqlx::query("UPDATE address_books SET password = ? WHERE guid = ?")
        .bind(&stored)
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("通訊錄不存在"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "ab_set_password",
        &format!("設定通訊錄 {guid} 的通訊錄級密碼"),
    )
    .await;
    Ok(Json(json!({})))
}

pub async fn list_permissions(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let _ = session.require_perm(&state.pool, "ab:list").await?;
    // E-07: old version only checked ab:list, so anyone with that perm could
    // list any book's share targets (org-structure leak). Non-admins now need
    // at least read access to the book.
    // R2-N5：不存在（ab_access_level 回 404）與無權限一律回 403，呼叫端
    // 無法以狀態碼區分 guid 是否存在。
    if !session.is_admin {
        let level = match ab_access_level(&state, session.sub, false, &guid).await {
            Ok(level) => level,
            Err(err) if err.status == StatusCode::NOT_FOUND => {
                return Err(ApiError::forbidden("Insufficient permission"));
            }
            Err(err) => return Err(err),
        };
        if level < 1 {
            return Err(ApiError::forbidden("Insufficient permission"));
        }
    }
    let rows = sqlx::query_as::<_, (String, String, Option<i64>, Option<String>, Option<String>)>(
        "SELECT abp.share_type, abp.perm, abp.target_id,
                COALESCE(u.name, g.name) AS target_name,
                COALESCE(u.guid, g.guid) AS target_guid
         FROM address_book_permissions abp
         JOIN address_books ab ON ab.id = abp.ab_id
         LEFT JOIN users u ON u.id = abp.target_id AND abp.share_type = 'user'
         LEFT JOIN user_groups g ON g.id = abp.target_id AND abp.share_type = 'group'
         WHERE ab.guid = ? ORDER BY abp.id",
    )
    .bind(&guid)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(share_type, perm, target_id, target_name, target_guid)| {
                json!({
                    "share_type": share_type,
                    "perm": perm,
                    "target_id": target_id,
                    "target_name": target_name,
                    "target_guid": target_guid,
                })
            })
            .collect(),
    ))
}

pub async fn share(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<ShareReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "ab:share").await?;
    // 安全：非管理員只能管理自己擁有（或有 control 權限）的通訊錄，
    // 避免具 ab:share 權限的委派使用者共享/取消共享他人的通訊錄。
    if !session.is_admin {
        let level = ab_access_level(&state, session.sub, false, &guid).await?;
        if level < 3 {
            return Err(ApiError::forbidden("Insufficient permission"));
        }
    }
    let share_type = default_share_type(body.share_type)?;
    let perm = if body.perm.is_empty() {
        "read".to_owned()
    } else {
        body.perm
    };
    if !matches!(perm.as_str(), "read" | "write" | "control") {
        return Err(ApiError::bad_request("perm 必須是 read/write/control"));
    }
    // 非管理員把通訊錄共享到「使用者群組」時，需檢查全域開關。
    if !session.is_admin && share_type == "group" {
        let allow = super::admin_settings::get_setting(&state.pool, "allow_share_ab_cross_group")
            .await
            .and_then(|s| s.parse::<bool>().ok())
            .unwrap_or(true);
        if !allow {
            return Err(ApiError::forbidden("管理員未允許將通訊錄共享給其他群組"));
        }
    }
    let (ab_id,): (i64,) = sqlx::query_as("SELECT id FROM address_books WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("通訊錄不存在"))?;
    let target_id = resolve_share_target(&state, &share_type, &body.target).await?;

    // MySQL UNIQUE 對 NULL 不去重；everyone 先移除舊規則。
    if share_type == "everyone" {
        sqlx::query(
            "DELETE FROM address_book_permissions WHERE ab_id = ? AND share_type = 'everyone'",
        )
        .bind(ab_id)
        .execute(&state.pool)
        .await?;
    }
    sqlx::query(
        "INSERT INTO address_book_permissions (ab_id, share_type, target_id, perm)
         VALUES (?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE perm = VALUES(perm)",
    )
    .bind(ab_id)
    .bind(&share_type)
    .bind(target_id)
    .bind(&perm)
    .execute(&state.pool)
    .await?;
    sqlx::query("UPDATE address_books SET is_shared = TRUE WHERE id = ?")
        .bind(ab_id)
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "ab_share",
        &format!("共享通訊錄 {guid}（{share_type}，{perm}）"),
    )
    .await;
    Ok(Json(json!({})))
}

pub async fn unshare(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<ShareReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = session.require_perm(&state.pool, "ab:share").await?;
    // 安全：非管理員只能管理自己擁有（或有 control 權限）的通訊錄，
    // 避免具 ab:share 權限的委派使用者共享/取消共享他人的通訊錄。
    if !session.is_admin {
        let level = ab_access_level(&state, session.sub, false, &guid).await?;
        if level < 3 {
            return Err(ApiError::forbidden("Insufficient permission"));
        }
    }
    let share_type = default_share_type(body.share_type)?;
    let (ab_id,): (i64,) = sqlx::query_as("SELECT id FROM address_books WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("通訊錄不存在"))?;
    let target_id = resolve_share_target(&state, &share_type, &body.target).await?;
    if let Some(target_id) = target_id {
        sqlx::query(
            "DELETE FROM address_book_permissions
             WHERE ab_id = ? AND share_type = ? AND target_id = ?",
        )
        .bind(ab_id)
        .bind(&share_type)
        .bind(target_id)
        .execute(&state.pool)
        .await?;
    } else {
        sqlx::query(
            "DELETE FROM address_book_permissions WHERE ab_id = ? AND share_type = 'everyone'",
        )
        .bind(ab_id)
        .execute(&state.pool)
        .await?;
    }
    sqlx::query(
        "UPDATE address_books
         SET is_shared = is_named_shared OR EXISTS(SELECT 1 FROM address_book_permissions WHERE ab_id = ?)
         WHERE id = ?",
    )
    .bind(ab_id)
    .bind(ab_id)
    .execute(&state.pool)
    .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "ab_unshare",
        &format!("取消共享通訊錄 {guid}（{share_type}）"),
    )
    .await;
    Ok(Json(json!({})))
}

fn default_share_type(share_type: String) -> Result<String, ApiError> {
    let share_type = if share_type.is_empty() {
        "user".to_owned()
    } else {
        share_type
    };
    if !matches!(share_type.as_str(), "user" | "group" | "everyone") {
        return Err(ApiError::bad_request(
            "share_type 必須是 user/group/everyone",
        ));
    }
    Ok(share_type)
}

async fn resolve_share_target(
    state: &AppState,
    share_type: &str,
    target: &str,
) -> Result<Option<i64>, ApiError> {
    if share_type == "everyone" {
        return Ok(None);
    }
    let row: Option<(i64,)> = if share_type == "group" {
        sqlx::query_as("SELECT id FROM user_groups WHERE guid = ? OR name = ?")
            .bind(target)
            .bind(target)
            .fetch_optional(&state.pool)
            .await?
    } else {
        sqlx::query_as("SELECT id FROM users WHERE guid = ? OR name = ?")
            .bind(target)
            .bind(target)
            .fetch_optional(&state.pool)
            .await?
    };
    row.map(|(id,)| Some(id)).ok_or_else(|| {
        ApiError::not_found(if share_type == "group" {
            "目標群組不存在"
        } else {
            "目標使用者不存在"
        })
    })
}

// ---------- 通訊錄內容（tags / peers）CRUD ----------

fn parse_ab_data(data: &str) -> Value {
    let mut blob: Value = serde_json::from_str(data).unwrap_or_else(|_| json!({}));
    if !blob.is_object() {
        blob = json!({});
    }
    if !blob["peers"].is_array() {
        blob["peers"] = json!([]);
    }
    if !blob["trash"].is_array() {
        blob["trash"] = json!([]);
    }

    let mut colors = match &blob["tag_colors"] {
        Value::Object(map) => map.clone(),
        Value::String(encoded) => {
            serde_json::from_str::<Map<String, Value>>(encoded).unwrap_or_default()
        }
        _ => Map::new(),
    };
    let raw_tags = blob["tags"].as_array().cloned().unwrap_or_default();
    let mut tags = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for tag in raw_tags {
        if let Some(name) = tag.as_str() {
            if seen.insert(name.to_owned()) {
                tags.push(name.to_owned());
            }
        } else if let Some(name) = tag.get("name").and_then(Value::as_str) {
            if seen.insert(name.to_owned()) {
                tags.push(name.to_owned());
            }
            if let Some(color) = tag.get("color") {
                colors.insert(name.to_owned(), normalize_color(color));
            }
        }
    }
    for name in &tags {
        colors.entry(name.clone()).or_insert_with(|| json!(0));
    }
    blob["tags"] = json!(tags);
    blob["tag_colors"] = Value::Object(colors);
    blob
}

fn normalize_color(color: &Value) -> Value {
    if color.is_number() {
        color.clone()
    } else if let Some(value) = color.as_str().and_then(|v| v.parse::<u64>().ok()) {
        json!(value)
    } else {
        json!(0)
    }
}

async fn ensure_personal_ab(state: &AppState, user_id: i64) -> Result<(i64, String), ApiError> {
    if let Some(row) = sqlx::query_as::<_, (i64, String)>(
        "SELECT id, guid FROM address_books WHERE owner_user_id = ? AND NOT is_named_shared ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await?
    {
        return Ok(row);
    }
    let guid = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO address_books (guid, name, owner_user_id) VALUES (?, 'personal', ?)")
        .bind(&guid)
        .bind(user_id)
        .execute(&state.pool)
        .await?;
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM address_books WHERE guid = ?")
        .bind(&guid)
        .fetch_one(&state.pool)
        .await?;
    Ok((id, guid))
}

async fn load_ab_blob(state: &AppState, guid: &str) -> Result<(i64, Value), ApiError> {
    let row: Option<(i64, Option<String>)> = sqlx::query_as(
        "SELECT ab.id, p.data FROM address_books ab
         LEFT JOIN peers p ON p.ab_id = ab.id WHERE ab.guid = ?",
    )
    .bind(guid)
    .fetch_optional(&state.pool)
    .await?;
    row.map(|(id, data)| (id, parse_ab_data(data.as_deref().unwrap_or(""))))
        .ok_or_else(|| ApiError::not_found("通訊錄不存在"))
}

async fn verify_content_access(
    state: &AppState,
    session: &Session,
    guid: &str,
    write: bool,
) -> Result<(), ApiError> {
    if session.token_perms.is_some() {
        let permission = if write { "ab:edit" } else { "ab:list" };
        session
            .require_explicit_perm(&state.pool, permission)
            .await?;
    }
    let level = ab_access_level(state, session.sub, session.is_admin, guid).await?;
    if level < if write { 2 } else { 1 } {
        return Err(ApiError::forbidden("通訊錄權限不足"));
    }
    Ok(())
}

async fn load_authorized_blob(
    state: &AppState,
    guid: &str,
    auth: &AuthUser,
    write: bool,
) -> Result<(i64, Value), ApiError> {
    let level = ab_access_level(state, auth.0.sub, auth.0.is_admin, guid).await?;
    if level == 0 || (write && level < 2) {
        return Err(ApiError::forbidden("Insufficient permission"));
    }
    load_ab_blob(state, guid).await
}

async fn ab_access_level(
    state: &AppState,
    user_id: i64,
    is_admin: bool,
    guid: &str,
) -> Result<i8, ApiError> {
    let row: Option<(i64, Option<i64>)> =
        sqlx::query_as("SELECT id, owner_user_id FROM address_books WHERE guid = ?")
            .bind(guid)
            .fetch_optional(&state.pool)
            .await?;
    let Some((ab_id, owner_user_id)) = row else {
        return Err(ApiError::not_found("通訊錄不存在"));
    };
    if is_admin || owner_user_id == Some(user_id) {
        return Ok(3);
    }
    // 官方權限優先序：個人 > 群組 > 所有人。
    // 依 share_type 權重（user=3, group=2, everyone=1）取最高優先序層級，
    // 再取該層級的最高權限等級。
    let scoped: Vec<(String, String)> = sqlx::query_as(
        "SELECT share_type, MAX(perm) FROM address_book_permissions
         WHERE ab_id = ?
           AND (share_type = 'everyone'
                OR (share_type = 'user' AND target_id = ?)
                OR (share_type = 'group' AND target_id =
                    (SELECT group_id FROM users WHERE id = ?)))
         GROUP BY share_type",
    )
    .bind(ab_id)
    .bind(user_id)
    .bind(user_id)
    .fetch_all(&state.pool)
    .await?;
    let rank = |share_type: &str| match share_type {
        "user" => 3,
        "group" => 2,
        _ => 1,
    };
    let level_of = |perm: &str| match perm {
        "control" => 3,
        "write" => 2,
        _ => 1,
    };
    // 取 share_type 權重最高者；同層級時取權限等級最高者。
    let mut best_share = 0;
    let mut best_level = 0;
    for (share_type, perm) in scoped {
        let share = rank(&share_type);
        let level = level_of(&perm);
        if share > best_share || (share == best_share && level > best_level) {
            best_share = share;
            best_level = level;
        }
    }
    Ok(best_level)
}

async fn lock_ab_blob(
    state: &AppState,
    guid: &str,
) -> Result<(Transaction<'static, MySql>, i64, Value), ApiError> {
    let mut tx = state.pool.begin().await?;
    let id: i64 = sqlx::query_scalar("SELECT id FROM address_books WHERE guid = ? FOR UPDATE")
        .bind(guid)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::not_found("通訊錄不存在"))?;
    let data: Option<String> =
        sqlx::query_scalar("SELECT data FROM peers WHERE ab_id = ? FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let blob = parse_ab_data(data.as_deref().unwrap_or("{}"));
    Ok((tx, id, blob))
}

async fn save_ab_blob(
    mut tx: Transaction<'_, MySql>,
    ab_id: i64,
    blob: &Value,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO peers (ab_id, data) VALUES (?, ?)
         ON DUPLICATE KEY UPDATE data = VALUES(data)",
    )
    .bind(ab_id)
    .bind(blob.to_string())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

fn tag_values(blob: &Value) -> Vec<Value> {
    let colors = blob["tag_colors"].as_object();
    blob["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|name| {
            json!({
                "name": name,
                "color": colors.and_then(|map| map.get(name)).cloned().unwrap_or(json!(0)),
            })
        })
        .collect()
}

/// Web GET 格式 `{tags:[...]}`。
pub async fn list_tags(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    verify_content_access(&state, &session, &guid, false).await?;
    let (_, blob) = load_ab_blob(&state, &guid).await?;
    Ok(Json(json!({ "tags": tag_values(&blob) })))
}

/// RustDesk POST 格式為直接陣列。
pub async fn list_tags_client(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(guid): Path<String>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let (_, blob) = load_authorized_blob(&state, &guid, &auth, false).await?;
    Ok(Json(tag_values(&blob)))
}

#[derive(Deserialize)]
pub struct TagReq {
    #[serde(default)]
    pub name: String,
    pub color: Option<Value>,
}

pub async fn add_tag(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<TagReq>,
) -> Result<StatusCode, ApiError> {
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("標籤名稱不能為空"));
    }
    verify_content_access(&state, &session, &guid, true).await?;
    let (tx, ab_id, mut blob) = lock_ab_blob(&state, &guid).await?;
    let tags = blob["tags"].as_array_mut().expect("normalized tags");
    if tags.iter().any(|tag| tag.as_str() == Some(name)) {
        return Err(ApiError::bad_request("標籤已存在"));
    }
    tags.push(json!(name));
    blob["tag_colors"][name] = body.color.as_ref().map(normalize_color).unwrap_or(json!(0));
    save_ab_blob(tx, ab_id, &blob).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "ab_content_change",
        &format!("通訊錄 {guid} 新增標籤 {name}"),
    )
    .await;
    Ok(StatusCode::OK)
}

pub async fn update_tag(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<TagReq>,
) -> Result<StatusCode, ApiError> {
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("標籤名稱不能為空"));
    }
    verify_content_access(&state, &session, &guid, true).await?;
    let (tx, ab_id, mut blob) = lock_ab_blob(&state, &guid).await?;
    let found = blob["tags"]
        .as_array()
        .is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some(name)));
    if !found {
        return Err(ApiError::not_found("標籤不存在"));
    }
    if let Some(color) = body.color.as_ref() {
        blob["tag_colors"][name] = normalize_color(color);
    }
    save_ab_blob(tx, ab_id, &blob).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "ab_content_change",
        &format!("通訊錄 {guid} 更新標籤 {name}"),
    )
    .await;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
pub struct RenameTagReq {
    #[serde(default)]
    pub old: String,
    #[serde(default)]
    pub new: String,
}

pub async fn rename_tag(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<RenameTagReq>,
) -> Result<StatusCode, ApiError> {
    let old = body.old.trim();
    let new = body.new.trim();
    if old.is_empty() || new.is_empty() {
        return Err(ApiError::bad_request("標籤名稱不能為空"));
    }
    verify_content_access(&state, &session, &guid, true).await?;
    let (tx, ab_id, mut blob) = lock_ab_blob(&state, &guid).await?;
    let tags = blob["tags"].as_array_mut().expect("normalized tags");
    if tags.iter().any(|tag| tag.as_str() == Some(new)) {
        return Err(ApiError::bad_request("標籤已存在"));
    }
    let Some(tag) = tags.iter_mut().find(|tag| tag.as_str() == Some(old)) else {
        return Err(ApiError::not_found("標籤不存在"));
    };
    *tag = json!(new);
    let color = blob["tag_colors"]
        .as_object_mut()
        .and_then(|colors| colors.remove(old))
        .unwrap_or(json!(0));
    blob["tag_colors"][new] = color;
    if let Some(peers) = blob["peers"].as_array_mut() {
        for peer in peers {
            if let Some(peer_tags) = peer["tags"].as_array_mut() {
                for tag in peer_tags {
                    if tag.as_str() == Some(old) {
                        *tag = json!(new);
                    }
                }
            }
        }
    }
    save_ab_blob(tx, ab_id, &blob).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "ab_content_change",
        &format!("通訊錄 {guid} 標籤更名 {old} → {new}"),
    )
    .await;
    Ok(StatusCode::OK)
}

pub async fn delete_tag(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    let names = string_targets(&body, &["name"]);
    if names.is_empty() {
        return Err(ApiError::bad_request("標籤名稱不能為空"));
    }
    verify_content_access(&state, &session, &guid, true).await?;
    let (tx, ab_id, mut blob) = lock_ab_blob(&state, &guid).await?;
    if let Some(tags) = blob["tags"].as_array_mut() {
        tags.retain(|tag| {
            !tag.as_str()
                .is_some_and(|name| names.iter().any(|v| v == name))
        });
    }
    if let Some(colors) = blob["tag_colors"].as_object_mut() {
        for name in &names {
            colors.remove(name);
        }
    }
    if let Some(peers) = blob["peers"].as_array_mut() {
        for peer in peers {
            if let Some(tags) = peer["tags"].as_array_mut() {
                tags.retain(|tag| {
                    !tag.as_str()
                        .is_some_and(|name| names.iter().any(|v| v == name))
                });
            }
        }
    }
    save_ab_blob(tx, ab_id, &blob).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "ab_content_change",
        &format!("通訊錄 {guid} 刪除標籤 {}", names.join(",")),
    )
    .await;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
pub struct PeerReq {
    #[serde(default, alias = "peer_id")]
    pub id: String,
    pub alias: Option<String>,
    pub username: Option<String>,
    pub hostname: Option<String>,
    pub platform: Option<String>,
    pub tags: Option<Vec<String>>,
    pub note: Option<String>,
    pub password: Option<String>,
    pub hash: Option<String>,
}

/// Web GET 端點，補上 web 既有的 `peer_id` 別名。
pub async fn list_peers(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    verify_content_access(&state, &session, &guid, false).await?;
    let (_, blob) = load_ab_blob(&state, &guid).await?;
    let level = ab_access_level(&state, session.sub, session.is_admin, &guid).await?;
    let peers: Vec<Value> = blob["peers"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|mut peer| {
            peer["peer_id"] = peer["id"].clone();
            // R2-N4：唯讀（level < 2）不回設備連線密碼。
            if level < 2 {
                if let Value::Object(map) = &mut peer {
                    map.remove("password");
                    map.remove("hash");
                }
            }
            peer
        })
        .collect();
    Ok(Json(json!({ "peers": peers })))
}

pub async fn add_peer(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<PeerReq>,
) -> Result<StatusCode, ApiError> {
    let id = body.id.trim();
    if id.is_empty() {
        return Err(ApiError::bad_request("id 不能為空"));
    }
    verify_content_access(&state, &session, &guid, true).await?;
    let (tx, ab_id, mut blob) = lock_ab_blob(&state, &guid).await?;
    let peers = blob["peers"].as_array_mut().expect("normalized peers");
    if peers.iter().any(|peer| peer["id"] == id) {
        return Err(ApiError::bad_request("聯絡人已存在"));
    }
    let mut peer = json!({
        "id": id,
        "alias": body.alias.unwrap_or_default(),
        "username": body.username.unwrap_or_default(),
        "hostname": body.hostname.unwrap_or_default(),
        "platform": body.platform.unwrap_or_default(),
        "tags": body.tags.unwrap_or_default(),
    });
    if let Some(note) = body.note {
        peer["note"] = json!(note);
    }
    if let Some(password) = body.password {
        peer["password"] = json!(password);
    }
    if let Some(hash) = body.hash {
        peer["hash"] = json!(hash);
    }
    peers.push(peer);
    save_ab_blob(tx, ab_id, &blob).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "ab_content_change",
        &format!("通訊錄 {guid} 新增設備 {}", body.id),
    )
    .await;
    Ok(StatusCode::OK)
}

pub async fn update_peer(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<PeerReq>,
) -> Result<StatusCode, ApiError> {
    let id = body.id.trim();
    if id.is_empty() {
        return Err(ApiError::bad_request("id 不能為空"));
    }
    verify_content_access(&state, &session, &guid, true).await?;
    let (tx, ab_id, mut blob) = lock_ab_blob(&state, &guid).await?;
    let peer = blob["peers"]
        .as_array_mut()
        .and_then(|peers| peers.iter_mut().find(|peer| peer["id"] == id))
        .ok_or_else(|| ApiError::not_found("聯絡人不存在"))?;
    set_if_some(peer, "alias", body.alias);
    set_if_some(peer, "username", body.username);
    set_if_some(peer, "hostname", body.hostname);
    set_if_some(peer, "platform", body.platform);
    set_if_some(peer, "note", body.note);
    set_if_some(peer, "password", body.password);
    set_if_some(peer, "hash", body.hash);
    if let Some(tags) = body.tags {
        peer["tags"] = json!(tags);
    }
    save_ab_blob(tx, ab_id, &blob).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "ab_content_change",
        &format!("通訊錄 {guid} 更新設備 {id}"),
    )
    .await;
    Ok(StatusCode::OK)
}

pub async fn delete_peer(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    let ids = string_targets(&body, &["id", "peer_id"]);
    if ids.is_empty() {
        return Err(ApiError::bad_request("id 不能為空"));
    }
    verify_content_access(&state, &session, &guid, true).await?;
    let (tx, ab_id, mut blob) = lock_ab_blob(&state, &guid).await?;
    let mut deleted = Vec::new();
    if let Some(peers) = blob["peers"].as_array_mut() {
        let mut kept = Vec::with_capacity(peers.len());
        for peer in std::mem::take(peers) {
            if peer["id"]
                .as_str()
                .is_some_and(|id| ids.iter().any(|value| value == id))
            {
                deleted.push(peer);
            } else {
                kept.push(peer);
            }
        }
        *peers = kept;
    }
    if deleted.is_empty() {
        return Err(ApiError::not_found("聯絡人不存在"));
    }
    blob["trash"]
        .as_array_mut()
        .expect("normalized trash")
        .extend(deleted);
    save_ab_blob(tx, ab_id, &blob).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "ab_content_change",
        &format!("通訊錄 {guid} 刪除設備 {}", ids.join(",")),
    )
    .await;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
pub struct RestorePeerReq {
    pub peer_id: String,
}

/// 列出通訊錄回收站；僅有寫入權限者可存取。
pub async fn list_trash(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (_, blob) = load_authorized_blob(&state, &guid, &auth, true).await?;
    let peers: Vec<Value> = blob["trash"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|mut peer| {
            peer["peer_id"] = peer["id"].clone();
            peer
        })
        .collect();
    Ok(Json(json!({ "peers": peers })))
}

/// 將回收站中的聯絡人還原至通訊錄。
pub async fn restore_peer(
    State(state): State<AppState>,
    session: Session,
    Path(guid): Path<String>,
    Json(body): Json<RestorePeerReq>,
) -> Result<StatusCode, ApiError> {
    let peer_id = body.peer_id.trim();
    if peer_id.is_empty() {
        return Err(ApiError::bad_request("id 不能為空"));
    }
    verify_content_access(&state, &session, &guid, true).await?;
    let (tx, ab_id, mut blob) = lock_ab_blob(&state, &guid).await?;
    if blob["peers"]
        .as_array()
        .is_some_and(|peers| peers.iter().any(|peer| peer["id"] == peer_id))
    {
        return Err(ApiError::bad_request("聯絡人已存在"));
    }
    let trash = blob["trash"].as_array_mut().expect("normalized trash");
    let index = trash
        .iter()
        .position(|peer| peer["id"] == peer_id)
        .ok_or_else(|| ApiError::not_found("回收站聯絡人不存在"))?;
    let peer = trash.remove(index);
    blob["peers"]
        .as_array_mut()
        .expect("normalized peers")
        .push(peer);
    save_ab_blob(tx, ab_id, &blob).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "ab_content_change",
        &format!("通訊錄 {guid} 還原設備 {peer_id}"),
    )
    .await;
    Ok(StatusCode::OK)
}

/// 永久刪除回收站中的聯絡人。
pub async fn purge_peer(
    State(state): State<AppState>,
    session: Session,
    Path((guid, peer_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    verify_content_access(&state, &session, &guid, true).await?;
    let (tx, ab_id, mut blob) = lock_ab_blob(&state, &guid).await?;
    let trash = blob["trash"].as_array_mut().expect("normalized trash");
    let before = trash.len();
    trash.retain(|peer| peer["id"] != peer_id);
    if trash.len() == before {
        return Err(ApiError::not_found("回收站聯絡人不存在"));
    }
    save_ab_blob(tx, ab_id, &blob).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "ab_content_change",
        &format!("通訊錄 {guid} 永久刪除設備 {peer_id}"),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

fn set_if_some(peer: &mut Value, key: &str, value: Option<String>) {
    if let Some(value) = value {
        peer[key] = json!(value);
    }
}

fn string_targets(body: &Value, object_keys: &[&str]) -> Vec<String> {
    if let Some(values) = body.as_array() {
        return values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }
    object_keys
        .iter()
        .find_map(|key| body.get(key).and_then(Value::as_str))
        .map(|value| vec![value.to_owned()])
        .unwrap_or_default()
}

fn page_bounds(query: &PageQuery, total: usize) -> (usize, usize) {
    let page_size = query.page_size.unwrap_or(100).clamp(1, 500);
    let current = query.current.unwrap_or(1).max(1);
    let start = (current - 1).saturating_mul(page_size).min(total);
    (start, page_size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strip_peer_credentials_removes_password_and_hash() {
        let mut blob = json!({
            "peers": [
                {"id": "a", "alias": "A", "password": "secret", "hash": "abc"},
                {"id": "b", "alias": "B"}
            ],
            "trash": [
                {"id": "c", "password": "old", "hash": "def"}
            ]
        });
        strip_peer_credentials_from_blob(&mut blob);
        assert_eq!(blob["peers"][0].get("password"), None);
        assert_eq!(blob["peers"][0].get("hash"), None);
        assert_eq!(blob["peers"][0]["alias"], "A");
        assert_eq!(blob["peers"][1]["id"], "b");
        assert_eq!(blob["trash"][0].get("password"), None);
        assert_eq!(blob["trash"][0].get("hash"), None);
    }
}
