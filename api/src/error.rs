use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// 統一回應信封。所有錯誤都輸出為 `{"error": "<string>"}`，
/// 這正是官方用戶端 hbbs_http 解析的格式。`"Invalid token"` 用戶端會特殊處理。
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
    pub retry_after_seconds: Option<u64>,
}

impl ApiError {
    pub fn from_status_message(status: StatusCode, msg: impl Into<String>) -> Self {
        Self {
            status,
            message: msg.into(),
            retry_after_seconds: None,
        }
    }
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
            retry_after_seconds: None,
        }
    }
    pub fn unauthorized(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: msg.into(),
            retry_after_seconds: None,
        }
    }
    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: msg.into(),
            retry_after_seconds: None,
        }
    }
    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
            retry_after_seconds: None,
        }
    }
    pub fn payload_too_large(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            message: msg.into(),
            retry_after_seconds: None,
        }
    }
    pub fn too_many_requests(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: msg.into(),
            retry_after_seconds: None,
        }
    }
    pub fn too_many_requests_retry(seconds: u64) -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: "Too many requests".into(),
            retry_after_seconds: Some(seconds.max(1)),
        }
    }
    pub fn bad_gateway(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            message: msg.into(),
            retry_after_seconds: None,
        }
    }
    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: msg.into(),
            retry_after_seconds: None,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(json!({ "error": self.message }))).into_response();
        if let Some(seconds) = self.retry_after_seconds {
            if let Ok(value) = axum::http::HeaderValue::from_str(&seconds.to_string()) {
                response
                    .headers_mut()
                    .insert(axum::http::header::RETRY_AFTER, value);
            }
        }
        response
    }
}

/// 未預期錯誤（DB、IO、序列化等）一律只回通用訊息，細節寫入伺服器日誌。
/// 直接把底層錯誤字串回給呼叫端會洩漏表名、約束名、檔案路徑等內部資訊。
impl<E: std::fmt::Display> From<E> for ApiError {
    fn from(e: E) -> Self {
        tracing::error!("internal error: {e}");
        Self::internal("Internal server error")
    }
}

/// axum extractor rejection（畸形 JSON、缺欄位、錯誤 Content-Type、query
/// 解析失敗）與未註冊路徑／方法不符預設回純文字或空 body，官方用戶端無法
/// 解析。此 middleware 把 `/api/` 下所有非 JSON 的錯誤回應改寫為統一信封，
/// 保留原狀態碼，訊息改為通用文字（不回傳 rejection 細節，避免洩漏
/// struct 欄位名與期望型別）。成功回應與已是 JSON 的錯誤不動。
pub async fn error_envelope(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let is_api = req.uri().path().starts_with("/api/");
    let resp = next.run(req).await;
    if !is_api || (!resp.status().is_client_error() && !resp.status().is_server_error()) {
        return resp;
    }
    let is_json = resp
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if is_json {
        return resp;
    }
    let status = resp.status();
    let message = match status {
        StatusCode::BAD_REQUEST => "Bad request",
        StatusCode::UNAUTHORIZED => "Invalid token",
        StatusCode::FORBIDDEN => "Forbidden",
        StatusCode::NOT_FOUND => "Not found",
        StatusCode::METHOD_NOT_ALLOWED => "Method not allowed",
        StatusCode::PAYLOAD_TOO_LARGE => "Payload too large",
        StatusCode::UNSUPPORTED_MEDIA_TYPE => "Unsupported media type",
        StatusCode::UNPROCESSABLE_ENTITY => "Invalid request body",
        StatusCode::TOO_MANY_REQUESTS => "Too many requests",
        _ if status.is_server_error() => "Internal server error",
        _ => "Request failed",
    };
    // 保留與錯誤語意相關的標頭（如 416 的 Content-Range、429 的 Retry-After），
    // 只丟棄 body 細節。
    let preserved: Vec<_> = [
        axum::http::header::ALLOW,
        axum::http::header::CONTENT_RANGE,
        axum::http::header::CACHE_CONTROL,
        axum::http::header::RETRY_AFTER,
        axum::http::header::WWW_AUTHENTICATE,
        axum::http::header::SET_COOKIE,
    ]
    .iter()
    .filter_map(|name| resp.headers().get(name).map(|v| (name.clone(), v.clone())))
    .collect();
    let mut out = (status, Json(json!({ "error": message }))).into_response();
    for (name, value) in preserved {
        out.headers_mut().insert(name, value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    #[tokio::test]
    async fn internal_errors_do_not_leak_details() {
        let err = ApiError::from(std::io::Error::other(
            "relation users_secret_table does not exist",
        ));
        assert_eq!(err.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(err.message, "Internal server error");
        let resp = err.into_response();
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert_eq!(text, r#"{"error":"Internal server error"}"#);
    }
}
