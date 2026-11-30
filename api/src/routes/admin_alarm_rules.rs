//! 管理端點 — 告警通知規則（Webhook + Email）。
//! alarm 審計事件觸發時，client.rs::insert_audit 會非同步查此表，
//! 命中規則則寄 Email 或 POST webhook（fire-and-forget，不阻擋審計上傳）。

use crate::datetime::DatabaseDateTime;
use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{require_perm, AppState, ConsoleUser};
use crate::error::ApiError;

const PERM: &str = "alerts:manage";

#[derive(Serialize)]
pub struct AlarmRuleOut {
    pub guid: String,
    pub enabled: bool,
    pub name: String,
    pub kinds: String,
    pub min_severity: Option<i64>,
    pub webhook_url: Option<String>,
    pub email_to: Option<String>,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct AlarmRuleCreateReq {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub name: String,
    #[serde(default = "default_star")]
    pub kinds: String,
    #[serde(default)]
    pub min_severity: Option<i64>,
    #[serde(default)]
    pub webhook_url: Option<String>,
    #[serde(default)]
    pub email_to: Option<String>,
}

#[derive(Deserialize)]
pub struct AlarmRuleUpdateReq {
    pub enabled: bool,
    pub name: String,
    pub kinds: String,
    #[serde(default)]
    pub min_severity: Option<i64>,
    #[serde(default)]
    pub webhook_url: Option<String>,
    #[serde(default)]
    pub email_to: Option<String>,
}

fn default_true() -> bool {
    true
}
fn default_star() -> String {
    "*".to_string()
}

/// 列出所有告警規則。
#[allow(clippy::type_complexity)]
pub async fn list(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Vec<AlarmRuleOut>>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, PERM).await?;
    let rows: Vec<(
        String,
        bool,
        String,
        String,
        Option<i64>,
        Option<String>,
        Option<String>,
        DatabaseDateTime,
    )> = sqlx::query_as(
        "SELECT guid, enabled, name, kinds, min_severity, webhook_url, email_to, created_at
         FROM alarm_rules ORDER BY id",
    )
    .fetch_all(&state.pool)
    .await?;
    let rules = rows
        .into_iter()
        .map(
            |(guid, enabled, name, kinds, min_severity, webhook_url, email_to, created_at)| {
                AlarmRuleOut {
                    guid,
                    enabled,
                    name,
                    kinds,
                    min_severity,
                    webhook_url,
                    email_to,
                    created_at: created_at.to_string(),
                }
            },
        )
        .collect();
    Ok(Json(rules))
}

/// 建立告警規則。
pub async fn create(
    State(state): State<AppState>,
    user: ConsoleUser,
    Json(body): Json<AlarmRuleCreateReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, PERM).await?;
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
    }
    let guid = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO alarm_rules (guid, enabled, name, kinds, min_severity, webhook_url, email_to)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&guid)
    .bind(body.enabled)
    .bind(body.name.trim())
    .bind(if body.kinds.trim().is_empty() {
        "*"
    } else {
        body.kinds.trim()
    })
    .bind(body.min_severity)
    .bind(
        body.webhook_url
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty()),
    )
    .bind(
        body.email_to
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty()),
    )
    .execute(&state.pool)
    .await?;
    super::log_console(
        &state.pool,
        user.0.sub,
        "alarm_rule_create",
        &format!("建立告警規則 {}", body.name),
    )
    .await;
    Ok(Json(json!({ "guid": guid })))
}

/// 更新告警規則。
pub async fn update(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
    Json(body): Json<AlarmRuleUpdateReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, PERM).await?;
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("name 不能為空"));
    }
    let res = sqlx::query(
        "UPDATE alarm_rules SET enabled = ?, name = ?, kinds = ?, min_severity = ?,
            webhook_url = ?, email_to = ? WHERE guid = ?",
    )
    .bind(body.enabled)
    .bind(body.name.trim())
    .bind(if body.kinds.trim().is_empty() {
        "*"
    } else {
        body.kinds.trim()
    })
    .bind(body.min_severity)
    .bind(
        body.webhook_url
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty()),
    )
    .bind(
        body.email_to
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty()),
    )
    .bind(&guid)
    .execute(&state.pool)
    .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("規則不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "alarm_rule_update",
        &format!("更新告警規則 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

/// 刪除告警規則。
pub async fn delete(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, PERM).await?;
    let res = sqlx::query("DELETE FROM alarm_rules WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("規則不存在"));
    }
    super::log_console(
        &state.pool,
        user.0.sub,
        "alarm_rule_delete",
        &format!("刪除告警規則 {guid}"),
    )
    .await;
    Ok(Json(json!({})))
}

/// 測試規則：依規則寄一封測試通知 / POST webhook，不寫審計日誌。
pub async fn test_rule(
    State(state): State<AppState>,
    user: ConsoleUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, PERM).await?;
    let row: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT webhook_url, email_to FROM alarm_rules WHERE guid = ?")
            .bind(&guid)
            .fetch_optional(&state.pool)
            .await?;
    let Some((webhook_url, email_to)) = row else {
        return Err(ApiError::not_found("規則不存在"));
    };
    let brand = super::admin_branding::app_name(&state.pool).await;
    let mut sent_email = false;
    let mut sent_webhook = false;
    if let Some(to) = email_to.filter(|s| !s.is_empty()) {
        let cfg = crate::smtp::SmtpConfig::load(&state.pool).await;
        if cfg.is_configured() {
            let subject = format!("{brand} 告警測試通知");
            let body_text = "這是一封告警通知測試郵件，若你收到代表規則設定正確。";
            match crate::smtp::send_email(&cfg, &to, &subject, body_text).await {
                Ok(email_id) => {
                    let _ = sqlx::query(
                        "INSERT INTO email_logs (email_id, provider, recipient, subject, status)
                         VALUES (?, ?, ?, ?, 'sent')",
                    )
                    .bind(email_id.unwrap_or_default())
                    .bind(&cfg.provider)
                    .bind(&to)
                    .bind(&subject)
                    .execute(&state.pool)
                    .await;
                    sent_email = true;
                }
                Err(e) => return Err(ApiError::bad_request(format!("寄信失敗: {e}"))),
            }
        } else {
            return Err(ApiError::bad_request(
                "寄信設定尚未完成，無法測試 Email 通知",
            ));
        }
    }
    if let Some(url) = webhook_url.filter(|s| !s.is_empty()) {
        let payload = json!({
            "alarm_type": "test",
            "device_id": null,
            "detail": "告警 webhook 測試",
            "created_at": crate::datetime::utc_rfc3339(),
        });
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|e| ApiError::internal(format!("HTTP client 建立失敗: {e}")))?;
        match client.post(&url).json(&payload).send().await {
            Ok(r) if r.status().is_success() => {
                sent_webhook = true;
            }
            Ok(r) => {
                return Err(ApiError::bad_request(format!(
                    "webhook 回應非 2xx（{}）",
                    r.status()
                )))
            }
            Err(e) => return Err(ApiError::bad_request(format!("webhook 發送失敗: {e}"))),
        }
    }
    if !sent_email && !sent_webhook {
        return Err(ApiError::bad_request(
            "規則未設定 webhook 或 email，無法測試",
        ));
    }
    Ok(Json(
        json!({ "sent_email": sent_email, "sent_webhook": sent_webhook }),
    ))
}

