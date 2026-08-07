//! 通訊錄查詢端點 — 用戶端與管理後台共用。
//! 用戶端登入後即可查詢自己擁有／共享的通訊錄，不需要管理員權限
//! （官方用戶端在一般登入流程即會呼叫這三個端點）。

use axum::extract::State;
use axum::Json;
use serde::Serialize;
use serde_json::{json, Value};

use super::{require_perm, AppState, AuthUser, ConsoleUser};
use crate::error::ApiError;

#[derive(Serialize)]
pub struct AbProfileOut {
    pub guid: String,
    pub name: String,
    pub owner_user_id: Option<i64>,
    pub is_shared: bool,
}

/// 個人通訊錄列表（僅本人擁有的）。
pub async fn personal(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<AbProfileOut>>, ApiError> {
    let rows = sqlx::query_as::<_, (String, String, Option<i64>, bool)>(
        "SELECT guid, name, owner_user_id, is_shared FROM address_books WHERE owner_user_id = ? ORDER BY id",
    )
    .bind(auth.0.sub)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(guid, name, owner, shared)| AbProfileOut {
                guid,
                name,
                owner_user_id: owner,
                is_shared: shared,
            })
            .collect(),
    ))
}

/// 共享通訊錄列表（所有已登入使用者可見）。
pub async fn shared_profiles(
    State(state): State<AppState>,
    _auth: AuthUser,
) -> Result<Json<Vec<AbProfileOut>>, ApiError> {
    let rows = sqlx::query_as::<_, (String, String, Option<i64>, bool)>(
        "SELECT guid, name, owner_user_id, is_shared FROM address_books WHERE is_shared = TRUE ORDER BY id",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(guid, name, owner, shared)| AbProfileOut {
                guid,
                name,
                owner_user_id: owner,
                is_shared: shared,
            })
            .collect(),
    ))
}

/// 管理後台總覽：所有使用者的通訊錄清單（含擁有者），僅限管理員。
pub async fn all_profiles(
    State(state): State<AppState>,
    user: ConsoleUser,
) -> Result<Json<Vec<AbProfileOut>>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "ab:list").await?;
    let rows = sqlx::query_as::<_, (String, String, Option<i64>, bool)>(
        "SELECT guid, name, owner_user_id, is_shared FROM address_books ORDER BY id",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(guid, name, owner, shared)| AbProfileOut {
                guid,
                name,
                owner_user_id: owner,
                is_shared: shared,
            })
            .collect(),
    ))
}

/// 通訊錄內容（解析 data JSON），限本人擁有或共享的通訊錄。
pub async fn peers(State(state): State<AppState>, auth: AuthUser) -> Result<Json<Value>, ApiError> {
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT ab.guid, COALESCE(p.data, '{}') AS data
         FROM address_books ab LEFT JOIN peers p ON p.ab_id = ab.id
         WHERE ab.owner_user_id = ? OR ab.is_shared = TRUE
         ORDER BY ab.id",
    )
    .bind(auth.0.sub)
    .fetch_all(&state.pool)
    .await?;

    let mut result = Vec::new();
    for (guid, data) in rows {
        let parsed: Value = serde_json::from_str(&data).unwrap_or(json!({}));
        result.push(json!({ "ab_guid": guid, "data": parsed }));
    }
    Ok(Json(json!({ "profiles": result })))
}

// ---------- 共享通訊錄權限管理 ----------

#[derive(serde::Deserialize)]
pub struct ShareReq {
    /// 要共享給誰：user / group / everyone
    #[serde(default)]
    pub share_type: String,
    /// target 的 guid（share_type=user/group 時為使用者/群組 guid）
    #[serde(default)]
    pub target: String,
    /// 權限：read / write / control
    #[serde(default)]
    pub perm: String,
}

