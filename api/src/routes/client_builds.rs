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
/// 每位使用者同時排隊／建置中的工作上限（防佇列濫用塞爆工作站）。
const MAX_ACTIVE_PER_USER: i64 = 3;
/// 全系統同時排隊／建置中的工作上限。
const MAX_ACTIVE_GLOBAL: i64 = 20;
/// 品牌 PNG 邊長上限（與工作站一致，伺服器先擋下避免浪費建置）。
const MAX_LOGO_DIMENSION: u32 = 2048;
/// 工作站回報的失敗說明上限（字元）。
const MAX_FAILURE_DETAIL_CHARS: usize = 512;
const MINIMUM_MACOS: &str = "27.2";
// Older API processes only claim jobs from the unversioned macOS queue.
const MACOS_QUEUE: &str = "macos-arm64-27.2";

#[derive(Clone)]
pub(crate) struct BuildStorage {
    token: String,
    directory: PathBuf,
    retention_days: i64,
    quota_bytes: u64,
}

impl BuildStorage {
    pub(crate) fn from_config(cfg: &crate::config::Config) -> Option<Self> {
        let token = cfg.build_token.clone()?;
        let directory = cfg.artifact_dir.clone()?;
        if token.len() < 32 || token.trim() != token || !directory.is_absolute() {
            return None;
        }
        Some(Self {
            token,
            directory,
            retention_days: cfg.build_retention_days.clamp(0, 3650),
            quota_bytes: cfg.build_quota_bytes.min(i64::MAX as u64),
        })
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

pub(crate) async fn migrate(pool: &MySqlPool, retention_days: i64) -> anyhow::Result<()> {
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
    // 產生器 UX 欄位（進度／失敗說明／下載次數／效期）；舊資料列以 NULL／0 相容。
    for (column, ddl) in [
        ("progress_stage", "ADD COLUMN progress_stage VARCHAR(32)"),
        (
            "progress_percent",
            "ADD COLUMN progress_percent TINYINT UNSIGNED",
        ),
        ("progress_at", "ADD COLUMN progress_at DATETIME"),
        ("failure_detail", "ADD COLUMN failure_detail VARCHAR(512)"),
        (
            "download_count",
            "ADD COLUMN download_count INT UNSIGNED NOT NULL DEFAULT 0",
        ),
        ("expires_at", "ADD COLUMN expires_at DATETIME"),
        (
            "artifact_checked",
            "ADD COLUMN artifact_checked BOOLEAN NOT NULL DEFAULT FALSE",
        ),
    ] {
        let exists: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM information_schema.COLUMNS
             WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'managed_client_builds'
               AND COLUMN_NAME = ?",
        )
        .bind(column)
        .fetch_one(pool)
        .await?;
        if exists == 0 {
            // column/ddl 皆為上方硬編碼識別字，非使用者輸入。
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "ALTER TABLE managed_client_builds {ddl}"
            )))
            .execute(pool)
            .await?;
        }
    }
    if retention_days > 0 {
        // 存量 ready 列回填效期，避免升級前產物永不過期佔用配額。
        sqlx::query(
            "UPDATE managed_client_builds
             SET expires_at = TIMESTAMPADD(DAY, ?, COALESCE(finished_at, created_at))
             WHERE status = 'ready' AND expires_at IS NULL",
        )
        .bind(retention_days)
        .execute(pool)
        .await?;
    }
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
    /// 選填：覆寫品牌名稱（未填或空白時使用目前品牌設定）。
    #[serde(default)]
    app_name: Option<String>,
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

/// 品牌名稱驗證：名稱會進入建置工作站的檔案名、WiX 參數與 Info.plist，
/// 只允許文字／數字／空格／連字號／底線／句點，擋下 shell 與路徑注入字元。
fn validate_app_name(app_name: &str, platform: Platform) -> Result<(), ApiError> {
    if app_name.is_empty()
        || app_name.len() > 96
        || app_name.trim() != app_name
        || !app_name
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, ' ' | '-' | '_' | '.'))
        || !app_name.chars().next().is_some_and(char::is_alphanumeric)
        || app_name.ends_with('.')
        || app_name.contains("..")
    {
        return Err(ApiError::bad_request(
            "應用程式名稱可使用文字、數字、空格、連字號、底線與句點",
        ));
    }
    if matches!(platform, Platform::WindowsX64) && is_windows_device_name(app_name) {
        return Err(ApiError::bad_request("品牌名稱屬於 Windows 保留名稱"));
    }
    Ok(())
}

/// 解析 PNG IHDR 尺寸；非 PNG 或尺寸超限回 None。
fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // 簽章 8 + 長度 4 + "IHDR" 4 + 寬 4 + 高 4
    if bytes.len() < 24 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (width > 0 && height > 0 && width <= MAX_LOGO_DIMENSION && height <= MAX_LOGO_DIMENSION)
        .then_some((width, height))
}

/// 品牌 logo base64 上限（與工作站 build_worker.py 的 MAX_LOGO_BASE64_LENGTH
/// 一致，review2-B N-08：伺服器端同步設限，品牌設定在上傳當下就明確拒絕，
/// 而不是等建置時才失敗；2048×2048 照片級 PNG 約需 8 MiB base64）。
const MAX_LOGO_BASE64_LENGTH: usize = 8 * 1024 * 1024;

/// 驗證品牌 logo 並回傳 base64 PNG（無 logo 回 None）。
fn validated_logo_png(logo: &str) -> Result<Option<String>, ApiError> {
    if logo.is_empty() {
        return Ok(None);
    }
    let data = logo
        .strip_prefix("data:image/png;base64,")
        .ok_or_else(|| ApiError::bad_request("建置安裝檔的品牌圖示請上傳 PNG"))?;
    if data.len() > MAX_LOGO_BASE64_LENGTH {
        return Err(ApiError::bad_request(
            "品牌圖示 base64 超過 8 MiB 上限，請改用較小的 PNG",
        ));
    }
    let bytes = STANDARD
        .decode(data)
        .map_err(|_| ApiError::bad_request("建置安裝檔的品牌圖示請上傳 PNG"))?;
    if png_dimensions(&bytes).is_none() {
        return Err(ApiError::bad_request(format!(
            "品牌圖示須為 {MAX_LOGO_DIMENSION} × {MAX_LOGO_DIMENSION} 以內的 PNG"
        )));
    }
    Ok(Some(data.to_owned()))
}

