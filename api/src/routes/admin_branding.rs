//! 管理端點 — 自訂品牌（白標）。
//! 設定存 `settings` k/v 表。公開端點 `/api/branding` 供登入頁未登入時讀取。
//! logo 以 base64 data URI 存 settings（限制 ≤ 100KB），避免新表與檔案系統。

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;
use crate::routes::admin_settings::{get_setting, set_setting};

const K_APP_NAME: &str = "branding_app_name";
const K_LOGO_DATA: &str = "branding_logo_data";
const K_PRIMARY_COLOR: &str = "branding_primary_color";
const K_LOGIN_SUBTITLE: &str = "branding_login_subtitle";

/// logo data URI 最大長度（base64，約對應 ~75KB 圖檔）。
const LOGO_MAX_BYTES: usize = 100_000;

/// 公開品牌設定（登入頁與前端啟動時讀取，無需登入）。
#[derive(Serialize)]
pub struct BrandingPublic {
    pub app_name: String,
    pub logo_url: String,
    pub primary_color: String,
    pub login_subtitle: String,
}

/// 管理端品牌設定（讀取；logo 一律以明文 data URI 回傳，供後台預覽）。
#[derive(Serialize, Deserialize)]
pub struct BrandingAdmin {
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub logo_data: String,
    #[serde(default)]
    pub primary_color: String,
    #[serde(default)]
    pub login_subtitle: String,
}

/// 寫入請求。各欄位留空則清空（logo 留空保留原值，以「上傳清空」明確處理）。
#[derive(Deserialize)]
pub struct BrandingSetReq {
    #[serde(default)]
    pub app_name: String,
    /// base64 data URI；傳空字串表示清空 logo；不傳該欄位（或傳特殊值）表示保留原值。
    /// 為簡化前端邏輯，這裡以 `keep_logo` 旗標控制：true 時保留原 logo。
    #[serde(default)]
    pub logo_data: String,
    /// true：保留原 logo 不動；false：以 logo_data 覆寫（空字串即清空）。
    #[serde(default)]
    pub keep_logo: bool,
    #[serde(default)]
    pub primary_color: String,
    #[serde(default)]
    pub login_subtitle: String,
}

/// 公開品牌設定（無需登入）。供登入頁與前端啟動時載入。
pub async fn public_branding(
    State(state): State<AppState>,
) -> Result<Json<BrandingPublic>, ApiError> {
    let app_name = get_setting(&state.pool, K_APP_NAME)
        .await
        .unwrap_or_default();
    let logo_url = get_setting(&state.pool, K_LOGO_DATA)
        .await
        .unwrap_or_default();
    let primary_color = get_setting(&state.pool, K_PRIMARY_COLOR)
        .await
        .unwrap_or_default();
    let login_subtitle = get_setting(&state.pool, K_LOGIN_SUBTITLE)
        .await
        .unwrap_or_default();
    Ok(Json(BrandingPublic {
        app_name,
        logo_url,
        primary_color,
        login_subtitle,
    }))
}

/// 讀取管理端品牌設定。
pub async fn get_branding(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<BrandingAdmin>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:view").await?;
    Ok(Json(BrandingAdmin {
        app_name: get_setting(&state.pool, K_APP_NAME)
            .await
            .unwrap_or_default(),
        logo_data: get_setting(&state.pool, K_LOGO_DATA)
            .await
            .unwrap_or_default(),
        primary_color: get_setting(&state.pool, K_PRIMARY_COLOR)
            .await
            .unwrap_or_default(),
        login_subtitle: get_setting(&state.pool, K_LOGIN_SUBTITLE)
            .await
            .unwrap_or_default(),
    }))
}

/// 寫入管理端品牌設定。
pub async fn set_branding(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<BrandingSetReq>,
) -> Result<Json<BrandingAdmin>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "settings:update").await?;
    let app_name = body.app_name.trim().chars().take(64).collect::<String>();
    set_setting(&state.pool, K_APP_NAME, &app_name).await?;
    // logo 處理：keep_logo=true 保留原值；否則以 logo_data 覆寫（含大小檢查）
    if !body.keep_logo {
        let logo = body.logo_data.trim();
        if logo.len() > LOGO_MAX_BYTES {
            return Err(ApiError::bad_request(format!(
                "logo 過大（{} bytes），請壓縮至 100KB 以下",
                logo.len()
            )));
        }
        // 僅接受 data URI（image/*）；允許空字串代表清空
        if !logo.is_empty() && !logo.starts_with("data:image/") {
            return Err(ApiError::bad_request("logo 必須為圖片 data URI"));
        }
        set_setting(&state.pool, K_LOGO_DATA, logo).await?;
    }
    let primary_color = body
        .primary_color
        .trim()
        .chars()
        .take(32)
        .collect::<String>();
    set_setting(&state.pool, K_PRIMARY_COLOR, &primary_color).await?;
    let login_subtitle = body
        .login_subtitle
        .trim()
        .chars()
        .take(200)
        .collect::<String>();
    set_setting(&state.pool, K_LOGIN_SUBTITLE, &login_subtitle).await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "settings_branding",
        &format!("更新自訂品牌（app_name={app_name}）"),
    )
    .await;
    Ok(Json(BrandingAdmin {
        app_name,
        logo_data: get_setting(&state.pool, K_LOGO_DATA)
            .await
            .unwrap_or_default(),
        primary_color,
        login_subtitle,
    }))
}

/// 取得品牌應用名稱（供寄信標題等使用）。缺省回 "RustDesk Server"。
pub async fn app_name(pool: &sqlx::MySqlPool) -> String {
    let n = get_setting(pool, K_APP_NAME).await.unwrap_or_default();
    if n.trim().is_empty() {
        "RustDesk Server".to_string()
    } else {
        n
    }
}

pub(crate) async fn logo_data(pool: &sqlx::MySqlPool) -> String {
    get_setting(pool, K_LOGO_DATA).await.unwrap_or_default()
}
