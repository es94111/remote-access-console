//! 管理端點 — 用戶端配置字串（config string）與 hbbs 公開金鑰。
//!
//! 對應官方 RustDesk Server Pro Web 控制台提供的「配置字串」：用戶端可透過
//! 「設定 → 網路 → 匯入伺服器配置」（剪貼簿）或命令列 `rustdesk.exe --config <配置字串>`
//! 套用伺服器連線設定，不必手動填寫 ID 伺服器 / Relay / API / Key。
//!
//! 配置字串格式與官方用戶端 `ServerConfig.encode()`（flutter/lib/common.dart）一致：
//! `reverse(URL_SAFE_NO_PAD(base64url(JSON{host,relay,api,key})))`。
//! 用戶端 `decode()` 與 `--config`（src/custom_server.rs `get_custom_server_from_string`）
//! 皆可解析此格式（未簽章 JSON 直接可用）。

use std::future::Future;
use std::io::{Cursor, Write};
use std::pin::Pin;
use std::time::Duration;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::routes::admin_settings::set_setting;
use crate::routes::client::{build_client_config, hbbs_public_key};

/// 下載時固定的官方 Windows x64 MSI。封裝會核對 SHA-256，避免將 GitHub 的錯誤頁或
/// 被替換的檔案交付給使用者。升級 RustDesk 時必須一併更新四個常數。
const RUSTDESK_WINDOWS_X64_MSI_VERSION: &str = "1.4.9";
const RUSTDESK_WINDOWS_X64_MSI_FILENAME: &str = "rustdesk-1.4.9-x86_64.msi";
const RUSTDESK_WINDOWS_X64_MSI_URL: &str =
    "https://github.com/rustdesk/rustdesk/releases/download/1.4.9/rustdesk-1.4.9-x86_64.msi";
const RUSTDESK_WINDOWS_X64_MSI_SHA256: &str =
    "c87d2f4cef2a5acd6003b6507dcfbf5d5168a256db082cd90b54d35193224aaa";
const MAX_WINDOWS_INSTALLER_BYTES: usize = 128 * 1024 * 1024;

/// 配置字串編碼：反轉的 URL_SAFE_NO_PAD base64url(JSON{host,relay,api,key})。
/// 與官方用戶端 `ServerConfig.encode()` 一致；欄位序 host,relay,api,key。
pub fn encode_config_string(host: &str, relay: &str, api: &str, key: &str) -> String {
    let config = json!({
        "host": host,
        "relay": relay,
        "api": api,
        "key": key,
    });
    use base64::Engine;
    let encoded =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(config.to_string().as_bytes());
    encoded.chars().rev().collect()
}

/// 自訂用戶端部署封裝的輸入。這個封裝可套用到官方公開版 RustDesk；
/// 不會重新編譯、重簽或修改 RustDesk 的二進位檔。
#[derive(Debug, Deserialize)]
pub struct ClientBundleReq {
    /// 封裝顯示名稱（選填，空白時沿用品牌設定）。
    #[serde(default)]
    pub app_name: String,
    /// ID / rendezvous server（hbbs）。
    #[serde(default)]
    pub id_server: String,
    /// Relay server（hbbr）。
    #[serde(default)]
    pub relay_server: String,
    /// 完整 API URL（例如 https://api.example.com）。
    #[serde(default)]
    pub api_server: String,
    /// hbbs 公開金鑰；空白時沿用目前設定。
    #[serde(default)]
    pub hbbs_key: String,
}

/// 管理端回傳的用戶端配置資訊。
#[derive(Serialize)]
pub struct ClientConfigOut {
    /// ID / rendezvous host（hbbs）
    pub id_server: String,
    /// 挑選出的中繼 host（第一台中繼或 RELAY_HOST）
    pub relay_host: String,
    /// API 伺服器位址（可使用與 ID／Relay 分離的完整 URL）
    pub api_server: String,
    /// hbbs 公開金鑰（未設定為空字串）
    pub hbbs_key: String,
    /// 配置字串（剪貼簿匯入 / `--config` 用）
    pub config_string: String,
    /// 純文字格式（`host=...,key=...,api=...,relay=...`，`--config` 亦接受）
    pub config_plain: String,
    /// config.json 內容（放置於用戶端設定目錄用）
    pub config_json: Value,
}

/// GET /api/admin/settings/client-config — 讀取用戶端配置資訊。
pub async fn get_client_config(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<ClientConfigOut>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "client-bundle:generate",
    )
    .await?;
    let (config, relay_host) = build_client_config(&state, "", "").await?;
    let key = hbbs_public_key(&state).await;
    let id_server = config["custom-rendezvous-server"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let api_server = config["api-server"].as_str().unwrap_or("").to_string();
    let config_string = encode_config_string(&id_server, &relay_host, &api_server, &key);
    let config_plain = format!("host={id_server},key={key},api={api_server},relay={relay_host}");
    Ok(Json(ClientConfigOut {
        id_server,
        relay_host,
        api_server,
        hbbs_key: key,
        config_string,
        config_plain,
        config_json: config,
    }))
}

