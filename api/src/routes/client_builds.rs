//! Queue for branded desktop installers built and signed on isolated native workers.

use std::path::{Path as FsPath, PathBuf};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use base64::{engine::general_purpose::STANDARD, Engine};
use http_body_util::BodyExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::MySqlPool;
use subtle::ConstantTimeEq;
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use super::{AppState, Session};
use crate::error::ApiError;

const PERMISSION: &str = "client-builds:manage";
const MAX_ARTIFACT_SIZE: u64 = 600 * 1024 * 1024;
const MINIMUM_MACOS: &str = "27.2";
// Older API processes only claim jobs from the unversioned macOS queue.
const MACOS_QUEUE: &str = "macos-arm64-27.2";

#[derive(Clone)]
pub(crate) struct BuildStorage {
    token: String,
    directory: PathBuf,
}

impl BuildStorage {
    pub(crate) fn from_config(cfg: &crate::config::Config) -> Option<Self> {
        let token = cfg.build_token.clone()?;
        let directory = cfg.artifact_dir.clone()?;
        if token.len() < 32 || token.trim() != token || !directory.is_absolute() {
            return None;
        }
        Some(Self { token, directory })
    }

    fn worker(&self, headers: &HeaderMap) -> Result<(), ApiError> {
        let secret = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or_default();
        if !bool::from(
            Sha256::digest(&self.token)
                .as_slice()
                .ct_eq(Sha256::digest(secret).as_slice()),
        ) {
            return Err(ApiError::unauthorized("建置工作站驗證失敗"));
        }
        Ok(())
    }

    fn artifact(&self, id: Uuid, lease: Uuid) -> PathBuf {
        self.directory.join(format!("{id}-{lease}.zip"))
    }
}

pub(crate) async fn migrate(pool: &MySqlPool) -> anyhow::Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS managed_client_builds (
        id CHAR(36) PRIMARY KEY, requested_by INT NOT NULL, platform VARCHAR(16) NOT NULL,
        status VARCHAR(16) NOT NULL DEFAULT 'queued', config MEDIUMTEXT NOT NULL,
        lease CHAR(36), lease_until DATETIME, attempts TINYINT UNSIGNED NOT NULL DEFAULT 0,
        sha256 CHAR(64), size_bytes BIGINT, created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
        finished_at DATETIME, failure VARCHAR(32),
        INDEX idx_managed_build_queue (platform, status, created_at)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4",
    )
    .execute(pool)
    .await?;
    sqlx::query("UPDATE managed_client_builds
        SET status = 'failed', failure = 'platform_retired', finished_at = COALESCE(finished_at, UTC_TIMESTAMP()),
            lease = NULL, lease_until = NULL
        WHERE platform = 'macos-x64' AND status IN ('queued', 'building', 'ready')")
        .execute(pool)
        .await?;
    sqlx::query(
        "UPDATE managed_client_builds
        SET status = 'failed', failure = 'minimum_macos_changed', lease = NULL, lease_until = NULL
        WHERE platform = 'macos-arm64' AND status = 'ready'",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "UPDATE managed_client_builds
        SET platform = ?, status = 'queued', lease = NULL, lease_until = NULL, attempts = 0,
            config = JSON_SET(config, '$.minimum_macos', ?)
        WHERE platform = 'macos-arm64' AND status IN ('queued', 'building')",
    )
    .bind(MACOS_QUEUE)
    .bind(MINIMUM_MACOS)
    .execute(pool)
    .await?;
    Ok(())
}

fn storage(state: &AppState) -> Result<&BuildStorage, ApiError> {
    state
        .build_storage
        .as_ref()
        .ok_or_else(|| ApiError::forbidden("原生安裝檔建置尚未設定"))
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Platform {
    WindowsX64,
    MacosArm64,
}

impl Platform {
    fn as_str(self) -> &'static str {
        match self {
            Self::WindowsX64 => "windows-x64",
            Self::MacosArm64 => "macos-arm64",
        }
    }

    fn queue(self) -> &'static str {
        match self {
            Self::WindowsX64 => self.as_str(),
            Self::MacosArm64 => MACOS_QUEUE,
        }
    }
}

#[derive(Deserialize)]
pub struct BuildRequest {
    platform: Platform,
}

