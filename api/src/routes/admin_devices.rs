//! 管理端點 — 設備管理。

use axum::extract::{Path, State};
use axum::Json;
use serde::Serialize;
use serde_json::{json, Value};

use super::{AdminUser, AppState};
use crate::error::ApiError;
use crate::models::Device;

#[derive(Serialize)]
pub struct DeviceOut {
    pub guid: String,
    pub name: String,
    pub owner_user_id: Option<i64>,
    pub os: String,
    pub platform: String,
    pub last_online: Option<String>,
    pub note: Option<String>,
    pub status: i8,
}

impl From<Device> for DeviceOut {
    fn from(d: Device) -> Self {
        Self {
            guid: d.guid,
            name: d.name,
            owner_user_id: d.owner_user_id,
            os: d.os,
            platform: d.platform,
            last_online: d.last_online.map(|t| t.to_string()),
            note: d.note,
            status: d.status,
        }
    }
}

#[derive(Serialize)]
pub struct DeviceList {
    pub devices: Vec<DeviceOut>,
}

pub async fn list_devices(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<DeviceList>, ApiError> {
    let devices: Vec<Device> = sqlx::query_as("SELECT * FROM devices ORDER BY id")
        .fetch_all(&state.pool)
        .await?;
    Ok(Json(DeviceList {
        devices: devices.into_iter().map(DeviceOut::from).collect(),
    }))
}

pub async fn delete_device(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let res = sqlx::query("DELETE FROM devices WHERE guid = ?")
        .bind(&guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("设备不存在"));
    }
    Ok(Json(json!({})))
}

async fn set_device_status(state: &AppState, guid: &str, status: i8) -> Result<(), ApiError> {
    let res = sqlx::query("UPDATE devices SET status = ? WHERE guid = ?")
        .bind(status)
        .bind(guid)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("设备不存在"));
    }
    Ok(())
}

pub async fn disable_device(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    set_device_status(&state, &guid, 0).await?;
    Ok(Json(json!({})))
}

pub async fn enable_device(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(guid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    set_device_status(&state, &guid, 1).await?;
    Ok(Json(json!({})))
}
