pub mod auth;
pub mod config;
pub mod datetime;
pub mod db;
pub mod error;
pub mod geoip;
pub mod models;
pub mod routes;
pub mod secret;
pub mod smtp;
pub mod tfa;

/// 應用程式版本（與 changelog.json currentVersion 同步）。
pub const APP_VERSION: &str = "0.22.0";
