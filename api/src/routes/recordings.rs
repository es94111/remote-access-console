//! 工作階段錄影儲存：用戶端上傳、管理後台查詢／播放／下載／刪除、保存期限清理。
//!
//! 安全設計（威脅模型見 docs/RECORDINGS.md）：
//! - 上傳必須帶使用者 JWT（AuthUser），API token 不能上傳；功能預設關閉，
//!   管理員在後台啟用後才接受上傳（fail-closed）。
//! - 只接受 MP4／WebM：Content-Type 與檔案魔術位元組必須一致，串流寫入
//!   暫存檔並強制單檔上限與總容量配額（配額在交易內以設定列鎖序列化檢查）。
//! - 儲存檔名一律伺服器產生的 UUID，原始檔名只作顯示中繼資料，
//!   不參與任何路徑組合（防 path traversal 與儲存型 XSS：前端以文字渲染、
//!   下載檔名亦為伺服器產生，並帶 nosniff／CSP sandbox）。
//! - 後台存取需 `recordings:view`／`recordings:delete` 權限且錄影位於
//!   角色範圍內（上傳者本人、設備擁有者或群組範圍）；範圍外一律 404，
//!   避免 IDOR 枚舉。播放用 5 分鐘短效簽章 URL，綁定錄影與使用者，
//!   每次存取仍回查權限與範圍。
//! - 上傳／播放／下載／刪除／設定變更／逾期清理皆寫入主控台審計。

use std::path::{Path as FsPath, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use http_body_util::BodyExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{MySql, MySqlPool, QueryBuilder};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use super::{AppState, AuthUser, Session};
use crate::error::ApiError;

pub(crate) const PERM_VIEW: &str = "recordings:view";
pub(crate) const PERM_DELETE: &str = "recordings:delete";
pub(crate) const PERM_MANAGE: &str = "recordings:manage";

const DEFAULT_RETENTION_DAYS: i64 = 30;
const DEFAULT_MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const DEFAULT_QUOTA_BYTES: u64 = 10 * 1024 * 1024 * 1024;
const MIN_MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_MAX_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_QUOTA_BYTES: u64 = 1024 * 1024 * 1024 * 1024;
const PLAYBACK_TOKEN_TTL_SECS: i64 = 300;
const ORPHAN_MIN_AGE: Duration = Duration::from_secs(24 * 3600);

pub(crate) async fn migrate(pool: &MySqlPool) -> anyhow::Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS session_recordings (
        id CHAR(36) PRIMARY KEY,
        uploader_user_id INT NOT NULL,
        device_id INT,
        device_guid VARCHAR(64),
        peer_id VARCHAR(64),
        direction VARCHAR(16) NOT NULL DEFAULT 'unknown',
        original_name VARCHAR(255) NOT NULL DEFAULT '',
        stored_name VARCHAR(64) NOT NULL UNIQUE,
        format VARCHAR(8) NOT NULL,
        size_bytes BIGINT NOT NULL,
        sha256 CHAR(64) NOT NULL,
        created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
        INDEX idx_recordings_created (created_at),
        INDEX idx_recordings_uploader (uploader_user_id, created_at),
        INDEX idx_recordings_device (device_id, created_at)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4",
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ---------- 設定 ----------

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct RecordingSettings {
    pub enabled: bool,
    pub retention_days: i64,
    pub max_file_bytes: u64,
    pub quota_bytes: u64,
}

impl Default for RecordingSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            retention_days: DEFAULT_RETENTION_DAYS,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            quota_bytes: DEFAULT_QUOTA_BYTES,
        }
    }
}

async fn load_settings(pool: &MySqlPool) -> RecordingSettings {
    let mut settings = RecordingSettings::default();
    for (key, apply) in [
        ("recording_enabled", 0u8),
        ("recording_retention_days", 1),
        ("recording_max_file_bytes", 2),
        ("recording_quota_bytes", 3),
    ] {
        let Some(value) = super::admin_settings::get_setting(pool, key).await else {
            continue;
        };
        match apply {
            0 => settings.enabled = value.parse().unwrap_or(false),
            1 => {
                if let Ok(days) = value.parse::<i64>() {
                    settings.retention_days = days.clamp(0, 3650);
                }
            }
            2 => {
                if let Ok(bytes) = value.parse::<u64>() {
                    settings.max_file_bytes = bytes.clamp(MIN_MAX_FILE_BYTES, MAX_MAX_FILE_BYTES);
                }
            }
            _ => {
                if let Ok(bytes) = value.parse::<u64>() {
                    settings.quota_bytes = bytes.clamp(MIN_MAX_FILE_BYTES, MAX_QUOTA_BYTES);
                }
            }
        }
    }
    settings
}

fn validate_settings(settings: &RecordingSettings) -> Result<(), ApiError> {
    if !(0..=3650).contains(&settings.retention_days) {
        return Err(ApiError::bad_request(
            "保存天數須介於 0（不自動刪除）與 3650 之間",
        ));
    }
    if !(MIN_MAX_FILE_BYTES..=MAX_MAX_FILE_BYTES).contains(&settings.max_file_bytes) {
        return Err(ApiError::bad_request("單檔上限須介於 1 MiB 與 16 GiB 之間"));
    }
    if !(MIN_MAX_FILE_BYTES..=MAX_QUOTA_BYTES).contains(&settings.quota_bytes) {
        return Err(ApiError::bad_request(
            "總容量上限須介於 1 MiB 與 1 TiB 之間",
        ));
    }
    if settings.quota_bytes < settings.max_file_bytes {
        return Err(ApiError::bad_request("總容量上限不可小於單檔上限"));
    }
    Ok(())
}

fn storage_dir(state: &AppState) -> Result<PathBuf, ApiError> {
    let dir = &state.cfg.recording_dir;
    if !dir.is_absolute() {
        return Err(ApiError::forbidden(
            "錄影儲存目錄未正確設定（RUSTDESK_RECORDING_DIR 須為絕對路徑）",
        ));
    }
    Ok(dir.clone())
}

async fn usage(pool: &MySqlPool) -> (i64, i64) {
    sqlx::query_as(
        "SELECT COUNT(*), CAST(COALESCE(SUM(size_bytes), 0) AS SIGNED) FROM session_recordings",
    )
    .fetch_one(pool)
    .await
    .unwrap_or((0, 0))
}

