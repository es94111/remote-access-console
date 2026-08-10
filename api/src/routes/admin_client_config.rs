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

use std::io::{Cursor, Write};

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::routes::admin_settings::set_setting;
use crate::routes::client::{build_client_config, hbbs_public_key};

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
    /// 顯示在 RustDesk 用戶端的名稱（選填，空白時沿用品牌設定）。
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
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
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
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;

    // 先讀取已儲存的預設值；若尚未設定中繼，仍允許管理員在本次請求完整填入。
    let defaults = build_client_config(&state, "", "")
        .await
        .ok()
        .map(|(config, _)| config);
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
        config["custom-app-name"] = json!(app_name);
    }
    let config_string = encode_config_string(
        config["custom-rendezvous-server"]
            .as_str()
            .unwrap_or_default(),
        config["relay-server"].as_str().unwrap_or_default(),
        config["api-server"].as_str().unwrap_or_default(),
        config["key"].as_str().unwrap_or_default(),
    );
    let package = build_client_bundle(&app_name, &config, &config_string)
        .map_err(|e| ApiError::internal(format!("產生用戶端部署封裝失敗: {e}")))?;
    let filename = format!("{}-rustdesk-deployment.tar.gz", package_slug(&app_name));

    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_client_bundle",
        &format!(
            "產生用戶端部署封裝（{}）",
            if app_name.is_empty() {
                "預設名稱"
            } else {
                &app_name
            }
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

fn build_client_bundle(
    app_name: &str,
    config: &Value,
    config_string: &str,
) -> anyhow::Result<Vec<u8>> {
    let config_json = serde_json::to_vec_pretty(config)?;
    let manifest = serde_json::to_vec_pretty(&json!({
        "format": 1,
        "generated_at": chrono::Utc::now().to_rfc3339(),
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
}