#[derive(Deserialize)]
pub struct ClaimRequest {
    platform: Platform,
    minimum_macos: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct BuildConfig {
    id_server: String,
    api_server: String,
    public_key: String,
    app_name: String,
    logo_png: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    minimum_macos: Option<String>,
}

pub async fn create(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<BuildRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    session
        .require_explicit_perm(&state.pool, PERMISSION)
        .await?;
    storage(&state)?;
    let public_key = super::client::hbbs_public_key(&state).await;
    let valid_key = STANDARD
        .decode(&public_key)
        .ok()
        .and_then(|key| <[u8; 32]>::try_from(key).ok())
        .and_then(|key| ed25519_dalek::VerifyingKey::from_bytes(&key).ok())
        .is_some_and(|key| !key.is_weak());
    if !valid_key {
        return Err(ApiError::bad_request("請設定有效的 hbbs Ed25519 公開金鑰"));
    }
    let id_server = state.cfg.id_server.trim();
    let id = reqwest::Url::parse(&format!("tcp://{id_server}")).ok();
    if !id.is_some_and(|url| {
        url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path().is_empty()
            && url.query().is_none()
            && url.fragment().is_none()
    }) || id_server
        .bytes()
        .any(|byte| byte.is_ascii_whitespace() || b"/\\@".contains(&byte))
    {
        return Err(ApiError::bad_request("請設定用戶端可連線的 ID_SERVER"));
    }
    let api = reqwest::Url::parse(&state.cfg.api_server)
        .ok()
        .filter(|url| {
            url.scheme() == "https"
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none()
        })
        .ok_or_else(|| ApiError::bad_request("API_SERVER 必須為用戶端可直接連線的 HTTPS 來源"))?;
    let app_name = super::admin_branding::app_name(&state.pool).await;
    if app_name.len() > 96
        || app_name.trim() != app_name
        || !app_name
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, ' ' | '-' | '_' | '.'))
        || !app_name.chars().next().is_some_and(char::is_alphanumeric)
        || app_name.ends_with('.')
    {
        return Err(ApiError::bad_request(
            "應用程式名稱可使用文字、數字、空格、連字號、底線與句點",
        ));
    }
    if matches!(body.platform, Platform::WindowsX64) && is_windows_device_name(&app_name) {
        return Err(ApiError::bad_request("品牌名稱屬於 Windows 保留名稱"));
    }
    let logo = super::admin_branding::logo_data(&state.pool).await;
    let logo_png = if logo.is_empty() {
        None
    } else {
        let data = logo
            .strip_prefix("data:image/png;base64,")
            .filter(|data| {
                STANDARD
                    .decode(data)
                    .is_ok_and(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
            })
            .ok_or_else(|| ApiError::bad_request("建置安裝檔的品牌圖示請上傳 PNG"))?;
        Some(data.to_owned())
    };
    let config = BuildConfig {
        id_server: id_server.to_owned(),
        api_server: api.origin().ascii_serialization(),
        public_key,
        app_name,
        logo_png,
        minimum_macos: matches!(body.platform, Platform::MacosArm64)
            .then(|| MINIMUM_MACOS.to_owned()),
    };
    let id = Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO managed_client_builds (id, requested_by, platform, config) VALUES (?, ?, ?, ?)")
        .bind(&id).bind(session.sub).bind(body.platform.queue()).bind(serde_json::to_string(&config)?)
        .execute(&state.pool).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "client_build_request",
        &format!("{id} {}", body.platform.as_str()),
    )
    .await;
    Ok((StatusCode::ACCEPTED, Json(json!({ "id": id }))))
}

fn is_windows_device_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
}

#[derive(Serialize, sqlx::FromRow)]
struct BuildSummary {
    id: String,
    platform: String,
    status: String,
    app_name: String,
    created_at: String,
    finished_at: Option<String>,
    sha256: Option<String>,
    size_bytes: Option<i64>,
    failure: Option<String>,
}