/// POST /api/admin/settings/client-bundle — 產生可套用到官方 RustDesk 的部署封裝。
///
/// 回傳 tar.gz，內含 config.json、配置字串與 Windows/macOS/Linux 套用指令。
/// 設定內容不會寫入資料庫，管理員可安全地為不同環境產生個別封裝。
pub async fn generate_client_bundle(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<ClientBundleReq>,
) -> Result<Response, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "client-bundle:generate",
    )
    .await?;
    if has_manual_connection_value(&body) {
        super::admin_settings::require_admin(&user)?;
    }
    let resolved = resolve_client_bundle(&state, &body).await?;
    let package = build_client_bundle(
        &resolved.app_name,
        &resolved.config,
        &resolved.config_string,
    )
    .map_err(|e| ApiError::internal(format!("產生用戶端部署封裝失敗: {e}")))?;
    let filename = format!(
        "{}-rustdesk-deployment.tar.gz",
        package_slug(&resolved.app_name)
    );

    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_client_bundle",
        &format!(
            "產生用戶端部署封裝摘要：{}",
            bundle_audit_summary(&resolved, &body)
        ),
    )
    .await;

    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/gzip".to_string(),
            ),
            (
                axum::http::header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
        ],
        package,
    )
        .into_response())
}

/// POST /api/admin/settings/client-installer/windows — 產生可直接交付的 Windows 安裝包。
///
/// ZIP 內含未改寫的官方 RustDesk MSI，以及會提升權限並在安裝後套用伺服器設定的
/// 啟動器。這不是重新簽署的自訂 MSI，因此官方 MSI 的簽章仍可由 Windows 驗證。
pub async fn generate_windows_installer_bundle(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<ClientBundleReq>,
) -> Result<Response, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "client-bundle:generate",
    )
    .await?;
    if has_manual_connection_value(&body) {
        super::admin_settings::require_admin(&user)?;
    }
    let resolved = resolve_client_bundle(&state, &body).await?;
    let installer = state.windows_installer_provider.download().await?;
    let package = build_windows_installer_bundle(
        &resolved.app_name,
        &resolved.config,
        &resolved.config_string,
        &installer,
    )
    .map_err(|e| ApiError::internal(format!("產生 Windows 安裝包失敗: {e}")))?;
    let filename = format!(
        "{}-rustdesk-windows-installer.zip",
        package_slug(&resolved.app_name)
    );

    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_client_windows_installer",
        &format!(
            "產生 Windows 一鍵安裝包（RustDesk {} x64），摘要：{}",
            installer.version,
            bundle_audit_summary(&resolved, &body)
        ),
    )
    .await;

    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/zip".to_string(),
            ),
            (
                axum::http::header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
        ],
        package,
    )
        .into_response())
}

struct ResolvedClientBundle {
    app_name: String,
    config: Value,
    config_string: String,
}

/// 紀錄產製目標與覆寫欄位；只保留主機與埠，不記 key、URL 路徑、查詢參數或帳密。
fn bundle_audit_summary(resolved: &ResolvedClientBundle, body: &ClientBundleReq) -> String {
    let api_server = resolved.config["api-server"].as_str().unwrap_or_default();
    let api_host = reqwest::Url::parse(api_server)
        .ok()
        .and_then(|url| {
            let host = url.host_str()?.to_string();
            Some(match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host,
            })
        })
        .unwrap_or_else(|| "<invalid>".to_string());
    let target_addresses = |value: &str| {
        value
            .split(',')
            .filter_map(|address| {
                let url = reqwest::Url::parse(&format!("tcp://{}", address.trim())).ok()?;
                let host = url.host_str()?;
                Some(match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_string(),
                })
            })
            .collect::<Vec<_>>()
    };
    json!({
        "app_name": resolved.app_name,
        "target": {
            "id_servers": target_addresses(resolved.config["custom-rendezvous-server"].as_str().unwrap_or_default()),
            "relay_servers": target_addresses(resolved.config["relay-server"].as_str().unwrap_or_default()),
            "api_host": api_host,
        },
        "overrides": {
            "id_server": !body.id_server.trim().is_empty(),
            "relay_server": !body.relay_server.trim().is_empty(),
            "api_server": !body.api_server.trim().is_empty(),
            "hbbs_key": !body.hbbs_key.trim().is_empty(),
        },
    })
    .to_string()
}