/// 範圍內用量（E-10）：get/set_settings 回的 recording_count / usage_bytes
/// 只計呼叫者範圍內的錄影，避免非管理員從全域用量推斷他人錄影數量與大小。
async fn usage_in_scope(pool: &MySqlPool, session: &Session) -> (i64, i64) {
    let scope = super::load_scope(pool, session.sub, session.is_admin).await;
    let mut sql = QueryBuilder::<MySql>::new(
        "SELECT COUNT(*), CAST(COALESCE(SUM(r.size_bytes), 0) AS SIGNED)
         FROM session_recordings r
         LEFT JOIN devices d ON d.id = r.device_id
         LEFT JOIN users owner ON owner.id = d.owner_user_id
         WHERE 1 = 1",
    );
    push_scope(&mut sql, session, &scope);
    sql.build_query_as::<(i64, i64)>()
        .fetch_one(pool)
        .await
        .unwrap_or((0, 0))
}

pub async fn get_settings(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, PERM_VIEW)
        .await?;
    let settings = load_settings(&state.pool).await;
    let (count, bytes) = usage_in_scope(&state.pool, &session).await;
    Ok(Json(json!({
        "enabled": settings.enabled,
        "retention_days": settings.retention_days,
        "max_file_bytes": settings.max_file_bytes,
        "quota_bytes": settings.quota_bytes,
        "recording_count": count,
        "usage_bytes": bytes,
        "storage_configured": state.cfg.recording_dir.is_absolute(),
    })))
}

pub async fn set_settings(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<RecordingSettings>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, PERM_MANAGE)
        .await?;
    validate_settings(&body)?;
    if body.enabled {
        // 啟用前先確認目錄可建立，避免啟用後上傳才失敗。
        let dir = storage_dir(&state)?;
        ensure_storage_dir(&dir).await?;
    }
    for (key, value) in [
        ("recording_enabled", body.enabled.to_string()),
        ("recording_retention_days", body.retention_days.to_string()),
        ("recording_max_file_bytes", body.max_file_bytes.to_string()),
        ("recording_quota_bytes", body.quota_bytes.to_string()),
    ] {
        super::admin_settings::set_setting(&state.pool, key, &value)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
    }
    super::log_console(
        &state.pool,
        session.sub,
        "recording_settings",
        &format!(
            "錄影設定：enabled={} retention_days={} max_file_bytes={} quota_bytes={}",
            body.enabled, body.retention_days, body.max_file_bytes, body.quota_bytes
        ),
    )
    .await;
    let (count, bytes) = usage_in_scope(&state.pool, &session).await;
    Ok(Json(json!({
        "enabled": body.enabled,
        "retention_days": body.retention_days,
        "max_file_bytes": body.max_file_bytes,
        "quota_bytes": body.quota_bytes,
        "recording_count": count,
        "usage_bytes": bytes,
        "storage_configured": state.cfg.recording_dir.is_absolute(),
    })))
}

async fn ensure_storage_dir(dir: &FsPath) -> Result<(), ApiError> {
    let existed = tokio::fs::try_exists(dir).await.unwrap_or(false);
    tokio::fs::create_dir_all(dir).await?;
    #[cfg(unix)]
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        let _ = tokio::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).await;
    }
    Ok(())
}

// ---------- 格式與中繼資料驗證 ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Format {
    Mp4,
    Webm,
}

impl Format {
    fn as_str(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Webm => "webm",
        }
    }
    fn content_type(self) -> &'static str {
        match self {
            Self::Mp4 => "video/mp4",
            Self::Webm => "video/webm",
        }
    }
    fn from_content_type(value: &str) -> Option<Self> {
        match value
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "video/mp4" => Some(Self::Mp4),
            "video/webm" => Some(Self::Webm),
            _ => None,
        }
    }
    /// 魔術位元組檢查：MP4 須為 ftyp box（box 大小合理、brand 可列印），
    /// WebM 須為 EBML header。只看副檔名／Content-Type 不足以防偽裝。
    fn sniff(head: &[u8]) -> Option<Self> {
        if head.len() >= 12
            && &head[4..8] == b"ftyp"
            && u32::from_be_bytes([head[0], head[1], head[2], head[3]]) >= 8
            && u32::from_be_bytes([head[0], head[1], head[2], head[3]]) <= 4096
            && head[8..12]
                .iter()
                .all(|b| b.is_ascii_graphic() || *b == b' ')
        {
            return Some(Self::Mp4);
        }
        if head.len() >= 4 && head[..4] == [0x1a, 0x45, 0xdf, 0xa3] {
            return Some(Self::Webm);
        }
        None
    }
}

/// 原始檔名只作顯示：取 basename、移除控制字元與 HTML 特殊字元、截斷長度。
fn sanitize_original_name(raw: &str, format: Format) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '"' | '\'' | '&' | '`'))
        .take(128)
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim().to_string();
    if cleaned.is_empty() {
        format!("recording.{}", format.as_str())
    } else {
        cleaned
    }
}

