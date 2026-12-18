//! Authorization and telemetry for managed RustDesk endpoints and the paired connection servers.

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::Json;
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{MySqlConnection, MySqlPool};
use subtle::ConstantTimeEq;

use super::{AppState, ClientIp, DeviceScopeTarget, Session};
use crate::error::ApiError;

pub(crate) async fn migrate(pool: &MySqlPool) -> anyhow::Result<()> {
    sqlx::query("CREATE TABLE IF NOT EXISTS managed_devices (
        device_id INT PRIMARY KEY, public_key BINARY(32) NOT NULL, device_uuid VARCHAR(128) NOT NULL,
        allow_guest BOOLEAN NOT NULL DEFAULT FALSE, last_ip VARCHAR(45), last_seen DATETIME,
        FOREIGN KEY (device_id) REFERENCES devices(id) ON DELETE CASCADE
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4").execute(pool).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS managed_enrollments (
        device_id INT PRIMARY KEY, token_hash CHAR(64) NOT NULL UNIQUE, allow_guest BOOLEAN NOT NULL,
        expires_at DATETIME NOT NULL, FOREIGN KEY (device_id) REFERENCES devices(id) ON DELETE CASCADE
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4").execute(pool).await?;
    // E-08：票證可選綁定裝置（expected_uuid / expected_key_hash）。
    // 有綁定時 enroll 須比對，防票證外洩後任意裝置冒名註冊。
    for (col, ddl) in [
        ("expected_uuid", "ADD COLUMN expected_uuid VARCHAR(128)"),
        ("expected_key_hash", "ADD COLUMN expected_key_hash CHAR(64)"),
    ] {
        ensure_column(pool, "managed_enrollments", col, ddl).await?;
    }
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS managed_nonces (
        device_id INT NOT NULL, nonce CHAR(36) NOT NULL, expires_at DATETIME NOT NULL,
        PRIMARY KEY (device_id, nonce), INDEX idx_managed_nonce_expiry (expires_at),
        FOREIGN KEY (device_id) REFERENCES devices(id) ON DELETE CASCADE
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4",
    )
    .execute(pool)
    .await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS managed_sessions (
        id CHAR(36) PRIMARY KEY, target_device VARCHAR(64) NOT NULL, target_id INT NOT NULL,
        target_owner_id INT, target_name VARCHAR(128) NOT NULL,
        controller_id INT, controller_name VARCHAR(128), token_version INT, source_device VARCHAR(64),
        source_ip VARCHAR(45) NOT NULL, target_ip VARCHAR(45), state VARCHAR(16) NOT NULL DEFAULT 'pending',
        relay_uuid CHAR(36) UNIQUE, relay_host VARCHAR(256), relay_claims TINYINT NOT NULL DEFAULT 0,
        local_id INT, transport VARCHAR(8), controller_via VARCHAR(16) NOT NULL DEFAULT 'native',
        created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
        last_seen DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP, disconnect_at DATETIME,
        INDEX idx_managed_session_target (target_id, state), INDEX idx_managed_session_controller (controller_id, state)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4").execute(pool).await?;
    Ok(())
}

async fn ensure_column(pool: &MySqlPool, table: &str, col: &str, ddl: &str) -> anyhow::Result<()> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT COUNT(*) FROM information_schema.COLUMNS
         WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? AND COLUMN_NAME = ?",
    )
    .bind(table)
    .bind(col)
    .fetch_optional(pool)
    .await?;
    if exists.is_some_and(|n| n > 0) {
        return Ok(());
    }
    sqlx::query(sqlx::AssertSqlSafe(format!("ALTER TABLE `{table}` {ddl}")))
        .execute(pool)
        .await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct TicketRequest {
    device_id: String,
    #[serde(default)]
    allow_guest: bool,
    /// 可選：綁定裝置 UUID（enroll 時須與裝置回報的 uuid 一致）。
    #[serde(default)]
    device_uuid: Option<String>,
    /// 可選：綁定裝置 Ed25519 公鑰（base64，enroll 時須與 pk 一致）。
    #[serde(default)]
    public_key: Option<String>,
}

pub async fn issue_ticket(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<TicketRequest>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, "devices:enroll")
        .await?;
    ensure_configured(&state)?;
    let id = body.device_id.trim();
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    {
        return Err(ApiError::bad_request("設備 ID 格式無效"));
    }
    let scope = super::load_scope(&state.pool, session.sub, session.is_admin).await;
    let mut tx = state.pool.begin().await?;
    if session.is_admin {
        sqlx::query(
            "INSERT INTO devices (guid, name, owner_user_id) VALUES (?, ?, ?)
                     ON DUPLICATE KEY UPDATE guid = guid",
        )
        .bind(id)
        .bind(id)
        .bind(session.sub)
        .execute(&mut *tx)
        .await?;
    }
    let device: DeviceScopeTarget = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{} FOR UPDATE",
        DeviceScopeTarget::SELECT
    )))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::forbidden("只有管理員可核准全新的設備"))?;
    let target = device.require_scope(&scope, session.sub)?;
    // R2-N6（E-08）：票證綁定改為預設必填。優先順序：
    // 1) 呼叫端明確提供 device_uuid / public_key → 用提供的綁定；
    // 2) 未提供時，若該設備已有 managed_devices 紀錄（曾登記），自動綁定
    //    已登記的 uuid／公鑰（重新部署仍只接受同一台裝置）；
    // 3) 全新設備且無綁定：只有管理員可核發無綁定票證（首次部署時裝置
    //    金鑰尚無從得知）；非管理員必須提供 device_uuid 或 public_key，
    //    否則 400。無綁定票證仍只有 10 分鐘有效、用過即刪。
    let mut expected_uuid = body
        .device_uuid
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.len() <= 128)
        .map(str::to_owned);
    let mut expected_key_hash = match body.public_key.as_deref() {
        Some(pk) if !pk.trim().is_empty() => {
            let raw = STANDARD.decode(pk.trim()).ok().and_then(|v| {
                <[u8; 32]>::try_from(v).ok().and_then(|bytes| {
                    VerifyingKey::from_bytes(&bytes)
                        .ok()
                        .filter(|k| !k.is_weak())
                        .map(|_| hash(&bytes))
                })
            });
            match raw {
                Some(h) => Some(h),
                None => {
                    return Err(ApiError::bad_request("綁定的裝置公鑰格式無效"));
                }
            }
        }
        _ => None,
    };
    if expected_uuid.is_none() && expected_key_hash.is_none() {
        let known: Option<(Vec<u8>, String)> = sqlx::query_as(
            "SELECT public_key, device_uuid FROM managed_devices WHERE device_id = ?",
        )
        .bind(target)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((public_key, device_uuid)) = known {
            expected_uuid = Some(device_uuid);
            expected_key_hash = Some(hash(&public_key));
        } else if !session.is_admin {
            return Err(ApiError::bad_request(
                "全新設備的部署票證須綁定裝置：請提供 device_uuid 或 public_key，\
                 或由管理員核發首次部署票證",
            ));
        }
    }
    // R3-N2：明確提供的綁定若與已登記紀錄不一致即 400（fail fast，不要等
    // 到 enroll 才回 ID_TAKEN；且下方 issue_ticket 的 ON DUPLICATE KEY
    // UPDATE 會直接取代舊票證，錯誤綁定會覆寫上一張可用票證）。只比對
    // 有提供的那一側：uuid／公鑰任一與紀錄不符即拒絕。
    if expected_uuid.is_some() || expected_key_hash.is_some() {
        let known: Option<(Vec<u8>, String)> = sqlx::query_as(
            "SELECT public_key, device_uuid FROM managed_devices WHERE device_id = ?",
        )
        .bind(target)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((public_key, device_uuid)) = known {
            if expected_uuid.as_deref().is_some_and(|u| u != device_uuid)
                || expected_key_hash
                    .as_deref()
                    .is_some_and(|h| h != hash(&public_key))
            {
                return Err(ApiError::bad_request(
                    "提供的裝置綁定與已登記裝置不符：請確認 device_uuid／public_key 為該設備已登記的值",
                ));
            }
        }
    }
    let token = format!("rdm-{}", super::oidc_login::secret());
    sqlx::query("INSERT INTO managed_enrollments (device_id, token_hash, allow_guest, expires_at, expected_uuid, expected_key_hash)
        VALUES (?, ?, ?, TIMESTAMPADD(MINUTE, 10, UTC_TIMESTAMP()), ?, ?)
        ON DUPLICATE KEY UPDATE token_hash = VALUES(token_hash), allow_guest = VALUES(allow_guest), expires_at = VALUES(expires_at), expected_uuid = VALUES(expected_uuid), expected_key_hash = VALUES(expected_key_hash)")
        .bind(target).bind(hash(token.as_bytes())).bind(body.allow_guest).bind(&expected_uuid).bind(&expected_key_hash).execute(&mut *tx).await?;
    let bound = expected_uuid.is_some() || expected_key_hash.is_some();
    sqlx::query("DELETE FROM device_sightings WHERE guid = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    super::log_console(&state.pool, session.sub, "device_enrollment_issue", id).await;
    Ok(Json(
        json!({ "token": token, "device_id": id, "expires_in": 600, "bound": bound }),
    ))
}

pub(crate) async fn enroll(
    state: &AppState,
    token: &str,
    body: &Value,
) -> Result<Json<Value>, ApiError> {
    ensure_configured(state)?;
    let id = body["id"].as_str().unwrap_or_default();
    let uuid = body["uuid"]
        .as_str()
        .filter(|value| !value.is_empty() && value.len() <= 128);
    let key = body["pk"]
        .as_str()
        .and_then(|value| STANDARD.decode(value).ok())
        .and_then(|value| <[u8; 32]>::try_from(value).ok())
        .and_then(|value| VerifyingKey::from_bytes(&value).ok())
        .filter(|key| !key.is_weak());
    let (Some(uuid), Some(key)) = (uuid, key) else {
        return Ok(Json(json!({"result": "INVALID_INPUT"})));
    };
    let mut tx = state.pool.begin().await?;
    let (target, allow_guest, expected_uuid, expected_key_hash): (
        i64,
        bool,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT d.id, e.allow_guest, e.expected_uuid, e.expected_key_hash
         FROM managed_enrollments e JOIN devices d ON d.id = e.device_id
         WHERE e.token_hash = ? AND BINARY d.guid = BINARY ? AND d.status <> 0
             AND e.expires_at > UTC_TIMESTAMP() FOR UPDATE",
    )
    .bind(hash(token.as_bytes()))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::unauthorized("部署票證無效或已使用"))?;
    // E-08：票證有裝置綁定時，enroll 的 uuid / 公鑰須與綁定一致，
    // 否則拒絕（票證外洩也無法在別台裝置上使用）。
    if let Some(expected) = expected_uuid.as_deref() {
        if expected != uuid {
            return Err(ApiError::unauthorized("部署票證與裝置不符"));
        }
    }
    if let Some(expected) = expected_key_hash.as_deref() {
        if expected != hash(key.as_bytes()) {
            return Err(ApiError::unauthorized("部署票證與裝置不符"));
        }
    }
    let existing: Option<(Vec<u8>, String)> = sqlx::query_as(
        "SELECT public_key, device_uuid FROM managed_devices WHERE device_id = ? FOR UPDATE",
    )
    .bind(target)
    .fetch_optional(&mut *tx)
    .await?;
    if existing
        .is_some_and(|(public_key, saved_uuid)| public_key != key.as_bytes() || saved_uuid != uuid)
    {
        return Ok(Json(json!({"result": "ID_TAKEN"})));
    }
    sqlx::query("INSERT INTO managed_devices (device_id, public_key, device_uuid, allow_guest) VALUES (?, ?, ?, ?)
        ON DUPLICATE KEY UPDATE allow_guest = VALUES(allow_guest)")
        .bind(target).bind(key.as_bytes().as_slice()).bind(uuid).bind(allow_guest).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM managed_enrollments WHERE device_id = ?")
        .bind(target)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM device_sightings WHERE guid = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({ "result": "OK" })))
}

