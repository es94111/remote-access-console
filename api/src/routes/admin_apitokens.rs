//! 管理端點 — API Token（程式化查詢稽核日誌用）。
//! token 明文只在建立時回傳一次；之後以 hash 比對。
//! 查詢時帶 ?api_token=<明文> 即可（不需 Bearer）。

use crate::datetime::DatabaseDateTime;
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;

#[derive(Serialize, sqlx::FromRow)]
pub struct ApiTokenOut {
    pub guid: String,
    pub name: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub permissions: String,
    pub expires_at: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateTokenReq {
    pub name: String,
    /// 授權的權限鍵清單（與 admin_roles 同詞彙）；空 = 僅可唯讀查詢稽核日誌。
    #[serde(default)]
    pub permissions: Option<Vec<String>>,
    /// 到期時間（選填，ISO-8601）。缺省 = 永不過期。
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// 列出所有 token（不含 hash）。
pub async fn list_tokens(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Vec<ApiTokenOut>>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "api-tokens:manage",
    )
    .await?;
    let rows: Vec<ApiTokenOut> = if user.0.is_admin {
        sqlx::query_as(
            "SELECT guid, name, DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    DATE_FORMAT(last_used_at, '%Y-%m-%dT%H:%i:%s') AS last_used_at,
                    permissions,
                    DATE_FORMAT(expires_at, '%Y-%m-%dT%H:%i:%s') AS expires_at
             FROM api_tokens ORDER BY id DESC",
        )
        .fetch_all(&state.pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT guid, name, DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s') AS created_at,
                    DATE_FORMAT(last_used_at, '%Y-%m-%dT%H:%i:%s') AS last_used_at,
                    permissions,
                    DATE_FORMAT(expires_at, '%Y-%m-%dT%H:%i:%s') AS expires_at
             FROM api_tokens WHERE created_by = ? ORDER BY id DESC",
        )
        .bind(user.0.sub)
        .fetch_all(&state.pool)
        .await?
    };
    Ok(Json(rows))
}

/// 建立 token。回明文一次。
pub async fn create_token(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<CreateTokenReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "api-tokens:manage",
    )
    .await?;
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
    }
    // 驗證權限鍵都在目錄內；非管理員只能授予自己擁有的權限子集。
    let allowed = super::admin_roles::perm_catalog()
        .into_iter()
        .flat_map(|g| g.perms.into_iter().map(|p| p.key.to_string()))
        .collect::<Vec<String>>();
    // 禁止新建空 scope token：空 scope 沿用建立者全部權限（legacy 行為），
    // 既有 token 不受影響，但新 token 必須明示權限範圍。
    let perms = match &body.permissions {
        None => {
            return Err(ApiError::bad_request(
                "必須至少指定一個權限範圍（permissions）",
            ))
        }
        Some(list) if list.is_empty() => {
            return Err(ApiError::bad_request(
                "必須至少指定一個權限範圍（permissions）",
            ))
        }
        Some(list) => {
            for p in list {
                if !allowed.contains(p) {
                    return Err(ApiError::bad_request(format!("無效的權限鍵：{p}")));
                }
            }
            if !user.0.is_admin {
                let own = super::load_perms(&state.pool, user.0.sub, false).await;
                if !list.iter().all(|p| own.contains(p)) {
                    return Err(ApiError::forbidden("只能授予自己擁有的權限"));
                }
            }
            list.join(",")
        }
    };
    // 解析過期時間（選填）
    let expires = match &body.expires_at {
        None => None,
        Some(s) => Some(parse_expiry(s)?),
    };
    let guid = uuid::Uuid::new_v4().to_string();
    // A-H2 / review2-A N1：token 改為 `rdt_<id>_<secret>` 格式，secret 只存 SHA-256
    // （可索引單列查詢）。舊設計每次驗證要對全表做最多 100 次 Argon2（未登入 CPU
    // DoS，且第 101 個以後的 token 永遠比對不到）。
    // N1 回歸修正：絕對不要從已格式化的 token 字串反切 secret——base64url 字母表
    // 含 `_`，`rsplit('_')` 會在 secret 含 `_` 時（約 49%）取錯片段，導致新 token
    // 永遠驗不過。改為保留未格式化的 secret 字串直接算雜湊。
    // secret 的 SHA-256 不依賴列 id，故先產生 secret、單一 INSERT 同時寫入
    // token_sha256，再以 INSERT 結果的 id 組 token；不需交易 + UPDATE，
    // 也不留「已插列但無效」的 token。
    let secret = {
        let mut bytes = [0u8; 32];
        use rand::Rng;
        rand::rng().fill_bytes(&mut bytes);
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    };
    let sha256 = token_secret_sha256(&secret);
    let inserted = sqlx::query(
        "INSERT INTO api_tokens
             (guid, name, token_hash, token_sha256, created_by, permissions, expires_at)
         VALUES (?, ?, '', ?, ?, ?, ?)",
    )
    .bind(&guid)
    .bind(body.name.trim())
    .bind(&sha256)
    .bind(user.0.sub)
    .bind(&perms)
    .bind(expires)
    .execute(&state.pool)
    .await?;
    // 不要用 `SELECT LAST_INSERT_ID()` 以 i64 解碼：MySQL 該函式回傳
    // BIGINT UNSIGNED，sqlx 的 i64 型別相容檢查會拒絕（i64 對
    // BIGINT UNSIGNED），使建立 token 一律 500。改取 INSERT 結果的
    // last_insert_id（u64），與 oidc_login::resolve_user 的既有寫法一致。
    let token_id = inserted.last_insert_id() as i64;
    let token = format!("rdt_{token_id}_{secret}");
    super::log_console(
        &state.pool,
        user.0.sub,
        "api_token_create",
        &format!("建立 API Token {}", body.name.trim()),
    )
    .await;
    Ok(Json(
        json!({ "guid": guid, "name": body.name.trim(), "token": token, "permissions": perms }),
    ))
}