struct ResolvedConfig {
    config: BuildConfig,
    key_fingerprint: String,
}

/// 以目前品牌／伺服器設定組裝建置設定並完整驗證（create 與 preview 共用）。
async fn resolve_config(
    state: &AppState,
    platform: Platform,
    app_name_override: Option<&str>,
) -> Result<ResolvedConfig, ApiError> {
    let public_key = super::client::hbbs_public_key(state).await;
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
    let app_name = match app_name_override
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        Some(name) => name.to_owned(),
        None => super::admin_branding::app_name(&state.pool).await,
    };
    validate_app_name(&app_name, platform)?;
    let logo = super::admin_branding::logo_data(&state.pool).await;
    let logo_png = validated_logo_png(&logo)?;
    let key_fingerprint =
        data_encoding::HEXLOWER.encode(&Sha256::digest(public_key.as_bytes()))[..16].to_owned();
    Ok(ResolvedConfig {
        config: BuildConfig {
            id_server: id_server.to_owned(),
            api_server: api.origin().ascii_serialization(),
            public_key,
            app_name,
            logo_png,
            minimum_macos: matches!(platform, Platform::MacosArm64)
                .then(|| MINIMUM_MACOS.to_owned()),
        },
        key_fingerprint,
    })
}

/// 目前安裝檔總用量（ready 且未過期）。
async fn usage_bytes(pool: &MySqlPool) -> Result<i64, ApiError> {
    Ok(sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(size_bytes), 0) AS SIGNED) FROM managed_client_builds
         WHERE status = 'ready' AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP())",
    )
    .fetch_one(pool)
    .await?)
}

/// 在交易內鎖定申請者列後檢查佇列／配額並插入，避免併發繞過上限。
async fn queue_build(
    state: &AppState,
    owner_id: i64,
    platform: Platform,
    config: &BuildConfig,
    reject_duplicate: bool,
) -> Result<String, ApiError> {
    let store = storage(state)?;
    let mut tx = state.pool.begin().await?;
    // 鎖定固定列作為全域佇列互斥，串行化配額／上限檢查（建立頻率低，成本可接受）。
    let _: Option<i64> = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1 FOR UPDATE")
        .fetch_optional(&mut *tx)
        .await?;
    let (mine, total): (i64, i64) = sqlx::query_as(
        "SELECT CAST(COALESCE(SUM(requested_by = ?), 0) AS SIGNED), COUNT(*) FROM managed_client_builds
         WHERE status IN ('queued', 'building')",
    )
    .bind(owner_id)
    .fetch_one(&mut *tx)
    .await?;
    if mine >= MAX_ACTIVE_PER_USER {
        return Err(ApiError::too_many_requests(format!(
            "您已有 {MAX_ACTIVE_PER_USER} 個建置進行中，請等待完成或取消後再試"
        )));
    }
    if total >= MAX_ACTIVE_GLOBAL {
        return Err(ApiError::too_many_requests("建置佇列已滿，請稍後再試"));
    }
    if store.quota_bytes > 0 {
        let usage: i64 = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(size_bytes), 0) AS SIGNED) FROM managed_client_builds
             WHERE status = 'ready' AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP())",
        )
        .fetch_one(&mut *tx)
        .await?;
        if usage >= store.quota_bytes as i64 {
            return Err(ApiError::payload_too_large(
                "安裝檔總容量已達上限，請刪除舊安裝檔後再試",
            ));
        }
    }
    if reject_duplicate {
        let duplicate: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM managed_client_builds
             WHERE requested_by = ? AND platform = ? AND status IN ('queued', 'building')
               AND JSON_UNQUOTE(JSON_EXTRACT(config, '$.app_name')) = ?",
        )
        .bind(owner_id)
        .bind(platform.queue())
        .bind(&config.app_name)
        .fetch_one(&mut *tx)
        .await?;
        if duplicate > 0 {
            return Err(ApiError::bad_request("相同平台與品牌名稱的建置已在進行中"));
        }
    }
    let id = Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO managed_client_builds (id, requested_by, platform, config) VALUES (?, ?, ?, ?)")
        .bind(&id)
        .bind(owner_id)
        .bind(platform.queue())
        .bind(serde_json::to_string(config)?)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(id)
}

#[derive(Deserialize)]
pub struct PreviewQuery {
    platform: Platform,
    #[serde(default)]
    app_name: Option<String>,
}

