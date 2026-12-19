//! 管理端點 — 審計日誌查詢、CSV 匯出、連線備註。

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{MySql, QueryBuilder};

use super::admin_settings::get_setting;
use super::{AppState, Session};
use crate::error::ApiError;

#[derive(Default, Deserialize)]
pub struct QueryParams {
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
    pub kind: Option<String>,
    pub device: Option<String>,
    pub operator: Option<String>,
    pub source_ip: Option<String>,
    pub trust_level: Option<String>,
    pub primary_auth: Option<i16>,
    pub connection_state: Option<String>,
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
    pub controller_name: Option<String>,
    pub source_device: Option<String>,
    pub target_device: Option<String>,
    pub source_ip: Option<String>,
    pub reporter_ip: Option<String>,
    pub trust_level: String,
    pub primary_auth: Option<i16>,
    pub two_factor: Option<i16>,
    pub connection_state: Option<String>,
    pub connection_ref: Option<String>,
}

/// 若 `only_admin_can_view_logs` 開關啟用，非管理員即使有 logs:view 權限也不能查。
pub(crate) async fn check_logs_access(state: &AppState, session: &Session) -> Result<(), ApiError> {
    session.require_perm(&state.pool, "logs:view").await?;
    let only_admin = get_setting(&state.pool, "only_admin_can_view_logs")
        .await
        .and_then(|s| s.parse::<bool>().ok())
        .unwrap_or(false);
    if only_admin && !session.is_admin {
        return Err(ApiError::forbidden("只有管理員可以存取日誌"));
    }
    Ok(())
}

pub(crate) async fn load_audits(
    state: &AppState,
    session: &Session,
    kind: &str,
    q: &QueryParams,
    default_limit: i64,
    limit_max: i64,
) -> Result<Vec<AuditLogOut>, ApiError> {
    check_logs_access(state, session).await?;
    if !["conn", "file", "alarm", "console"].contains(&kind) {
        return Err(ApiError::bad_request("未知的日誌類型"));
    }
    if q.trust_level.as_deref().is_some_and(|level| {
        ![
            "managed_signed",
            "authenticated",
            "unverified",
            "quarantined",
        ]
        .contains(&level)
    }) {
        return Err(ApiError::bad_request("未知的審計信任等級"));
    }
    let scope = super::load_scope(&state.pool, session.sub, session.is_admin).await;
    let mut sql = QueryBuilder::<MySql>::new(
        "SELECT a.id, DATE_FORMAT(a.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                a.user_id, a.device_id, a.kind, a.action, a.detail, a.note,
                COALESCE(NULLIF(u.display_name, ''), u.name) AS user_name,
                COALESCE(a.device_name_snapshot, NULLIF(d.name, '')) AS device_name,
                a.controller_name, a.source_device, COALESCE(a.target_device, d.guid) AS target_device,
                a.source_ip, a.reporter_ip, a.trust_level,
                a.primary_auth, a.two_factor, a.connection_state, a.connection_ref
         FROM audit_logs a LEFT JOIN users u ON u.id = a.user_id
         LEFT JOIN devices d ON d.id = a.device_id WHERE a.kind = ",
    );
    sql.push_bind(kind);
    if !session.is_admin && !scope.has_global {
        sql.push(" AND (a.user_id = ")
            .push_bind(session.sub)
            .push(" OR d.owner_user_id = ")
            .push_bind(session.sub)
            .push(" OR (d.id IS NULL AND a.target_owner_id = ")
            .push_bind(session.sub)
            .push("))");
    }
    if let Some(device) = q
        .device
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        sql.push(" AND (COALESCE(a.target_device, d.guid) = ")
            .push_bind(device)
            .push(" OR a.source_device = ")
            .push_bind(device)
            .push(")");
    }
    // 操作者來自伺服器驗證的連線資料。主控台操作沿用事件現有的帳號關聯。
    if let Some(operator) = q
        .operator
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        sql.push(" AND (a.controller_name = ")
            .push_bind(operator)
            .push(" OR (a.kind = 'console' AND (u.name = ")
            .push_bind(operator)
            .push(" OR u.display_name = ")
            .push_bind(operator)
            .push(")))");
    }
    if let Some(ip) = q
        .source_ip
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let ip: std::net::IpAddr = ip
            .parse()
            .map_err(|_| ApiError::bad_request("來源 IP 格式無效"))?;
        sql.push(" AND a.source_ip = ").push_bind(ip.to_string());
    }
    if let Some(level) = q
        .trust_level
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        sql.push(" AND a.trust_level = ").push_bind(level);
    }
    if let Some(auth) = q.primary_auth {
        sql.push(" AND a.primary_auth = ").push_bind(auth);
    }
    if let Some(status) = q
        .connection_state
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        sql.push(" AND a.connection_state = ").push_bind(status);
    }
    sql.push(" ORDER BY a.id DESC LIMIT ")
        .push_bind(q.limit.unwrap_or(default_limit).clamp(1, limit_max))
        .push(" OFFSET ")
        .push_bind(q.offset.unwrap_or(0).max(0));
    Ok(sql
        .build_query_as::<AuditLogOut>()
        .fetch_all(&state.pool)
        .await?)
}

