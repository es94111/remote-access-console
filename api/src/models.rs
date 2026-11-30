use crate::datetime::DatabaseDateTime;
use serde::{Deserialize, Serialize};

/// 使用者資料（資料庫列）。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct User {
    pub id: i64,
    pub guid: String,
    pub name: String,
    pub ldap_user_name: String,
    pub password_hash: String,
    pub email: String,
    pub display_name: String,
    pub avatar: String,
    pub note: Option<String>,
    pub is_admin: bool,
    pub status: i8,
    pub tfa_secret: String,
    pub tfa_enabled: bool,
    pub email_verified: bool,
    pub role_id: Option<i64>,
    pub group_id: Option<i64>,
    pub token_version: i32,
    pub ip_whitelist: Option<String>,
    pub timezone: String,
    pub email_2fa_enabled: bool,
}

/// 對外輸出的使用者（不含密碼、不含 2FA 機密）。
#[derive(Debug, Serialize)]
pub struct UserOut {
    pub guid: String,
    pub name: String,
    pub display_name: String,
    pub avatar: String,
    pub email: String,
    pub note: Option<String>,
    pub is_admin: bool,
    pub status: i8,
    pub tfa_enabled: bool,
    /// 2FA 是否已過期（已啟用但密鑰超過 180 天未更新）
    pub tfa_expired: bool,
    pub email_verified: bool,
    pub group_id: Option<i64>,
    pub group_name: Option<String>,
    pub role_id: Option<i64>,
    pub token_version: i32,
    pub ip_whitelist: Option<String>,
    /// Web 主控台顯示日期時間的時區（IANA 名稱）；空字串 = 未設定，前端以瀏覽器預設時區顯示。
    pub timezone: String,
    /// 主控台 Email 登入驗證（2FA）。TOTP 啟用後此設定不作用。
    pub email_2fa_enabled: bool,
}

impl From<User> for UserOut {
    fn from(u: User) -> Self {
        Self {
            guid: u.guid,
            name: u.name,
            display_name: u.display_name,
            avatar: u.avatar,
            email: u.email,
            note: u.note,
            is_admin: u.is_admin,
            status: u.status,
            tfa_enabled: u.tfa_enabled,
            // 此建構器不帶 tfa_enabled_at，無法判斷過期；由 list_users 查詢時計算。
            tfa_expired: false,
            email_verified: u.email_verified,
            group_id: u.group_id,
            group_name: None,
            role_id: u.role_id,
            token_version: u.token_version,
            ip_whitelist: u.ip_whitelist,
            timezone: u.timezone,
            email_2fa_enabled: u.email_2fa_enabled,
        }
    }
}

/// 設備資料。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Device {
    pub id: i64,
    pub guid: String,
    pub name: String,
    pub owner_user_id: Option<i64>,
    pub os: String,
    pub platform: String,
    pub last_online: Option<DatabaseDateTime>,
    pub note: Option<String>,
    pub status: i8,
    pub device_group_id: Option<i64>,
    pub device_username: String,
}

/// 通訊錄（address book）資料列。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AddressBook {
    pub id: i64,
    pub guid: String,
    pub name: String,
    pub owner_user_id: Option<i64>,
    pub is_shared: bool,
}

/// 通訊錄內容（peers 表一列，data 為 JSON 字串）。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct PeerRow {
    pub id: i64,
    pub ab_id: i64,
    pub data: String,
    pub updated_at: DatabaseDateTime,
}

/// 審計日誌。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AuditLog {
    pub id: i64,
    pub created_at: DatabaseDateTime,
    pub user_id: Option<i64>,
    pub device_id: Option<i64>,
    pub kind: String,
    pub action: String,
    pub detail: Option<String>,
    pub note: Option<String>,
}

/// 共享通訊錄權限列。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AbPermission {
    pub id: i64,
    pub ab_id: i64,
    pub share_type: String, // user/group/everyone
    pub target_id: Option<i64>,
    pub perm: String, // read/write/control
}

/// 管理角色。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AdminRole {
    pub id: i64,
    pub guid: String,
    pub name: String,
    pub perms: String, // 逗號分隔權限鍵
    pub role_type: String,
    pub scope: Option<String>,
}

/// 使用者群組。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct UserGroup {
    pub id: i64,
    pub guid: String,
    pub name: String,
    pub note: Option<String>,
}

/// 設備群組。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct DeviceGroup {
    pub id: i64,
    pub guid: String,
    pub name: String,
    pub note: Option<String>,
}

/// 跨群組存取規則（from 群組可存取 to 群組）。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct GroupAccess {
    pub id: i64,
    pub from_group_id: i64,
    pub to_group_id: i64,
}

/// 2FA 備用碼。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TfaBackupCode {
    pub id: i64,
    pub user_id: i64,
    pub code_hash: String,
    pub used: bool,
}

/// 使用者邀請。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Invite {
    pub id: i64,
    pub token: String,
    pub name: String,
    pub email: String,
    pub role_id: Option<i64>,
    pub group_id: Option<i64>,
    pub is_admin: bool,
    pub expires_at: DatabaseDateTime,
    pub used: bool,
}

/// Email 驗證碼。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct EmailCode {
    pub id: i64,
    pub email: String,
    pub code_hash: String,
    pub purpose: String,
    pub expires_at: DatabaseDateTime,
    pub used: bool,
}