/// 產生前預覽：將帶入的品牌／伺服器設定、警告與配額，讓管理員確認後再送出。
pub async fn preview(
    State(state): State<AppState>,
    session: Session,
    axum::extract::Query(query): axum::extract::Query<PreviewQuery>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, PERMISSION)
        .await?;
    let configured = state.build_storage.is_some();
    let (retention_days, quota_bytes) = state
        .build_storage
        .as_ref()
        .map(|store| (store.retention_days, store.quota_bytes))
        .unwrap_or((0, 0));
    let usage = usage_bytes(&state.pool).await?;
    let brand_name = super::admin_branding::app_name(&state.pool).await;
    let logo = super::admin_branding::logo_data(&state.pool).await;
    let mut warnings: Vec<String> = Vec::new();
    if !configured {
        warnings.push("這個伺服器尚未啟用安裝檔建置工作佇列".into());
    }
    let resolved = match resolve_config(&state, query.platform, query.app_name.as_deref()).await {
        Ok(resolved) => Some(resolved),
        Err(error) => {
            warnings.push(error.message.clone());
            None
        }
    };
    if quota_bytes > 0 && usage >= quota_bytes as i64 {
        warnings.push("安裝檔總容量已達上限，請刪除舊安裝檔後再試".into());
    }
    Ok(Json(json!({
        "configured": configured,
        "platform": query.platform.as_str(),
        "app_name": resolved.as_ref().map(|r| r.config.app_name.clone()).unwrap_or(brand_name),
        "has_logo": !logo.is_empty(),
        "logo_data": if validated_logo_png(&logo).is_ok_and(|png| png.is_some()) { logo } else { String::new() },
        "id_server": resolved.as_ref().map(|r| r.config.id_server.clone()).unwrap_or_default(),
        "api_server": resolved.as_ref().map(|r| r.config.api_server.clone()).unwrap_or_default(),
        "key_fingerprint": resolved.map(|r| r.key_fingerprint).unwrap_or_default(),
        "minimum_macos": matches!(query.platform, Platform::MacosArm64).then_some(MINIMUM_MACOS),
        "retention_days": retention_days,
        "quota_bytes": quota_bytes,
        "usage_bytes": usage,
        "warnings": warnings,
    })))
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
    let resolved = resolve_config(&state, body.platform, body.app_name.as_deref()).await?;
    let id = queue_build(&state, session.sub, body.platform, &resolved.config, true).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "client_build_request",
        &format!(
            "{id} {} {}",
            body.platform.as_str(),
            resolved.config.app_name
        ),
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
    requested_by: i64,
    attempts: i64,
    progress_stage: Option<String>,
    progress_percent: Option<i64>,
    created_at: String,
    finished_at: Option<String>,
    expires_at: Option<String>,
    sha256: Option<String>,
    size_bytes: Option<i64>,
    download_count: i64,
    failure: Option<String>,
    failure_detail: Option<String>,
    /// Server-side ZIP content validation passed (B-01; false = legacy artifact).
    artifact_checked: bool,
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
              WHEN status = 'ready' AND expires_at IS NOT NULL AND expires_at <= UTC_TIMESTAMP()
             THEN 'expired'
              WHEN status = 'building' AND lease_until < UTC_TIMESTAMP()
             THEN IF(attempts >= 3, 'failed', 'queued') ELSE status END AS status,
         JSON_UNQUOTE(JSON_EXTRACT(config, '$.app_name')) AS app_name,
         requested_by, CAST(attempts AS SIGNED) AS attempts, progress_stage,
         CAST(progress_percent AS SIGNED) AS progress_percent,
         DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%sZ') AS created_at,
         DATE_FORMAT(finished_at, '%Y-%m-%dT%H:%i:%sZ') AS finished_at,
         DATE_FORMAT(expires_at, '%Y-%m-%dT%H:%i:%sZ') AS expires_at,
         sha256, size_bytes, CAST(download_count AS SIGNED) AS download_count,
         CASE WHEN status != 'failed' AND platform = 'macos-arm64' THEN 'minimum_macos_changed'
              WHEN status != 'failed' AND platform = 'macos-x64' THEN 'platform_retired'
              WHEN status = 'building' AND lease_until < UTC_TIMESTAMP() AND attempts >= 3 THEN 'expired'
              ELSE failure END AS failure,
         failure_detail, COALESCE(artifact_checked, FALSE) AS artifact_checked
         FROM managed_client_builds WHERE (? OR requested_by = ?) ORDER BY created_at DESC, id DESC LIMIT 100",
    ).bind(MACOS_QUEUE).bind(session.is_admin).bind(session.sub).fetch_all(&state.pool).await?;
    let (retention_days, quota_bytes) = state
        .build_storage
        .as_ref()
        .map(|store| (store.retention_days, store.quota_bytes))
        .unwrap_or((0, 0));
    Ok(Json(json!({
        "configured": state.build_storage.is_some(),
        "builds": rows,
        "retention_days": retention_days,
        "quota_bytes": quota_bytes,
        "usage_bytes": usage_bytes(&state.pool).await?,
    })))
}

/// 取消排隊中／建置中的工作。建置中取消會作廢 lease，工作站後續上傳／回報一律被拒。
pub async fn cancel(
    State(state): State<AppState>,
    session: Session,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, PERMISSION)
        .await?;
    let changed = sqlx::query(
        "UPDATE managed_client_builds SET status = 'cancelled', lease = NULL, lease_until = NULL,
           finished_at = UTC_TIMESTAMP()
         WHERE id = ? AND status IN ('queued', 'building') AND (? OR requested_by = ?)",
    )
    .bind(id.to_string())
    .bind(session.is_admin)
    .bind(session.sub)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if changed != 1 {
        return Err(ApiError::not_found("建置不存在或已無法取消"));
    }
    super::log_console(
        &state.pool,
        session.sub,
        "client_build_cancel",
        &id.to_string(),
    )
    .await;
    Ok(Json(json!({ "id": id.to_string(), "status": "cancelled" })))
}

/// 以原工作快照設定重新排隊（失敗／已取消／已過期皆可），產生新的一筆紀錄。
pub async fn retry(
    State(state): State<AppState>,
    session: Session,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    session
        .require_explicit_perm(&state.pool, PERMISSION)
        .await?;
    storage(&state)?;
    let row: Option<(String, String, String, bool, i64)> = sqlx::query_as(
        "SELECT platform, status, config,
           ((status = 'ready' AND expires_at IS NOT NULL AND expires_at <= UTC_TIMESTAMP())
            OR (status = 'building' AND lease_until < UTC_TIMESTAMP() AND attempts >= 3)),
           requested_by
         FROM managed_client_builds
         WHERE id = ? AND (? OR requested_by = ?)",
    )
    .bind(id.to_string())
    .bind(session.is_admin)
    .bind(session.sub)
    .fetch_optional(&state.pool)
    .await?;
    let Some((platform, status, config, past_expiry, owner_id)) = row else {
        return Err(ApiError::not_found("建置不存在或無法存取"));
    };
    if !matches!(status.as_str(), "failed" | "cancelled" | "expired") && !past_expiry {
        return Err(ApiError::bad_request(
            "只有失敗、已取消或已過期的建置可以重試",
        ));
    }
    let platform = match platform.as_str() {
        "windows-x64" => Platform::WindowsX64,
        MACOS_QUEUE | "macos-arm64" => Platform::MacosArm64,
        _ => return Err(ApiError::bad_request("此平台已停用，請建立新的建置")),
    };
    // 以目前品牌／伺服器設定重新解析，避免沿用已失效的舊設定；
    // 品牌名稱沿用原工作快照。
    let snapshot: BuildConfig = serde_json::from_str(&config)?;
    let resolved = resolve_config(&state, platform, Some(&snapshot.app_name)).await?;
    let new_id = queue_build(&state, owner_id, platform, &resolved.config, true).await?;
    super::log_console(
        &state.pool,
        session.sub,
        "client_build_retry",
        &format!("{id} -> {new_id} {}", platform.as_str()),
    )
    .await;
    Ok((StatusCode::ACCEPTED, Json(json!({ "id": new_id }))))
}