#[derive(Deserialize)]
pub struct Envelope {
    id: String,
    timestamp: i64,
    nonce: String,
    payload: String,
    signature: String,
}

#[derive(sqlx::FromRow)]
struct Device {
    id: i64,
    guid: String,
    name: String,
    owner_user_id: Option<i64>,
    device_group_id: Option<i64>,
    status: i8,
    public_key: Vec<u8>,
    device_uuid: String,
    allow_guest: bool,
    last_ip: Option<String>,
}

const DEVICE_SELECT: &str =
    "SELECT d.id, d.guid, d.name, d.owner_user_id, d.device_group_id, d.status,
    md.public_key, md.device_uuid, md.allow_guest, md.last_ip
    FROM devices d JOIN managed_devices md ON md.device_id = d.id WHERE d.guid = ? AND BINARY d.guid = BINARY ?";

async fn find_device(state: &AppState, id: &str) -> Result<Option<Device>, ApiError> {
    Ok(
        sqlx::query_as::<_, Device>(sqlx::AssertSqlSafe(DEVICE_SELECT))
            .bind(id)
            .bind(id)
            .fetch_optional(&state.pool)
            .await?,
    )
}

async fn verify_device<T: serde::de::DeserializeOwned>(
    state: &AppState,
    envelope: Envelope,
    purpose: &str,
) -> Result<(Device, T), ApiError> {
    ensure_configured(state)?;
    let deny = || ApiError::unauthorized("設備驗證失敗");
    if envelope.id.len() > 64
        || uuid::Uuid::parse_str(&envelope.nonce).is_err()
        || envelope.nonce.len() != 36
        || envelope.payload.len() > 16_384
        || envelope
            .timestamp
            .abs_diff(time::OffsetDateTime::now_utc().unix_timestamp())
            > 45
    {
        return Err(deny());
    }
    let device = find_device(state, &envelope.id).await?.ok_or_else(deny)?;
    let key = VerifyingKey::from_bytes(
        &device
            .public_key
            .as_slice()
            .try_into()
            .map_err(|_| deny())?,
    )
    .map_err(|_| deny())?;
    let signature =
        Signature::from_slice(&STANDARD.decode(&envelope.signature).map_err(|_| deny())?)
            .map_err(|_| deny())?;
    let signed = format!(
        "rustdesk-managed-v1\n{purpose}\n{}\n{}\n{}\n{}",
        envelope.id, envelope.timestamp, envelope.nonce, envelope.payload
    );
    key.verify_strict(signed.as_bytes(), &signature)
        .map_err(|_| deny())?;
    let data: T = serde_json::from_slice(&STANDARD.decode(envelope.payload).map_err(|_| deny())?)
        .map_err(|_| deny())?;
    if sqlx::query(
        "INSERT IGNORE INTO managed_nonces (device_id, nonce, expires_at)
          VALUES (?, ?, TIMESTAMPADD(SECOND, 100, UTC_TIMESTAMP()))",
    )
    .bind(device.id)
    .bind(envelope.nonce)
    .execute(&state.pool)
    .await?
    .rows_affected()
        != 1
    {
        return Err(deny());
    }
    Ok((device, data))
}