pub async fn list(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, PERMISSION)
        .await?;
    let rows = sqlx::query_as::<_, BuildSummary>(
        "SELECT id, IF(platform = ?, 'macos-arm64', platform) AS platform,
         CASE WHEN platform IN ('macos-arm64', 'macos-x64') THEN 'failed'
              WHEN status = 'building' AND lease_until < UTC_TIMESTAMP()
             THEN IF(attempts >= 3, 'failed', 'queued') ELSE status END AS status,
         JSON_UNQUOTE(JSON_EXTRACT(config, '$.app_name')) AS app_name,
         DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%sZ') AS created_at,
         DATE_FORMAT(finished_at, '%Y-%m-%dT%H:%i:%sZ') AS finished_at, sha256, size_bytes,
         CASE WHEN status != 'failed' AND platform = 'macos-arm64' THEN 'minimum_macos_changed'
              WHEN status != 'failed' AND platform = 'macos-x64' THEN 'platform_retired'
              WHEN status = 'building' AND lease_until < UTC_TIMESTAMP() AND attempts >= 3 THEN 'expired'
              ELSE failure END AS failure
         FROM managed_client_builds WHERE (? OR requested_by = ?) ORDER BY created_at DESC, id DESC LIMIT 100",
    ).bind(MACOS_QUEUE).bind(session.is_admin).bind(session.sub).fetch_all(&state.pool).await?;
    Ok(Json(
        json!({"configured": state.build_storage.is_some(), "builds": rows}),
    ))
}

pub async fn claim(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ClaimRequest>,
) -> Result<Response, ApiError> {
    storage(&state)?.worker(&headers)?;
    if matches!(body.platform, Platform::MacosArm64)
        && body.minimum_macos.as_deref() != Some(MINIMUM_MACOS)
    {
        return Err(ApiError::bad_request("請更新工作站以支援 macOS 27.2 建置"));
    }
    let mut tx = state.pool.begin().await?;
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT id, config FROM managed_client_builds WHERE platform = ? AND attempts < 3
           AND (status = 'queued' OR (status = 'building' AND lease_until < UTC_TIMESTAMP()))
         ORDER BY created_at, id LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .bind(body.platform.queue())
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, config)) = row else {
        return Ok(Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())?);
    };
    let config: BuildConfig = serde_json::from_str(&config)?;
    let lease = Uuid::new_v4().to_string();
    sqlx::query("UPDATE managed_client_builds SET status = 'building', lease = ?,
                lease_until = TIMESTAMPADD(HOUR, 8, UTC_TIMESTAMP()), attempts = attempts + 1 WHERE id = ?")
        .bind(&lease).bind(&id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(axum::response::IntoResponse::into_response(Json(
        json!({"id": id, "lease": lease, "config": config}),
    )))
}

fn lease(headers: &HeaderMap) -> Result<Uuid, ApiError> {
    headers
        .get("x-build-lease")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| ApiError::forbidden("建置工作憑證無效"))
}

async fn spool(
    directory: &FsPath,
    mut body: Body,
) -> Result<(tempfile::NamedTempFile, u64, String), ApiError> {
    tokio::fs::create_dir_all(directory).await?;
    let temp = tempfile::NamedTempFile::new_in(directory)?;
    let mut file = tokio::fs::File::from_std(temp.reopen()?);
    let mut digest = Sha256::new();
    let mut size = 0u64;
    let mut magic = Vec::with_capacity(4);
    while let Some(frame) = body.frame().await {
        let Ok(bytes) = frame?.into_data() else {
            continue;
        };
        size += bytes.len() as u64;
        if size > MAX_ARTIFACT_SIZE {
            return Err(ApiError::bad_request("安裝檔大小超過上限"));
        }
        if magic.len() < 4 {
            magic.extend_from_slice(&bytes[..bytes.len().min(4 - magic.len())]);
            if magic.len() == 4 && magic != b"PK\x03\x04" {
                return Err(ApiError::bad_request("建置工作站須提供 ZIP 安裝包"));
            }
        }
        digest.update(&bytes);
        file.write_all(&bytes).await?;
    }
    if magic != b"PK\x03\x04" {
        return Err(ApiError::bad_request("建置工作站須提供 ZIP 安裝包"));
    }
    file.sync_all().await?;
    Ok((
        temp,
        size,
        data_encoding::HEXLOWER.encode(&digest.finalize()),
    ))
}

