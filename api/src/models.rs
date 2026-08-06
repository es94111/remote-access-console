use serde::{Deserialize, Serialize};

/// 使用者資料（資料庫列）。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct User {
    pub id: i64,
    pub guid: String,
    pub name: String,
    pub password_hash: String,
    pub email: String,
    pub display_name: String,
    pub avatar: String,
    pub note: Option<String>,
    pub is_admin: bool,
    pub status: i8,
}

/// 對外輸出的使用者（不含密碼）。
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
    pub last_online: Option<chrono::NaiveDateTime>,
    pub note: Option<String>,
    pub status: i8,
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
    pub updated_at: chrono::NaiveDateTime,
}

/// 審計日誌。
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AuditLog {
    pub id: i64,
    pub created_at: chrono::NaiveDateTime,
    pub user_id: Option<i64>,
    pub device_id: Option<i64>,
    pub kind: String,
    pub action: String,
    pub detail: Option<String>,
}