/// 檔名標頭的 %XX 解碼（讓 UTF-8 檔名可經 HTTP 標頭傳遞）；無效序列保留原樣。
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let decoded = if bytes[i] == b'%' && i + 2 < bytes.len() {
            std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        } else {
            None
        };
        match decoded {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn valid_peer_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// 儲存檔名必須是伺服器產生的 `<uuid>.<ext>`；DB 被竄改時也不得跳出目錄。
/// 解析儲存路徑並驗證實體檔案確實在儲存目錄內（B-07）。
/// stored_name 須為 UUID 檔名（見 stored_path），再以 canonicalize 驗證
/// 實體父目錄 == 儲存目錄，防 symlink 把檔案指到目錄外。
/// content()/delete()/cleanup() 共用，任一處都不再只靠字串 join。
async fn resolve_stored_path(dir: &FsPath, stored_name: &str) -> Option<PathBuf> {
    let path = stored_path(dir, stored_name)?;
    let canonical_dir = tokio::fs::canonicalize(dir).await.ok()?;
    let canonical_path = tokio::fs::canonicalize(&path).await.ok()?;
    if canonical_path.parent() != Some(canonical_dir.as_path()) {
        return None;
    }
    Some(canonical_path)
}

/// 刪除用驗證（review2-B N-10、R3-04）：回傳**原始儲存路徑**（連結
/// 本身），刪除時刪連結而非 canonical 目標——舊版刪 canonical 目標會
/// 在儲存目錄內有 symlink 時刪掉另一支錄影的實體檔案。
///
///   - 檔案本身是 symlink：直接回傳原始路徑。`remove_file` 刪連結本身，
///     不跟隨目標，故目標在目錄外也不會誤刪實體檔；舊版遇 symlink 回 None，
///     delete／清理刪了 DB 紀錄卻留下檔案，孤兒掃描亦永久跳過，檔案滯留。
///   - 一般檔案：canonical 父目錄正確，且 canonical 路徑 ==
///     儲存目錄.join(檔名) 才回傳。
///
/// `content()` 開 canonical 檔維持現狀（讀取語意正確）。
async fn resolve_stored_link(dir: &FsPath, stored_name: &str) -> Option<PathBuf> {
    let path = stored_path(dir, stored_name)?;
    // symlink（含斷掉的連結）先判：canonicalize 會跟隨目標，斷鏈與目錄外
    // 目標皆會失敗，故須在 canonical 檢查之前處理。
    if let Ok(meta) = tokio::fs::symlink_metadata(&path).await {
        if meta.file_type().is_symlink() {
            tracing::warn!("錄影檔案為 symlink，僅刪除連結本身：{stored_name}");
            return Some(path);
        }
    }
    let canonical_dir = tokio::fs::canonicalize(dir).await.ok()?;
    let canonical_path = tokio::fs::canonicalize(&path).await.ok()?;
    if canonical_path.parent() != Some(canonical_dir.as_path()) {
        return None;
    }
    if canonical_path != canonical_dir.join(stored_name) {
        return None;
    }
    Some(path)
}

fn stored_path(dir: &FsPath, stored_name: &str) -> Option<PathBuf> {
    let (stem, ext) = stored_name.rsplit_once('.')?;
    if !matches!(ext, "mp4" | "webm") || Uuid::parse_str(stem).is_err() {
        return None;
    }
    if stored_name.contains(['/', '\\']) {
        return None;
    }
    Some(dir.join(stored_name))
}

// ---------- 上傳 ----------

/// POST /api/record — 已登入用戶端上傳一支工作階段錄影（原始 body，非 multipart）。
/// 標頭：Content-Type: video/mp4|video/webm（必填，與內容一致）、
/// X-Recording-Device-Id（來源設備 guid，選填，須屬上傳者或管理員）、
/// X-Recording-Peer-Id（對端 ID，選填）、X-Recording-Direction（incoming|outgoing，選填）、
/// X-Recording-Filename（原始檔名，選填，僅顯示用）。
pub async fn upload(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let settings = load_settings(&state.pool).await;
    if !settings.enabled {
        return Err(ApiError::forbidden("錄影儲存尚未啟用"));
    }
    let dir = storage_dir(&state)?;
    let format = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(Format::from_content_type)
        .ok_or_else(|| ApiError::bad_request("Content-Type 須為 video/mp4 或 video/webm"))?;
    let content_length = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if let Some(length) = content_length {
        if length > settings.max_file_bytes {
            return Err(ApiError::payload_too_large("錄影檔案超過單檔上限"));
        }
        if length == 0 {
            return Err(ApiError::bad_request("錄影檔案不可為空"));
        }
    }
    // B-03 / review2-B N-07：spool 前配額預檢——舊版先把整個檔案寫到磁碟
    // 才檢查配額，可反覆上傳大檔塞爆磁碟。預估值**一律用 max_file_bytes**，
    // 不信任 Content-Length（謊報 1 byte 即可繞過舊版預檢）；Content-Length
    // 只用來拒收 > max_file_bytes 與 == 0（見上方）。
    // 預檢在取得 semaphore 之後、以 max_file_bytes 預留在途計量內執行，
    // 並行上傳不再同時通過同一份用量快照；spool 期間每 16 MiB 重查一次
    // 配額，spool 後交易內仍有正式檢查。
    // 限制：先取得 semaphore 再預檢，忙碌時先回 429 而非配額錯誤。
    let _permit = state
        .recording_uploads
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::too_many_requests("錄影上傳忙碌中，請稍後再試"))?;
    let _inflight = InflightReservation::new(
        state.recording_inflight_bytes.clone(),
        settings.max_file_bytes,
    );
    {
        let (_, used) = usage(&state.pool).await;
        let inflight = state
            .recording_inflight_bytes
            .load(std::sync::atomic::Ordering::SeqCst);
        if used.max(0) as u64 + inflight > settings.quota_bytes {
            return Err(ApiError::payload_too_large(
                "錄影儲存空間已達上限，請聯絡管理員調整保存期限或容量",
            ));
        }
    }
    let direction = match headers
        .get("x-recording-direction")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown")
    {
        "incoming" => "incoming",
        "outgoing" => "outgoing",
        "unknown" => "unknown",
        _ => return Err(ApiError::bad_request("X-Recording-Direction 無效")),
    };
    let mut peer_id = headers
        .get("x-recording-peer-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    if peer_id.as_deref().is_some_and(|v| !valid_peer_id(v)) {
        return Err(ApiError::bad_request("X-Recording-Peer-Id 格式無效"));
    }
    // R2-N7（E-12）：peer 歸屬改用與 push_scope 一致的範圍檢查（擁有者、
    // 設備群組、擁有者使用者群組），不再只看 owner_user_id，以免群組授權
    // 的合法上傳被誤清。DB 內的設備若不在上傳者範圍內，peer_id 改存為空
    // （並寫 warn 日誌，不再無聲清空）；不存在於 DB 的外部 peer 保持原樣，
    // 但清單回傳標示 peer_verified=false（未驗證）。
    // direction 完全由上傳端自述，無法與當下連線工作階段比對，故一律視為
    // 未驗證（僅存宣告值，見 recording_json 註解）。
    if let Some(peer) = peer_id.clone() {
        let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM devices WHERE guid = ?")
            .bind(&peer)
            .fetch_optional(&state.pool)
            .await?;
        if exists.is_some()
            && !device_guid_in_scope(&state.pool, auth.0.sub, auth.0.is_admin, &peer).await
        {
            tracing::warn!(
                "錄影上傳：peer_id {peer} 不在上傳者 {} 的範圍內，已清空歸屬",
                auth.0.sub
            );
            peer_id = None;
        }
    }
    // R3-N4：設備歸屬改用與 peer_id 相同的 device_guid_in_scope（擁有者、
    // 設備群組、擁有者使用者群組、include_unassigned），不再只看
    // owner_user_id，以免群組授權的合法上傳被拒。status 仍須非停用。
    // 不存在與不屬於自己回同一錯誤，避免枚舉設備。
    let device_guid = headers
        .get("x-recording-device-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let mut device_id: Option<i64> = None;
    if let Some(guid) = &device_guid {
        if !valid_peer_id(guid) {
            return Err(ApiError::bad_request("X-Recording-Device-Id 格式無效"));
        }
        let row: Option<(i64, i8)> =
            sqlx::query_as("SELECT id, status FROM devices WHERE guid = ?")
                .bind(guid)
                .fetch_optional(&state.pool)
                .await?;
        match row {
            Some((id, status))
                if status != 0
                    && device_guid_in_scope(&state.pool, auth.0.sub, auth.0.is_admin, guid)
                        .await =>
            {
                device_id = Some(id);
            }
            _ => return Err(ApiError::forbidden("設備不可用")),
        }
    }
    let original_name = sanitize_original_name(
        &percent_decode(
            headers
                .get("x-recording-filename")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default(),
        ),
        format,
    );

    ensure_storage_dir(&dir).await?;
    let (temp, size, sha256) = spool(
        &dir,
        body,
        format,
        settings.max_file_bytes,
        &state.pool,
        settings.quota_bytes,
        &state.recording_inflight_bytes,
    )
    .await?;

    let id = Uuid::new_v4();
    let stored_name = format!("{id}.{}", format.as_str());
    let destination = dir.join(&stored_name);

    // 配額檢查與寫入在同一交易內序列化（鎖設定列），避免並行上傳超額。
    let mut tx = state.pool.begin().await?;
    sqlx::query("INSERT IGNORE INTO settings (skey, svalue) VALUES ('recording_quota_lock', '1')")
        .execute(&mut *tx)
        .await?;
    let _: Option<(String,)> = sqlx::query_as(
        "SELECT svalue FROM settings WHERE skey = 'recording_quota_lock' FOR UPDATE",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let (_, used): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), CAST(COALESCE(SUM(size_bytes), 0) AS SIGNED) FROM session_recordings",
    )
    .fetch_one(&mut *tx)
    .await?;
    if used.max(0) as u64 + size > settings.quota_bytes {
        return Err(ApiError::payload_too_large(
            "錄影儲存空間已達上限，請聯絡管理員調整保存期限或容量",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o600));
    }
    if let Err(error) = temp.persist(&destination) {
        return Err(ApiError::internal(format!("錄影寫入失敗：{}", error.error)));
    }
    let insert = sqlx::query(
        "INSERT INTO session_recordings
         (id, uploader_user_id, device_id, device_guid, peer_id, direction,
          original_name, stored_name, format, size_bytes, sha256)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id.to_string())
    .bind(auth.0.sub)
    .bind(device_id)
    .bind(&device_guid)
    .bind(&peer_id)
    .bind(direction)
    .bind(&original_name)
    .bind(&stored_name)
    .bind(format.as_str())
    .bind(size as i64)
    .bind(&sha256)
    .execute(&mut *tx)
    .await;
    if let Err(error) = insert {
        let _ = tokio::fs::remove_file(&destination).await;
        return Err(error.into());
    }
    if let Err(error) = tx.commit().await {
        let _ = tokio::fs::remove_file(&destination).await;
        return Err(error.into());
    }
    super::log_console(
        &state.pool,
        auth.0.sub,
        "recording_upload",
        &format!(
            "上傳錄影 {id}（{}，{size} bytes，device={}）",
            format.as_str(),
            device_guid.as_deref().unwrap_or("-")
        ),
    )
    .await;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id.to_string(), "size_bytes": size, "sha256": sha256 })),
    ))
}