// ---------- 告警觸發（insert_audit 呼叫） ----------

/// 命中條件的告警規則。action 形如 `alarm_0`；kinds 為 `*` 或逗號分隔清單。
/// severity 為該 alarm 事件的 typ 數字（可能為 None）。
#[allow(clippy::type_complexity)]
async fn matching_rules(
    pool: &sqlx::MySqlPool,
    action: &str,
    severity: Option<i64>,
) -> Vec<(Option<String>, Option<String>)> {
    let rows: Vec<(String, bool, Option<i64>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT kinds, enabled, min_severity, webhook_url, email_to FROM alarm_rules",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let mut out = Vec::new();
    for (kinds, enabled, min_sev, webhook, email) in rows {
        if !enabled {
            continue;
        }
        // kinds 比對：* 全部，或逗號分隔清單含 action
        let hit = kinds.trim() == "*" || kinds.split(',').any(|k| k.trim() == action);
        if !hit {
            continue;
        }
        // min_severity 比對：None 表示不限；否則 severity >= min_severity
        if let Some(min) = min_sev {
            match severity {
                Some(s) if s >= min => {}
                _ => continue,
            }
        }
        out.push((webhook, email));
    }
    out
}

/// 去重記憶體表：(device_id, action) → 上次通知時間。5 分鐘內只通知一次。
/// 個人版單程序，重啟歸零（可接受）。
fn notify_dedupe() -> &'static std::sync::Mutex<std::collections::HashMap<(i64, String), i64>> {
    static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<(i64, String), i64>>> =
        std::sync::OnceLock::new();
    M.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

const DEDUPE_SECS: i64 = 300;

/// insert_audit 寫入 kind="alarm" 成功後呼叫此函式（fire-and-forget）。
/// 非同步查規則、去重、寄信/POST webhook；失敗只記 log，不影響審計。
pub fn fire(
    pool: sqlx::MySqlPool,
    device_id: Option<i64>,
    action: String,
    severity: Option<i64>,
    detail: String,
) {
    tokio::spawn(async move {
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        // 去重：同設備同 action 5 分鐘內只通知一次
        if let Some(did) = device_id {
            let key = (did, action.clone());
            let mut map = notify_dedupe().lock().unwrap();
            if let Some(&t) = map.get(&key) {
                if now - t < DEDUPE_SECS {
                    return;
                }
            }
            map.insert(key, now);
            // 清理過期（簡易，避免無限增長）
            map.retain(|_, t| now - *t < DEDUPE_SECS * 2);
        }
        let rules = matching_rules(&pool, &action, severity).await;
        if rules.is_empty() {
            return;
        }
        let brand = super::admin_branding::app_name(&pool).await;
        let cfg = crate::smtp::SmtpConfig::load(&pool).await;
        for (webhook, email) in rules {
            if let Some(to) = email.filter(|s| !s.is_empty()) {
                if cfg.is_configured() {
                    let subject = format!("{brand} 告警通知：{action}");
                    let body_text = format!(
                        "設備 ID：{}\n告警類型：{action}\n詳情：{detail}",
                        device_id.unwrap_or(0)
                    );
                    if let Ok(email_id) =
                        crate::smtp::send_email(&cfg, &to, &subject, &body_text).await
                    {
                        let _ = sqlx::query(
                            "INSERT INTO email_logs (email_id, provider, recipient, subject, status)
                             VALUES (?, ?, ?, ?, 'sent')",
                        )
                        .bind(email_id.unwrap_or_default())
                        .bind(&cfg.provider)
                        .bind(&to)
                        .bind(&subject)
                        .execute(&pool)
                        .await;
                    }
                }
            }
            if let Some(url) = webhook.filter(|s| !s.is_empty()) {
                let payload = json!({
                    "alarm_type": action,
                    "device_id": device_id,
                    "detail": detail,
                    "created_at": crate::datetime::utc_rfc3339(),
                });
                let client = reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(10))
                    .build();
                if let Ok(client) = client {
                    let _ = client.post(&url).json(&payload).send().await;
                }
            }
        }
    });
}