/// 刪除已完成／失敗／已取消／已過期的紀錄與安裝檔（進行中請先取消）。
pub async fn delete_build(
    State(state): State<AppState>,
    session: Session,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    session
        .require_explicit_perm(&state.pool, PERMISSION)
        .await?;
    let row: Option<(String, Option<String>, bool)> = sqlx::query_as(
        "SELECT status, lease,
           (status = 'building' AND lease_until < UTC_TIMESTAMP() AND attempts >= 3)
         FROM managed_client_builds
         WHERE id = ? AND (? OR requested_by = ?)",
    )
    .bind(id.to_string())
    .bind(session.is_admin)
    .bind(session.sub)
    .fetch_optional(&state.pool)
    .await?;
    let Some((status, lease, dead_building)) = row else {
        return Err(ApiError::not_found("建置不存在或無法存取"));
    };
    if matches!(status.as_str(), "queued" | "building") && !dead_building {
        return Err(ApiError::bad_request("建置進行中，請先取消再刪除"));
    }
    let changed = sqlx::query(
        "DELETE FROM managed_client_builds WHERE id = ?
           AND (status NOT IN ('queued', 'building')
                OR (status = 'building' AND lease_until < UTC_TIMESTAMP() AND attempts >= 3))
           AND (? OR requested_by = ?)",
    )
    .bind(id.to_string())
    .bind(session.is_admin)
    .bind(session.sub)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if changed != 1 {
        return Err(ApiError::not_found("建置不存在或已無法刪除"));
    }
    if let (Some(store), Some(lease)) = (state.build_storage.as_ref(), lease) {
        if let Ok(lease) = Uuid::parse_str(&lease) {
            // 檔案刪除失敗由維護清理掃除孤兒檔，不阻擋紀錄刪除。
            let _ = tokio::fs::remove_file(store.artifact(id, lease)).await;
        }
    }
    super::log_console(
        &state.pool,
        session.sub,
        "client_build_delete",
        &id.to_string(),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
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
    sqlx::query(
        "UPDATE managed_client_builds SET status = 'building', lease = ?,
                lease_until = TIMESTAMPADD(HOUR, 8, UTC_TIMESTAMP()), attempts = attempts + 1,
                progress_stage = 'preparing', progress_percent = 0, progress_at = UTC_TIMESTAMP()
                WHERE id = ?",
    )
    .bind(&lease)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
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

/// B-01 server-side ZIP content validation (stopgap until workstation Ed25519
/// signatures land; see CONSOLIDATED-FIXES.md). After spool, before marking
/// ready, read only the central-directory metadata (no file extraction):
///
///   - at most 1000 entries; reject absolute paths, `..`, backslash separators, symlinks
///   - per-file and total uncompressed size caps, decompression-ratio cap (zip bomb)
///   - Windows: exactly one .msi, no .exe/.dll/.sys/.bat/.ps1/.vbs/.js
///   - macOS: exactly one .dmg
///
/// A malicious workstation can still upload a structurally valid but malicious
/// package; a pass only means the structure matches expectations. list/download
/// expose artifact_checked so the UI can warn on unverified artifacts.
///
/// review2-B R-01：`package()` 會把整份 RustDesk 來源碼樹包進 ZIP
/// （`source/rustdesk/**`，含 `.bat`/`.ps1`/`.js` 等來源檔）。可執行檔禁令
/// 與安裝檔計數**只檢查頂層項目**（安裝檔 `rustdesk-managed-*.msi/.dmg`、
/// `build.json`、`SHA256SUMS` 皆在頂層），來源碼樹內的同名副檔名不誤殺
/// 合法建置。路徑穿越／symlink／解壓比／總量檢查仍對全 ZIP 執行。
fn validate_artifact_zip(path: &FsPath, platform: &str) -> Result<(), ApiError> {
    const MAX_ENTRIES: usize = 1000;
    const MAX_TOTAL_UNCOMPRESSED: u64 = 2 * 1024 * 1024 * 1024;
    const MAX_RATIO: u64 = 100;
    let file = std::fs::File::open(path).map_err(|e| ApiError::internal(e.to_string()))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| ApiError::bad_request("Invalid artifact ZIP"))?;
    if archive.is_empty() || archive.len() > MAX_ENTRIES {
        return Err(ApiError::bad_request("Invalid artifact ZIP entry count"));
    }
    let mut total_uncompressed: u64 = 0;
    let mut msi_count = 0usize;
    let mut dmg_count = 0usize;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|_| ApiError::bad_request("Cannot read artifact ZIP entry"))?;
        let name = entry
            .name()
            .map_err(|_| ApiError::bad_request("Cannot read artifact ZIP entry name"))?;
        if name.starts_with('/') || name.starts_with('\\') || name.contains('\\') {
            return Err(ApiError::bad_request(format!(
                "Unsafe path in artifact: {name}"
            )));
        }
        // R3-01：拒絕 "." 路徑段與空路徑段（"./evil.exe"、"a//b"）。
        // 頂層判斷只看有無 '/'，"." 段會讓 "./evil.exe" 被當成非頂層而跳
        // 過可執行檔禁令，解壓時卻正規化為頂層 evil.exe。目錄條目尾端
        // 的 '/'（最後一段為空）除外。
        // R3-02：Windows 視 ':' 為非法字元（ADS 語法 "evil.exe:alt"），
        // package() 從不產生含 ':' 的名稱，一律拒絕。
        if name.contains(':') {
            return Err(ApiError::bad_request(format!(
                "Unsafe path in artifact: {name}"
            )));
        }
        let parts: Vec<&str> = name.split('/').collect();
        if parts
            .iter()
            .enumerate()
            .any(|(i, part)| *part == "." || (part.is_empty() && i + 1 != parts.len()))
        {
            return Err(ApiError::bad_request(format!(
                "Unsafe path in artifact: {name}"
            )));
        }
        if name.split('/').any(|part| part == "..") {
            return Err(ApiError::bad_request(format!(
                "Parent path in artifact: {name}"
            )));
        }
        // symlink entries (unix mode file-type bits)
        if let Some(mode) = entry.unix_mode() {
            if mode & 0o170000 == 0o120000 {
                return Err(ApiError::bad_request(format!(
                    "Symlink in artifact: {name}"
                )));
            }
        }
        let compressed = entry.compressed_size();
        let uncompressed = entry.size();
        if compressed > 0 && uncompressed > compressed.saturating_mul(MAX_RATIO) {
            return Err(ApiError::bad_request(format!(
                "Suspicious compression ratio in artifact: {name}"
            )));
        }
        total_uncompressed = total_uncompressed.saturating_add(uncompressed);
        if total_uncompressed > MAX_TOTAL_UNCOMPRESSED {
            return Err(ApiError::bad_request(
                "Artifact uncompressed size exceeds limit",
            ));
        }
        // review2-B R-01：安裝檔計數與可執行檔禁令只看頂層項目。
        // 來源碼樹（source/rustdesk/**）內的 .bat/.ps1/.js 等來源檔不計入。
        let is_top_level = !name.contains('/');
        if is_top_level {
            // R3-02：Windows 語義正規化——Win32 解壓時會去掉檔名尾端的
            // '.' 與空白，"evil.exe."／"evil.exe " 會還原成 evil.exe。
            // 先去掉尾端 '.'／空白再比副檔名；安裝檔計數亦用正規化後的名稱。
            let win_name = name.trim_end_matches(['.', ' ']);
            let lower = win_name.to_ascii_lowercase();
            if lower.ends_with(".msi") {
                msi_count += 1;
            } else if lower.ends_with(".dmg") {
                dmg_count += 1;
            } else if lower.ends_with(".exe")
                || lower.ends_with(".dll")
                || lower.ends_with(".sys")
                || lower.ends_with(".bat")
                || lower.ends_with(".ps1")
                || lower.ends_with(".vbs")
                || lower.ends_with(".js")
            {
                return Err(ApiError::bad_request(format!(
                    "Executable file not allowed in artifact: {name}"
                )));
            }
        }
    }
    // review2-B N-01：DB 內 macOS 平台實際存的是 MACOS_QUEUE
    //（"macos-arm64-27.2"），舊版只比對 "macos-arm64" 永遠落入 `_`，
    // .dmg 數量檢查是死碼。改為先正規化再比對。
    match platform {
        "windows-x64" if msi_count != 1 => {
            return Err(ApiError::bad_request(
                "Windows artifact must contain exactly one .msi",
            ));
        }
        MACOS_QUEUE | "macos-arm64" | "macos-x64" if dmg_count != 1 => {
            return Err(ApiError::bad_request(
                "macOS artifact must contain exactly one .dmg",
            ));
        }
        _ => {}
    }
    Ok(())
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
    // 並行上傳上限 + spool 前先以 Content-Length 預估配額，避免寫滿才被拒。
    let _permit = state
        .build_uploads
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::too_many_requests("安裝包上傳並行已達上限，請稍後再試"))?;
    if store.quota_bytes > 0 {
        let declared = headers
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        if usage_bytes(&state.pool).await? + declared > store.quota_bytes as i64 {
            return Err(ApiError::payload_too_large(
                "安裝檔總容量已達上限，請刪除舊安裝檔後再試",
            ));
        }
    }
    let (file, size, sha256) = spool(&store.directory, body).await?;
    if checksum.is_some_and(|provided| provided != sha256) {
        return Err(ApiError::bad_request("安裝包 SHA-256 不符"));
    }
    // B-01: server-side ZIP content validation after spool, before ready.
    // Platform comes from the DB row (lease lookup), not request params.
    let platform: String =
        sqlx::query_scalar("SELECT platform FROM managed_client_builds WHERE id = ?")
            .bind(&id_text)
            .fetch_optional(&state.pool)
            .await?
            .unwrap_or_default();
    validate_artifact_zip(file.path(), &platform)?;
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
    // 與 queue_build 共用全域鎖，在交易內重算配額，避免併發上傳同時通過檢查。
    let _: Option<i64> = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1 FOR UPDATE")
        .fetch_optional(&mut *tx)
        .await?;
    if store.quota_bytes > 0 {
        let usage: i64 = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(size_bytes), 0) AS SIGNED) FROM managed_client_builds
             WHERE status = 'ready' AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP())",
        )
        .fetch_one(&mut *tx)
        .await?;
        if usage + size as i64 > store.quota_bytes as i64 {
            return Err(ApiError::payload_too_large(
                "安裝檔總容量已達上限，請刪除舊安裝檔後再試",
            ));
        }
    }
    // A retry with the same valid lease can replace its own unreferenced file after a DB rollback.
    file.persist(store.artifact(id, lease))?;
    sqlx::query(
        "UPDATE managed_client_builds SET status = 'ready', sha256 = ?, size_bytes = ?,
        finished_at = UTC_TIMESTAMP(), progress_stage = 'done', progress_percent = 100,
        progress_at = UTC_TIMESTAMP(), artifact_checked = TRUE,
        expires_at = IF(? > 0, TIMESTAMPADD(DAY, ?, UTC_TIMESTAMP()), NULL)
        WHERE id = ?",
    )
    .bind(&sha256)
    .bind(size as i64)
    .bind(store.retention_days)
    .bind(store.retention_days)
    .bind(&id_text)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let _ = sqlx::query(
        "INSERT INTO audit_logs (user_id, kind, action, detail, trust_level)
         VALUES (NULL, 'console', 'client_build_upload', ?, 'authenticated')",
    )
    .bind(format!("{id_text} {size} bytes sha256={sha256}"))
    .execute(&state.pool)
    .await;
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