fn hash(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
}

fn ensure_configured(state: &AppState) -> Result<&str, ApiError> {
    state
        .core_token
        .as_deref()
        .ok_or_else(|| ApiError::forbidden("受控連線核心尚未設定"))
}

#[derive(Clone, Copy)]
enum CoreAction {
    Register,
    Authorize,
    RelayLink,
    RelayAdmission,
}

impl CoreAction {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Register => "register",
            Self::Authorize => "authorize",
            Self::RelayLink => "relay_link",
            Self::RelayAdmission => "relay_admission",
        }
    }
}

fn require_core(state: &AppState, headers: &HeaderMap, action: CoreAction) -> Result<(), ApiError> {
    let required = match ensure_configured(state) {
        Ok(required) => required,
        Err(error) => {
            tracing::error!(
                core_action = action.as_str(),
                "managed core token is not configured"
            );
            return Err(error);
        }
    };
    let supplied = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(|| {
            tracing::warn!(
                core_action = action.as_str(),
                reason = "missing_or_malformed_bearer",
                "managed core authentication denied"
            );
            ApiError::unauthorized("連線核心驗證失敗")
        })?;
    if !bool::from(
        Sha256::digest(required)
            .as_slice()
            .ct_eq(Sha256::digest(supplied).as_slice()),
    ) {
        tracing::warn!(
            core_action = action.as_str(),
            reason = "invalid_bearer",
            "managed core authentication denied"
        );
        return Err(ApiError::unauthorized("連線核心驗證失敗"));
    }
    tracing::info!(core_action = action.as_str(), "managed core token accepted");
    Ok(())
}