async fn resolve_client_bundle(
    state: &AppState,
    body: &ClientBundleReq,
) -> Result<ResolvedClientBundle, ApiError> {
    // 先讀取已儲存的預設值；若尚未設定中繼，仍允許管理員在本次請求完整填入。
    let defaults = match build_client_config(state, "", "").await {
        Ok((config, _)) => Some(config),
        // 自動模式應保留原始原因（例如尚未設定中繼），而不是回覆較籠統的欄位錯誤。
        Err(error) if !has_manual_connection_value(body) => return Err(error),
        // 管理員正在手動覆寫時，允許用請求內提供的值完成封裝。
        Err(_) => None,
    };
    let default_value = |key: &str| {
        defaults
            .as_ref()
            .and_then(|config| config[key].as_str())
            .unwrap_or("")
    };

    let id_server = required_text(
        "ID 伺服器",
        choose_value(&body.id_server, default_value("custom-rendezvous-server")),
        255,
    )?;
    let relay_server = required_text(
        "Relay 伺服器",
        choose_value(&body.relay_server, default_value("relay-server")),
        255,
    )?;
    let api_server = choose_value(&body.api_server, default_value("api-server"));
    let api_server = if api_server.is_empty() {
        crate::routes::client::default_api_server(&id_server)
    } else {
        validate_api_server(api_server)?
    };
    let hbbs_key = optional_text(
        "hbbs 公開金鑰",
        choose_value(&body.hbbs_key, default_value("key")),
        4096,
    )?;
    let branding_name = super::admin_branding::app_name(&state.pool).await;
    let app_name = optional_text(
        "用戶端顯示名稱",
        choose_value(&body.app_name, &branding_name),
        80,
    )?;

    let mut config = json!({
        "custom-rendezvous-server": id_server,
        "relay-server": relay_server,
        "api-server": api_server,
        "key": hbbs_key,
        "no-pin": false,
    });
    if !app_name.is_empty() && app_name != "RustDesk Server" {
        config["custom-app-name"] = json!(app_name.clone());
    }
    let config_string = encode_config_string(
        config["custom-rendezvous-server"]
            .as_str()
            .unwrap_or_default(),
        config["relay-server"].as_str().unwrap_or_default(),
        config["api-server"].as_str().unwrap_or_default(),
        config["key"].as_str().unwrap_or_default(),
    );

    Ok(ResolvedClientBundle {
        app_name,
        config,
        config_string,
    })
}

fn has_manual_connection_value(body: &ClientBundleReq) -> bool {
    [
        &body.id_server,
        &body.relay_server,
        &body.api_server,
        &body.hbbs_key,
    ]
    .into_iter()
    .any(|value| !value.trim().is_empty())
}

fn choose_value<'a>(requested: &'a str, fallback: &'a str) -> &'a str {
    if requested.trim().is_empty() {
        fallback.trim()
    } else {
        requested.trim()
    }
}

fn required_text(label: &str, value: &str, max_len: usize) -> Result<String, ApiError> {
    let value = optional_text(label, value, max_len)?;
    if value.is_empty() {
        return Err(ApiError::bad_request(format!("{label} 不能為空")));
    }
    if value.chars().any(char::is_whitespace) {
        return Err(ApiError::bad_request(format!("{label} 不能包含空白字元")));
    }
    Ok(value)
}

fn optional_text(label: &str, value: &str, max_len: usize) -> Result<String, ApiError> {
    let value = value.trim();
    if value.len() > max_len {
        return Err(ApiError::bad_request(format!(
            "{label} 最多 {max_len} 個位元組"
        )));
    }
    if value.chars().any(char::is_control) {
        return Err(ApiError::bad_request(format!("{label} 不能包含控制字元")));
    }
    Ok(value.to_string())
}

fn validate_api_server(value: &str) -> Result<String, ApiError> {
    let value = optional_text("API 伺服器", value, 512)?;
    if !(value.starts_with("http://") || value.starts_with("https://")) {
        return Err(ApiError::bad_request(
            "API 伺服器需使用完整 http:// 或 https:// 網址",
        ));
    }
    Ok(value)
}

fn package_slug(app_name: &str) -> String {
    let slug = app_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else if c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>();
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "rustdesk".to_string()
    } else {
        slug.chars().take(48).collect()
    }
}

pub struct OfficialWindowsInstaller {
    pub version: &'static str,
    pub filename: &'static str,
    pub source_url: &'static str,
    pub sha256: &'static str,
    pub bytes: Vec<u8>,
}

/// 取得已固定版本並完成摘要驗證的官方 MSI。
pub trait WindowsInstallerProvider: Send + Sync {
    fn download<'a>(
        &'a self,
    ) -> Pin<Box<dyn Future<Output = Result<OfficialWindowsInstaller, ApiError>> + Send + 'a>>;
}