/// 在途 spool 預留（review2-B N-07）：建立時把 `bytes` 加進共享計數器，
/// drop 時扣回，確保上傳中途失敗／提前返回也不會漏扣。
struct InflightReservation {
    counter: std::sync::Arc<std::sync::atomic::AtomicU64>,
    bytes: u64,
}

impl InflightReservation {
    fn new(counter: std::sync::Arc<std::sync::atomic::AtomicU64>, bytes: u64) -> Self {
        counter.fetch_add(bytes, std::sync::atomic::Ordering::SeqCst);
        Self { counter, bytes }
    }
}

impl Drop for InflightReservation {
    fn drop(&mut self) {
        self.counter
            .fetch_sub(self.bytes, std::sync::atomic::Ordering::SeqCst);
    }
}

async fn spool(
    dir: &FsPath,
    mut body: Body,
    format: Format,
    max_bytes: u64,
    pool: &sqlx::MySqlPool,
    quota_bytes: u64,
    inflight: &std::sync::Arc<std::sync::atomic::AtomicU64>,
) -> Result<(tempfile::NamedTempFile, u64, String), ApiError> {
    let temp = tempfile::NamedTempFile::new_in(dir)?;
    let mut file = tokio::fs::File::from_std(temp.reopen()?);
    let mut digest = Sha256::new();
    let mut size = 0u64;
    let mut head: Vec<u8> = Vec::with_capacity(16);
    // review2-B N-07：spool 期中配額重查——每寫入 16 MiB 回查一次 DB 用量
    // ＋在途總量，超了就地中止，避免「預檢通過、spool 期間其他上傳把
    // 配額寫滿」仍一路寫到單檔上限。
    const RECHECK_EVERY: u64 = 16 * 1024 * 1024;
    let mut next_recheck = RECHECK_EVERY;
    while let Some(frame) = body.frame().await {
        let Ok(bytes) = frame?.into_data() else {
            continue;
        };
        size += bytes.len() as u64;
        if size > max_bytes {
            return Err(ApiError::payload_too_large("錄影檔案超過單檔上限"));
        }
        if size >= next_recheck {
            next_recheck += RECHECK_EVERY;
            let (_, used) = usage(pool).await;
            let in_flight = inflight.load(std::sync::atomic::Ordering::SeqCst);
            if used.max(0) as u64 + in_flight > quota_bytes {
                return Err(ApiError::payload_too_large(
                    "錄影儲存空間已達上限，請聯絡管理員調整保存期限或容量",
                ));
            }
        }
        if head.len() < 16 {
            let take = (16 - head.len()).min(bytes.len());
            head.extend_from_slice(&bytes[..take]);
            if head.len() == 16 && Format::sniff(&head) != Some(format) {
                return Err(ApiError::bad_request(
                    "錄影內容與宣告格式不符（僅接受 MP4／WebM）",
                ));
            }
        }
        digest.update(&bytes);
        file.write_all(&bytes).await?;
    }
    if size < 16 || Format::sniff(&head) != Some(format) {
        return Err(ApiError::bad_request(
            "錄影內容與宣告格式不符（僅接受 MP4／WebM）",
        ));
    }
    file.sync_all().await?;
    Ok((
        temp,
        size,
        data_encoding::HEXLOWER.encode(&digest.finalize()),
    ))
}