/// 解析無時區的到期時間，與 DB DATETIME 一致。只給日期時以當天 23:59:59 為準。
fn parse_expiry(s: &str) -> Result<DatabaseDateTime, ApiError> {
    use time::macros::{format_description, time};

    let s = s.trim();
    if s.is_empty() {
        return Err(ApiError::bad_request("expires_at 不能為空"));
    }
    let date_fields = normalize_expiry_date(s);
    for format in [
        format_description!("[year padding:none]-[month padding:none]-[day padding:none]T[hour padding:none]:[minute padding:none]:[second padding:none]"),
        format_description!("[year padding:none]-[month padding:none]-[day padding:none]T[hour padding:none]:[minute padding:none]"),
    ] {
        if let Ok(dt) = time::PrimitiveDateTime::parse(&date_fields, format) {
            return Ok(DatabaseDateTime::from(dt));
        }
    }
    if let Ok(date) = time::Date::parse(
        &date_fields,
        format_description!("[year padding:none]-[month padding:none]-[day padding:none]"),
    ) {
        return Ok(DatabaseDateTime::from(date.with_time(time!(23:59:59))));
    }
    if let Ok(secs) = s.parse::<i64>() {
        if let Ok(dt) = time::OffsetDateTime::from_unix_timestamp(secs) {
            return Ok(DatabaseDateTime::from(dt));
        }
    }
    Err(ApiError::bad_request(
        "expires_at 格式錯誤，請用 YYYY-MM-DDTHH:MM:SS 或 YYYY-MM-DD",
    ))
}

fn normalize_expiry_date(input: &str) -> String {
    // 舊版接受帶正負號的年份及補零，但符號與年份數字須相連。
    let unsigned_date = input.strip_prefix(['+', '-']).unwrap_or(input);
    let year_width = unsigned_date.find('-').unwrap_or(unsigned_date.len());
    let sign_width = input.len() - unsigned_date.len();
    let (year, remainder) = input.split_at(sign_width + year_width);
    let mut normalized = if sign_width == 0 {
        year.to_owned()
    } else {
        year.parse::<i32>()
            .map_or_else(|_| year.to_owned(), |year| year.to_string())
    };
    // 日期與時間其他欄位的數字前可有空白。
    normalized.extend(
        remainder
            .split_inclusive(['-', 'T', ':'])
            .map(str::trim_start),
    );
    normalized
}