/// 正式環境只從釘選的 GitHub Release 下載並驗證 Windows MSI。
#[derive(Default)]
pub struct NetworkWindowsInstallerProvider;

impl WindowsInstallerProvider for NetworkWindowsInstallerProvider {
    fn download<'a>(
        &'a self,
    ) -> Pin<Box<dyn Future<Output = Result<OfficialWindowsInstaller, ApiError>> + Send + 'a>> {
        Box::pin(download_official_windows_installer())
    }
}

/// 下載官方發行檔並比對釘選的 SHA-256。使用者輸入完全不參與 URL，因此這不是 proxy
/// 或任意 URL 下載端點；若 GitHub 無法提供預期檔案，寧可拒絕產生封裝。
async fn download_official_windows_installer() -> Result<OfficialWindowsInstaller, ApiError> {
    let url = reqwest::Url::parse(RUSTDESK_WINDOWS_X64_MSI_URL).map_err(|error| {
        tracing::error!(error = %error, "invalid pinned RustDesk Windows installer URL");
        ApiError::internal("Windows 安裝包來源設定無效")
    })?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.path()
            != format!(
                "/rustdesk/rustdesk/releases/download/{RUSTDESK_WINDOWS_X64_MSI_VERSION}/{RUSTDESK_WINDOWS_X64_MSI_FILENAME}"
            )
    {
        tracing::error!("untrusted pinned RustDesk Windows installer URL");
        return Err(ApiError::internal("Windows 安裝包來源設定不受信任"));
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::limited(5))
        .user_agent(concat!("rustdesk-server/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| {
            tracing::error!(error = %error, "failed to build RustDesk installer HTTP client");
            ApiError::internal("無法建立 Windows 安裝包下載連線")
        })?;
    let mut response = client.get(url).send().await.map_err(|error| {
        tracing::warn!(error = %error, "failed to download pinned RustDesk Windows installer");
        ApiError::bad_gateway("無法從 RustDesk 官方取得 Windows 安裝程式，請稍後再試")
    })?;
    if !response.status().is_success() {
        tracing::warn!(status = %response.status(), "RustDesk Windows installer download failed");
        return Err(ApiError::bad_gateway(
            "RustDesk 官方 Windows 安裝程式暫時無法下載，請稍後再試",
        ));
    }
    if response.content_length().unwrap_or(0) > MAX_WINDOWS_INSTALLER_BYTES as u64 {
        tracing::warn!(
            content_length = response.content_length(),
            "RustDesk Windows installer exceeds the configured download limit"
        );
        return Err(ApiError::bad_gateway(
            "RustDesk 官方安裝程式大小超出允許範圍",
        ));
    }

    let capacity = response
        .content_length()
        .unwrap_or(0)
        .min(MAX_WINDOWS_INSTALLER_BYTES as u64) as usize;
    let mut bytes = Vec::with_capacity(capacity);
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        tracing::warn!(error = %error, "failed while downloading RustDesk Windows installer");
        ApiError::bad_gateway("下載 RustDesk 官方 Windows 安裝程式時中斷，請稍後再試")
    })? {
        if bytes.len().saturating_add(chunk.len()) > MAX_WINDOWS_INSTALLER_BYTES {
            tracing::warn!("RustDesk Windows installer exceeded the configured download limit");
            return Err(ApiError::bad_gateway(
                "RustDesk 官方安裝程式大小超出允許範圍",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }

    let actual_sha256 = data_encoding::HEXLOWER.encode(&Sha256::digest(&bytes));
    if !actual_sha256.eq_ignore_ascii_case(RUSTDESK_WINDOWS_X64_MSI_SHA256) {
        tracing::error!(
            expected_sha256 = RUSTDESK_WINDOWS_X64_MSI_SHA256,
            actual_sha256,
            "downloaded RustDesk Windows installer digest does not match"
        );
        return Err(ApiError::bad_gateway(
            "RustDesk 官方 Windows 安裝程式完整性驗證失敗，請稍後再試",
        ));
    }

    Ok(OfficialWindowsInstaller {
        version: RUSTDESK_WINDOWS_X64_MSI_VERSION,
        filename: RUSTDESK_WINDOWS_X64_MSI_FILENAME,
        source_url: RUSTDESK_WINDOWS_X64_MSI_URL,
        sha256: RUSTDESK_WINDOWS_X64_MSI_SHA256,
        bytes,
    })
}

fn build_windows_installer_bundle(
    app_name: &str,
    config: &Value,
    config_string: &str,
    installer: &OfficialWindowsInstaller,
) -> anyhow::Result<Vec<u8>> {
    let config_json = serde_json::to_vec_pretty(config)?;
    let manifest = serde_json::to_vec_pretty(&json!({
        "format": 1,
        "generated_at": crate::datetime::utc_rfc3339(),
        "app_name": app_name,
        "platform": "windows",
        "architecture": "x86_64",
        "official_installer": {
            "file_name": installer.filename,
            "version": installer.version,
            "source_url": installer.source_url,
            "sha256": installer.sha256,
        },
        "files": [
            "Install-RustDesk.cmd",
            "Install-RustDesk.ps1",
            installer.filename,
            "server-config.txt",
            "config.json",
            "README.txt"
        ]
    }))?;
    let installer_script = windows_bootstrap_install_script(installer);
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    append_windows_zip_file(
        &mut archive,
        "Install-RustDesk.cmd",
        windows_bootstrap_cmd().as_bytes(),
    )?;
    append_windows_zip_file(
        &mut archive,
        "Install-RustDesk.ps1",
        installer_script.as_bytes(),
    )?;
    append_windows_zip_file(&mut archive, installer.filename, &installer.bytes)?;
    append_windows_zip_file(
        &mut archive,
        "server-config.txt",
        format!("{config_string}\n").as_bytes(),
    )?;
    append_windows_zip_file(&mut archive, "config.json", &config_json)?;
    append_windows_zip_file(
        &mut archive,
        "README.txt",
        windows_installer_readme(app_name, installer).as_bytes(),
    )?;
    append_windows_zip_file(&mut archive, "manifest.json", &manifest)?;
    let output = archive.finish()?;
    Ok(output.into_inner())
}

fn append_windows_zip_file<W: Write + std::io::Seek>(
    archive: &mut ZipWriter<W>,
    path: &str,
    data: &[u8],
) -> anyhow::Result<()> {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    archive.start_file(path, options)?;
    archive.write_all(data)?;
    Ok(())
}

fn windows_bootstrap_cmd() -> &'static str {
    "@echo off\r\nsetlocal\r\npowershell.exe -NoProfile -ExecutionPolicy Bypass -File \"%~dp0Install-RustDesk.ps1\"\r\nset \"exit_code=%ERRORLEVEL%\"\r\nif not \"%exit_code%\"==\"0\" (\r\n  echo.\r\n  echo RustDesk installation did not complete. See the message above.\r\n  pause\r\n)\r\nexit /b %exit_code%\r\n"
}

fn windows_bootstrap_install_script(installer: &OfficialWindowsInstaller) -> String {
    r#"# Requires PowerShell 5.1 or later.
[CmdletBinding()]
param([switch]$Elevated)

$ErrorActionPreference = 'Stop'

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
  $escapedScriptPath = $PSCommandPath.Replace('"', '""')
  $arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$escapedScriptPath`" -Elevated"
  $process = Start-Process -FilePath 'powershell.exe' -Verb RunAs -ArgumentList $arguments -Wait -PassThru
  exit $process.ExitCode
}

function Find-RustDeskExe {
  $candidates = @((Join-Path $env:ProgramFiles 'RustDesk\RustDesk.exe'))
  if (${env:ProgramFiles(x86)}) {
    $candidates += Join-Path ${env:ProgramFiles(x86)} 'RustDesk\RustDesk.exe'
  }
  foreach ($candidate in $candidates) {
    if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) { return $candidate }
  }
  foreach ($root in @(
    'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'
  )) {
    $entry = Get-ItemProperty -Path $root -ErrorAction SilentlyContinue |
      Where-Object { $_.DisplayName -like 'RustDesk*' -and $_.InstallLocation } |
      Select-Object -First 1
    if ($entry) {
      $candidate = Join-Path $entry.InstallLocation 'RustDesk.exe'
      if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
    }
  }
  return $null
}

$installerPath = Join-Path $PSScriptRoot '__INSTALLER_FILENAME__'
$expectedInstallerSha256 = '__INSTALLER_SHA256__'
$serverConfigPath = Join-Path $PSScriptRoot 'server-config.txt'

if (-not (Test-Path -LiteralPath $installerPath -PathType Leaf)) {
  throw "Missing bundled installer: $installerPath"
}
$actualInstallerSha256 = (Get-FileHash -LiteralPath $installerPath -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actualInstallerSha256 -ne $expectedInstallerSha256) {
  throw 'The bundled RustDesk installer failed its SHA-256 integrity check.'
}
$signature = Get-AuthenticodeSignature -LiteralPath $installerPath
if ($signature.Status -ne 'Valid') {
  throw "The bundled RustDesk installer does not have a valid Authenticode signature: $($signature.Status)"
}

$rustDeskPath = Find-RustDeskExe
if (-not $rustDeskPath) {
  $install = Start-Process -FilePath 'msiexec.exe' -ArgumentList @('/i', "`"$installerPath`"", '/qn', '/norestart') -Wait -PassThru
  if ($install.ExitCode -notin @(0, 3010)) {
    throw "RustDesk MSI installation failed with exit code $($install.ExitCode)."
  }
  $deadline = (Get-Date).AddSeconds(60)
  do {
    Start-Sleep -Seconds 2
    $rustDeskPath = Find-RustDeskExe
  } while (-not $rustDeskPath -and (Get-Date) -lt $deadline)
}
if (-not $rustDeskPath) {
  throw 'RustDesk.exe was not found after installation.'
}

$service = Get-Service -Name 'RustDesk' -ErrorAction SilentlyContinue
if (-not $service) {
  & $rustDeskPath '--install-service'
  if ($LASTEXITCODE -ne 0) { throw "RustDesk service installation failed with exit code $LASTEXITCODE." }
  $service = Get-Service -Name 'RustDesk' -ErrorAction SilentlyContinue
}
if ($service -and $service.Status -ne 'Running') {
  Start-Service -Name $service.Name
  $service.WaitForStatus('Running', [TimeSpan]::FromSeconds(30))
}

$serverConfig = (Get-Content -LiteralPath $serverConfigPath -Raw).Trim()
if ([string]::IsNullOrWhiteSpace($serverConfig)) {
  throw 'The bundled server configuration is empty.'
}
& $rustDeskPath '--config' $serverConfig
if ($LASTEXITCODE -ne 0) { throw "RustDesk configuration failed with exit code $LASTEXITCODE." }

Start-Process -FilePath $rustDeskPath
Write-Host 'RustDesk was installed and configured successfully.'
"#
    .replace("__INSTALLER_FILENAME__", installer.filename)
    .replace("__INSTALLER_SHA256__", installer.sha256)
}