#[derive(Deserialize)]
pub struct ProgressRequest {
    stage: String,
    percent: u8,
}

/// 工作站進度回報（同時作為心跳延長 lease）。階段採白名單、百分比 0–100。
pub async fn progress(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ProgressRequest>,
) -> Result<StatusCode, ApiError> {
    storage(&state)?.worker(&headers)?;
    if !matches!(
        body.stage.as_str(),
        "preparing" | "building" | "signing" | "packaging" | "uploading"
    ) || body.percent > 100
    {
        return Err(ApiError::bad_request("進度階段或百分比無效"));
    }
    let changed = sqlx::query(
        "UPDATE managed_client_builds SET progress_stage = ?, progress_percent = ?,
           progress_at = UTC_TIMESTAMP(),
           lease_until = LEAST(
             GREATEST(lease_until, TIMESTAMPADD(HOUR, 2, UTC_TIMESTAMP())),
             TIMESTAMPADD(DAY, 7, created_at))
         WHERE id = ? AND lease = ? AND status = 'building'
           AND lease_until > UTC_TIMESTAMP() AND platform IN ('windows-x64', ?)",
    )
    .bind(&body.stage)
    .bind(body.percent)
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

#[derive(Deserialize, Default)]
pub struct FailureRequest {
    #[serde(default)]
    detail: Option<String>,
}

/// 清理工作站回報的失敗說明：去控制字元、壓成單行、截斷，
/// 並遮蔽疑似 token 的長字串，避免把憑證寫進後台與審計。
fn sanitize_failure_detail(detail: &str) -> String {
    let cleaned: String = detail
        .chars()
        .map(|ch| {
            if ch.is_control()
                || matches!(ch, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{2064}' | '\u{feff}')
            {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let mut out = String::new();
    let mut redact_next = false;
    for word in cleaned.split_whitespace() {
        let redact = redact_next;
        redact_next = word.eq_ignore_ascii_case("bearer");
        let word = if redact
            || word.len() >= 32
                && word
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '='))
        {
            "[已遮蔽]"
        } else {
            word
        };
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() >= MAX_FAILURE_DETAIL_CHARS {
            break;
        }
    }
    out.chars().take(MAX_FAILURE_DETAIL_CHARS).collect()
}

pub async fn failure(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    body: Body,
) -> Result<StatusCode, ApiError> {
    storage(&state)?.worker(&headers)?;
    // 先驗證工作站再讀 body；舊版工作站無 body、壞 JSON 皆容錯為無說明。
    let bytes = axum::body::to_bytes(body, 8192).await.unwrap_or_default();
    let detail = serde_json::from_slice::<FailureRequest>(&bytes)
        .ok()
        .and_then(|body| body.detail)
        .map(|detail| sanitize_failure_detail(&detail))
        .filter(|detail| !detail.is_empty());
    let changed = sqlx::query(
        "UPDATE managed_client_builds SET status = 'failed', failure = 'worker_failed',
          failure_detail = ?, finished_at = UTC_TIMESTAMP()
          WHERE id = ? AND lease = ? AND status = 'building'
          AND lease_until > UTC_TIMESTAMP() AND platform IN ('windows-x64', ?)",
    )
    .bind(&detail)
    .bind(id.to_string())
    .bind(lease(&headers)?.to_string())
    .bind(MACOS_QUEUE)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if changed != 1 {
        return Err(ApiError::forbidden("建置工作憑證已失效"));
    }
    let _ = sqlx::query(
        "INSERT INTO audit_logs (user_id, kind, action, detail, trust_level)
         VALUES (NULL, 'console', 'client_build_failure', ?, 'authenticated')",
    )
    .bind(format!("{id} {}", detail.as_deref().unwrap_or("")))
    .execute(&state.pool)
    .await;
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
    let (platform, lease, size, artifact_checked): (String, String, i64, bool) = sqlx::query_as(
        "SELECT platform, lease, size_bytes, COALESCE(artifact_checked, FALSE) FROM managed_client_builds WHERE id = ? AND status = 'ready'
         AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP())
         AND platform IN ('windows-x64', ?) AND (? OR requested_by = ?)",
    ).bind(id.to_string()).bind(MACOS_QUEUE).bind(session.is_admin).bind(session.sub).fetch_optional(&state.pool).await?
        .ok_or_else(|| ApiError::not_found("安裝檔尚未完成、已過期或無法存取"))?;
    let platform = if platform == MACOS_QUEUE {
        Platform::MacosArm64.as_str()
    } else {
        &platform
    };
    let file = tokio::fs::File::open(store.artifact(id, Uuid::parse_str(&lease)?))
        .await
        .map_err(|_| ApiError::not_found("安裝檔不存在"))?;
    let _ = sqlx::query(
        "UPDATE managed_client_builds SET download_count = download_count + 1 WHERE id = ?",
    )
    .bind(id.to_string())
    .execute(&state.pool)
    .await;
    super::log_console(
        &state.pool,
        session.sub,
        "client_build_download",
        &format!("{id} {platform}"),
    )
    .await;
    // B-01: unverified artifacts (pre-upgrade) are flagged on download.
    let artifact_verified = if artifact_checked { "true" } else { "false" };
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_LENGTH, size)
        .header(header::CACHE_CONTROL, "private, no-store")
        .header("x-artifact-verified", artifact_verified)
        .header("x-content-type-options", "nosniff")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=rustdesk-{platform}-{id}.zip"),
        )
        .body(Body::from_stream(ReaderStream::new(file)))?)
}