/// 刪除 token。
pub async fn delete_token(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(
        &state.pool,
        user.0.sub,
        user.0.is_admin,
        "api-tokens:manage",
    )
    .await?;
    let res = if user.0.is_admin {
        sqlx::query("DELETE FROM api_tokens WHERE guid = ?")
            .bind(&guid)
            .execute(&state.pool)
            .await?
    } else {
        sqlx::query("DELETE FROM api_tokens WHERE guid = ? AND created_by = ?")
            .bind(&guid)
            .bind(user.0.sub)
            .execute(&state.pool)
            .await?
    };
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("token 不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "api_token_delete",
        &format!("刪除 API Token {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

/// 以未格式化的 secret 字串算 SHA-256（hex）。建立與驗證必須共用此函式，
/// 且建立時傳入的是 secret 本身、不是從 `rdt_<id>_<secret>` 反切的片段
/// （見 N1：base64url 含 `_`，反切會取錯）。
pub fn token_secret_sha256(secret: &str) -> String {
    use sha2::Digest;
    data_encoding::HEXLOWER.encode(&sha2::Sha256::digest(secret.as_bytes()))
}

/// 從 `rdt_<id>_<secret>` 取出 (id, secret)：`split_once('_')` 取第一個 `_`
/// 之後「全部」當 secret，與建立時保留的完整 secret 一致。
fn parse_new_token(token: &str) -> Option<(i64, String)> {
    let rest = token.strip_prefix("rdt_")?;
    let (id_str, secret) = rest.split_once('_')?;
    Some((id_str.parse().ok()?, secret.to_string()))
}

/// 解析成功的 API token 身分。`perms` 為逗號分隔的權限鍵（空 = 僅稽核查詢）。
#[derive(Clone)]
pub struct ApiTokenSession {
    pub token_id: i64,
    pub user_id: i64,
    pub is_admin: bool,
    pub permissions: Vec<String>,
}

/// 比對 API token 明文並回傳完整 session（含 creator 身分與權限）。
/// 檢查：hash 匹配、未過期（expires_at）、creator 未被停用。
/// 供 `/api/devices/cli`、`/api/devices/deploy`、Session extractor 共用。
pub async fn resolve_api_token(pool: &sqlx::MySqlPool, token: &str) -> Option<ApiTokenSession> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let token_id = if token.starts_with("rdt_") {
        // 新格式 `rdt_<id>_<secret>`：以 id + SHA-256 單列查詢，只做一次雜湊比對。
        let (id, secret) = parse_new_token(token)?;
        let sha256 = token_secret_sha256(&secret);
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT id FROM api_tokens WHERE id = ? AND token_sha256 = ?")
                .bind(id)
                .bind(&sha256)
                .fetch_optional(pool)
                .await
                .ok()?;
        row?.0
    } else {
        // 舊格式（Argon2 hash、無 id）：僅對尚未遷移的舊 token 列做比對。
        // 舊 token 數量有限（建議管理員刪除後重建為新格式）；新 token 與隨機
        // 字串一律不走此路徑，故未登入者無法再觸發全表 Argon2 掃描。
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT id, token_hash FROM api_tokens WHERE token_sha256 IS NULL OR token_sha256 = ''",
        )
        .fetch_all(pool)
        .await
        .ok()?;
        let mut found = None;
        for (id, hash) in rows {
            if crate::tfa::verify_code(token, &hash) {
                found = Some(id);
                break;
            }
        }
        found?
    };
    let row: Option<(i64, i8, Option<DatabaseDateTime>, String, i64, bool)> = sqlx::query_as(
        "SELECT t.id, u.status, t.expires_at, t.permissions, u.id, u.is_admin
             FROM api_tokens t
             JOIN users u ON u.id = t.created_by
             WHERE t.id = ?",
    )
    .bind(token_id)
    .fetch_optional(pool)
    .await
    .ok()?;
    let (_, creator_status, expires_at, perms, user_id, is_admin) = row?;
    if creator_status == 0 {
        return None;
    }
    if let Some(exp) = expires_at {
        if DatabaseDateTime::now_utc() > exp {
            return None; // 已過期
        }
    }
    // A-M7：舊版空權限 token 不再繼承建立者全部權限；明確降為僅可唯讀查詢稽核日誌。
    let permissions = if perms.trim().is_empty() {
        vec!["logs:view".to_string()]
    } else {
        perms.split(',').map(|s| s.trim().to_string()).collect()
    };
    Some(ApiTokenSession {
        token_id,
        user_id,
        is_admin,
        permissions,
    })
}

/// 舊版簡易查詢（僅回傳 token id），保留給 `/api/audits/query` 等既有呼叫點；
/// 已含過期檢查。新程式請用 `resolve_api_token`。
pub async fn verify_api_token(pool: &sqlx::MySqlPool, token: &str) -> Option<i64> {
    resolve_api_token(pool, token).await.map(|s| s.token_id)
}

/// 以 API token 查詢稽核日誌（程式化存取，不需 Bearer）。
/// token 改經 `X-API-Token` header 傳遞（不放 query string，
/// 避免長期 token 洩漏到 Web server access log、瀏覽器歷史或 Referrer）。
/// 回傳與 /api/audits/:kind 相同形狀。
pub async fn query_by_token(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Query(q): Query<super::admin_audits::QueryParams>,
) -> Result<Json<Value>, ApiError> {
    let api_token = headers
        .get("x-api-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string();
    let session = match resolve_api_token(&state.pool, &api_token).await {
        Some(s) => s,
        None => return Err(ApiError::unauthorized("Invalid token")),
    };
    let caller = super::Session {
        sub: session.user_id,
        is_admin: session.is_admin,
        token_perms: Some(session.permissions),
    };
    let kind = q.kind.as_deref().unwrap_or("conn");
    let logs = super::admin_audits::load_audits(&state, &caller, kind, &q, 50, 1000).await?;
    let _ = sqlx::query("UPDATE api_tokens SET last_used_at = NOW() WHERE id = ?")
        .bind(session.token_id)
        .execute(&state.pool)
        .await;
    Ok(Json(json!({ "logs": logs })))
}

#[cfg(test)]
mod tests {
    use super::{parse_expiry, parse_new_token, token_secret_sha256};

    /// review2-A N1：secret 含 `_` 時，建立端保留的完整 secret 與驗證端
    /// `split_once` 取出的 secret 必須算出同一雜湊（舊版 `rsplit('_')` 會取錯，
    /// 約 49% 新 token 永遠無法使用）。
    #[test]
    fn new_token_secret_with_underscores_roundtrips() {
        // 43 字元 base64url，含多個 `_`（最壞情況）。
        for secret in [
            "ab_cd_ef_gh_ij_kl_mn_op_qr_st_uv_wx_yz_01234",
            "___________________________________________",
            "no_underscores_here_but_still_valid_1234567",
        ] {
            let token = format!("rdt_42_{secret}");
            let (id, parsed_secret) = parse_new_token(&token).expect("應解析出 id 與 secret");
            assert_eq!(id, 42);
            assert_eq!(parsed_secret, secret);
            // 建立時以完整 secret 算的雜湊，必須等於驗證時以解析出的 secret 算的雜湊。
            assert_eq!(
                token_secret_sha256(secret),
                token_secret_sha256(&parsed_secret)
            );
            // 舊版錯誤寫法對照：rsplit 取最後一段，含 `_` 時雜湊必然不同。
            let wrong = token.rsplit('_').next().unwrap_or_default();
            if secret.contains('_') {
                assert_ne!(token_secret_sha256(wrong), token_secret_sha256(secret));
            }
        }
        assert!(parse_new_token("rdt_").is_none());
        assert!(parse_new_token("rdt_abc_secret").is_none());
    }

    #[test]
    fn parses_existing_expiry_formats_as_utc() {
        for (input, expected) in [
            ("2026-01-02T04:05:06", "2026-01-02 04:05:06"),
            ("2026-1-2T4:5:6", "2026-01-02 04:05:06"),
            ("2026-01-02T04:05", "2026-01-02 04:05:00"),
            ("2026-01-02T 04:05", "2026-01-02 04:05:00"),
            ("+02026-01-02T04:05", "2026-01-02 04:05:00"),
            ("2026- 1- 2T4: 5: 6", "2026-01-02 04:05:06"),
            ("2026- 1- 2", "2026-01-02 23:59:59"),
            ("2026-01-02", "2026-01-02 23:59:59"),
            ("0", "1970-01-01 00:00:00"),
        ] {
            let date =
                parse_expiry(input).unwrap_or_else(|_| panic!("無法解析測試到期時間：{input}"));
            assert_eq!(date.to_string(), expected);
        }
        assert!(parse_expiry("2026-01-02T04:05:06+08:00").is_err());
        assert!(parse_expiry("2026-02-29").is_err());
        assert!(parse_expiry("2026-01-02T0 4:05").is_err());
        assert!(parse_expiry("- 2026-01-02T04:05").is_err());
    }
}