// ---------- 後台查詢與範圍 ----------

#[derive(Serialize, sqlx::FromRow)]
struct RecordingRow {
    id: String,
    uploader_user_id: i64,
    uploader_name: Option<String>,
    device_guid: Option<String>,
    device_name: Option<String>,
    peer_id: Option<String>,
    /// R2-N7：peer_id 是否對應到 DB 內已登記的設備。外部 peer（未登記）
    /// 仍會原樣儲存，但回傳 peer_verified=false，呼叫端不得將其視為已驗證歸屬。
    peer_verified: bool,
    direction: String,
    original_name: String,
    stored_name: String,
    format: String,
    size_bytes: i64,
    sha256: String,
    created_at: String,
}

const SELECT_RECORDING: &str = "SELECT r.id, r.uploader_user_id,
    COALESCE(NULLIF(u.display_name, ''), u.name) AS uploader_name,
    r.device_guid, NULLIF(d.name, '') AS device_name, r.peer_id,
    EXISTS (SELECT 1 FROM devices pd WHERE pd.guid = r.peer_id) AS peer_verified,
    r.direction,
    r.original_name, r.stored_name, r.format, r.size_bytes, r.sha256,
    DATE_FORMAT(r.created_at, '%Y-%m-%dT%H:%i:%sZ') AS created_at
 FROM session_recordings r
 LEFT JOIN users u ON u.id = r.uploader_user_id
 LEFT JOIN devices d ON d.id = r.device_id
 LEFT JOIN users owner ON owner.id = d.owner_user_id";

/// R2-N7：單一設備 guid 是否在上傳者範圍內（與 push_scope 同一套條件：
/// 擁有者、設備群組、擁有者所屬使用者群組；管理員／global 全過）。
async fn device_guid_in_scope(pool: &MySqlPool, user_id: i64, is_admin: bool, guid: &str) -> bool {
    let scope = super::load_scope(pool, user_id, is_admin).await;
    if is_admin || scope.has_global {
        return true;
    }
    let mut sql = QueryBuilder::<MySql>::new(
        "SELECT COUNT(*) FROM devices d
         LEFT JOIN users owner ON owner.id = d.owner_user_id
         WHERE d.guid = ",
    );
    sql.push_bind(guid);
    sql.push(" AND (d.owner_user_id = ").push_bind(user_id);
    if !scope.device_group_ids.is_empty() {
        sql.push(" OR d.device_group_id IN (");
        let mut separated = sql.separated(", ");
        for id in &scope.device_group_ids {
            separated.push_bind(*id);
        }
        separated.push_unseparated(")");
    }
    if !scope.user_group_ids.is_empty() {
        sql.push(" OR owner.group_id IN (");
        let mut separated = sql.separated(", ");
        for id in &scope.user_group_ids {
            separated.push_bind(*id);
        }
        separated.push_unseparated(")");
    }
    // R3-N4：include_unassigned 角色可視未指派（owner_user_id IS NULL）的
    // 設備，錄影歸屬也應在範圍內（與 list_devices 的範圍條件一致）。
    if scope.include_unassigned {
        sql.push(" OR d.owner_user_id IS NULL");
    }
    sql.push(")");
    sql.build_query_scalar::<i64>()
        .fetch_one(pool)
        .await
        .unwrap_or(0)
        > 0
}

/// 範圍過濾：管理員／global 角色看全部；其餘只看自己上傳、自己設備的錄影，
/// 以及角色群組範圍（設備群組／設備擁有者所屬使用者群組）內的錄影。
fn push_scope(sql: &mut QueryBuilder<MySql>, session: &Session, scope: &super::ScopeInfo) {
    if session.is_admin || scope.has_global {
        return;
    }
    sql.push(" AND (r.uploader_user_id = ")
        .push_bind(session.sub)
        .push(" OR d.owner_user_id = ")
        .push_bind(session.sub);
    if !scope.device_group_ids.is_empty() {
        sql.push(" OR d.device_group_id IN (");
        let mut separated = sql.separated(", ");
        for id in &scope.device_group_ids {
            separated.push_bind(*id);
        }
        separated.push_unseparated(")");
    }
    if !scope.user_group_ids.is_empty() {
        sql.push(" OR owner.group_id IN (");
        let mut separated = sql.separated(", ");
        for id in &scope.user_group_ids {
            separated.push_bind(*id);
        }
        separated.push_unseparated(")");
    }
    sql.push(")");
}

#[derive(Default, Deserialize)]
pub struct ListQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub device: Option<String>,
}

