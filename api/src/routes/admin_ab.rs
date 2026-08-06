//! 管理端點 — 通訊錄查詢。

use axum::extract::State;
use axum::Json;
use serde::Serialize;
use serde_json::{json, Value};

use super::{AdminUser, AppState};
use crate::error::ApiError;

#[derive(Serialize)]
pub struct AbProfileOut {
    pub guid: String,
    pub name: String,
    pub owner_user_id: Option<i64>,
    pub is_shared: bool,
}

/// 個人通訊錄列表。
pub async fn personal(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<Vec<AbProfileOut>>, ApiError> {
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

/// 共享通訊錄列表。
pub async fn shared_profiles(
    State(state): State<AppState>,
    _admin: AdminUser,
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

/// 所有通訊錄內容（解析 data JSON）。
pub async fn peers(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<Value>, ApiError> {
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT ab.guid, COALESCE(p.data, '{}') AS data
         FROM address_books ab LEFT JOIN peers p ON p.ab_id = ab.id ORDER BY ab.id",
    )
    .fetch_all(&state.pool)
    .await?;

    let mut result = Vec::new();
    for (guid, data) in rows {
        let parsed: Value = serde_json::from_str(&data).unwrap_or(json!({}));
        result.push(json!({ "ab_guid": guid, "data": parsed }));
    }
    Ok(Json(json!({ "profiles": result })))
}