/// 逾期安裝檔清理：標記 expired 並刪檔；再掃除超過 24 小時、無 DB 紀錄的孤兒檔
/// （僅限本模組產生的 `<uuid>-<uuid>.zip` 檔名樣式）。回傳 (筆數, 釋放 bytes)。
pub async fn cleanup(state: &AppState) -> (u64, u64) {
    let Some(store) = state.build_storage.as_ref() else {
        return (0, 0);
    };
    let mut removed = 0u64;
    let mut freed = 0u64;
    // lease 逾期且嘗試耗盡的 building 列實體轉 failed，避免永久佔用佇列配額。
    let _ = sqlx::query(
        "UPDATE managed_client_builds SET status = 'failed', failure = 'expired',
           lease = NULL, lease_until = NULL, finished_at = COALESCE(finished_at, UTC_TIMESTAMP())
         WHERE status = 'building' AND lease_until < UTC_TIMESTAMP() AND attempts >= 3",
    )
    .execute(&state.pool)
    .await;
    // 終態紀錄保留 90 天後清除，避免 config（含 logo）無限累積。
    let _ = sqlx::query(
        "DELETE FROM managed_client_builds
         WHERE status IN ('failed', 'cancelled', 'expired')
           AND COALESCE(finished_at, created_at) < UTC_TIMESTAMP() - INTERVAL 90 DAY",
    )
    .execute(&state.pool)
    .await;
    let expired: Vec<(String, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT id, lease, size_bytes FROM managed_client_builds
         WHERE status = 'ready' AND expires_at IS NOT NULL AND expires_at <= UTC_TIMESTAMP()
         ORDER BY expires_at LIMIT 500",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    for (id, lease, size) in expired {
        let changed = sqlx::query(
            "UPDATE managed_client_builds SET status = 'expired'
             WHERE id = ? AND status = 'ready' AND expires_at <= UTC_TIMESTAMP()",
        )
        .bind(&id)
        .execute(&state.pool)
        .await
        .map(|result| result.rows_affected())
        .unwrap_or(0);
        if changed == 1 {
            if let (Ok(id), Some(lease)) = (Uuid::parse_str(&id), lease) {
                if let Ok(lease) = Uuid::parse_str(&lease) {
                    let _ = tokio::fs::remove_file(store.artifact(id, lease)).await;
                }
            }
            removed += 1;
            freed += size.unwrap_or(0).max(0) as u64;
        }
    }
    // 孤兒檔掃描：上傳中斷或刪除失敗留下的檔案。
    if let Ok(referenced) = sqlx::query_scalar::<_, String>(
        "SELECT CONCAT(id, '-', lease, '.zip') FROM managed_client_builds
         WHERE lease IS NOT NULL AND status = 'ready'",
    )
    .fetch_all(&state.pool)
    .await
    {
        let referenced: std::collections::HashSet<String> = referenced.into_iter().collect();
        if let Ok(mut entries) = tokio::fs::read_dir(&store.directory).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let name = entry.file_name().to_string_lossy().into_owned();
                let is_temp = name.starts_with(".tmp");
                let is_ours = is_temp
                    || name
                        .strip_suffix(".zip")
                        .and_then(|stem| stem.split_once('-'))
                        .is_some_and(|_| {
                            // <uuid>-<uuid> 共 73 字元，逐段驗證 UUID 格式防路徑誤刪。
                            name.len() == 77
                                && name.is_ascii()
                                && Uuid::parse_str(&name[..36]).is_ok()
                                && Uuid::parse_str(&name[37..73]).is_ok()
                        });
                if !is_ours || referenced.contains(&name) {
                    continue;
                }
                let old_enough = entry
                    .metadata()
                    .await
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .and_then(|time| std::time::SystemTime::now().duration_since(time).ok())
                    .is_some_and(|age| age > std::time::Duration::from_secs(24 * 3600));
                if old_enough {
                    let _ = tokio::fs::remove_file(entry.path()).await;
                }
            }
        }
    }
    if removed > 0 {
        // 可信後端保留期限工作產生的紀錄，不是外部用戶端上報。
        let _ = sqlx::query(
            "INSERT INTO audit_logs (user_id, kind, action, detail, trust_level)
             VALUES (NULL, 'console', 'client_build_retention_cleanup', ?, 'authenticated')",
        )
        .bind(format!(
            "保存期限清理：{removed} 個逾期安裝檔，釋放 {freed} bytes"
        ))
        .execute(&state.pool)
        .await;
    }
    (removed, freed)
}