#[derive(Deserialize)]
pub struct RegisterEnvelope {
    id: String,
    uuid: String,
    public_key: String,
    source_ip: std::net::IpAddr,
    proof: Option<Envelope>,
}

pub async fn core_register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RegisterEnvelope>,
) -> Result<Json<Value>, ApiError> {
    require_core(&state, &headers, CoreAction::Register)?;
    let pending = find_device(&state, &body.id).await?;
    let public_key = STANDARD.decode(&body.public_key).unwrap_or_default();
    if let Some(device) = pending {
        let proof = body
            .proof
            .ok_or_else(|| ApiError::forbidden("註冊需要受控端簽章"))?;
        let (verified, payload): (Device, Value) = verify_device(&state, proof, "register").await?;
        if verified.id != device.id
            || verified.status == 0
            || verified.device_uuid != body.uuid
            || verified.public_key != public_key
            || payload["uuid"] != body.uuid
        {
            return Err(ApiError::forbidden("設備未核准註冊"));
        }
        sqlx::query("UPDATE managed_devices SET last_ip = ? WHERE device_id = ?")
            .bind(body.source_ip.to_string())
            .bind(device.id)
            .execute(&state.pool)
            .await?;
        return Ok(Json(json!({ "managed": true })));
    }
    if body.proof.is_some() {
        return Err(ApiError::forbidden("設備尚未部署"));
    }
    Ok(Json(json!({ "managed": false })))
}

#[derive(Deserialize)]
pub struct Authorize {
    target: String,
    #[serde(default)]
    token: String,
    source_ip: std::net::IpAddr,
    relay_uuid: Option<uuid::Uuid>,
    relay_host: Option<String>,
    #[serde(default)]
    relay_required: bool,
    #[serde(default)]
    via_websocket: bool,
}

#[derive(sqlx::FromRow)]
struct Operator {
    id: i64,
    name: String,
    status: i8,
    is_admin: bool,
    token_version: i32,
    ip_whitelist: Option<String>,
}

async fn lookup_operator(
    state: &AppState,
    conn: &mut MySqlConnection,
    token: &str,
    ip: std::net::IpAddr,
) -> Result<Option<Operator>, ApiError> {
    if token.is_empty() {
        return Ok(None);
    }
    let unauthorized = || ApiError::unauthorized("使用者需重新登入");
    let claims =
        crate::auth::verify_token(&state.cfg.jwt_secret, token).map_err(|_| unauthorized())?;
    let operator: Operator = sqlx::query_as(
        "SELECT id, name, status, is_admin, token_version, ip_whitelist FROM users WHERE id = ? FOR SHARE",
    )
    .bind(claims.sub)
    .fetch_optional(conn)
    .await?
    .ok_or_else(unauthorized)?;
    if operator.status != 1
        || operator.is_admin != claims.is_admin
        || operator.token_version != claims.ver
    {
        return Err(unauthorized());
    }
    if !super::client::login_ip_allowed(&ip.to_string(), operator.ip_whitelist.as_deref()) {
        tracing::warn!(
            operator_id = operator.id,
            source_ip = %ip,
            reason = "ip_whitelist_mismatch",
            "managed operator IP whitelist denied"
        );
        return Err(unauthorized());
    }
    Ok(Some(operator))
}

async fn eligible(
    conn: &mut MySqlConnection,
    operator: Option<&Operator>,
    device: &Device,
) -> Result<bool, ApiError> {
    if device.status == 0 {
        return Ok(false);
    }
    if let Some(owner) = device.owner_user_id {
        let status: Option<i8> =
            sqlx::query_scalar("SELECT status FROM users WHERE id = ? FOR SHARE")
                .bind(owner)
                .fetch_optional(&mut *conn)
                .await?;
        if status.is_none_or(|status| status == 0) {
            return Ok(false);
        }
    }
    let Some(operator) = operator else {
        return Ok(device.allow_guest);
    };
    if device.owner_user_id == Some(operator.id) {
        return Ok(true);
    }
    let allowed: bool = sqlx::query_scalar("SELECT EXISTS(
        SELECT 1 FROM users u LEFT JOIN users owner ON owner.id = ?
        WHERE u.id = ? AND (
            u.group_id IS NOT NULL AND u.group_id = owner.group_id
            OR EXISTS(SELECT 1 FROM group_access WHERE from_group_id = u.group_id AND to_group_id = owner.group_id)
            OR EXISTS(SELECT 1 FROM device_group_access WHERE device_group_id = ?
               AND ((target_type = 'user' AND target_id = u.id) OR (target_type = 'group' AND target_id = u.group_id)))
        ))")
        .bind(device.owner_user_id).bind(operator.id).bind(device.device_group_id).fetch_one(conn).await?;
    Ok(allowed)
}