/// 查詢通訊錄的共享權限清單。
pub async fn list_permissions(
    State(state): State<AppState>,
    user: ConsoleUser,
    axum::extract::Path(guid): axum::extract::Path<String>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "ab:list").await?;
    let rows = sqlx::query_as::<_, (String, String, Option<i64>, String)>(
        "SELECT abp.share_type, abp.perm, abp.target_id, u.name
         FROM address_book_permissions abp
         JOIN address_books ab ON ab.id = abp.ab_id
         LEFT JOIN users u ON u.id = abp.target_id AND abp.share_type = 'user'
         WHERE ab.guid = ? ORDER BY abp.id",
    )
    .bind(&guid)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(share_type, perm, target_id, name)| {
                json!({ "share_type": share_type, "perm": perm, "target_id": target_id, "target_name": name })
            })
            .collect(),
    ))
}

/// 新增/更新一條共享權限。
pub async fn share(
    State(state): State<AppState>,
    user: ConsoleUser,
    axum::extract::Path(guid): axum::extract::Path<String>,
    Json(body): Json<ShareReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "ab:share").await?;
    let share_type = if body.share_type.is_empty() {
        "user".to_string()
    } else {
        body.share_type
    };
    let perm = if body.perm.is_empty() {
        "read".to_string()
    } else {
        body.perm
    };
    if !matches!(perm.as_str(), "read" | "write" | "control") {
        return Err(ApiError::bad_request("perm 必须是 read/write/control"));
    }
    if !matches!(share_type.as_str(), "user" | "group" | "everyone") {
        return Err(ApiError::bad_request(
            "share_type 必须是 user/group/everyone",
        ));
    }

    let ab_id: (i64,) = sqlx::query_as("SELECT id FROM address_books WHERE guid = ?")
        .bind(&guid)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("通訊录不存在"))?;

    let target_id = if share_type == "everyone" {
        None
    } else {
        let t: (i64,) = sqlx::query_as("SELECT id FROM users WHERE guid = ?")
            .bind(&body.target)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| ApiError::not_found("目标用户不存在"))?;
        Some(t.0)
    };

    sqlx::query(
        "INSERT INTO address_book_permissions (ab_id, share_type, target_id, perm)
         VALUES (?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE perm = VALUES(perm)",
    )
    .bind(ab_id.0)
    .bind(&share_type)
    .bind(target_id)
    .bind(&perm)
    .execute(&state.pool)
    .await?;

    Ok(Json(json!({})))
}

/// 移除一條共享權限。
pub async fn unshare(
    State(state): State<AppState>,
    user: ConsoleUser,
    axum::extract::Path(guid): axum::extract::Path<String>,
    Json(body): Json<ShareReq>,
) -> Result<Json<Value>, ApiError> {
    let _ = require_perm(&state.pool, user.0.sub, user.0.is_admin, "ab:share").await?;
    let share_type = if body.share_type.is_empty() {
        "user".to_string()
    } else {
        body.share_type
    };
    let target_id = if share_type == "everyone" {
        None
    } else {
        let t: (i64,) = sqlx::query_as("SELECT id FROM users WHERE guid = ?")
            .bind(&body.target)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| ApiError::not_found("目标用户不存在"))?;
        Some(t.0)
    };
    sqlx::query(
        "DELETE FROM address_book_permissions
         WHERE ab_id = (SELECT id FROM address_books WHERE guid = ?)
           AND share_type = ? AND (? IS NULL OR target_id = ?)",
    )
    .bind(&guid)
    .bind(&share_type)
    .bind(target_id)
    .bind(target_id)
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({})))
}

// ---------- 通訊錄內容（tags / peers）CRUD ----------
// 通訊錄內容以 JSON blob 存於 `peers.data`，結構為 {peers:[...], tags:[...]}。
// 以下端點解析 blob → 修改 → 寫回，維持與用戶端格式相容。

/// 解析 `peers.data` 的 JSON blob（含預設空結構）。
fn parse_ab_data(data: &str) -> Value {
    serde_json::from_str(data).unwrap_or_else(|_| json!({ "peers": [], "tags": [] }))
}

