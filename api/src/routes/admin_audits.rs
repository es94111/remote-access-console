//! 管理端點 — 審計日誌查詢。

use axum::extract::{Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::models::AuditLog;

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

#[derive(Serialize)]
pub struct AuditLogOut {
    pub id: i64,
    pub created_at: String,
    pub user_id: Option<i64>,
    pub device_id: Option<i64>,
    pub kind: String,
    pub action: String,
    pub detail: Option<String>,
}

impl From<AuditLog> for AuditLogOut {
    fn from(a: AuditLog) -> Self {
        Self {
            id: a.id,
            created_at: a.created_at.to_string(),
            user_id: a.user_id,
            device_id: a.device_id,
            kind: a.kind,
            action: a.action,
            detail: a.detail,
        }
    }
}

async fn list_audits(
    state: &AppState,
    user_id: i64,
    is_admin: bool,
    kind: &str,
    q: QueryParams,
) -> Result<Json<AuditList>, ApiError> {
    let _ = require_perm(&state.pool, user_id, is_admin, "logs:view").await?;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let offset = q.offset.unwrap_or(0).max(0);
    let logs: Vec<AuditLog> =
        sqlx::query_as("SELECT * FROM audit_logs WHERE kind = ? ORDER BY id DESC LIMIT ? OFFSET ?")
            .bind(kind)
            .bind(limit)
            .bind(offset)
            .fetch_all(&state.pool)
            .await?;
    Ok(Json(AuditList {
        logs: logs.into_iter().map(AuditLogOut::from).collect(),
    }))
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