async fn control_permissions(
    conn: &mut MySqlConnection,
    operator: Option<&Operator>,
) -> Result<Value, ApiError> {
    let role: Option<String> = match operator {
        Some(user) => sqlx::query_scalar("SELECT COALESCE(
                (SELECT IF(cr.enabled, cr.perms, '{}') FROM user_control_roles ucr
                 JOIN control_roles cr ON cr.id = ucr.control_role_id WHERE ucr.user_id = ? AND cr.name <> 'Not Logged'),
                (SELECT perms FROM control_roles WHERE name = 'Default' AND enabled))")
            .bind(user.id).fetch_one(conn).await?,
        None => sqlx::query_scalar::<_, String>("SELECT perms FROM control_roles WHERE name = 'Not Logged' AND enabled").fetch_optional(conn).await?,
    };
    Ok(role
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or(json!({})))
}

fn escaped_log_field(value: &str) -> String {
    format!("{value:?}")
}

pub async fn core_authorize(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Authorize>,
) -> Result<Json<Value>, ApiError> {
    require_core(&state, &headers, CoreAction::Authorize)?;
    let relay_host = if let Some(requested) = &body.relay_host {
        super::admin_relay::is_live(&state, requested)
            .await
            .then(|| requested.clone())
    } else {
        super::admin_relay::pick_live(&state, &body.target, body.source_ip).await
    };
    // Keep the device and account status stable until the pending session is committed.
    let mut tx = state.pool.begin().await?;
    let device =
        sqlx::query_as::<_, Device>(sqlx::AssertSqlSafe(format!("{DEVICE_SELECT} FOR SHARE")))
            .bind(&body.target)
            .bind(&body.target)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(device) = device else {
        tracing::warn!(
            target = %escaped_log_field(&body.target),
            source_ip = %body.source_ip,
            via_websocket = body.via_websocket,
            "managed connection authorization denied: target not deployed"
        );
        return Err(ApiError::forbidden("受控設備尚未部署"));
    };
    let operator = match lookup_operator(&state, &mut tx, &body.token, body.source_ip).await {
        Ok(operator) => operator,
        Err(error) if error.status == StatusCode::UNAUTHORIZED => {
            tracing::warn!(
                target = %escaped_log_field(&body.target),
                source_ip = %body.source_ip,
                via_websocket = body.via_websocket,
                "managed operator validation denied"
            );
            return Err(error);
        }
        Err(error) => {
            tracing::error!(
                target = %escaped_log_field(&body.target),
                source_ip = %body.source_ip,
                via_websocket = body.via_websocket,
                error_status = %error.status,
                "managed operator lookup failed"
            );
            return Err(error);
        }
    };
    if !eligible(&mut tx, operator.as_ref(), &device).await? {
        tracing::warn!(
            target = %escaped_log_field(&body.target),
            source_ip = %body.source_ip,
            via_websocket = body.via_websocket,
            controller = operator.as_ref().map(|user| user.id),
            "managed connection authorization denied"
        );
        return Err(ApiError::forbidden("此使用者無法連線到指定設備"));
    }
    if body.relay_required && relay_host.is_none() {
        tracing::warn!(
            target = %escaped_log_field(&body.target),
            source_ip = %body.source_ip,
            via_websocket = body.via_websocket,
            "managed connection denied: no live relay"
        );
        return Err(ApiError::bad_gateway("中繼不可用"));
    }
    let permissions = control_permissions(&mut tx, operator.as_ref()).await?;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO managed_sessions (id, target_device, target_id, target_owner_id, target_name,
            controller_id, controller_name, token_version, source_ip, target_ip, relay_uuid, relay_host, controller_via)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(&id).bind(&device.guid).bind(device.id).bind(device.owner_user_id).bind(&device.name)
        .bind(operator.as_ref().map(|user| user.id)).bind(operator.as_ref().map(|user| &user.name))
        .bind(operator.as_ref().map(|user| user.token_version)).bind(body.source_ip.to_string())
        .bind(device.last_ip).bind(body.relay_uuid.map(|id| id.to_string())).bind(&relay_host)
        .bind(if body.via_websocket { "websocket" } else { "native" })
        .execute(&mut *tx).await?;
    tx.commit().await?;
    tracing::info!(
        target = %escaped_log_field(&body.target),
        source_ip = %body.source_ip,
        via_websocket = body.via_websocket,
        controller = operator.as_ref().map(|user| user.id),
        "managed connection authorization allowed"
    );
    Ok(Json(
        json!({ "session_id": id, "target": device.guid, "permissions": permissions, "relay_host": relay_host,
                    "relay_uuid": body.relay_uuid,
                    "expires_at": time::OffsetDateTime::now_utc().unix_timestamp() + 45 }),
    ))
}

#[derive(Deserialize)]
pub struct RelayAdmission {
    uuid: uuid::Uuid,
    relay_host: String,
    source_ip: std::net::IpAddr,
}

#[derive(Deserialize)]
pub struct RelayLink {
    session_id: uuid::Uuid,
    uuid: uuid::Uuid,
    relay_host: String,
    target_ip: std::net::IpAddr,
    proof: Envelope,
}