/// 依 ab_guid 找通訊錄並回傳其 blob 內容 (ab_id, data)。
async fn load_ab_blob(state: &AppState, ab_guid: &str) -> Result<(i64, String), ApiError> {
    let row: Option<(i64, Option<String>)> = sqlx::query_as(
        "SELECT ab.id, p.data FROM address_books ab
         LEFT JOIN peers p ON p.ab_id = ab.id
         WHERE ab.guid = ?",
    )
    .bind(ab_guid)
    .fetch_optional(&state.pool)
    .await?;
    row.ok_or_else(|| ApiError::not_found("通訊录不存在"))
        .map(|(id, data)| (id, data.unwrap_or_default()))
}

/// 寫回通訊錄 blob。
async fn save_ab_blob(state: &AppState, ab_id: i64, blob: &Value) -> Result<(), ApiError> {
    let data = blob.to_string();
    sqlx::query(
        "INSERT INTO peers (ab_id, data) VALUES (?, ?)
         ON DUPLICATE KEY UPDATE data = VALUES(data)",
    )
    .bind(ab_id)
    .bind(&data)
    .execute(&state.pool)
    .await?;
    Ok(())
}

/// 列出通訊錄的所有標籤。
pub async fn list_tags(
    State(state): State<AppState>,
    _auth: AuthUser,
    axum::extract::Path(guid): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (_id, data) = load_ab_blob(&state, &guid).await?;
    let blob = parse_ab_data(&data);
    Ok(Json(json!({ "tags": blob["tags"] })))
}

#[derive(serde::Deserialize)]
pub struct TagReq {
    /// 標籤名稱（add/update 用）
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub color: String,
}

/// 新增一個標籤。
pub async fn add_tag(
    State(state): State<AppState>,
    _user: ConsoleUser,
    axum::extract::Path(guid): axum::extract::Path<String>,
    Json(body): Json<TagReq>,
) -> Result<Json<Value>, ApiError> {
    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Err(ApiError::bad_request("标签名不能为空"));
    }
    let (ab_id, data) = load_ab_blob(&state, &guid).await?;
    let mut blob = parse_ab_data(&data);
    let tags = blob["tags"].as_array_mut().unwrap();
    if tags.iter().any(|t| t["name"] == name) {
        return Err(ApiError::bad_request("标签已存在"));
    }
    tags.push(json!({ "name": name, "color": body.color }));
    save_ab_blob(&state, ab_id, &blob).await?;
    Ok(Json(json!({})))
}

/// 更新標籤名稱/顏色。
pub async fn update_tag(
    State(state): State<AppState>,
    _user: ConsoleUser,
    axum::extract::Path(guid): axum::extract::Path<String>,
    Json(body): Json<TagReq>,
) -> Result<Json<Value>, ApiError> {
    let name = body.name.trim().to_string();
    if name.is_empty() {
        return Err(ApiError::bad_request("标签名不能为空"));
    }
    let (ab_id, data) = load_ab_blob(&state, &guid).await?;
    let mut blob = parse_ab_data(&data);
    let tags = blob["tags"].as_array_mut().unwrap();
    let mut found = false;
    for t in tags.iter_mut() {
        if t["name"] == name {
            if !body.color.is_empty() {
                t["color"] = json!(body.color);
            }
            found = true;
        }
    }
    if !found {
        return Err(ApiError::not_found("标签不存在"));
    }
    save_ab_blob(&state, ab_id, &blob).await?;
    Ok(Json(json!({})))
}

/// 刪除標籤（也會從所有 peer 的 tags 中移除該標籤）。
pub async fn delete_tag(
    State(state): State<AppState>,
    _user: ConsoleUser,
    axum::extract::Path(guid): axum::extract::Path<String>,
    Json(body): Json<TagReq>,
) -> Result<Json<Value>, ApiError> {
    let name = body.name.trim().to_string();
    let (ab_id, data) = load_ab_blob(&state, &guid).await?;
    let mut blob = parse_ab_data(&data);
    // 從 tags 移除
    blob["tags"] = json!(blob["tags"]
        .as_array()
        .unwrap_or(&vec![])
        .iter()
        .filter(|t| t["name"] != name)
        .collect::<Vec<_>>());
    // 從每個 peer 的 tags 移除
    if let Some(peers) = blob["peers"].as_array_mut() {
        for p in peers.iter_mut() {
            if let Some(tags) = p["tags"].as_array_mut() {
                tags.retain(|t| t.as_str() != Some(&name));
            }
        }
    }
    save_ab_blob(&state, ab_id, &blob).await?;
    Ok(Json(json!({})))
}