async fn list_audits(
    state: &AppState,
    session: &Session,
    kind: &str,
    q: QueryParams,
) -> Result<Json<AuditList>, ApiError> {
    Ok(Json(AuditList {
        logs: load_audits(state, session, kind, &q, 50, 500).await?,
    }))
}

pub async fn list_conn(
    State(state): State<AppState>,
    session: Session,
    q: Query<QueryParams>,
) -> Result<Json<AuditList>, ApiError> {
    list_audits(&state, &session, "conn", q.0).await
}
pub async fn list_file(
    State(state): State<AppState>,
    session: Session,
    q: Query<QueryParams>,
) -> Result<Json<AuditList>, ApiError> {
    list_audits(&state, &session, "file", q.0).await
}
pub async fn list_alarm(
    State(state): State<AppState>,
    session: Session,
    q: Query<QueryParams>,
) -> Result<Json<AuditList>, ApiError> {
    list_audits(&state, &session, "alarm", q.0).await
}
pub async fn list_console(
    State(state): State<AppState>,
    session: Session,
    q: Query<QueryParams>,
) -> Result<Json<AuditList>, ApiError> {
    list_audits(&state, &session, "console", q.0).await
}

/// CSV 匯出。每批最多 1000 筆，遵循 limit/offset。
pub async fn export_csv(
    State(state): State<AppState>,
    session: Session,
    Path(kind): Path<String>,
    q: Query<QueryParams>,
) -> Result<axum::response::Response, ApiError> {
    session.require_perm(&state.pool, "audits:export").await?;
    let logs = load_audits(&state, &session, &kind, &q.0, 1000, 1000).await?;
    let mut csv = String::from(
        "id,created_at,user_id,user_name,device_id,device_name,kind,action,detail,note,controller_name,source_device,target_device,source_ip,reporter_ip,trust_level,primary_auth,two_factor,connection_state,connection_ref\n",
    );
    for log in logs {
        let fields = [
            log.id.to_string(),
            log.created_at,
            log.user_id.map(|v| v.to_string()).unwrap_or_default(),
            log.user_name.unwrap_or_default(),
            log.device_id.map(|v| v.to_string()).unwrap_or_default(),
            log.device_name.unwrap_or_default(),
            log.kind,
            log.action,
            log.detail.unwrap_or_default(),
            log.note.unwrap_or_default(),
            log.controller_name.unwrap_or_default(),
            log.source_device.unwrap_or_default(),
            log.target_device.unwrap_or_default(),
            log.source_ip.unwrap_or_default(),
            log.reporter_ip.unwrap_or_default(),
            log.trust_level,
            log.primary_auth.map(|v| v.to_string()).unwrap_or_default(),
            log.two_factor.map(|v| v.to_string()).unwrap_or_default(),
            log.connection_state.unwrap_or_default(),
            log.connection_ref.unwrap_or_default(),
        ];
        csv.push_str(
            &fields
                .iter()
                .map(|field| csv_escape(field))
                .collect::<Vec<_>>()
                .join(","),
        );
        csv.push('\n');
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
    session: Session,
    Path(id): Path<i64>,
    Json(body): Json<NoteReq>,
) -> Result<Json<Value>, ApiError> {
    check_logs_access(&state, &session).await?;
    // 非管理員：僅允許編輯自己相關的日誌，避免越權修改他人日誌備註
    if !session.is_admin {
        let owned: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM audit_logs
             WHERE id = ?
               AND (user_id = ?
                    OR device_id IN (SELECT id FROM devices WHERE owner_user_id = ?))",
        )
        .bind(id)
        .bind(session.sub)
        .bind(session.sub)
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
    // E-13：備註本身也是審計證據——改動備註要留下紀錄（不含備註內容，避免
    // 敏感資訊進日誌），否則可悄悄改寫審計軌跡。
    super::log_console(
        &state.pool,
        session.sub,
        "audit_note_update",
        &format!("更新審計日誌 {id} 的備註"),
    )
    .await;
    Ok(Json(json!({ "id": id, "note": body.note })))
}
