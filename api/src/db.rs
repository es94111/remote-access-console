use sqlx::mysql::MySqlPoolOptions;
use sqlx::{MySqlPool, Row};
use std::time::Duration;

use crate::config::Config;

/// 建立 MySQL 連線池並執行遷移與種子資料。
pub async fn init_pool(cfg: &Config) -> anyhow::Result<MySqlPool> {
    let pool = MySqlPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(10))
        .connect(&cfg.database_url)
        .await?;

    // 執行內建 SQL 遷移（建表）
    run_migrations(&pool, cfg.build_retention_days).await?;

    // 確保初始管理員存在
    ensure_admin(&pool, cfg).await?;

    Ok(pool)
}

/// 公開的種子管理員（供測試在清空資料表後重新建立）。
pub async fn seed_admin(pool: &MySqlPool, cfg: &Config) -> anyhow::Result<()> {
    ensure_admin(pool, cfg).await
}

pub(crate) async fn run_migrations(
    pool: &MySqlPool,
    build_retention_days: i64,
) -> anyhow::Result<()> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS users (
            id INT AUTO_INCREMENT PRIMARY KEY,
            guid VARCHAR(36) NOT NULL UNIQUE,
            name VARCHAR(128) NOT NULL UNIQUE,
            password_hash VARCHAR(255) NOT NULL,
            email VARCHAR(255) NOT NULL DEFAULT '',
            display_name VARCHAR(128) NOT NULL DEFAULT '',
            avatar VARCHAR(255) NOT NULL DEFAULT '',
            note TEXT,
            is_admin BOOLEAN NOT NULL DEFAULT FALSE,
            status TINYINT NOT NULL DEFAULT 1 COMMENT '0=disabled,1=normal,-1=unverified',
            tfa_secret VARCHAR(255) NOT NULL DEFAULT '',
            tfa_enabled BOOLEAN NOT NULL DEFAULT FALSE,
            email_verified BOOLEAN NOT NULL DEFAULT FALSE,
            role_id INT,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS devices (
            id INT AUTO_INCREMENT PRIMARY KEY,
            guid VARCHAR(64) NOT NULL UNIQUE,
            name VARCHAR(128) NOT NULL DEFAULT '',
            owner_user_id INT,
            os VARCHAR(64) NOT NULL DEFAULT '',
            platform VARCHAR(64) NOT NULL DEFAULT '',
            last_online DATETIME,
            note TEXT,
            status TINYINT NOT NULL DEFAULT 1 COMMENT '0=disabled,1=normal',
            device_username VARCHAR(128) NOT NULL DEFAULT '',
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (owner_user_id) REFERENCES users(id) ON DELETE SET NULL
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    ensure_column(
        pool,
        "devices",
        "device_uuid",
        "ADD COLUMN device_uuid VARCHAR(128)",
    )
    .await?;
    ensure_column(
        pool,
        "devices",
        "uuid_bound_at",
        "ADD COLUMN uuid_bound_at DATETIME",
    )
    .await?;
    ensure_index(
        pool,
        "devices",
        "idx_devices_device_uuid",
        "ADD INDEX idx_devices_device_uuid (device_uuid)",
    )
    .await?;
    sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS device_sightings (
        id BIGINT AUTO_INCREMENT PRIMARY KEY,
        guid VARCHAR(64) NOT NULL,
        reporter_ip VARCHAR(45) NOT NULL DEFAULT '',
        name VARCHAR(128) NOT NULL DEFAULT '',
        os VARCHAR(64) NOT NULL DEFAULT '',
        platform VARCHAR(64) NOT NULL DEFAULT '',
        first_seen DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
        last_seen DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
        count BIGINT UNSIGNED NOT NULL DEFAULT 1,
        UNIQUE KEY uq_device_sightings_guid_ip (guid, reporter_ip),
        INDEX idx_device_sightings_last_seen (last_seen),
        INDEX idx_device_sightings_reporter_last_seen (reporter_ip, last_seen)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4"#,
    )
    .execute(pool)
    .await?;
    ensure_index(
        pool,
        "device_sightings",
        "idx_device_sightings_reporter_last_seen",
        "ADD INDEX idx_device_sightings_reporter_last_seen (reporter_ip, last_seen)",
    )
    .await?;

    // A single locked row serializes only new-key admission checks. Existing
    // (guid, reporter_ip) aggregates stay on the unlocked fast path.
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS device_sighting_admission_guard (id TINYINT PRIMARY KEY)
         ENGINE=InnoDB",
    )
    .execute(pool)
    .await?;
    sqlx::query("INSERT IGNORE INTO device_sighting_admission_guard (id) VALUES (1)")
        .execute(pool)
        .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS address_books (
            id INT AUTO_INCREMENT PRIMARY KEY,
            guid VARCHAR(36) NOT NULL UNIQUE,
            name VARCHAR(128) NOT NULL DEFAULT 'personal',
            owner_user_id INT,
            note TEXT,
            is_shared BOOLEAN NOT NULL DEFAULT FALSE,
            is_named_shared BOOLEAN NOT NULL DEFAULT FALSE,
            password VARCHAR(255) NOT NULL DEFAULT '',
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (owner_user_id) REFERENCES users(id) ON DELETE CASCADE
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    ensure_column(
        pool,
        "address_books",
        "is_named_shared",
        "ADD COLUMN is_named_shared BOOLEAN NOT NULL DEFAULT FALSE",
    )
    .await?;

    // peers 存通訊錄內容。data 以 JSON 字串儲存（對應用戶端 ab 的雙重編碼結構）
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS peers (
            id INT AUTO_INCREMENT PRIMARY KEY,
            ab_id INT NOT NULL UNIQUE,
            data MEDIUMTEXT NOT NULL,
            updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
            FOREIGN KEY (ab_id) REFERENCES address_books(id) ON DELETE CASCADE
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    let peer_data_type: String = sqlx::query_scalar(
        "SELECT DATA_TYPE FROM information_schema.COLUMNS
         WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'peers' AND COLUMN_NAME = 'data'",
    )
    .fetch_one(pool)
    .await?;
    if peer_data_type == "text" {
        sqlx::query("ALTER TABLE peers MODIFY data MEDIUMTEXT NOT NULL")
            .execute(pool)
            .await?;
    }

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS audit_logs (
            id INT AUTO_INCREMENT PRIMARY KEY,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            user_id INT,
            device_id INT,
            kind VARCHAR(16) NOT NULL DEFAULT 'conn' COMMENT 'conn/file/alarm/console',
            action VARCHAR(64) NOT NULL DEFAULT '',
            detail TEXT,
            nonce VARCHAR(36),
            UNIQUE KEY uq_audit_nonce (nonce)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    for (column, ddl) in [
        ("controller_name", "ADD COLUMN controller_name VARCHAR(128)"),
        ("source_device", "ADD COLUMN source_device VARCHAR(64)"),
        ("target_device", "ADD COLUMN target_device VARCHAR(64)"),
        (
            "device_name_snapshot",
            "ADD COLUMN device_name_snapshot VARCHAR(128)",
        ),
        ("target_owner_id", "ADD COLUMN target_owner_id INT"),
        ("source_ip", "ADD COLUMN source_ip VARCHAR(45)"),
        (
            "trust_level",
            "ADD COLUMN trust_level VARCHAR(16) NOT NULL DEFAULT 'unverified'",
        ),
        ("reporter_ip", "ADD COLUMN reporter_ip VARCHAR(45)"),
        ("primary_auth", "ADD COLUMN primary_auth SMALLINT"),
        ("two_factor", "ADD COLUMN two_factor SMALLINT"),
        (
            "connection_state",
            "ADD COLUMN connection_state VARCHAR(24)",
        ),
        ("connection_ref", "ADD COLUMN connection_ref VARCHAR(64)"),
        (
            "controller_via",
            "ADD COLUMN controller_via VARCHAR(16) NOT NULL DEFAULT 'native'",
        ),
    ] {
        ensure_column(pool, "audit_logs", column, ddl).await?;
    }

    sqlx::query(
        "CREATE TABLE IF NOT EXISTS client_login_challenges (
            proof_hash CHAR(64) PRIMARY KEY,
            user_id INT NOT NULL,
            auth_version INT NOT NULL,
            device_hash CHAR(64) NOT NULL,
            method VARCHAR(16) NOT NULL,
            expires_at DATETIME NOT NULL,
            INDEX idx_client_login_challenges_expiry (expires_at),
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE TABLE IF NOT EXISTS oidc_login_flows (
            state_hash CHAR(64) PRIMARY KEY,
            poll_hash CHAR(64) UNIQUE,
            device_id VARCHAR(64),
            device_uuid VARCHAR(128),
            verifier VARCHAR(64) NOT NULL,
            nonce VARCHAR(64) NOT NULL,
            expires_at DATETIME NOT NULL,
            started BOOLEAN NOT NULL DEFAULT FALSE,
            consumed BOOLEAN NOT NULL DEFAULT FALSE,
            user_id INT,
            auth_version INT,
            INDEX idx_oidc_expiry (expires_at)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4",
    )
    .execute(pool)
    .await?;
    ensure_column(
        pool,
        "oidc_login_flows",
        "mfa_hash",
        "ADD COLUMN mfa_hash CHAR(64) UNIQUE",
    )
    .await?;
    ensure_column(
        pool,
        "oidc_login_flows",
        "mfa_kind",
        "ADD COLUMN mfa_kind VARCHAR(8)",
    )
    .await?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS oidc_accounts (
            identity_hash CHAR(64) PRIMARY KEY,
            user_id INT NOT NULL,
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4",
    )
    .execute(pool)
    .await?;

    // 共享通訊錄權限表：share_type = user/group/everyone；perm = read/write/control
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS address_book_permissions (
            id INT AUTO_INCREMENT PRIMARY KEY,
            ab_id INT NOT NULL,
            share_type VARCHAR(16) NOT NULL DEFAULT 'user' COMMENT 'user/group/everyone',
            target_id INT COMMENT 'users.id 或 groups.id，share_type=everyone 時為 NULL',
            perm VARCHAR(16) NOT NULL DEFAULT 'read' COMMENT 'read/write/control',
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (ab_id) REFERENCES address_books(id) ON DELETE CASCADE,
            UNIQUE KEY uq_ab_target (ab_id, share_type, target_id)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 管理角色表：委派部分主控台權限給非管理員
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS admin_roles (
            id INT AUTO_INCREMENT PRIMARY KEY,
            guid VARCHAR(36) NOT NULL UNIQUE,
            name VARCHAR(128) NOT NULL UNIQUE,
            perms VARCHAR(512) NOT NULL DEFAULT '' COMMENT '逗號分隔的權限鍵，如 users:list,devices:list',
            role_type VARCHAR(16) NOT NULL DEFAULT 'global' COMMENT 'global/individual/group_scoped',
            scope TEXT COMMENT 'JSON：{user_group_ids:[],device_group_ids:[],include_unassigned:bool}，僅 group_scoped 用',
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 使用者群組表
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS user_groups (
            id INT AUTO_INCREMENT PRIMARY KEY,
            guid VARCHAR(36) NOT NULL UNIQUE,
            name VARCHAR(128) NOT NULL UNIQUE,
            note TEXT,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 設備群組表
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS device_groups (
            id INT AUTO_INCREMENT PRIMARY KEY,
            guid VARCHAR(36) NOT NULL UNIQUE,
            name VARCHAR(128) NOT NULL UNIQUE,
            note TEXT,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 跨群組存取規則表：from_group 可存取 to_group
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS group_access (
            id INT AUTO_INCREMENT PRIMARY KEY,
            from_group_id INT NOT NULL,
            to_group_id INT NOT NULL,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (from_group_id) REFERENCES user_groups(id) ON DELETE CASCADE,
            FOREIGN KEY (to_group_id) REFERENCES user_groups(id) ON DELETE CASCADE,
            UNIQUE KEY uq_from_to (from_group_id, to_group_id)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 設備群組存取權限表：使用者/使用者群組可存取哪些設備群組。
    // target_type = user/group；與使用者群組跨群組存取累積（任一允許即授權）。
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS device_group_access (
            id INT AUTO_INCREMENT PRIMARY KEY,
            device_group_id INT NOT NULL,
            target_type VARCHAR(16) NOT NULL DEFAULT 'user' COMMENT 'user/group',
            target_id INT NOT NULL,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (device_group_id) REFERENCES device_groups(id) ON DELETE CASCADE,
            UNIQUE KEY uq_dga (device_group_id, target_type, target_id)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 為既有 users 表補 2FA/角色欄位（跨升級冪等）
    for (col, ddl) in [
        (
            "tfa_secret",
            "ADD COLUMN tfa_secret VARCHAR(255) NOT NULL DEFAULT ''",
        ),
        (
            "tfa_enabled",
            "ADD COLUMN tfa_enabled BOOLEAN NOT NULL DEFAULT FALSE",
        ),
        (
            "email_verified",
            "ADD COLUMN email_verified BOOLEAN NOT NULL DEFAULT FALSE",
        ),
        ("role_id", "ADD COLUMN role_id INT"),
        ("group_id", "ADD COLUMN group_id INT"),
        (
            "token_version",
            "ADD COLUMN token_version INT NOT NULL DEFAULT 0",
        ),
        ("ip_whitelist", "ADD COLUMN ip_whitelist TEXT"),
        (
            "ldap_user_name",
            "ADD COLUMN ldap_user_name VARCHAR(128) NOT NULL DEFAULT ''",
        ),
        ("tfa_enabled_at", "ADD COLUMN tfa_enabled_at DATETIME"),
        (
            "tfa_pending_secret",
            "ADD COLUMN tfa_pending_secret VARCHAR(255)",
        ),
        ("tfa_pending_until", "ADD COLUMN tfa_pending_until DATETIME"),
        (
            "timezone",
            "ADD COLUMN timezone VARCHAR(64) NOT NULL DEFAULT ''",
        ),
        (
            "email_2fa_enabled",
            "ADD COLUMN email_2fa_enabled BOOLEAN NOT NULL DEFAULT FALSE",
        ),
    ] {
        ensure_column(pool, "users", col, ddl).await?;
    }

    // TOTP 密鑰改加密儲存（enc:v1: + base64，約 120 字元）：把舊版 VARCHAR(64)
    // 拓寬為 VARCHAR(255)，否則加密密文寫不進去。
    for (col, ddl) in [
        (
            "tfa_secret",
            "MODIFY COLUMN tfa_secret VARCHAR(255) NOT NULL DEFAULT ''",
        ),
        (
            "tfa_pending_secret",
            "MODIFY COLUMN tfa_pending_secret VARCHAR(255)",
        ),
    ] {
        ensure_column_width(pool, "users", col, 255, ddl).await?;
    }

    // SAML 身分綁定表（比照 oidc_accounts）：identity = Issuer + NameID 的 SHA-256，
    // 登入時只認綁定，不再僅憑 email 認人（A-C2）。
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS saml_accounts (
            id INT AUTO_INCREMENT PRIMARY KEY,
            identity_hash CHAR(64) NOT NULL UNIQUE,
            user_id INT NOT NULL,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
            INDEX idx_saml_accounts_user (user_id)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 已使用的 SAML Assertion ID（一次性去重，防重放；A-C1）。
    // 過期列由 saml_acs 每次順手清理。
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS saml_used_assertions (
            assertion_id VARCHAR(255) NOT NULL PRIMARY KEY,
            used_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            expires_at DATETIME NOT NULL,
            INDEX idx_saml_used_assertions_expiry (expires_at)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 管理角色三型態（global/individual/group_scoped）與群組範圍。
    ensure_column(
        pool,
        "admin_roles",
        "role_type",
        "ADD COLUMN role_type VARCHAR(16) NOT NULL DEFAULT 'global'",
    )
    .await?;
    ensure_column(
        pool,
        "admin_roles",
        "scope",
        "ADD COLUMN scope TEXT COMMENT 'JSON：{user_group_ids:[],device_group_ids:[],include_unassigned:bool}'",
    )
    .await?;

    // 使用者 ↔ 管理角色多對多（官方：一使用者可多角色，權限聯集）。
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS user_admin_roles (
            user_id INT NOT NULL,
            admin_role_id INT NOT NULL,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (user_id, admin_role_id),
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
            FOREIGN KEY (admin_role_id) REFERENCES admin_roles(id) ON DELETE CASCADE
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;
    // 遷移：既有 users.role_id（單一角色）複製進 join 表，保持相容。
    sqlx::query(
        r#"INSERT IGNORE INTO user_admin_roles (user_id, admin_role_id)
           SELECT id, role_id FROM users WHERE role_id IS NOT NULL"#,
    )
    .execute(pool)
    .await?;

    // 為既有 devices 表補設備群組欄位
    ensure_column(
        pool,
        "devices",
        "device_group_id",
        "ADD COLUMN device_group_id INT",
    )
    .await?;

    // 地理位置 relay 自動選擇：記錄設備最近一次心跳來源 IP，供 config.json 產生時做 GeoIP 判定。
    ensure_column(
        pool,
        "devices",
        "last_ip",
        "ADD COLUMN last_ip VARCHAR(45) NOT NULL DEFAULT ''",
    )
    .await?;

    // 設備登入的系統使用者名稱（--assign --device_username / 後台 Devices-Edit Info）。
    ensure_column(
        pool,
        "devices",
        "device_username",
        "ADD COLUMN device_username VARCHAR(128) NOT NULL DEFAULT ''",
    )
    .await?;

    // 設備群組可綁定中繼區域標籤（ISO 國碼或自訂標籤）；空字串 = 未指派，走自動 IP 判定。
    ensure_column(
        pool,
        "device_groups",
        "relay_region",
        "ADD COLUMN relay_region VARCHAR(16) NOT NULL DEFAULT ''",
    )
    .await?;

    // 新版客戶端會在審計事件附 nonce，重試時以此去重。
    ensure_column(pool, "audit_logs", "nonce", "ADD COLUMN nonce VARCHAR(36)").await?;
    ensure_index(
        pool,
        "audit_logs",
        "uq_audit_nonce",
        "ADD UNIQUE INDEX uq_audit_nonce (nonce)",
    )
    .await?;

    // 連線備註欄（主控端可加備註，有權限者可編輯）
    ensure_column(pool, "audit_logs", "note", "ADD COLUMN note TEXT").await?;

    // 審計列 guid：用戶端以 GET /api/audit/conn/active 取得後，
    // 再以 PUT /api/audit 更新備註（上游 model.dart / dialog.dart）。
    ensure_column(pool, "audit_logs", "guid", "ADD COLUMN guid VARCHAR(36)").await?;
    ensure_index(
        pool,
        "audit_logs",
        "uq_audit_guid",
        "ADD UNIQUE INDEX uq_audit_guid (guid)",
    )
    .await?;

    // 連線 session_id（u64 隨機值，以字串存）：conn/active 與主控端備註
    // 以 (target_device, session_id) 查列，避免對 detail 做 JSON_EXTRACT
    // 全表掃描（未認證端點可觸發，屬 DoS 面）。
    ensure_column(
        pool,
        "audit_logs",
        "session_id",
        "ADD COLUMN session_id VARCHAR(20)",
    )
    .await?;
    ensure_index(
        pool,
        "audit_logs",
        "idx_audit_target_session",
        "ADD INDEX idx_audit_target_session (target_device, session_id)",
    )
    .await?;

    // API token：程式化查詢稽核日誌用
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS api_tokens (
            id INT AUTO_INCREMENT PRIMARY KEY,
            guid VARCHAR(36) NOT NULL UNIQUE,
            name VARCHAR(128) NOT NULL,
            token_hash VARCHAR(255) NOT NULL,
            created_by INT,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            last_used_at DATETIME,
            INDEX idx_api_tokens (guid)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;
    // API token 資源範圍：逗號分隔的權限鍵（與 admin_roles.perms 同詞彙）；
    // 空字串 = 舊行為，僅可唯讀查詢稽核日誌。
    ensure_column(
        pool,
        "api_tokens",
        "permissions",
        "ADD COLUMN permissions VARCHAR(500) NOT NULL DEFAULT ''",
    )
    .await?;
    // API token 到期時間（選填）；NULL = 永不過期。
    ensure_column(
        pool,
        "api_tokens",
        "expires_at",
        "ADD COLUMN expires_at DATETIME",
    )
    .await?;
    // 新格式 token（rdt_<id>_<secret>）的 SHA-256，可索引單列查詢（A-H2）。
    // 舊 token 此欄為 NULL，走有限的舊版比對路徑。
    ensure_column(
        pool,
        "api_tokens",
        "token_sha256",
        "ADD COLUMN token_sha256 CHAR(64)",
    )
    .await?;
    ensure_index(
        pool,
        "api_tokens",
        "idx_api_tokens_sha256",
        "ADD INDEX idx_api_tokens_sha256 (token_sha256)",
    )
    .await?;

    // 全域設定表（key/value）：審計輪替天數等
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS settings (
            skey VARCHAR(64) PRIMARY KEY,
            svalue TEXT NOT NULL,
            updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 2FA 備用碼：使用者鎖定時可用備用碼登入，用過即失效
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS tfa_backup_codes (
            id INT AUTO_INCREMENT PRIMARY KEY,
            user_id INT NOT NULL,
            code_hash VARCHAR(255) NOT NULL,
            used BOOLEAN NOT NULL DEFAULT FALSE,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 使用者邀請：受邀者用 token 自助註冊
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS invites (
            id INT AUTO_INCREMENT PRIMARY KEY,
            token VARCHAR(64) NOT NULL UNIQUE,
            name VARCHAR(128) NOT NULL,
            email VARCHAR(255) NOT NULL DEFAULT '',
            role_id INT,
            group_id INT,
            is_admin BOOLEAN NOT NULL DEFAULT FALSE,
            expires_at DATETIME NOT NULL,
            used BOOLEAN NOT NULL DEFAULT FALSE,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (role_id) REFERENCES admin_roles(id) ON DELETE SET NULL,
            FOREIGN KEY (group_id) REFERENCES user_groups(id) ON DELETE SET NULL
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    for (column, ddl) in [
        ("created_by_user_id", "ADD COLUMN created_by_user_id INT"),
        (
            "mail_state",
            "ADD COLUMN mail_state VARCHAR(16) NOT NULL DEFAULT 'unsent'",
        ),
        ("mail_updated_at", "ADD COLUMN mail_updated_at DATETIME"),
    ] {
        ensure_column(pool, "invites", column, ddl).await?;
    }

    // Email 驗證碼：登入驗證與通知用，單次有效
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS email_codes (
            id INT AUTO_INCREMENT PRIMARY KEY,
            email VARCHAR(255) NOT NULL,
            code_hash VARCHAR(255) NOT NULL,
            purpose VARCHAR(32) NOT NULL DEFAULT 'login' COMMENT 'login/reset/notify',
            expires_at DATETIME NOT NULL,
            used BOOLEAN NOT NULL DEFAULT FALSE,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            INDEX idx_email_codes (email, purpose)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 寄信紀錄：SMTP / Zeabur 寄出的信件，供後台查詢狀態
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS email_logs (
            id INT AUTO_INCREMENT PRIMARY KEY,
            email_id VARCHAR(64) NOT NULL DEFAULT '',
            provider VARCHAR(16) NOT NULL DEFAULT 'smtp' COMMENT 'smtp/zeabur',
            recipient VARCHAR(255) NOT NULL,
            subject VARCHAR(255) NOT NULL,
            status VARCHAR(32) NOT NULL DEFAULT 'sent',
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            INDEX idx_email_logs (created_at)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 策略：批次同步用戶端設定到使用者/設備/群組
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS strategies (
            id INT AUTO_INCREMENT PRIMARY KEY,
            guid VARCHAR(36) NOT NULL UNIQUE,
            name VARCHAR(128) NOT NULL,
            enabled BOOLEAN NOT NULL DEFAULT TRUE,
            settings TEXT NOT NULL COMMENT 'JSON：用戶端設定鍵值',
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 策略指派關係：每台設備/使用者/群組同時只受一個策略管理（UNIQUE）
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS user_strategies (
            user_id INT PRIMARY KEY,
            strategy_id INT NOT NULL,
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
            FOREIGN KEY (strategy_id) REFERENCES strategies(id) ON DELETE CASCADE
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS device_strategies (
            device_guid VARCHAR(64) PRIMARY KEY,
            strategy_id INT NOT NULL,
            FOREIGN KEY (device_guid) REFERENCES devices(guid) ON DELETE CASCADE,
            FOREIGN KEY (strategy_id) REFERENCES strategies(id) ON DELETE CASCADE
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS device_group_strategies (
            device_group_id INT PRIMARY KEY,
            strategy_id INT NOT NULL,
            FOREIGN KEY (device_group_id) REFERENCES device_groups(id) ON DELETE CASCADE,
            FOREIGN KEY (strategy_id) REFERENCES strategies(id) ON DELETE CASCADE
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 控制角色：決定連線階段權限（鍵盤/剪貼簿/檔案…）× 3 態
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS control_roles (
            id INT AUTO_INCREMENT PRIMARY KEY,
            guid VARCHAR(36) NOT NULL UNIQUE,
            name VARCHAR(128) NOT NULL UNIQUE,
            perms TEXT NOT NULL COMMENT 'JSON：12 權限 × 3 態',
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    ensure_column(
        pool,
        "control_roles",
        "enabled",
        "ADD COLUMN enabled BOOLEAN NOT NULL DEFAULT TRUE",
    )
    .await?;

    // 每人一個控制角色
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS user_control_roles (
            user_id INT PRIMARY KEY,
            control_role_id INT NOT NULL,
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
            FOREIGN KEY (control_role_id) REFERENCES control_roles(id) ON DELETE CASCADE
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    // 內建控制角色：所有權限 = 用戶端設定。
    // 「Default」給已登入但未指派角色的控制端；「Not Logged」給未登入連線（官方兩者並存）。
    let default_perms = serde_json::json!({
        "keyboard": "default", "mouse": "default", "printer": "default",
        "clipboard": "default", "file_transfer": "default", "audio": "default",
        "camera": "default", "terminal": "default", "tcp_tunnel": "default",
        "remote_restart": "default", "record_session": "default",
        "block_user_input": "default", "remote_config_modification": "default", "privacy_mode": "default"
    })
    .to_string();
    for name in ["Default", "Not Logged"] {
        let exists: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM control_roles WHERE name = ?")
            .bind(name)
            .fetch_one(pool)
            .await?;
        if exists.0 == 0 {
            let guid = uuid::Uuid::new_v4().to_string();
            sqlx::query("INSERT INTO control_roles (guid, name, perms) VALUES (?, ?, ?)")
                .bind(&guid)
                .bind(name)
                .bind(&default_perms)
                .execute(pool)
                .await?;
        }
    }

    // 告警通知規則：alarm 審計事件觸發時，依規則寄 Email 或 POST webhook。
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS alarm_rules (
            id INT AUTO_INCREMENT PRIMARY KEY,
            guid VARCHAR(36) NOT NULL UNIQUE,
            enabled BOOLEAN NOT NULL DEFAULT TRUE,
            name VARCHAR(128) NOT NULL,
            kinds VARCHAR(255) NOT NULL DEFAULT '*' COMMENT '逗號分隔 alarm 類型（alarm_0,alarm_1）或 * 全部',
            min_severity INT NULL COMMENT 'alarm typ 數字下限，NULL 表示不限',
            webhook_url TEXT,
            email_to VARCHAR(255),
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
        "#,
    )
    .execute(pool)
    .await?;

    crate::routes::managed::migrate(pool).await?;
    for column in ["strategy_expected", "strategy_applied"] {
        let ddl = format!("ADD COLUMN {column} CHAR(64)");
        ensure_column(pool, "managed_devices", column, &ddl).await?;
    }
    ensure_column(
        pool,
        "managed_sessions",
        "controller_via",
        "ADD COLUMN controller_via VARCHAR(16) NOT NULL DEFAULT 'native'",
    )
    .await?;
    crate::routes::client_builds::migrate(pool, build_retention_days).await?;
    crate::routes::recordings::migrate(pool).await?;
    if sqlx::query_scalar::<_, String>(
        "SELECT svalue FROM settings WHERE skey = 'audit_snapshot_migration_v1'",
    )
    .fetch_optional(pool)
    .await?
    .is_none()
    {
        sqlx::query(
            "UPDATE audit_logs a JOIN devices d ON d.id = a.device_id
             SET a.target_device = COALESCE(a.target_device, d.guid),
                 a.device_name_snapshot = COALESCE(a.device_name_snapshot, NULLIF(d.name, '')),
                 a.target_owner_id = COALESCE(a.target_owner_id, a.user_id)
             WHERE a.kind IN ('conn', 'file', 'alarm') AND a.target_device IS NULL",
        )
        .execute(pool)
        .await?;
        sqlx::query("INSERT IGNORE INTO settings (skey, svalue) VALUES ('audit_snapshot_migration_v1', 'true')")
            .execute(pool).await?;
    }

    Ok(())
}

/// 若資料表缺該欄位則補上（用 information_schema 檢查，MySQL 無 ADD COLUMN IF NOT EXISTS）。
async fn ensure_column(pool: &MySqlPool, table: &str, col: &str, ddl: &str) -> anyhow::Result<()> {
    let row = sqlx::query(
        "SELECT COUNT(*) AS n FROM information_schema.COLUMNS
         WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? AND COLUMN_NAME = ?",
    )
    .bind(table)
    .bind(col)
    .fetch_one(pool)
    .await?;
    let n: i64 = row.try_get("n")?;
    if n == 0 {
        // table/col/ddl 皆為本檔案內硬編碼的識別字，非使用者輸入。
        sqlx::query(sqlx::AssertSqlSafe(format!("ALTER TABLE `{table}` {ddl}")))
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// 若欄位寬度不足則拓寬（用於加密密文等需更長欄位的遷移）。
async fn ensure_column_width(
    pool: &MySqlPool,
    table: &str,
    col: &str,
    min_width: i64,
    ddl: &str,
) -> anyhow::Result<()> {
    let width: Option<i64> = sqlx::query_scalar(
        "SELECT CHARACTER_MAXIMUM_LENGTH FROM information_schema.COLUMNS
         WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? AND COLUMN_NAME = ?",
    )
    .bind(table)
    .bind(col)
    .fetch_optional(pool)
    .await?;
    if width.is_some_and(|w| w >= min_width) {
        return Ok(());
    }
    sqlx::query(sqlx::AssertSqlSafe(format!("ALTER TABLE `{table}` {ddl}")))
        .execute(pool)
        .await?;
    Ok(())
}

/// 若資料表缺該索引則補上。
async fn ensure_index(pool: &MySqlPool, table: &str, index: &str, ddl: &str) -> anyhow::Result<()> {
    let row = sqlx::query(
        "SELECT COUNT(*) AS n FROM information_schema.STATISTICS
         WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? AND INDEX_NAME = ?",
    )
    .bind(table)
    .bind(index)
    .fetch_one(pool)
    .await?;
    let n: i64 = row.try_get("n")?;
    if n == 0 {
        // table/index/ddl 皆為本檔案內硬編碼的識別字，非使用者輸入。
        sqlx::query(sqlx::AssertSqlSafe(format!("ALTER TABLE `{table}` {ddl}")))
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// 確保管理員存在；不存在則用環境變數帳密建立。
async fn ensure_admin(pool: &MySqlPool, cfg: &Config) -> anyhow::Result<()> {
    let row = sqlx::query("SELECT COUNT(*) AS n FROM users WHERE is_admin = TRUE")
        .fetch_one(pool)
        .await?;
    let n: i64 = row.try_get("n")?;
    if n > 0 {
        return Ok(());
    }

    use crate::auth::hash_password;
    let hash = hash_password(&cfg.admin_pass)?;
    let guid = uuid::Uuid::new_v4().to_string();
    // INSERT IGNORE：並行測試/重啟時避免重複 admin 競態
    sqlx::query(
        "INSERT IGNORE INTO users (guid, name, password_hash, is_admin, status) VALUES (?, ?, ?, TRUE, 1)",
    )
    .bind(&guid)
    .bind(&cfg.admin_user)
    .bind(&hash)
    .execute(pool)
    .await?;

    Ok(())
}