pub async fn list(
    State(state): State<AppState>,
    session: Session,
    Query(query): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, PERM_VIEW)
        .await?;
    let scope = super::load_scope(&state.pool, session.sub, session.is_admin).await;
    let device = query
        .device
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);

    let mut count_sql = QueryBuilder::<MySql>::new(
        "SELECT COUNT(*) FROM session_recordings r
         LEFT JOIN devices d ON d.id = r.device_id
         LEFT JOIN users owner ON owner.id = d.owner_user_id WHERE 1 = 1",
    );
    push_scope(&mut count_sql, &session, &scope);
    if let Some(device) = &device {
        count_sql
            .push(" AND r.device_guid = ")
            .push_bind(device.clone());
    }
    let total: i64 = count_sql
        .build_query_scalar()
        .fetch_one(&state.pool)
        .await?;

    let mut sql = QueryBuilder::<MySql>::new(SELECT_RECORDING);
    sql.push(" WHERE 1 = 1");
    push_scope(&mut sql, &session, &scope);
    if let Some(device) = &device {
        sql.push(" AND r.device_guid = ").push_bind(device.clone());
    }
    sql.push(" ORDER BY r.created_at DESC, r.id DESC LIMIT ")
        .push_bind(query.limit.unwrap_or(50).clamp(1, 200))
        .push(" OFFSET ")
        .push_bind(query.offset.unwrap_or(0).max(0));
    let rows: Vec<RecordingRow> = sql.build_query_as().fetch_all(&state.pool).await?;
    let settings = load_settings(&state.pool).await;
    let (count, bytes) = if session.is_admin || scope.has_global {
        usage(&state.pool).await
    } else {
        (total, rows.iter().map(|r| r.size_bytes).sum())
    };
    Ok(Json(json!({
        "recordings": rows.iter().map(recording_json).collect::<Vec<_>>(),
        "total": total,
        "enabled": settings.enabled,
        "recording_count": count,
        "usage_bytes": bytes,
        "quota_bytes": settings.quota_bytes,
    })))
}

fn recording_json(row: &RecordingRow) -> Value {
    json!({
        "id": row.id,
        "uploader_name": row.uploader_name,
        "device_guid": row.device_guid,
        "device_name": row.device_name,
        "peer_id": row.peer_id,
        // R2-N7：peer_verified=false 表示 peer_id 未對應到已登記設備，
        // 不得視為已驗證歸屬；direction 為上傳端自述值，無法與當下連線
        // 工作階段比對，一律視為未驗證。
        "peer_verified": row.peer_verified,
        "direction": row.direction,
        // R3-N1：direction 一律未驗證（上傳端自述），呼叫端不得將其視為
        // 已驗證事實；前端在方向後標示「（未驗證）」。
        "direction_verified": false,
        "original_name": row.original_name,
        "format": row.format,
        "size_bytes": row.size_bytes,
        "sha256": row.sha256,
        "created_at": row.created_at,
    })
}

/// 依權限與範圍取得單筆錄影；範圍外與不存在皆回 404（防 IDOR 枚舉）。
async fn load_in_scope(
    state: &AppState,
    session: &Session,
    id: Uuid,
) -> Result<RecordingRow, ApiError> {
    let scope = super::load_scope(&state.pool, session.sub, session.is_admin).await;
    let mut sql = QueryBuilder::<MySql>::new(SELECT_RECORDING);
    sql.push(" WHERE r.id = ").push_bind(id.to_string());
    push_scope(&mut sql, session, &scope);
    sql.build_query_as::<RecordingRow>()
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("錄影不存在或無法存取"))
}

// ---------- 播放簽章 token ----------

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        key_block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(key_block.iter().map(|b| b ^ 0x36).collect::<Vec<_>>());
    inner.update(message);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(key_block.iter().map(|b| b ^ 0x5c).collect::<Vec<_>>());
    outer.update(inner_hash);
    outer.finalize().into()
}

fn playback_key(jwt_secret: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"recording-playback\0");
    hasher.update(jwt_secret.as_bytes());
    hasher.finalize().into()
}

/// 簽章內容：v1.<錄影 id>.<使用者 id>.<token_version>.<到期 epoch>
fn sign_playback_token(
    jwt_secret: &str,
    recording_id: Uuid,
    user_id: i64,
    token_version: i32,
    expires_at: i64,
) -> String {
    let payload = format!("v1.{recording_id}.{user_id}.{token_version}.{expires_at}");
    let signature = hmac_sha256(&playback_key(jwt_secret), payload.as_bytes());
    format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(payload.as_bytes()),
        URL_SAFE_NO_PAD.encode(signature)
    )
}

fn verify_playback_token(
    jwt_secret: &str,
    token: &str,
    recording_id: Uuid,
    now: i64,
) -> Option<(i64, i32)> {
    let (payload_b64, signature_b64) = token.rsplit_once('.')?;
    let payload = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    let signature = URL_SAFE_NO_PAD.decode(signature_b64).ok()?;
    let expected = hmac_sha256(&playback_key(jwt_secret), &payload);
    if !bool::from(expected.as_slice().ct_eq(signature.as_slice())) {
        return None;
    }
    let payload = String::from_utf8(payload).ok()?;
    let mut parts = payload.split('.');
    if parts.next()? != "v1" {
        return None;
    }
    if Uuid::parse_str(parts.next()?).ok()? != recording_id {
        return None;
    }
    let user_id: i64 = parts.next()?.parse().ok()?;
    let token_version: i32 = parts.next()?.parse().ok()?;
    let expires_at: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || expires_at < now {
        return None;
    }
    Some((user_id, token_version))
}

pub async fn playback_token(
    State(state): State<AppState>,
    session: Session,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, PERM_VIEW)
        .await?;
    let row = load_in_scope(&state, &session, id).await?;
    let (token_version,): (i32,) = sqlx::query_as("SELECT token_version FROM users WHERE id = ?")
        .bind(session.sub)
        .fetch_one(&state.pool)
        .await?;
    let expires_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + PLAYBACK_TOKEN_TTL_SECS;
    let token = sign_playback_token(
        &state.cfg.jwt_secret,
        id,
        session.sub,
        token_version,
        expires_at,
    );
    super::log_console(
        &state.pool,
        session.sub,
        "recording_view",
        &format!("播放錄影 {id}（{} bytes）", row.size_bytes),
    )
    .await;
    Ok(Json(json!({
        "url": format!("/api/admin/recordings/{id}/content?token={token}"),
        "expires_in": PLAYBACK_TOKEN_TTL_SECS,
    })))
}

// ---------- 內容（播放／下載） ----------

#[derive(Default, Deserialize)]
pub struct ContentQuery {
    pub token: Option<String>,
    pub download: Option<String>,
}