pub async fn maintenance_loop(state: AppState) {
    loop {
        cleanup(&state).await;
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_name_rejects_injection() {
        for name in [
            "../evil", "a/b", "a\\b", "a;rm -rf", "a$(id)", "a`id`", "a\"b", "a'b", "-flag",
            "a\nb", "a..b", "name.", " name", "",
        ] {
            assert!(
                validate_app_name(name, Platform::WindowsX64).is_err(),
                "{name:?} 應被拒"
            );
        }
        assert!(validate_app_name("My Desk 2.0", Platform::WindowsX64).is_ok());
        assert!(validate_app_name("遠端桌面", Platform::MacosArm64).is_ok());
        assert!(validate_app_name("CON", Platform::WindowsX64).is_err());
        assert!(validate_app_name("con.txt", Platform::WindowsX64).is_err());
        assert!(validate_app_name("CON", Platform::MacosArm64).is_ok());
    }

    #[test]
    fn png_dimensions_checks_ihdr_and_size() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&512u32.to_be_bytes());
        png.extend_from_slice(&512u32.to_be_bytes());
        assert_eq!(png_dimensions(&png), Some((512, 512)));
        let mut big = png.clone();
        big[16..20].copy_from_slice(&4096u32.to_be_bytes());
        assert_eq!(png_dimensions(&big), None);
        assert_eq!(png_dimensions(b"<svg onload=alert(1)>"), None);
        assert_eq!(png_dimensions(&png[..10]), None);
    }

    #[test]
    fn logo_requires_png_data_uri() {
        assert_eq!(validated_logo_png("").ok(), Some(None));
        assert!(validated_logo_png("data:image/svg+xml;base64,PHN2Zz4=").is_err());
        assert!(validated_logo_png("data:image/png;base64,not-base64!!").is_err());
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&64u32.to_be_bytes());
        png.extend_from_slice(&64u32.to_be_bytes());
        let uri = format!("data:image/png;base64,{}", STANDARD.encode(&png));
        assert!(validated_logo_png(&uri).ok().flatten().is_some());
    }

    fn write_test_zip(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        use std::io::Write;
        let mut tmp = tempfile::NamedTempFile::new().expect("tempfile");
        let mut zip = zip::ZipWriter::new(&mut tmp);
        for (name, content) in entries {
            zip.start_file::<&str, ()>(name, zip::write::SimpleFileOptions::default())
                .expect("start_file");
            zip.write_all(content).expect("write");
        }
        zip.finish().expect("finish");
        tmp
    }

    /// review2-B N-01 / R-01：macOS 以 DB 實際平台字串餵入、無 .dmg 必須被拒；
    /// Windows 無 .msi / 多 .msi / 頂層 .exe / `../` 必須被拒；
    /// 來源碼樹內的 .bat/.ps1/.js（package() 產物）不得誤殺合法建置。
    #[test]
    fn artifact_zip_validation() {
        // Windows 合法產物（package() 形狀：頂層 .msi + build.json + 來源碼樹）
        let good_win = write_test_zip(&[
            ("rustdesk-managed-windows-x64.msi", b"fake-msi"),
            ("build.json", b"{}"),
            ("SHA256SUMS", b"abc  rustdesk-managed-windows-x64.msi\n"),
            ("source/rustdesk/build.bat", b"@echo off"),
            ("source/rustdesk/flutter/lib/main.js", b"// js"),
            ("source/build_worker.py", b"# worker"),
        ]);
        assert!(validate_artifact_zip(good_win.path(), "windows-x64").is_ok());
        // macOS 合法產物：平台字串為 DB 實際值 MACOS_QUEUE
        let good_mac = write_test_zip(&[
            ("rustdesk-managed-macos-arm64.dmg", b"fake-dmg"),
            ("build.json", b"{}"),
            ("source/rustdesk/scripts/setup.ps1", b"# ps1"),
        ]);
        assert!(validate_artifact_zip(good_mac.path(), MACOS_QUEUE).is_ok());
        assert!(validate_artifact_zip(good_mac.path(), "macos-arm64").is_ok());
        // macOS 無 .dmg → 拒絕（N-01：舊版此案例會通過）
        let no_dmg = write_test_zip(&[("build.json", b"{}")]);
        assert!(validate_artifact_zip(no_dmg.path(), MACOS_QUEUE).is_err());
        assert!(validate_artifact_zip(no_dmg.path(), "macos-arm64").is_err());
        // macOS 多 .dmg → 拒絕
        let two_dmg = write_test_zip(&[("a.dmg", b"x"), ("b.dmg", b"x")]);
        assert!(validate_artifact_zip(two_dmg.path(), MACOS_QUEUE).is_err());
        // Windows 無 .msi / 多 .msi → 拒絕
        let no_msi = write_test_zip(&[("build.json", b"{}")]);
        assert!(validate_artifact_zip(no_msi.path(), "windows-x64").is_err());
        let two_msi = write_test_zip(&[("a.msi", b"x"), ("b.msi", b"x")]);
        assert!(validate_artifact_zip(two_msi.path(), "windows-x64").is_err());
        // 頂層 .exe → 拒絕（來源碼樹內的 .exe 則不拒，見 good_win 案例）
        let top_exe = write_test_zip(&[
            ("rustdesk-managed-windows-x64.msi", b"fake-msi"),
            ("evil.exe", b"x"),
        ]);
        assert!(validate_artifact_zip(top_exe.path(), "windows-x64").is_err());
        // 路徑穿越 → 拒絕
        let traversal = write_test_zip(&[
            ("rustdesk-managed-windows-x64.msi", b"fake-msi"),
            ("../evil.txt", b"x"),
        ]);
        assert!(validate_artifact_zip(traversal.path(), "windows-x64").is_err());
        // R3-01："./" 前綴不得繞過頂層禁令與安裝檔計數
        let dot_prefix_exe = write_test_zip(&[
            ("rustdesk-managed-windows-x64.msi", b"fake-msi"),
            ("./evil.exe", b"x"),
        ]);
        assert!(validate_artifact_zip(dot_prefix_exe.path(), "windows-x64").is_err());
        let dot_prefix_msi = write_test_zip(&[
            ("rustdesk-managed-windows-x64.msi", b"fake-msi"),
            ("./b.msi", b"x"),
        ]);
        assert!(validate_artifact_zip(dot_prefix_msi.path(), "windows-x64").is_err());
        let dot_segment = write_test_zip(&[
            ("rustdesk-managed-windows-x64.msi", b"fake-msi"),
            ("source/./evil.exe", b"x"),
        ]);
        assert!(validate_artifact_zip(dot_segment.path(), "windows-x64").is_err());
        // R3-02：尾端 '.'／空白不得繞過副檔名檢查（Windows 會還原成 evil.exe）
        for sneaky in ["evil.exe.", "evil.exe ", "evil.EXE."] {
            let zip = write_test_zip(&[
                ("rustdesk-managed-windows-x64.msi", b"fake-msi"),
                (sneaky, b"x"),
            ]);
            assert!(
                validate_artifact_zip(zip.path(), "windows-x64").is_err(),
                "{sneaky} 應被拒絕"
            );
        }
        // R3-02：含 ':' 的條目（ADS 語法）一律拒絕
        let ads = write_test_zip(&[
            ("rustdesk-managed-windows-x64.msi", b"fake-msi"),
            ("evil.exe:alt", b"x"),
        ]);
        assert!(validate_artifact_zip(ads.path(), "windows-x64").is_err());
    }

    #[test]
    fn failure_detail_is_sanitized_and_redacted() {
        let detail = sanitize_failure_detail(
            "build failed\nBearer abcdefghijklmnopqrstuvwxyz0123456789 \u{1b}[31mred",
        );
        assert!(!detail.contains('\n'));
        assert!(!detail.contains("abcdefghijklmnopqrstuvwxyz0123456789"));
        assert!(detail.contains("[已遮蔽]"));
        assert!(sanitize_failure_detail(&"x ".repeat(1000)).chars().count() <= 512);
    }
}
