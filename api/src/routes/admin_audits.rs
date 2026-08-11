//! 管理端點 — 審計日誌查詢、CSV 匯出、連線備註。

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::admin_settings::get_setting;
use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;

#[derive(Deserialize)]
pub struct QueryParams {
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

#[derive(Serialize)]
pub struct AuditList {
    pub logs: Vec<AuditLogOut>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct AuditLogOut {
    pub id: i64,
    pub created_at: String,
    pub user_id: Option<i64>,
    pub device_id: Option<i64>,
    pub kind: String,
    pub action: String,
    pub detail: Option<String>,
    pub note: Option<String>,
    pub user_name: Option<String>,
    pub device_name: Option<String>,
}

/// 若 `only_admin_can_view_logs` 開關啟用，非管理員即使有 logs:view 權限也不能查。
async fn check_logs_access(state: &AppState, user_id: i64, is_admin: bool) -> Result<(), ApiError> {
    let _ = require_perm(&state.pool, user_id, is_admin, "logs:view").await?;
    let only_admin = get_setting(&state.pool, "only_admin_can_view_logs")
        .await
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);
    if only_admin && !is_admin {
        return Err(ApiError::forbidden("只有管理員可以存取日誌"));
    }
    Ok(())
}

async fn list_audits(
    state: &AppState,
    user_id: i64,
    is_admin: bool,
    kind: &str,
    q: QueryParams,
) -> Result<Json<AuditList>, ApiError> {
    check_logs_access(state, user_id, is_admin).await?;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let offset = q.offset.unwrap_or(0).max(0);
    // 個人日誌範圍：非管理員只能看與自己相關的日誌。
    // - conn/file：自己擁有的設備當被控或主控（device_id 屬於自己），或自己是主控使用者（user_id = 自己）
    // - alarm：自己擁有的設備或自己登入帳號的警報
    // - console：自己執行的操作（user_id = 自己）
    // Global Admin Role（logs:view）→ 可看全部日誌（與管理員同）。
    let scope = super::load_scope(&state.pool, user_id, is_admin).await;
    let logs: Vec<AuditLogOut> = if is_admin || scope.has_global {
        sqlx::query_as(
            "SELECT a.id, DATE_FORMAT(a.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    a.user_id, a.device_id, a.kind, a.action, a.detail, a.note,
                    COALESCE(NULLIF(u.display_name, ''), u.name) AS user_name,
                    NULLIF(d.name, '') AS device_name
             FROM audit_logs a
             LEFT JOIN users u ON u.id = a.user_id
             LEFT JOIN devices d ON d.id = a.device_id
             WHERE a.kind = ? ORDER BY a.id DESC LIMIT ? OFFSET ?",
        )
        .bind(kind)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT a.id, DATE_FORMAT(a.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    a.user_id, a.device_id, a.kind, a.action, a.detail, a.note,
                    COALESCE(NULLIF(u.display_name, ''), u.name) AS user_name,
                    NULLIF(d.name, '') AS device_name
             FROM audit_logs a
             LEFT JOIN users u ON u.id = a.user_id
             LEFT JOIN devices d ON d.id = a.device_id
             WHERE a.kind = ?
               AND (
                    a.user_id = ?
                    OR a.device_id IN (SELECT id FROM devices WHERE owner_user_id = ?)
               )
             ORDER BY a.id DESC LIMIT ? OFFSET ?",
        )
        .bind(kind)
        .bind(user_id)
        .bind(user_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.pool)
        .await?
    };
    Ok(Json(AuditList { logs }))
}

pub async fn list_conn(
    State(state): State<AppState>,
    user: ConsoleUser,
    q: Query<QueryParams>,
) -> Result<Json<AuditList>, ApiError> {
    list_audits(&state, user.0.sub, user.0.is_admin, "conn", q.0).await
}
pub async fn list_file(
    State(state): State<AppState>,
    user: ConsoleUser,
    q: Query<QueryParams>,
) -> Result<Json<AuditList>, ApiError> {
    list_audits(&state, user.0.sub, user.0.is_admin, "file", q.0).await
}
pub async fn list_alarm(
    State(state): State<AppState>,
    user: ConsoleUser,
    q: Query<QueryParams>,
) -> Result<Json<AuditList>, ApiError> {
    list_audits(&state, user.0.sub, user.0.is_admin, "alarm", q.0).await
}
pub async fn list_console(
    State(state): State<AppState>,
    user: ConsoleUser,
    q: Query<QueryParams>,
) -> Result<Json<AuditList>, ApiError> {
    list_audits(&state, user.0.sub, user.0.is_admin, "console", q.0).await
}

/// CSV 匯出。每批最多 1000 筆，遵循 limit/offset。
pub async fn export_csv(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(kind): Path<String>,
    q: Query<QueryParams>,
) -> Result<axum::response::Response, ApiError> {
    check_logs_access(&state, user.0.sub, user.0.is_admin).await?;
    if !["conn", "file", "alarm", "console"].contains(&kind.as_str()) {
        return Err(ApiError::bad_request("未知的日誌類型"));
    }
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "audits:export").await?;
    let limit = q.limit.unwrap_or(1000).clamp(1, 1000);
    let offset = q.offset.unwrap_or(0).max(0);
    // 個人日誌範圍：與 list_audits 相同，非管理員只匯出與自己相關的日誌。
    let logs: Vec<AuditLogOut> = if user.0.is_admin {
        sqlx::query_as(
            "SELECT a.id, DATE_FORMAT(a.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    a.user_id, a.device_id, a.kind, a.action, a.detail, a.note,
                    COALESCE(NULLIF(u.display_name, ''), u.name) AS user_name,
                    NULLIF(d.name, '') AS device_name
             FROM audit_logs a
             LEFT JOIN users u ON u.id = a.user_id
             LEFT JOIN devices d ON d.id = a.device_id
             WHERE a.kind = ? ORDER BY a.id DESC LIMIT ? OFFSET ?",
        )
        .bind(&kind)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT a.id, DATE_FORMAT(a.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    a.user_id, a.device_id, a.kind, a.action, a.detail, a.note,
                    COALESCE(NULLIF(u.display_name, ''), u.name) AS user_name,
                    NULLIF(d.name, '') AS device_name
             FROM audit_logs a
             LEFT JOIN users u ON u.id = a.user_id
             LEFT JOIN devices d ON d.id = a.device_id
             WHERE a.kind = ?
               AND (
                    a.user_id = ?
                    OR a.device_id IN (SELECT id FROM devices WHERE owner_user_id = ?)
               )
             ORDER BY a.id DESC LIMIT ? OFFSET ?",
        )
        .bind(&kind)
        .bind(user.0.sub)
        .bind(user.0.sub)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.pool)
        .await?
    };

    let mut csv = String::from(
        "id,created_at,user_id,user_name,device_id,device_name,kind,action,detail,note\n",
    );
    for l in logs {
        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{}\n",
            l.id,
            csv_escape(&l.created_at),
            l.user_id.map(|v| v.to_string()).unwrap_or_default(),
            csv_escape(&l.user_name.unwrap_or_default()),
            l.device_id.map(|v| v.to_string()).unwrap_or_default(),
            csv_escape(&l.device_name.unwrap_or_default()),
            csv_escape(&l.kind),
            csv_escape(&l.action),
            csv_escape(&l.detail.unwrap_or_default()),
            csv_escape(&l.note.unwrap_or_default()),
        ));
    }
    let filename = format!("audits_{kind}.csv");
    Ok((
        [(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string())],
        [(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )],
        csv,
    )
        .into_response())
}