fn windows_installer_readme(app_name: &str, installer: &OfficialWindowsInstaller) -> String {
    let display_name = if app_name.is_empty() {
        "RustDesk"
    } else {
        app_name
    };
    format!(
        "{display_name} RustDesk Windows 安裝包\n\n\
使用方式\n\
1. 解壓縮此 ZIP 檔。\n\
2. 雙擊 Install-RustDesk.cmd，並在 Windows 提示時允許系統管理員權限。\n\
3. 啟動器會驗證內附的官方 RustDesk {version} x64 MSI 簽章與 SHA-256，安裝後套用 ID、Relay、API 與 hbbs 公開金鑰，最後開啟 RustDesk。\n\n\
本封裝內的 {filename} 是 RustDesk 官方原始 MSI，未經重新編譯、改寫或重簽。\n\
官方來源：{source_url}\n\
SHA-256：{sha256}\n\n\
注意\n\
- 此安裝包僅適用 64 位元 Intel/AMD Windows。\n\
- 若電腦已有 RustDesk，啟動器會保留現有安裝並直接套用伺服器設定。\n\
- 不會設定固定遠端密碼、部署 Token 或任何帳密。\n\
- 請勿只雙擊 MSI；應執行 Install-RustDesk.cmd，才能在安裝後自動套用伺服器設定。\n",
        version = installer.version,
        filename = installer.filename,
        source_url = installer.source_url,
        sha256 = installer.sha256,
    )
}