/// 解析單一 Range；回傳 (start, end_inclusive)。無效回 None（呼叫端回 416）。
fn parse_range(value: &str, size: u64) -> Option<(u64, u64)> {
    let spec = value.strip_prefix("bytes=")?;
    if spec.contains(',') || size == 0 {
        return None;
    }
    let (start, end) = spec.split_once('-')?;
    if start.is_empty() {
        // suffix：最後 N bytes
        let suffix: u64 = end.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = size.saturating_sub(suffix);
        return Some((start, size - 1));
    }
    let start: u64 = start.parse().ok()?;
    if start >= size {
        return None;
    }
    let end = if end.is_empty() {
        size - 1
    } else {
        end.parse::<u64>().ok()?.min(size - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

pub async fn content(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(query): Query<ContentQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    // 認證：優先 Authorization（Session，含 API token 明示權限檢查），
    // 否則短效播放簽章 token（<video> 無法帶標頭）。兩者都回查權限與範圍。
    let session = if headers.contains_key(header::AUTHORIZATION) {
        let mut parts = axum::http::Request::builder()
            .uri("/")
            .body(())
            .map_err(|e| ApiError::internal(e.to_string()))?
            .into_parts()
            .0;
        parts.headers = headers.clone();
        <Session as axum::extract::FromRequestParts<AppState>>::from_request_parts(
            &mut parts, &state,
        )
        .await?
    } else {
        let token = query
            .token
            .as_deref()
            .ok_or_else(|| ApiError::unauthorized("Invalid token"))?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let (user_id, token_version) = verify_playback_token(&state.cfg.jwt_secret, token, id, now)
            .ok_or_else(|| ApiError::unauthorized("Invalid token"))?;
        let user: Option<(bool, i8, i32)> =
            sqlx::query_as("SELECT is_admin, status, token_version FROM users WHERE id = ?")
                .bind(user_id)
                .fetch_optional(&state.pool)
                .await?;
        match user {
            Some((is_admin, status, version)) if status != 0 && version == token_version => {
                Session {
                    sub: user_id,
                    is_admin,
                    token_perms: None,
                }
            }
            _ => return Err(ApiError::unauthorized("Invalid token")),
        }
    };
    session
        .require_explicit_perm(&state.pool, PERM_VIEW)
        .await?;
    let row = load_in_scope(&state, &session, id).await?;
    let format = match row.format.as_str() {
        "mp4" => Format::Mp4,
        "webm" => Format::Webm,
        _ => return Err(ApiError::internal("錄影格式紀錄無效")),
    };
    let dir = storage_dir(&state)?;
    let canonical_path = resolve_stored_path(&dir, &row.stored_name)
        .await
        .ok_or_else(|| ApiError::not_found("錄影檔案不存在"))?;
    let mut file = tokio::fs::File::open(&canonical_path)
        .await
        .map_err(|_| ApiError::not_found("錄影檔案不存在"))?;
    let size = file.metadata().await?.len();
    if size == 0 {
        return Err(ApiError::not_found("錄影檔案不存在"));
    }
    let download = matches!(query.download.as_deref(), Some("1") | Some("true"));
    let range_header = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (start, end, status) = match &range_header {
        None => (0, size - 1, StatusCode::OK),
        Some(value) => match parse_range(value, size) {
            Some((start, end)) => (start, end, StatusCode::PARTIAL_CONTENT),
            None => {
                return Ok(Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                    .header(header::CACHE_CONTROL, "private, no-store")
                    .body(Body::empty())?);
            }
        },
    };
    // 審計：下載必記；播放只記起始請求，避免 Range 續傳洗版。
    if download || start == 0 {
        super::log_console(
            &state.pool,
            session.sub,
            if download {
                "recording_download"
            } else {
                "recording_view"
            },
            &format!(
                "{}錄影 {id}（{size} bytes）",
                if download { "下載" } else { "播放" }
            ),
        )
        .await;
    }
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let length = end - start + 1;
    let stream = ReaderStream::new(file.take(length));
    let disposition = if download { "attachment" } else { "inline" };
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, format.content_type())
        .header(header::CONTENT_LENGTH, length)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, no-store")
        .header("x-content-type-options", "nosniff")
        .header("content-security-policy", "sandbox")
        .header(
            header::CONTENT_DISPOSITION,
            format!(
                "{disposition}; filename=\"recording-{id}.{}\"",
                format.as_str()
            ),
        );
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
    }
    Ok(builder.body(Body::from_stream(stream))?)
}

// ---------- 刪除 ----------

pub async fn delete(
    State(state): State<AppState>,
    session: Session,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    session
        .require_explicit_perm(&state.pool, PERM_DELETE)
        .await?;
    let row = load_in_scope(&state, &session, id).await?;
    let dir = storage_dir(&state)?;
    // B-07 / review2-B N-10：刪除用 resolve_stored_link 驗證後刪原始連結
    // 本身（非 canonical 目標）；檔案已不存在視為已刪。
    let path = resolve_stored_link(&dir, &row.stored_name).await;
    // 先刪檔案再刪紀錄：檔案刪除失敗時紀錄保留，可重試，不留無主紀錄。
    if let Some(path) = path {
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    sqlx::query("DELETE FROM session_recordings WHERE id = ?")
        .bind(id.to_string())
        .execute(&state.pool)
        .await?;
    super::log_console(
        &state.pool,
        session.sub,
        "recording_delete",
        &format!("刪除錄影 {id}（{} bytes）", row.size_bytes),
    )
    .await;
    Ok(Json(json!({ "id": id.to_string(), "deleted": true })))
}

// ---------- 保存期限與孤兒清理 ----------

/// 刪除逾期錄影（retention_days > 0）與超過 24 小時、無 DB 紀錄的孤兒檔
/// （僅限本模組產生的檔名樣式）。回傳 (刪除筆數, 釋放 bytes)。
pub async fn cleanup(state: &AppState) -> (u64, u64) {
    let settings = load_settings(&state.pool).await;
    let Ok(dir) = storage_dir(state) else {
        return (0, 0);
    };
    let mut removed = 0u64;
    let mut freed = 0u64;
    if settings.retention_days > 0 {
        let expired: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT id, stored_name, size_bytes FROM session_recordings
             WHERE created_at < NOW() - INTERVAL ? DAY ORDER BY created_at LIMIT 500",
        )
        .bind(settings.retention_days)
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();
        for (id, stored_name, size) in expired {
            if let Some(path) = resolve_stored_link(&dir, &stored_name).await {
                let _ = tokio::fs::remove_file(&path).await;
            }
            if sqlx::query("DELETE FROM session_recordings WHERE id = ?")
                .bind(&id)
                .execute(&state.pool)
                .await
                .map(|r| r.rows_affected())
                .unwrap_or(0)
                == 1
            {
                removed += 1;
                freed += size.max(0) as u64;
            }
        }
    }
    // 孤兒檔掃描：上傳中斷或刪除失敗留下的檔案。
    if let Ok(referenced) =
        sqlx::query_scalar::<_, String>("SELECT stored_name FROM session_recordings")
            .fetch_all(&state.pool)
            .await
    {
        let referenced: std::collections::HashSet<String> = referenced.into_iter().collect();
        if let Ok(mut entries) = tokio::fs::read_dir(&dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let name = entry.file_name().to_string_lossy().into_owned();
                if referenced.contains(&name) {
                    continue;
                }
                // review2-B N-09 / R3-04：孤兒掃描走 canonical 驗證。UUID
                // 檔名走 resolve_stored_link（一般檔須 canonical 在目錄內；
                // symlink 刪連結本身，目標在目錄外亦可刪）；`.tmp`
                // 暫存檔另以 canonical 父目錄驗證後才刪原始路徑。
                let deletable = if stored_path(&dir, &name).is_some() {
                    resolve_stored_link(&dir, &name).await.is_some()
                } else if name.starts_with(".tmp") {
                    let canonical_dir = tokio::fs::canonicalize(&dir).await.ok();
                    let canonical = tokio::fs::canonicalize(entry.path()).await.ok();
                    matches!(
                        (canonical_dir, canonical),
                        (Some(cdir), Some(cpath)) if cpath.parent() == Some(cdir.as_path())
                    )
                } else {
                    false
                };
                if !deletable {
                    continue;
                }
                let old_enough = entry
                    .metadata()
                    .await
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| SystemTime::now().duration_since(t).ok())
                    .is_some_and(|age| age > ORPHAN_MIN_AGE);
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
             VALUES (NULL, 'console', 'recording_retention_cleanup', ?, 'authenticated')",
        )
        .bind(format!(
            "保存期限清理：刪除 {removed} 支逾期錄影，釋放 {freed} bytes"
        ))
        .execute(&state.pool)
        .await;
    }
    (removed, freed)
}