pub async fn upload(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<Value>, ApiError> {
    let store = storage(&state)?;
    store.worker(&headers)?;
    let lease = lease(&headers)?;
    let id_text = id.to_string();
    let lease_text = lease.to_string();
    const LEASE: &str =
        "SELECT status, sha256 FROM managed_client_builds WHERE id = ? AND lease = ?
        AND platform IN ('windows-x64', ?)
        AND (status = 'ready' OR (status = 'building' AND lease_until > UTC_TIMESTAMP()))";
    let (status, existing): (String, Option<String>) = sqlx::query_as(sqlx::AssertSqlSafe(LEASE))
        .bind(&id_text)
        .bind(&lease_text)
        .bind(MACOS_QUEUE)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::forbidden("建置工作憑證已失效"))?;
    let checksum = headers
        .get("x-build-sha256")
        .and_then(|value| value.to_str().ok());
    if status == "ready" {
        return repeat_upload(existing.as_deref(), checksum);
    }
    let (file, size, sha256) = spool(&store.directory, body).await?;
    if checksum.is_some_and(|provided| provided != sha256) {
        return Err(ApiError::bad_request("安裝包 SHA-256 不符"));
    }
    let mut tx = state.pool.begin().await?;
    let (status, existing): (String, Option<String>) =
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{LEASE} FOR UPDATE")))
            .bind(&id_text)
            .bind(&lease_text)
            .bind(MACOS_QUEUE)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| ApiError::forbidden("建置工作憑證已失效"))?;
    if status == "ready" {
        return repeat_upload(existing.as_deref(), Some(&sha256));
    }
    // A retry with the same valid lease can replace its own unreferenced file after a DB rollback.
    file.persist(store.artifact(id, lease))?;
    sqlx::query(
        "UPDATE managed_client_builds SET status = 'ready', sha256 = ?, size_bytes = ?,
        finished_at = UTC_TIMESTAMP() WHERE id = ?",
    )
    .bind(&sha256)
    .bind(size as i64)
    .bind(&id_text)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "sha256": sha256 })))
}

fn repeat_upload(existing: Option<&str>, uploaded: Option<&str>) -> Result<Json<Value>, ApiError> {
    let sha256 = existing
        .filter(|sha256| Some(*sha256) == uploaded)
        .ok_or_else(|| ApiError::bad_request("此建置已完成，請使用已儲存的安裝包"))?;
    Ok(Json(json!({ "sha256": sha256 })))
}

pub async fn receipt(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    storage(&state)?.worker(&headers)?;
    let sha256: String = sqlx::query_scalar(
        "SELECT sha256 FROM managed_client_builds
        WHERE id = ? AND lease = ? AND status = 'ready' AND platform IN ('windows-x64', ?)",
    )
    .bind(id.to_string())
    .bind(lease(&headers)?.to_string())
    .bind(MACOS_QUEUE)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| ApiError::not_found("安裝包尚未上傳"))?;
    Ok(Json(json!({ "sha256": sha256 })))
}

pub async fn failure(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    storage(&state)?.worker(&headers)?;
    let changed = sqlx::query(
        "UPDATE managed_client_builds SET status = 'failed', failure = 'worker_failed',
          finished_at = UTC_TIMESTAMP() WHERE id = ? AND lease = ? AND status = 'building'
          AND lease_until > UTC_TIMESTAMP() AND platform IN ('windows-x64', ?)",
    )
    .bind(id.to_string())
    .bind(lease(&headers)?.to_string())
    .bind(MACOS_QUEUE)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if changed != 1 {
        return Err(ApiError::forbidden("建置工作憑證已失效"));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn download(
    State(state): State<AppState>,
    session: Session,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    session
        .require_explicit_perm(&state.pool, PERMISSION)
        .await?;
    let store = storage(&state)?;
    let (platform, lease, size): (String, String, i64) = sqlx::query_as(
        "SELECT platform, lease, size_bytes FROM managed_client_builds WHERE id = ? AND status = 'ready'
         AND platform IN ('windows-x64', ?) AND (? OR requested_by = ?)",
    ).bind(id.to_string()).bind(MACOS_QUEUE).bind(session.is_admin).bind(session.sub).fetch_optional(&state.pool).await?
        .ok_or_else(|| ApiError::not_found("安裝檔尚未完成或無法存取"))?;
    let platform = if platform == MACOS_QUEUE {
        Platform::MacosArm64.as_str()
    } else {
        &platform
    };
    let file = tokio::fs::File::open(store.artifact(id, Uuid::parse_str(&lease)?))
        .await
        .map_err(|_| ApiError::not_found("安裝檔不存在"))?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_LENGTH, size)
        .header(header::CACHE_CONTROL, "private, no-store")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=rustdesk-{platform}-{id}.zip"),
        )
        .body(Body::from_stream(ReaderStream::new(file)))?)
}