fn build_client_bundle(
    app_name: &str,
    config: &Value,
    config_string: &str,
) -> anyhow::Result<Vec<u8>> {
    let config_json = serde_json::to_vec_pretty(config)?;
    let manifest = serde_json::to_vec_pretty(&json!({
        "format": 1,
        "generated_at": crate::datetime::utc_rfc3339(),
        "app_name": app_name,
        "files": [
            "config.json",
            "server-config.txt",
            "install-windows.ps1",
            "install-linux.sh",
            "install-macos.command",
            "README.txt"
        ]
    }))?;
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut archive = tar::Builder::new(encoder);
    append_bundle_file(&mut archive, "config.json", &config_json, 0o644)?;
    append_bundle_file(
        &mut archive,
        "server-config.txt",
        format!("{config_string}\n").as_bytes(),
        0o600,
    )?;
    append_bundle_file(
        &mut archive,
        "install-windows.ps1",
        windows_install_script().as_bytes(),
        0o755,
    )?;
    append_bundle_file(
        &mut archive,
        "install-linux.sh",
        linux_install_script().as_bytes(),
        0o755,
    )?;
    append_bundle_file(
        &mut archive,
        "install-macos.command",
        macos_install_script().as_bytes(),
        0o755,
    )?;
    append_bundle_file(
        &mut archive,
        "README.txt",
        bundle_readme(app_name).as_bytes(),
        0o644,
    )?;
    append_bundle_file(&mut archive, "manifest.json", &manifest, 0o644)?;
    let encoder = archive.into_inner()?;
    Ok(encoder.finish()?)
}