pub async fn maintenance_loop(state: AppState) {
    loop {
        cleanup(&state).await;
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mp4_head() -> Vec<u8> {
        let mut head = Vec::new();
        head.extend_from_slice(&24u32.to_be_bytes());
        head.extend_from_slice(b"ftypisom");
        head.extend_from_slice(&[0u8; 4]);
        head
    }

    #[test]
    fn sniff_accepts_mp4_and_webm_only() {
        assert_eq!(Format::sniff(&mp4_head()), Some(Format::Mp4));
        assert_eq!(
            Format::sniff(&[0x1a, 0x45, 0xdf, 0xa3, 0, 0, 0, 0]),
            Some(Format::Webm)
        );
        // 偽裝：HTML／ZIP／ftyp 不在正確位置皆拒絕
        assert_eq!(Format::sniff(b"<html><script>alert(1)</script>"), None);
        assert_eq!(Format::sniff(b"PK\x03\x04zipbomb........"), None);
        let mut bad = mp4_head();
        bad[4..8].copy_from_slice(b"free");
        assert_eq!(Format::sniff(&bad), None);
        // box 大小異常
        let mut bad_size = mp4_head();
        bad_size[..4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(Format::sniff(&bad_size), None);
    }

    #[test]
    fn original_name_is_sanitized() {
        assert_eq!(
            sanitize_original_name("../../etc/passwd", Format::Mp4),
            "passwd"
        );
        assert_eq!(
            sanitize_original_name("<script>alert(1)</script>.mp4", Format::Mp4),
            "script.mp4"
        );
        assert_eq!(sanitize_original_name("", Format::Webm), "recording.webm");
        assert!(sanitize_original_name(&"a".repeat(500), Format::Mp4).len() <= 128);
    }

    #[test]
    fn stored_path_rejects_traversal() {
        let dir = FsPath::new("/data/recordings");
        let id = Uuid::new_v4();
        assert!(stored_path(dir, &format!("{id}.mp4")).is_some());
        assert!(stored_path(dir, "../secret.mp4").is_none());
        assert!(stored_path(dir, &format!("{id}.html")).is_none());
        assert!(stored_path(dir, &format!("../{id}.mp4")).is_none());
        assert!(stored_path(dir, "not-a-uuid.mp4").is_none());
    }

    #[test]
    fn range_parsing() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_range("bytes=500-", 1000), Some((500, 999)));
        assert_eq!(parse_range("bytes=-100", 1000), Some((900, 999)));
        assert_eq!(parse_range("bytes=0-99999", 1000), Some((0, 999)));
        assert_eq!(parse_range("bytes=1000-", 1000), None);
        assert_eq!(parse_range("bytes=50-40", 1000), None);
        assert_eq!(parse_range("bytes=0-1,5-6", 1000), None);
        assert_eq!(parse_range("items=0-1", 1000), None);
    }

    #[test]
    fn playback_token_roundtrip_and_tamper() {
        let id = Uuid::new_v4();
        let token = sign_playback_token("secret", id, 42, 3, 2_000_000_000);
        assert_eq!(
            verify_playback_token("secret", &token, id, 1_900_000_000),
            Some((42, 3))
        );
        // 過期、換錄影、換密鑰、竄改皆拒絕
        assert_eq!(
            verify_playback_token("secret", &token, id, 2_000_000_001),
            None
        );
        assert_eq!(
            verify_playback_token("secret", &token, Uuid::new_v4(), 1_900_000_000),
            None
        );
        assert_eq!(
            verify_playback_token("other", &token, id, 1_900_000_000),
            None
        );
        let tampered = format!("{}x", token);
        assert_eq!(
            verify_playback_token("secret", &tampered, id, 1_900_000_000),
            None
        );
    }

    #[test]
    fn settings_validation() {
        assert!(validate_settings(&RecordingSettings::default()).is_ok());
        let bad = RecordingSettings {
            quota_bytes: DEFAULT_MAX_FILE_BYTES - 1,
            ..Default::default()
        };
        assert!(validate_settings(&bad).is_err());
        let bad = RecordingSettings {
            retention_days: -1,
            ..Default::default()
        };
        assert!(validate_settings(&bad).is_err());
    }
}