/// CSV 欄位轉義：含逗號/引號/換行則以雙引號包住，內部引號重複。
/// 另防 CSV formula 注入：以 `=`、`+`、`-`、`@` 開頭的值前置 `'`，
/// 避免 Excel/LibreOffice 開啟時把審計內容當成公式執行。
fn csv_escape(s: &str) -> String {
    let s = if s.starts_with('=') || s.starts_with('+') || s.starts_with('-') || s.starts_with('@')
    {
        format!("'{}", s)
    } else {
        s.to_string()
    };
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

#[derive(Deserialize)]
pub struct NoteReq {
    pub note: String,
}

/// 編輯連線備註。官方「有檢視權限可編輯備註」。
/// 非管理員只能編輯與自己相關的日誌（自己執行的操作，或自己擁有的設備）。
pub async fn set_note(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(id): Path<i64>,
    Json(body): Json<NoteReq>,
) -> Result<Json<Value>, ApiError> {
    check_logs_access(&state, user.0.sub, user.0.is_admin).await?;
    // 非管理員：僅允許編輯自己相關的日誌，避免越權修改他人日誌備註
    if !user.0.is_admin {
        let owned: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM audit_logs
             WHERE id = ?
               AND (user_id = ?
                    OR device_id IN (SELECT id FROM devices WHERE owner_user_id = ?))",
        )
        .bind(id)
        .bind(user.0.sub)
        .bind(user.0.sub)
        .fetch_optional(&state.pool)
        .await?;
        if owned.is_none() {
            return Err(ApiError::forbidden("只能編輯與自己相關的日誌"));
        }
    }
    let res = sqlx::query("UPDATE audit_logs SET note = ? WHERE id = ?")
        .bind(&body.note)
        .bind(id)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("日誌不存在"));
    }
    Ok(Json(json!({ "id": id, "note": body.note })))
}