fn append_bundle_file<W: Write>(
    archive: &mut tar::Builder<W>,
    path: &str,
    data: &[u8],
    mode: u32,
) -> anyhow::Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(mode);
    header.set_cksum();
    archive.append_data(&mut header, path, Cursor::new(data))?;
    Ok(())
}

fn windows_install_script() -> &'static str {
    r#"# Requires PowerShell 5.1 or later.
[CmdletBinding()]
param(
  [string]$RustDeskPath = "$env:ProgramFiles\RustDesk\RustDesk.exe"
)

$ErrorActionPreference = 'Stop'
$configPath = Join-Path $PSScriptRoot 'server-config.txt'
$serverConfig = (Get-Content -LiteralPath $configPath -Raw).Trim()

if (-not (Test-Path -LiteralPath $RustDeskPath)) {
  $command = Get-Command rustdesk.exe -ErrorAction SilentlyContinue
  if ($command) { $RustDeskPath = $command.Source }
}
if (-not (Test-Path -LiteralPath $RustDeskPath)) {
  throw '找不到 RustDesk.exe。請先安裝官方 RustDesk，或以 -RustDeskPath 指定執行檔。'
}

& $RustDeskPath --config $serverConfig
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Write-Host 'RustDesk 伺服器設定已套用。'
"#
}

fn linux_install_script() -> &'static str {
    r#"#!/usr/bin/env sh
set -eu

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
server_config=$(tr -d '\r\n' < "$script_dir/server-config.txt")
rustdesk_bin=${RUSTDESK_BIN:-rustdesk}

if ! command -v "$rustdesk_bin" >/dev/null 2>&1; then
  echo "找不到 RustDesk。請先安裝官方 RustDesk，或設定 RUSTDESK_BIN。" >&2
  exit 1
fi

exec "$rustdesk_bin" --config "$server_config"
"#
}

fn macos_install_script() -> &'static str {
    r#"#!/usr/bin/env sh
set -eu

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
server_config=$(tr -d '\r\n' < "$script_dir/server-config.txt")
rustdesk_app=${RUSTDESK_APP:-/Applications/RustDesk.app}

if [ -x "$rustdesk_app/Contents/MacOS/RustDesk" ]; then
  exec "$rustdesk_app/Contents/MacOS/RustDesk" --config "$server_config"
fi

echo "找不到 RustDesk.app。請先安裝官方 RustDesk，或設定 RUSTDESK_APP。" >&2
exit 1
"#
}

fn bundle_readme(app_name: &str) -> String {
    let display_name = if app_name.is_empty() {
        "RustDesk"
    } else {
        app_name
    };
    format!(
        "{display_name} RustDesk 部署封裝\n\n\
本封裝可將伺服器設定套用到已安裝的官方 RustDesk 用戶端。它不包含 RustDesk 執行檔，\n\
也不會重新編譯、重簽或變更圖示、套件識別與官方簽章。\n\n\
使用方式\n\
1. 先從 RustDesk 官方發行頁安裝對應平台的 RustDesk。\n\
2. 解壓本封裝。\n\
3. Windows：以 PowerShell 執行 install-windows.ps1。\n\
   Linux：執行 sh install-linux.sh。\n\
   macOS：允許 install-macos.command 執行後雙擊，或在終端機執行 sh install-macos.command。\n\
4. 指令會使用 server-config.txt 的配置字串套用 ID、Relay、API 與公開金鑰。\n\n\
手動備援\n\
可在 RustDesk 的「設定 → 網路」解鎖後，使用 server-config.txt 匯入伺服器配置；\n\
config.json 也保留在封裝內，供受管理的部署流程使用。\n\n\
安全提醒\n\
部署前請確認 config.json 內的 ID、Relay 與 API 主機皆屬於你的環境。\n"
    )
}

/// POST /api/admin/settings/hbbs-key — 儲存 hbbs 公開金鑰。
#[derive(Deserialize)]
pub struct SetHbbsKeyReq {
    #[serde(default)]
    pub hbbs_key: String,
}

