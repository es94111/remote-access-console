//! 管理端點 — 儀表板統計。
//! 提供使用者/設備/通訊錄/審計的總覽計數與近期活動。

use axum::extract::State;
use axum::Json;
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;

/// 非管理員的設備範圍 WHERE 條件（與 list_devices 相同規則）。
/// 回傳 (條件字串, 參數)；條件永非空（無範圍時只看自己的設備）。
///
/// 回傳字串僅由固定 SQL 片段與 `?` 佔位符組成，實際值一律走 bind 參數，
/// 因此可安全交給 `sqlx::AssertSqlSafe`。
fn device_scope_conditions(scope: &super::ScopeInfo, me: i64) -> (String, Vec<i64>) {
    let mut conds: Vec<String> = Vec::new();
    let mut binds: Vec<i64> = Vec::new();
    if scope.has_individual {
        conds.push("owner_user_id = ?".to_string());
        binds.push(me);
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
        binds.push(me);
    }
    (format!("({})", conds.join(" OR ")), binds)
}

pub async fn stats(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "dashboard:view").await?;
    let scope = super::load_scope(&state.pool, user.0.sub, user.0.is_admin).await;

    // 管理員 / 全域角色：系統總覽。
    if user.0.is_admin || scope.has_global {
        let users: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
            .fetch_one(&state.pool)
            .await?;
        let devices: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM devices")
            .fetch_one(&state.pool)
            .await?;
        let online_devices: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM devices WHERE last_online > NOW() - INTERVAL 5 MINUTE",
        )
        .fetch_one(&state.pool)
        .await?;
        let abs: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM address_books")
            .fetch_one(&state.pool)
            .await?;
        let audits: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM audit_logs WHERE trust_level <> 'quarantined'")
                .fetch_one(&state.pool)
                .await?;

        // 近期連線審計（最近 10 筆）
        let recent = sqlx::query_as::<_, (i64, String, String, String, Option<String>)>(
            "SELECT id, DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    kind, action, detail FROM audit_logs
             WHERE trust_level <> 'quarantined' ORDER BY id DESC LIMIT 10",
        )
        .fetch_all(&state.pool)
        .await?;
        let recent: Vec<Value> = recent
            .into_iter()
            .map(|(id, created_at, kind, action, detail)| {
                json!({ "id": id, "created_at": created_at, "kind": kind, "action": action, "detail": detail })
            })
            .collect();

        return Ok(Json(json!({
            "users": users.0,
            "devices": devices.0,
            "online_devices": online_devices.0,
            "address_books": abs.0,
            "audit_logs": audits.0,
            "recent_audits": recent,
        })));
    }

    // 安全：非管理員只能看到自己範圍內的統計，避免洩漏全系統的使用者/設備/審計資料。
    let me = user.0.sub;

    // 使用者數：與 list_users 相同的範圍（自己 + 所選使用者群組成員）。
    let users: (i64,) = if scope.user_group_ids.is_empty() {
        sqlx::query_as("SELECT COUNT(*) FROM users WHERE id = ?")
            .bind(me)
            .fetch_one(&state.pool)
            .await?
    } else if scope.has_individual {
        let ph = vec!["?"; scope.user_group_ids.len()].join(",");
        let sql = format!("SELECT COUNT(*) FROM users WHERE id = ? OR group_id IN ({ph})");
        let mut q = sqlx::query_as::<_, (i64,)>(sqlx::AssertSqlSafe(sql)).bind(me);
        for g in &scope.user_group_ids {
            q = q.bind(*g);
        }
        q.fetch_one(&state.pool).await?
    } else {
        let ph = vec!["?"; scope.user_group_ids.len()].join(",");
        let sql = format!("SELECT COUNT(*) FROM users WHERE group_id IN ({ph})");
        let mut q = sqlx::query_as::<_, (i64,)>(sqlx::AssertSqlSafe(sql));
        for g in &scope.user_group_ids {
            q = q.bind(*g);
        }
        q.fetch_one(&state.pool).await?
    };

    // 設備數 / 線上設備數：與 list_devices 相同的範圍。
    let (dev_cond, dev_binds) = device_scope_conditions(&scope, me);
    let devices: (i64,) = {
        let sql = format!("SELECT COUNT(*) FROM devices WHERE {dev_cond}");
        let mut q = sqlx::query_as::<_, (i64,)>(sqlx::AssertSqlSafe(sql));
        for b in &dev_binds {
            q = q.bind(*b);
        }
        q.fetch_one(&state.pool).await?
    };
    let online_devices: (i64,) = {
        let sql = format!(
            "SELECT COUNT(*) FROM devices WHERE {dev_cond} AND last_online > NOW() - INTERVAL 5 MINUTE"
        );
        let mut q = sqlx::query_as::<_, (i64,)>(sqlx::AssertSqlSafe(sql));
        for b in &dev_binds {
            q = q.bind(*b);
        }
        q.fetch_one(&state.pool).await?
    };

    // 通訊錄數：自己擁有 + 共享給自己的。
    let abs: (i64,) = sqlx::query_as(
        "SELECT COUNT(DISTINCT ab.id) FROM address_books ab
         LEFT JOIN address_book_permissions abp ON abp.ab_id = ab.id
         WHERE ab.owner_user_id = ?
            OR abp.share_type = 'everyone'
            OR (abp.share_type = 'user' AND abp.target_id = ?)
            OR (abp.share_type = 'group' AND abp.target_id =
                (SELECT group_id FROM users WHERE id = ?))",
    )
    .bind(me)
    .bind(me)
    .bind(me)
    .fetch_one(&state.pool)
    .await?;

    // 審計數 / 近期審計：與 list_audits 相同的範圍（自己 + 自己範圍內設備）。
    let audit_where = format!(
        "(a.user_id = ? OR a.device_id IN (SELECT id FROM devices WHERE {dev_cond}))
         AND a.trust_level <> 'quarantined'"
    );
    let audits: (i64,) = {
        let sql = format!("SELECT COUNT(*) FROM audit_logs a WHERE {audit_where}");
        let mut q = sqlx::query_as::<_, (i64,)>(sqlx::AssertSqlSafe(sql)).bind(me);
        for b in &dev_binds {
            q = q.bind(*b);
        }
        q.fetch_one(&state.pool).await?
    };
    let recent = {
        let sql = format!(
            "SELECT a.id, DATE_FORMAT(a.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    a.kind, a.action, a.detail
             FROM audit_logs a
             WHERE {audit_where}
             ORDER BY a.id DESC LIMIT 10"
        );
        let mut q = sqlx::query_as::<_, (i64, String, String, String, Option<String>)>(
            sqlx::AssertSqlSafe(sql),
        )
        .bind(me);
        for b in &dev_binds {
            q = q.bind(*b);
        }
        q.fetch_all(&state.pool).await?
    };
    let recent: Vec<Value> = recent
        .into_iter()
        .map(|(id, created_at, kind, action, detail)| {
            json!({ "id": id, "created_at": created_at, "kind": kind, "action": action, "detail": detail })
        })
        .collect();

    Ok(Json(json!({
        "users": users.0,
        "devices": devices.0,
        "online_devices": online_devices.0,
        "address_books": abs.0,
        "audit_logs": audits.0,
        "recent_audits": recent,
    })))
}