#[derive(serde::Deserialize)]
pub struct PeerReq {
    /// peer id（RustDesk ID）
    #[serde(default)]
    pub peer_id: String,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// 列出通訊錄的所有聯絡人。
pub async fn list_peers(
    State(state): State<AppState>,
    _user: ConsoleUser,
    axum::extract::Path(guid): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (_id, data) = load_ab_blob(&state, &guid).await?;
    let blob = parse_ab_data(&data);
    Ok(Json(json!({ "peers": blob["peers"] })))
}

/// 新增一個聯絡人。
pub async fn add_peer(
    State(state): State<AppState>,
    _user: ConsoleUser,
    axum::extract::Path(guid): axum::extract::Path<String>,
    Json(body): Json<PeerReq>,
) -> Result<Json<Value>, ApiError> {
    let peer_id = body.peer_id.trim().to_string();
    if peer_id.is_empty() {
        return Err(ApiError::bad_request("peer_id 不能为空"));
    }
    let (ab_id, data) = load_ab_blob(&state, &guid).await?;
    let mut blob = parse_ab_data(&data);
    let peers = blob["peers"].as_array_mut().unwrap();
    if peers.iter().any(|p| p["id"] == peer_id) {
        return Err(ApiError::bad_request("联系人已存在"));
    }
    peers.push(json!({
        "id": peer_id,
        "username": body.username,
        "hostname": body.hostname,
        "platform": body.platform,
        "alias": body.alias,
        "tags": body.tags,
    }));
    save_ab_blob(&state, ab_id, &blob).await?;
    Ok(Json(json!({})))
}

/// 更新聯絡人屬性。
pub async fn update_peer(
    State(state): State<AppState>,
    _user: ConsoleUser,
    axum::extract::Path(guid): axum::extract::Path<String>,
    Json(body): Json<PeerReq>,
) -> Result<Json<Value>, ApiError> {
    let peer_id = body.peer_id.trim().to_string();
    let (ab_id, data) = load_ab_blob(&state, &guid).await?;
    let mut blob = parse_ab_data(&data);
    let peers = blob["peers"].as_array_mut().unwrap();
    let mut found = false;
    for p in peers.iter_mut() {
        if p["id"] == peer_id {
            if !body.alias.is_empty() {
                p["alias"] = json!(body.alias);
            }
            if !body.username.is_empty() {
                p["username"] = json!(body.username);
            }
            if !body.hostname.is_empty() {
                p["hostname"] = json!(body.hostname);
            }
            if !body.platform.is_empty() {
                p["platform"] = json!(body.platform);
            }
            if !body.tags.is_empty() {
                p["tags"] = json!(body.tags);
            }
            found = true;
        }
    }
    if !found {
        return Err(ApiError::not_found("联系人不存在"));
    }
    save_ab_blob(&state, ab_id, &blob).await?;
    Ok(Json(json!({})))
}

/// 刪除聯絡人。
pub async fn delete_peer(
    State(state): State<AppState>,
    _user: ConsoleUser,
    axum::extract::Path(guid): axum::extract::Path<String>,
    Json(body): Json<PeerReq>,
) -> Result<Json<Value>, ApiError> {
    let peer_id = body.peer_id.trim().to_string();
    let (ab_id, data) = load_ab_blob(&state, &guid).await?;
    let mut blob = parse_ab_data(&data);
    let before = blob["peers"].as_array().map(|a| a.len()).unwrap_or(0);
    blob["peers"] = json!(blob["peers"]
        .as_array()
        .unwrap_or(&vec![])
        .iter()
        .filter(|p| p["id"] != peer_id)
        .collect::<Vec<_>>());
    let after = blob["peers"].as_array().map(|a| a.len()).unwrap_or(0);
    if before == after {
        return Err(ApiError::not_found("联系人不存在"));
    }
    save_ab_blob(&state, ab_id, &blob).await?;
    Ok(Json(json!({})))
}