pub async fn set_hbbs_key(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<SetHbbsKeyReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    super::admin_settings::require_admin(&user)?;
    let key = body.hbbs_key.trim().to_string();
    set_setting(&state.pool, "hbbs_public_key", &key).await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_hbbs_key",
        if key.is_empty() {
            "清除 hbbs 公開金鑰"
        } else {
            "更新 hbbs 公開金鑰"
        },
    )
    .await;
    Ok(Json(json!({ "hbbs_key": key })))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Read;

    use super::*;
    use zip::ZipArchive;

    #[test]
    fn client_bundle_contains_config_and_platform_scripts() {
        let config = json!({
            "custom-rendezvous-server": "hbbs.example.com",
            "relay-server": "hbbr.example.com:21117",
            "api-server": "https://api.example.com",
            "key": "public-key",
            "custom-app-name": "Acme Remote",
            "no-pin": false,
        });
        let config_string = encode_config_string(
            "hbbs.example.com",
            "hbbr.example.com:21117",
            "https://api.example.com",
            "public-key",
        );
        let bundle = build_client_bundle("Acme Remote", &config, &config_string).unwrap();

        let decoder = flate2::read::GzDecoder::new(Cursor::new(bundle));
        let mut archive = tar::Archive::new(decoder);
        let mut files = BTreeMap::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let path = entry.path().unwrap().to_string_lossy().into_owned();
            let mut data = String::new();
            entry.read_to_string(&mut data).unwrap();
            files.insert(path, data);
        }

        let generated_config: Value =
            serde_json::from_str(files.get("config.json").unwrap()).unwrap();
        assert_eq!(
            generated_config["custom-rendezvous-server"],
            "hbbs.example.com"
        );
        assert_eq!(generated_config["relay-server"], "hbbr.example.com:21117");
        assert_eq!(generated_config["api-server"], "https://api.example.com");
        assert_eq!(
            files.get("server-config.txt").unwrap().trim(),
            config_string
        );
        assert!(files.contains_key("install-windows.ps1"));
        assert!(files.contains_key("install-linux.sh"));
        assert!(files.contains_key("install-macos.command"));
        assert!(files
            .get("README.txt")
            .unwrap()
            .contains("不包含 RustDesk 執行檔"));
    }

    #[test]
    fn package_slug_is_safe_for_download_filename() {
        assert_eq!(package_slug("Acme Remote / 台灣"), "acme-remote");
        assert_eq!(package_slug("台灣遠端"), "rustdesk");
    }

    #[test]
    fn empty_connection_fields_select_server_auto_detection() {
        let auto = ClientBundleReq {
            app_name: "Acme Remote".to_string(),
            id_server: String::new(),
            relay_server: String::new(),
            api_server: String::new(),
            hbbs_key: String::new(),
        };
        assert!(!has_manual_connection_value(&auto));

        let manual = ClientBundleReq {
            app_name: String::new(),
            id_server: "hbbs.example.com".to_string(),
            relay_server: String::new(),
            api_server: String::new(),
            hbbs_key: String::new(),
        };
        assert!(has_manual_connection_value(&manual));
    }

    #[test]
    fn windows_installer_bundle_contains_official_msi_and_safe_bootstrapper() {
        let config = json!({
            "custom-rendezvous-server": "hbbs.example.com",
            "relay-server": "hbbr.example.com:21117",
            "api-server": "https://api.example.com",
            "key": "public-key",
            "no-pin": false,
        });
        let config_string = encode_config_string(
            "hbbs.example.com",
            "hbbr.example.com:21117",
            "https://api.example.com",
            "public-key",
        );
        let installer = OfficialWindowsInstaller {
            version: "1.4.9",
            filename: "rustdesk-1.4.9-x86_64.msi",
            source_url: "https://github.com/rustdesk/rustdesk/releases/download/1.4.9/rustdesk-1.4.9-x86_64.msi",
            sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            bytes: b"official-msi-bytes".to_vec(),
        };
        let bundle =
            build_windows_installer_bundle("Acme Remote", &config, &config_string, &installer)
                .unwrap();

        let mut archive = ZipArchive::new(Cursor::new(bundle)).unwrap();
        let mut files = BTreeMap::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).unwrap();
            let mut data = Vec::new();
            entry.read_to_end(&mut data).unwrap();
            files.insert(entry.name().unwrap().to_string(), data);
        }

        assert_eq!(
            files.get(installer.filename).unwrap(),
            &installer.bytes,
            "the official installer bytes must be preserved in the ZIP"
        );
        assert_eq!(
            String::from_utf8(files.get("server-config.txt").unwrap().clone())
                .unwrap()
                .trim(),
            config_string
        );
        let script = String::from_utf8(files.get("Install-RustDesk.ps1").unwrap().clone()).unwrap();
        assert!(script.contains("msiexec.exe"));
        assert!(script.contains("'--config' $serverConfig"));
        assert!(script.contains(installer.sha256));
        assert!(!script.contains(&config_string));
        assert!(files.contains_key("Install-RustDesk.cmd"));
        assert!(files.contains_key("config.json"));
        assert!(files.contains_key("README.txt"));
        let manifest: Value = serde_json::from_slice(files.get("manifest.json").unwrap()).unwrap();
        assert_eq!(
            manifest["official_installer"]["file_name"],
            installer.filename
        );
        assert_eq!(manifest["official_installer"]["sha256"], installer.sha256);
    }
}