#[derive(Deserialize)]
struct RelayLinkPayload {
    session_id: uuid::Uuid,
    uuid: uuid::Uuid,
    relay_host: String,
}

pub async fn relay_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RelayLink>,
) -> Result<StatusCode, ApiError> {
    require_core(&state, &headers, CoreAction::RelayLink)?;
    let (device, proof): (Device, RelayLinkPayload) =
        verify_device(&state, body.proof, "relay-link").await?;
    if device.status == 0
        || proof.session_id != body.session_id
        || proof.uuid != body.uuid
        || proof.relay_host != body.relay_host
    {
        return Err(ApiError::forbidden("中繼工作階段未核准"));
    }
    let session = body.session_id.to_string();
    let uuid = body.uuid.to_string();
    let changed = sqlx::query("UPDATE managed_sessions SET relay_uuid = ?, last_seen = UTC_TIMESTAMP()
        WHERE id = ? AND target_id = ? AND target_ip = ? AND relay_host = ? AND (relay_uuid IS NULL OR relay_uuid = ?)
        AND state = 'pending' AND disconnect_at IS NULL AND created_at >= TIMESTAMPADD(SECOND, -45, UTC_TIMESTAMP())")
        .bind(&uuid).bind(&session).bind(device.id).bind(body.target_ip.to_string()).bind(&body.relay_host).bind(&uuid)
        .execute(&state.pool).await?.rows_affected();
    if changed != 1 {
        return Err(ApiError::forbidden("中繼工作階段未核准"));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn relay_admission(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RelayAdmission>,
) -> Result<Json<Value>, ApiError> {
    require_core(&state, &headers, CoreAction::RelayAdmission)?;
    let affected = sqlx::query("UPDATE managed_sessions SET relay_claims = relay_claims + 1
        WHERE relay_uuid = ? AND relay_host = ? AND relay_claims < 2 AND state = 'pending'
        AND disconnect_at IS NULL
        AND created_at >= TIMESTAMPADD(SECOND, -45, UTC_TIMESTAMP()) AND (source_ip = ? OR target_ip = ?)")
        .bind(body.uuid.to_string()).bind(body.relay_host).bind(body.source_ip.to_string()).bind(body.source_ip.to_string())
        .execute(&state.pool).await?.rows_affected();
    if affected != 1 {
        return Err(ApiError::forbidden("中繼配對未核准"));
    }
    Ok(Json(json!({ "allowed": true })))
}

#[derive(Deserialize)]
struct DeviceHeartbeat {
    #[serde(default)]
    modified_at: Option<String>,
    #[serde(default)]
    sessions: Vec<LiveConnection>,
}

#[derive(Deserialize)]
struct LiveConnection {
    id: uuid::Uuid,
    local_id: i32,
}

pub async fn heartbeat(
    State(state): State<AppState>,
    Json(envelope): Json<Envelope>,
) -> Result<Json<Value>, ApiError> {
    let (device, input): (Device, DeviceHeartbeat) =
        verify_device(&state, envelope, "heartbeat").await?;
    state.rate_limiter.check_managed_device(device.id)?;
    if input.sessions.len() > 100 {
        return Err(ApiError::bad_request("工作階段數超過上限"));
    }
    let mut disconnect = Vec::new();
    for connection in input.sessions {
        let id = connection.id.to_string();
        let row: Option<(String, Option<i32>, bool, bool)> = sqlx::query_as(
            "SELECT s.state, s.local_id,
            (s.disconnect_at IS NOT NULL OR d.status = 0 OR NOT (d.owner_user_id <=> s.target_owner_id)
               OR (d.owner_user_id IS NOT NULL AND (owner.id IS NULL OR owner.status = 0))
               OR (s.controller_id IS NOT NULL AND
                  (u.id IS NULL OR u.status <> 1 OR u.token_version <> s.token_version))),
            s.created_at >= TIMESTAMPADD(SECOND, -45, UTC_TIMESTAMP())
             FROM managed_sessions s JOIN devices d ON d.id = s.target_id
             LEFT JOIN users owner ON owner.id = d.owner_user_id
             LEFT JOIN users u ON u.id = s.controller_id
             WHERE s.id = ? AND s.target_id = ?",
        )
        .bind(&id)
        .bind(device.id)
        .fetch_optional(&state.pool)
        .await?;
        match row {
            Some((status, Some(local_id), false, _))
                if device.status != 0 && status == "active" && local_id == connection.local_id =>
            {
                sqlx::query("UPDATE managed_sessions SET last_seen = UTC_TIMESTAMP() WHERE id = ? AND state = 'active'")
                    .bind(&id).execute(&state.pool).await?;
            }
            Some((status, None, false, true)) if device.status != 0 && status == "pending" => {}
            _ => disconnect.push(connection.local_id),
        }
    }
    let options = if device.status == 0 {
        json!({})
    } else {
        effective_strategy(&state, &device).await?
    };
    let modified_at = hash(options.to_string().as_bytes());
    let strategy = (input.modified_at.as_deref() != Some(modified_at.as_str())).then_some(options);
    if device.status != 0 {
        sqlx::query(
            "UPDATE devices SET last_online = UTC_TIMESTAMP() WHERE id = ? AND status <> 0",
        )
        .bind(device.id)
        .execute(&state.pool)
        .await?;
        sqlx::query(
            "UPDATE managed_devices SET last_seen = UTC_TIMESTAMP(),
            strategy_expected = ?, strategy_applied = ? WHERE device_id = ?",
        )
        .bind(&modified_at)
        .bind(input.modified_at.filter(|revision| {
            revision.len() == 64 && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        }))
        .bind(device.id)
        .execute(&state.pool)
        .await?;
    }
    Ok(Json(
        json!({ "modified_at": modified_at, "strategy": strategy, "disconnect": disconnect }),
    ))
}

async fn effective_strategy(state: &AppState, device: &Device) -> Result<Value, ApiError> {
    let row: Option<(bool, String)> = sqlx::query_as(
        "SELECT s.enabled, s.settings FROM strategies s WHERE s.id = COALESCE(
            (SELECT strategy_id FROM device_strategies WHERE device_guid = ?),
            (SELECT strategy_id FROM user_strategies WHERE user_id = ?),
            (SELECT strategy_id FROM device_group_strategies WHERE device_group_id = ?))",
    )
    .bind(&device.guid)
    .bind(device.owner_user_id)
    .bind(device.device_group_id)
    .fetch_optional(&state.pool)
    .await?;
    let raw: Value = row
        .filter(|(enabled, _)| *enabled)
        .and_then(|(_, settings)| serde_json::from_str(&settings).ok())
        .unwrap_or(json!({}));
    Ok(managed_strategy_options(&raw))
}

pub(super) fn managed_strategy_options(raw: &Value) -> Value {
    let mut allowed = serde_json::Map::new();
    if let Some(object) = raw.as_object() {
        for spec in super::strategy_catalog::OPTIONS {
            let key = spec.key;
            let value = object
                .get(key)
                .or_else(|| spec.aliases.iter().find_map(|alias| object.get(*alias)));
            if let Some(value) = value {
                if let Some(value) = value.as_str() {
                    allowed.insert(key.to_owned(), json!(value));
                } else if let Some(value) = value.as_bool() {
                    allowed.insert(key.to_owned(), json!(if value { "Y" } else { "N" }));
                } else if value.is_number() {
                    allowed.insert(key.to_owned(), json!(value.to_string()));
                }
            }
        }
    }
    Value::Object(allowed)
}

#[derive(Deserialize)]
struct DeviceEvent {
    id: uuid::Uuid,
    local_id: i32,
    state: String,
    source_device: Option<String>,
    transport: Option<String>,
    primary_auth: Option<i16>,
    two_factor: Option<i16>,
}

pub async fn event(
    State(state): State<AppState>,
    ClientIp(reporter_ip): ClientIp,
    Json(envelope): Json<Envelope>,
) -> Result<StatusCode, ApiError> {
    let (device, event): (Device, DeviceEvent) = verify_device(&state, envelope, "event").await?;
    state.rate_limiter.check_managed_device(device.id)?;
    let id = event.id.to_string();
    let mut tx = state.pool.begin().await?;
    let (previous, existing_local_id, requested, fresh): (String, Option<i32>, bool, bool) = sqlx::query_as(
        "SELECT state, local_id, disconnect_at IS NOT NULL, created_at >= TIMESTAMPADD(SECOND, -45, UTC_TIMESTAMP())
         FROM managed_sessions WHERE id = ? AND target_id = ? FOR UPDATE",
    ).bind(&id).bind(device.id).fetch_optional(&mut *tx).await?.ok_or_else(|| ApiError::not_found("工作階段不存在"))?;
    let next = match event.state.as_str() {
        "authorized" if previous == "pending" && device.status != 0 && !requested && fresh => {
            "active"
        }
        "ended" if previous == "pending" || previous == "active" => {
            if requested {
                "disconnected"
            } else {
                "ended"
            }
        }
        "authorized" if previous == "active" && existing_local_id == Some(event.local_id) => {
            return Ok(StatusCode::NO_CONTENT)
        }
        "ended" if previous == "ended" || previous == "disconnected" => {
            return Ok(StatusCode::NO_CONTENT)
        }
        _ => return Err(ApiError::forbidden("工作階段狀態已變更")),
    };
    if existing_local_id.is_some_and(|id| id != event.local_id) {
        return Err(ApiError::forbidden("工作階段識別不符"));
    }
    let peer = event
        .source_device
        .filter(|value| !value.is_empty() && value.chars().count() <= 64);
    let transport = event
        .transport
        .filter(|value| matches!(value.as_str(), "relay" | "p2p"));
    sqlx::query("UPDATE managed_sessions SET state = ?, local_id = ?, transport = COALESCE(?, transport),
                    source_device = COALESCE(?, source_device), last_seen = UTC_TIMESTAMP() WHERE id = ?")
        .bind(next).bind(event.local_id).bind(transport).bind(peer).bind(&id).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO audit_logs (user_id, device_id, kind, action, controller_name, source_device, target_device,
                   device_name_snapshot, target_owner_id, source_ip, reporter_ip, trust_level,
                   primary_auth, two_factor, connection_state, connection_ref, controller_via)
        SELECT controller_id, target_id, 'conn', ?, controller_name, source_device, target_device,
               target_name, target_owner_id, source_ip, ?, 'managed_signed', ?, ?, ?, id, controller_via
        FROM managed_sessions WHERE id = ?")
        .bind(format!("session_{next}")).bind(reporter_ip)
        .bind(event.primary_auth.filter(|v| (1..=4).contains(v)))
        .bind(event.two_factor.filter(|v| (1..=2).contains(v))).bind(if next == "active" { "authorized" } else { next })
        .bind(&id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, sqlx::FromRow)]
pub struct ActiveSession {
    id: String,
    target_device: String,
    target_name: String,
    controller_name: Option<String>,
    source_ip: String,
    transport: Option<String>,
    controller_via: String,
    state: String,
    created_at: String,
}

pub async fn list_sessions(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<ActiveSession>>, ApiError> {
    session
        .require_explicit_perm(&state.pool, "logs:view")
        .await?;
    super::admin_audits::check_logs_access(&state, &session).await?;
    let scope = super::load_scope(&state.pool, session.sub, session.is_admin).await;
    let global = session.is_admin || scope.has_global;
    let rows = sqlx::query_as("SELECT s.id, s.target_device, s.target_name, s.controller_name, s.source_ip, s.transport, s.controller_via,
        CASE WHEN s.disconnect_at IS NOT NULL AND s.state IN ('pending','active') THEN
            IF(s.disconnect_at < TIMESTAMPADD(SECOND, -15, UTC_TIMESTAMP()), 'timeout', 'disconnecting')
            WHEN s.state = 'active' AND s.last_seen < TIMESTAMPADD(SECOND, -35, UTC_TIMESTAMP()) THEN 'offline'
            ELSE s.state END AS state,
        DATE_FORMAT(s.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at
        FROM managed_sessions s LEFT JOIN devices d ON d.id = s.target_id
        LEFT JOIN users owner ON owner.id = d.owner_user_id
        WHERE s.state <> 'pending' AND (? OR s.controller_id = ? OR (? AND d.owner_user_id = ?)
            OR (d.id IS NOT NULL AND d.owner_user_id IS NULL AND ?)
            OR JSON_CONTAINS(?, JSON_ARRAY(d.device_group_id))
            OR JSON_CONTAINS(?, JSON_ARRAY(owner.group_id)))
        ORDER BY s.created_at DESC LIMIT 200")
        .bind(global).bind(session.sub)
        .bind(scope.has_individual || (scope.user_group_ids.is_empty() && scope.device_group_ids.is_empty() && !scope.include_unassigned))
        .bind(session.sub).bind(scope.include_unassigned)
        .bind(json!(scope.device_group_ids)).bind(json!(scope.user_group_ids))
        .fetch_all(&state.pool).await?;
    Ok(Json(rows))
}

pub async fn disconnect(
    State(state): State<AppState>,
    session: Session,
    Path(id): Path<uuid::Uuid>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, "sessions:disconnect")
        .await?;
    let id = id.to_string();
    let target: String = sqlx::query_scalar(
        "SELECT target_device FROM managed_sessions WHERE id = ? AND state = 'active'",
    )
    .bind(&id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| ApiError::not_found("工作階段已結束或不存在"))?;
    session
        .require_device_in_scope(&state.pool, &target)
        .await?;
    sqlx::query("UPDATE managed_sessions SET disconnect_at = COALESCE(disconnect_at, UTC_TIMESTAMP()) WHERE id = ? AND state = 'active'")
        .bind(&id).execute(&state.pool).await?;
    super::log_console(&state.pool, session.sub, "session_disconnect", &id).await;
    Ok(Json(json!({ "state": "disconnecting" })))
}

pub(crate) async fn stop_for_user(state: &AppState, user_id: i64) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE managed_sessions SET disconnect_at = COALESCE(disconnect_at, UTC_TIMESTAMP())
         WHERE state IN ('pending','active') AND (controller_id = ? OR target_owner_id = ?)",
    )
    .bind(user_id)
    .bind(user_id)
    .execute(&state.pool)
    .await?;
    Ok(())
}

pub(crate) async fn stop_for_device(state: &AppState, device_id: &str) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE managed_sessions SET disconnect_at = COALESCE(disconnect_at, UTC_TIMESTAMP())
         WHERE state IN ('pending','active') AND target_device = ?",
    )
    .bind(device_id)
    .execute(&state.pool)
    .await?;
    Ok(())
}

pub async fn maintenance_loop(pool: MySqlPool) {
    let mut timer = tokio::time::interval(std::time::Duration::from_secs(60));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        for statement in [
            "DELETE FROM managed_nonces WHERE expires_at < UTC_TIMESTAMP() LIMIT 20000",
            "DELETE FROM managed_enrollments WHERE expires_at < UTC_TIMESTAMP() LIMIT 1000",
            "DELETE FROM managed_sessions WHERE state = 'pending' AND created_at < TIMESTAMPADD(DAY, -1, UTC_TIMESTAMP()) LIMIT 1000",
        ] {
            if let Err(error) = sqlx::query(sqlx::AssertSqlSafe(statement)).execute(&pool).await {
                tracing::warn!(%error, "清理受管連線過期資料失敗");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::escaped_log_field;

    #[test]
    fn escaped_log_field_keeps_control_characters_on_one_line() {
        let escaped = escaped_log_field("wire-target\nforged\r\u{1b}[2J");

        assert_eq!(escaped, r#""wire-target\nforged\r\u{1b}[2J""#);
        assert!(!escaped.chars().any(char::is_control));
    }
}
