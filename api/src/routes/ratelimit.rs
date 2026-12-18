//! Bounded in-process token buckets for public API routes.
use axum::{
    body::{to_bytes, Body},
    extract::State,
    http::{header::RETRY_AFTER, Request, Response, StatusCode},
    middleware::Next,
    response::IntoResponse,
    Json,
};
use serde_json::{json, Value};
use std::{
    collections::{hash_map::RandomState, HashMap},
    hash::BuildHasher,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use super::{AdminUser, AppState};

const BODY_PEEK_LIMIT: usize = 2 * 1024 * 1024; // axum Json 的預設上限
const MAX_BUCKETS: usize = 16_384;
const OVERFLOW_SHARDS: usize = MAX_BUCKETS * 4;
const GC_EVERY: u64 = 256;

#[derive(Clone, Copy)]
struct Policy {
    capacity: f64,
    refill_per_second: f64,
}

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    updated: Instant,
}

#[derive(Default, Clone, Copy)]
struct Counters {
    values: [u64; Class::COUNT],
}

impl Counters {
    fn increment(&mut self, class: Class) {
        self.values[class.index()] += 1;
    }
}

struct Inner {
    buckets: HashMap<String, Bucket>,
    overflow_buckets: Vec<Option<Bucket>>,
    hash_builder: RandomState,
    overflow_mode: bool,
    rejected: Counters,
    calls: u64,
}

impl Inner {
    fn new() -> Self {
        Self {
            buckets: HashMap::new(),
            overflow_buckets: vec![None; OVERFLOW_SHARDS * Class::COUNT],
            hash_builder: RandomState::new(),
            overflow_mode: false,
            rejected: Counters::default(),
            calls: 0,
        }
    }
}

#[derive(Clone)]
pub struct RateLimiter {
    inner: Arc<Mutex<Inner>>,
    enabled: bool,
    auth: Policy,
    report_ip: Policy,
    report_device: Policy,
    general: Policy,
    core: Policy,
}

impl RateLimiter {
    pub fn from_env() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner::new())),
            enabled: enabled_from_env(std::env::var("RUSTDESK_RATE_LIMIT_ENABLED").ok().as_deref()),
            auth: Policy {
                capacity: env_u32("RUSTDESK_RATE_AUTH_BURST", 10) as f64,
                refill_per_second: env_u32("RUSTDESK_RATE_AUTH_PER_MINUTE", 30) as f64 / 60.0,
            },
            // 心跳可每台約每 3 秒一次；IP 桶刻意放寬，避免 NAT 後多設備互相影響。
            report_ip: Policy {
                capacity: env_u32("RUSTDESK_RATE_REPORT_IP_BURST", 200) as f64,
                refill_per_second: env_u32("RUSTDESK_RATE_REPORT_IP_PER_MINUTE", 600) as f64 / 60.0,
            },
            report_device: Policy {
                capacity: env_u32("RUSTDESK_RATE_REPORT_DEVICE_BURST", 10) as f64,
                refill_per_second: env_u32("RUSTDESK_RATE_REPORT_DEVICE_PER_MINUTE", 30) as f64
                    / 60.0,
            },
            general: Policy {
                capacity: env_u32("RUSTDESK_RATE_GENERAL_BURST", 300) as f64,
                refill_per_second: env_u32("RUSTDESK_RATE_GENERAL_PER_MINUTE", 1200) as f64 / 60.0,
            },
            core: Policy {
                capacity: env_u32("RUSTDESK_RATE_CORE_BURST", 120) as f64,
                refill_per_second: env_u32("RUSTDESK_RATE_CORE_PER_MINUTE", 600) as f64 / 60.0,
            },
        }
    }

    fn allow(&self, key: String, policy: Policy, class: Class) -> Result<(), u64> {
        self.allow_at(key, policy, class, Instant::now())
    }

    fn allow_at(&self, key: String, policy: Policy, class: Class, now: Instant) -> Result<(), u64> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.calls += 1;
        if inner.calls.is_multiple_of(GC_EVERY) {
            inner
                .buckets
                .retain(|_, bucket| now.duration_since(bucket.updated) < Duration::from_secs(3600));
            inner.overflow_buckets.iter_mut().for_each(|bucket| {
                if bucket.is_some_and(|value| {
                    now.duration_since(value.updated) >= Duration::from_secs(3600)
                }) {
                    *bucket = None;
                }
            });
            inner.overflow_mode = inner.overflow_buckets.iter().any(Option::is_some);
        }
        if !inner.buckets.contains_key(&key) {
            if inner.overflow_mode || inner.buckets.len() >= MAX_BUCKETS {
                // Keep overflow identities on the same fixed, randomized bucket until all
                // overflow state expires. This prevents an idle main-table slot from
                // promoting an existing overflow identity into a fresh full-capacity bucket.
                inner.overflow_mode = true;
                let shard = overflow_bucket_index(&inner.hash_builder, class, &key);
                let bucket = inner.overflow_buckets[shard].get_or_insert(Bucket {
                    tokens: policy.capacity,
                    updated: now,
                });
                return consume(bucket, policy, now);
            }
            inner.buckets.insert(
                key.clone(),
                Bucket {
                    tokens: policy.capacity,
                    updated: now,
                },
            );
        }
        let bucket = inner.buckets.get_mut(&key).expect("inserted above");
        consume(bucket, policy, now)
    }

    fn reject(&self, class: Class, retry: u64) -> Response<Body> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.rejected.increment(class);
        drop(inner);
        tracing::warn!(rate_limit_class = class.label(), "request rate limited");
        let mut response = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error":"Too many requests"})),
        )
            .into_response();
        response.headers_mut().insert(RETRY_AFTER, retry.into());
        response
    }

    fn counts(&self) -> Value {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        json!({"enabled":self.enabled, "scope":"single_api_process", "active_buckets":inner.buckets.len(), "max_buckets":MAX_BUCKETS, "overflow_buckets":inner.overflow_buckets.iter().filter(|bucket| bucket.is_some()).count(), "max_overflow_buckets":OVERFLOW_SHARDS * Class::COUNT, "overflow_shards_per_class":OVERFLOW_SHARDS,
            "rejected":{"auth":inner.rejected.values[Class::Auth.index()],"report_ip":inner.rejected.values[Class::ReportIp.index()],"report_device":inner.rejected.values[Class::ReportDevice.index()],"general":inner.rejected.values[Class::General.index()],"core":inner.rejected.values[Class::Core.index()]}})
    }

    pub(crate) fn check_managed_device(
        &self,
        device_id: i64,
    ) -> Result<(), crate::error::ApiError> {
        if !self.enabled {
            return Ok(());
        }
        match self.allow(
            format!("managed-device:{device_id}"),
            self.report_device,
            Class::ReportDevice,
        ) {
            Ok(()) => Ok(()),
            Err(retry) => {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.rejected.increment(Class::ReportDevice);
                drop(inner);
                tracing::warn!(rate_limit_class = "report_device", "request rate limited");
                Err(crate::error::ApiError::too_many_requests_retry(retry))
            }
        }
    }
}

fn enabled_from_env(value: Option<&str>) -> bool {
    !value.is_some_and(|v| v.trim().eq_ignore_ascii_case("false"))
}

fn overflow_bucket_index(builder: &RandomState, class: Class, key: &str) -> usize {
    class.index() * OVERFLOW_SHARDS + builder.hash_one(key) as usize % OVERFLOW_SHARDS
}

fn consume(bucket: &mut Bucket, policy: Policy, now: Instant) -> Result<(), u64> {
    bucket.tokens = (bucket.tokens
        + now.duration_since(bucket.updated).as_secs_f64() * policy.refill_per_second)
        .min(policy.capacity);
    bucket.updated = now;
    if bucket.tokens >= 1.0 {
        bucket.tokens -= 1.0;
        Ok(())
    } else {
        Err(((1.0 - bucket.tokens) / policy.refill_per_second)
            .ceil()
            .max(1.0) as u64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Class {
    Auth = 0,
    ReportIp = 1,
    ReportDevice = 2,
    General = 3,
    Core = 4,
}
impl Class {
    const COUNT: usize = 5;
    const LABELS: [&'static str; Self::COUNT] =
        ["auth", "report_ip", "report_device", "general", "core"];

    const fn index(self) -> usize {
        self as usize
    }

    fn label(self) -> &'static str {
        Self::LABELS[self.index()]
    }
}

fn env_u32(name: &str, default: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default)
        .clamp(1, 1_000_000)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RouteClass {
    Core,
    Report { by_device_id: bool },
    Auth,
    General,
}

impl RouteClass {
    fn counter_class(self) -> Class {
        match self {
            Self::Core => Class::Core,
            Self::Report { .. } => Class::ReportIp,
            Self::Auth => Class::Auth,
            Self::General => Class::General,
        }
    }

    fn policy(self, limiter: &RateLimiter) -> Policy {
        match self {
            Self::Core => limiter.core,
            Self::Report { .. } => limiter.report_ip,
            Self::Auth => limiter.auth,
            Self::General => limiter.general,
        }
    }
}

fn classify_route(path: &str) -> RouteClass {
    if path.starts_with("/api/internal/core/") {
        RouteClass::Core
    } else if matches!(
        path,
        "/api/heartbeat"
            | "/api/sysinfo"
            | "/api/audit"
            | "/api/audit/conn"
            | "/api/audit/file"
            | "/api/audit/alarm"
            | "/api/audit/console"
    ) {
        RouteClass::Report { by_device_id: true }
    } else if matches!(
        path,
        "/api/audit/conn/active"
            | "/api/managed/heartbeat"
            | "/api/managed/event"
            | "/api/sysinfo_ver"
    ) {
        RouteClass::Report {
            by_device_id: false,
        }
    } else if is_auth(path) {
        RouteClass::Auth
    } else {
        RouteClass::General
    }
}

fn is_auth(path: &str) -> bool {
    matches!(
        path,
        "/api/login-options"
            | "/api/admin/login-options"
            | "/api/login"
            | "/api/admin/login"
            | "/api/login/email-code"
            | "/api/invite/register"
            | "/api/saml/acs"
            | "/api/saml/redirect"
            | "/api/oauth/redirect"
            | "/api/oauth/callback"
            | "/api/oauth/mfa"
            | "/api/oidc/auth"
            | "/api/oidc/auth-query"
    )
}

pub async fn middleware(
    State(state): State<AppState>,
    req: Request<Body>,
    next: Next,
) -> Response<Body> {
    let path = req.uri().path().to_owned();
    if !state.rate_limiter.enabled
        || !path.starts_with("/api/")
        || path == "/api/health"
        || req.method() == axum::http::Method::OPTIONS
    {
        return next.run(req).await;
    }
    let ip = match super::resolve_client_ip(req.headers(), req.extensions(), &state.cfg) {
        Ok(ip) => ip,
        Err(error) => return error.into_response(),
    };
    let route_class = classify_route(&path);
    let core = route_class == RouteClass::Core;
    let class = route_class.counter_class();
    // Internal core requests use the configured credential identity only after it matches; invalid credentials stay IP-scoped.
    if core {
        if let Err(retry) = state.rate_limiter.allow(
            format!("core-ip:{ip}"),
            state.rate_limiter.core,
            Class::Core,
        ) {
            return state.rate_limiter.reject(Class::Core, retry);
        }
    }
    if core {
        let supplied = req
            .headers()
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        let valid = supplied
            .zip(state.core_token.as_deref())
            .is_some_and(|(a, b)| subtle::ConstantTimeEq::ct_eq(a.as_bytes(), b.as_bytes()).into());
        if valid {
            let token_key = format!(
                "core:{}",
                hex_digest(state.core_token.as_deref().unwrap_or_default())
            );
            if let Err(retry) =
                state
                    .rate_limiter
                    .allow(token_key, state.rate_limiter.core, Class::Core)
            {
                return state.rate_limiter.reject(Class::Core, retry);
            }
        }
    } else {
        let policy = route_class.policy(&state.rate_limiter);
        if let Err(retry) =
            state
                .rate_limiter
                .allow(format!("{}:{ip}", class.label()), policy, class)
        {
            return state.rate_limiter.reject(class, retry);
        }
    };
    let req = if matches!(route_class, RouteClass::Report { by_device_id: true }) {
        let (parts, body) = req.into_parts();
        match to_bytes(body, BODY_PEEK_LIMIT).await {
            Ok(bytes) => {
                if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                    if let Some(guid) = value
                        .get("guid")
                        .and_then(Value::as_str)
                        .or_else(|| value.get("uuid").and_then(Value::as_str))
                        .or_else(|| value.get("id").and_then(Value::as_str))
                        .or_else(|| value.get("source_device").and_then(Value::as_str))
                        .or_else(|| value.get("target_device").and_then(Value::as_str))
                        .filter(|s| !s.is_empty() && s.len() <= 128)
                    {
                        let key = format!("report-device:{}:{}", hex_digest(&ip), hex_digest(guid));
                        if let Err(retry) = state.rate_limiter.allow(
                            key,
                            state.rate_limiter.report_device,
                            Class::ReportDevice,
                        ) {
                            return state.rate_limiter.reject(Class::ReportDevice, retry);
                        }
                    }
                }
                Request::from_parts(parts, Body::from(bytes))
            }
            Err(_) => {
                return (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    Json(json!({"error":"Payload too large"})),
                )
                    .into_response()
            }
        }
    } else {
        req
    };
    next.run(req).await
}

fn hex_digest(value: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub async fn stats(_admin: AdminUser, State(state): State<AppState>) -> Json<Value> {
    Json(state.rate_limiter.counts())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Bytes, Router};
    use std::net::SocketAddr;
    use tower::ServiceExt;

    #[test]
    fn route_classes_cover_public_auth_report_and_core_paths() {
        for path in [
            "/api/heartbeat",
            "/api/sysinfo",
            "/api/audit",
            "/api/audit/conn",
            "/api/audit/file",
            "/api/audit/alarm",
            "/api/audit/console",
        ] {
            assert_eq!(
                classify_route(path),
                RouteClass::Report { by_device_id: true },
                "{path}"
            );
        }
        for path in [
            "/api/audit/conn/active",
            "/api/managed/heartbeat",
            "/api/managed/event",
            "/api/sysinfo_ver",
        ] {
            assert_eq!(
                classify_route(path),
                RouteClass::Report {
                    by_device_id: false
                },
                "{path}"
            );
        }
        for path in ["/api/admin/login", "/api/invite/register"] {
            assert_eq!(classify_route(path), RouteClass::Auth, "{path}");
        }
        assert_eq!(
            classify_route("/api/internal/core/authorize"),
            RouteClass::Core
        );
        assert_eq!(classify_route("/api/compliance"), RouteClass::General);
    }

    #[test]
    fn token_bucket_refills_and_bounds_storage() {
        let limiter = RateLimiter {
            inner: Arc::new(Mutex::new(Inner::new())),
            enabled: true,
            auth: Policy {
                capacity: 1.0,
                refill_per_second: 1.0,
            },
            report_ip: Policy {
                capacity: 1.0,
                refill_per_second: 1.0,
            },
            report_device: Policy {
                capacity: 1.0,
                refill_per_second: 1.0,
            },
            general: Policy {
                capacity: 1.0,
                refill_per_second: 1.0,
            },
            core: Policy {
                capacity: 1.0,
                refill_per_second: 1.0,
            },
        };
        assert!(limiter
            .allow("one".into(), limiter.auth, Class::Auth)
            .is_ok());
        assert!(limiter
            .allow("one".into(), limiter.auth, Class::Auth)
            .is_err());
        let now = Instant::now();
        for index in 0..(MAX_BUCKETS - 1) {
            assert!(limiter
                .allow_at(format!("key-{index}"), limiter.auth, Class::Auth, now)
                .is_ok());
        }
        assert_eq!(limiter.inner.lock().unwrap().buckets.len(), MAX_BUCKETS);
        assert!(limiter
            .allow_at("overflow-key".into(), limiter.auth, Class::Auth, now)
            .is_ok());
        {
            let inner = limiter.inner.lock().unwrap();
            assert_eq!(inner.buckets.len(), MAX_BUCKETS);
            assert_eq!(inner.overflow_buckets.len(), OVERFLOW_SHARDS * Class::COUNT);
            assert!(inner.overflow_mode);
            assert_eq!(
                inner
                    .overflow_buckets
                    .iter()
                    .filter(|bucket| bucket.is_some())
                    .count(),
                1
            );
        }
        assert_eq!(limiter.counts()["overflow_buckets"], 1);
    }

    #[test]
    fn overflow_hash_collisions_share_one_normal_bucket_quota() {
        let policy = Policy {
            capacity: 1.0,
            refill_per_second: 0.1,
        };
        let limiter = RateLimiter {
            inner: Arc::new(Mutex::new(Inner::new())),
            enabled: true,
            auth: policy,
            report_ip: policy,
            report_device: policy,
            general: policy,
            core: policy,
        };
        let now = Instant::now();
        let (first, second) = {
            let inner = limiter.inner.lock().unwrap();
            let mut seen = vec![None; OVERFLOW_SHARDS];
            let mut collision = None;
            for index in 0..=OVERFLOW_SHARDS {
                let key = format!("overflow-collision-{index}");
                let shard = overflow_bucket_index(&inner.hash_builder, Class::Auth, &key);
                if let Some(previous) = seen[shard].replace(key.clone()) {
                    collision = Some((previous, key));
                    break;
                }
            }
            collision.expect("pigeonhole principle guarantees an overflow shard collision")
        };

        {
            let mut inner = limiter.inner.lock().unwrap();
            for index in 0..MAX_BUCKETS {
                inner.buckets.insert(
                    format!("occupied-{index}"),
                    Bucket {
                        tokens: policy.capacity,
                        updated: now,
                    },
                );
            }
        }

        assert!(limiter.allow_at(first, policy, Class::Auth, now).is_ok());
        assert_eq!(limiter.allow_at(second, policy, Class::Auth, now), Err(10));
        assert_eq!(limiter.counts()["overflow_buckets"], 1);
    }

    #[test]
    fn active_overflow_identity_is_not_promoted_after_main_table_gc() {
        let policy = Policy {
            capacity: 1.0,
            refill_per_second: 0.1,
        };
        let limiter = RateLimiter {
            inner: Arc::new(Mutex::new(Inner::new())),
            enabled: true,
            auth: policy,
            report_ip: policy,
            report_device: policy,
            general: policy,
            core: policy,
        };
        let start = Instant::now();
        let now = start + Duration::from_secs(3601);
        let key = "recent-overflow-identity";
        {
            let mut inner = limiter.inner.lock().unwrap();
            for index in 0..MAX_BUCKETS {
                inner.buckets.insert(
                    format!("expired-{index}"),
                    Bucket {
                        tokens: policy.capacity,
                        updated: start,
                    },
                );
            }
            let shard = overflow_bucket_index(&inner.hash_builder, Class::Auth, key);
            inner.overflow_buckets[shard] = Some(Bucket {
                tokens: 0.0,
                updated: now,
            });
            inner.overflow_mode = true;
            inner.calls = GC_EVERY - 1;
        }

        assert_eq!(
            limiter.allow_at(key.into(), policy, Class::Auth, now),
            Err(10)
        );
        let inner = limiter.inner.lock().unwrap();
        assert!(inner.buckets.is_empty());
        assert!(inner.overflow_mode);
        assert_eq!(inner.overflow_buckets.iter().flatten().count(), 1);
    }

    #[test]
    fn overflow_mode_ends_after_all_overflow_buckets_idle_out() {
        let policy = Policy {
            capacity: 1.0,
            refill_per_second: 0.1,
        };
        let limiter = RateLimiter {
            inner: Arc::new(Mutex::new(Inner::new())),
            enabled: true,
            auth: policy,
            report_ip: policy,
            report_device: policy,
            general: policy,
            core: policy,
        };
        let start = Instant::now();
        {
            let mut inner = limiter.inner.lock().unwrap();
            let shard = overflow_bucket_index(&inner.hash_builder, Class::Auth, "expired");
            inner.overflow_buckets[shard] = Some(Bucket {
                tokens: 0.0,
                updated: start,
            });
            inner.overflow_mode = true;
            inner.calls = GC_EVERY - 1;
        }

        let now = start + Duration::from_secs(3600);
        assert!(limiter
            .allow_at("new-after-idle".into(), policy, Class::Auth, now)
            .is_ok());
        let inner = limiter.inner.lock().unwrap();
        assert_eq!(inner.buckets.len(), 1);
        assert!(!inner.overflow_mode);
        assert_eq!(inner.overflow_buckets.iter().flatten().count(), 0);
    }

    #[test]
    fn same_device_heartbeat_every_three_seconds_stays_under_device_limit() {
        let policy = Policy {
            capacity: 10.0,
            refill_per_second: 0.5,
        };
        let limiter = RateLimiter {
            inner: Arc::new(Mutex::new(Inner::new())),
            enabled: true,
            auth: policy,
            report_ip: policy,
            report_device: policy,
            general: policy,
            core: policy,
        };
        let start = Instant::now();
        for heartbeat in 0..20 {
            assert!(limiter
                .allow_at(
                    "device:stable-id".into(),
                    policy,
                    Class::ReportDevice,
                    start + Duration::from_secs(heartbeat * 3)
                )
                .is_ok());
        }
    }

    #[tokio::test]
    async fn verified_managed_device_bucket_returns_retry_after() {
        let mut state = test_state();
        state.rate_limiter.report_device = Policy {
            capacity: 1.0,
            refill_per_second: 0.1,
        };
        assert!(state.rate_limiter.check_managed_device(12).is_ok());
        let response = state
            .rate_limiter
            .check_managed_device(12)
            .unwrap_err()
            .into_response();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(response.headers().get(RETRY_AFTER).unwrap(), "10");
    }

    #[tokio::test]
    async fn middleware_replays_report_body_unchanged() {
        let state = test_state();
        let app = Router::new()
            .route(
                "/api/heartbeat",
                axum::routing::post(|body: Bytes| async move { body }),
            )
            .layer(axum::middleware::from_fn_with_state(state, middleware));
        let original = br#"{"id":"device-123","name":"workstation"}"#;
        let response = app
            .oneshot(
                Request::post("/api/heartbeat")
                    .body(Body::from(original.to_vec()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let returned = to_bytes(response.into_body(), BODY_PEEK_LIMIT)
            .await
            .unwrap();
        assert_eq!(returned.as_ref(), original);
    }

    #[tokio::test]
    async fn device_bucket_rejects_repeats_while_nat_ip_allows_many_devices() {
        let mut state = test_state();
        state.rate_limiter.report_device = Policy {
            capacity: 1.0,
            refill_per_second: 0.01,
        };
        state.rate_limiter.report_ip = Policy {
            capacity: 200.0,
            refill_per_second: 10.0,
        };
        let app = Router::new()
            .route("/api/heartbeat", axum::routing::post(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(state, middleware));
        let send = |id: &str| {
            app.clone().oneshot(
                Request::post("/api/heartbeat")
                    .body(Body::from(format!(r#"{{"id":"{id}"}}"#)))
                    .unwrap(),
            )
        };
        assert_eq!(send("same").await.unwrap().status(), StatusCode::OK);
        assert_eq!(
            send("same").await.unwrap().status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        for heartbeat in 0..10 {
            for device in 0..15 {
                assert_eq!(
                    send(&format!("nat-{device}-{heartbeat}"))
                        .await
                        .unwrap()
                        .status(),
                    StatusCode::OK
                );
            }
        }
    }

    #[tokio::test]
    async fn the_same_reported_guid_from_different_ips_has_separate_device_buckets() {
        let mut state = test_state();
        state.rate_limiter.report_device = Policy {
            capacity: 1.0,
            refill_per_second: 0.01,
        };
        state.rate_limiter.report_ip = Policy {
            capacity: 100.0,
            refill_per_second: 10.0,
        };
        let app = Router::new()
            .route("/api/heartbeat", axum::routing::post(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(state, middleware));
        let send = |ip: &str| {
            let mut request = Request::post("/api/heartbeat")
                .body(Body::from(r#"{"id":"shared-guid"}"#))
                .unwrap();
            request.extensions_mut().insert(axum::extract::ConnectInfo(
                format!("{ip}:12345").parse::<SocketAddr>().unwrap(),
            ));
            app.clone().oneshot(request)
        };
        assert_eq!(send("198.51.100.1").await.unwrap().status(), StatusCode::OK);
        assert_eq!(
            send("198.51.100.1").await.unwrap().status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(send("198.51.100.2").await.unwrap().status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn rotating_device_id_does_not_evade_ip_bucket() {
        let mut state = test_state();
        state.rate_limiter.report_ip = Policy {
            capacity: 1.0,
            refill_per_second: 0.01,
        };
        state.rate_limiter.report_device = Policy {
            capacity: 100.0,
            refill_per_second: 1.0,
        };
        let app = Router::new()
            .route("/api/heartbeat", axum::routing::post(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(state, middleware));
        let send = |id: &str| {
            app.clone().oneshot(
                Request::post("/api/heartbeat")
                    .body(Body::from(format!(r#"{{"id":"{id}"}}"#)))
                    .unwrap(),
            )
        };
        assert_eq!(send("a").await.unwrap().status(), StatusCode::OK);
        let rejected = send("rotated").await.unwrap();
        assert_eq!(rejected.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(
            rejected
                .headers()
                .get(RETRY_AFTER)
                .unwrap()
                .to_str()
                .unwrap()
                .parse::<u64>()
                .unwrap()
                >= 1
        );
    }

    #[tokio::test]
    async fn forwarded_ip_is_used_only_when_tcp_peer_is_trusted() {
        let mut state = test_state();
        state.cfg.trusted_proxy_cidrs = vec!["10.0.0.0/8".parse().unwrap()];
        let mut trusted = Request::get("/api/login")
            .header("x-forwarded-for", "198.51.100.8, 10.0.0.4")
            .body(Body::empty())
            .unwrap();
        trusted.extensions_mut().insert(axum::extract::ConnectInfo(
            "10.0.0.2:12345".parse::<SocketAddr>().unwrap(),
        ));
        let trusted_ip =
            super::super::resolve_client_ip(trusted.headers(), trusted.extensions(), &state.cfg)
                .unwrap_or_else(|_| panic!("valid trusted proxy chain must resolve"));
        assert_eq!(trusted_ip, "198.51.100.8");

        let mut untrusted = Request::get("/api/login")
            .header("x-forwarded-for", "192.0.2.5")
            .body(Body::empty())
            .unwrap();
        untrusted
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(
                "203.0.113.9:12345".parse::<SocketAddr>().unwrap(),
            ));
        let untrusted_ip = super::super::resolve_client_ip(
            untrusted.headers(),
            untrusted.extensions(),
            &state.cfg,
        )
        .unwrap_or_else(|_| panic!("untrusted peer must ignore XFF"));
        assert_eq!(untrusted_ip, "203.0.113.9");
    }

    #[tokio::test]
    async fn malformed_forwarded_ip_keeps_client_ip_bad_request_semantics() {
        let mut state = test_state();
        state.cfg.trusted_proxy_cidrs = vec!["10.0.0.0/8".parse().unwrap()];
        let app = Router::new()
            .route("/api/login", axum::routing::post(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(state, middleware));
        let mut req = Request::post("/api/login")
            .header("x-forwarded-for", "invalid-ip")
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(axum::extract::ConnectInfo(
            "10.0.0.2:12345".parse::<std::net::SocketAddr>().unwrap(),
        ));
        assert_eq!(
            app.oneshot(req).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn trusted_proxy_ips_get_separate_buckets_and_untrusted_xff_cannot_bypass() {
        let mut state = test_state();
        state.cfg.trusted_proxy_cidrs = vec!["10.0.0.0/8".parse().unwrap()];
        state.rate_limiter.auth = Policy {
            capacity: 1.0,
            refill_per_second: 0.01,
        };
        let app = Router::new()
            .route("/api/login", axum::routing::post(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(state, middleware));
        let send = |tcp_peer: &str, forwarded: &str| {
            let mut request = Request::post("/api/login")
                .header("x-forwarded-for", forwarded)
                .body(Body::empty())
                .unwrap();
            request.extensions_mut().insert(axum::extract::ConnectInfo(
                format!("{tcp_peer}:12345").parse::<SocketAddr>().unwrap(),
            ));
            app.clone().oneshot(request)
        };
        assert_eq!(
            send("10.0.0.2", "198.51.100.10").await.unwrap().status(),
            StatusCode::OK
        );
        assert_eq!(
            send("10.0.0.2", "198.51.100.10").await.unwrap().status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            send("10.0.0.2", "198.51.100.11").await.unwrap().status(),
            StatusCode::OK
        );
        assert_eq!(
            send("203.0.113.9", "192.0.2.10").await.unwrap().status(),
            StatusCode::OK
        );
        assert_eq!(
            send("203.0.113.9", "192.0.2.11").await.unwrap().status(),
            StatusCode::TOO_MANY_REQUESTS
        );
    }

    #[tokio::test]
    async fn login_and_audit_routes_return_429_with_retry_after() {
        let mut state = test_state();
        state.rate_limiter.auth = Policy {
            capacity: 1.0,
            refill_per_second: 0.01,
        };
        state.rate_limiter.report_ip = Policy {
            capacity: 1.0,
            refill_per_second: 0.01,
        };
        let rate_limiter = state.rate_limiter.clone();
        let app = Router::new()
            .route("/api/login", axum::routing::post(|| async { "ok" }))
            .route("/api/sysinfo_ver", axum::routing::post(|| async { "ok" }))
            .route(
                "/api/audit/conn",
                axum::routing::post(|body: Bytes| async move { body }),
            )
            .layer(axum::middleware::from_fn_with_state(state, middleware));
        for (path, ip) in [
            ("/api/login", "198.51.100.1"),
            ("/api/audit/conn", "198.51.100.2"),
            ("/api/sysinfo_ver", "198.51.100.3"),
        ] {
            let send = || {
                let mut request = Request::post(path).body(Body::from("{}")).unwrap();
                request.extensions_mut().insert(axum::extract::ConnectInfo(
                    format!("{ip}:12345").parse::<SocketAddr>().unwrap(),
                ));
                app.clone().oneshot(request)
            };
            assert_eq!(send().await.unwrap().status(), StatusCode::OK);
            let rejected = send().await.unwrap();
            assert_eq!(rejected.status(), StatusCode::TOO_MANY_REQUESTS, "{path}");
            assert!(rejected.headers().get(RETRY_AFTER).is_some(), "{path}");
        }
        let counts = rate_limiter.counts();
        assert_eq!(counts["rejected"]["auth"], 1);
        assert_eq!(counts["rejected"]["report_ip"], 2);
    }

    #[tokio::test]
    async fn production_router_applies_rate_limit_and_error_envelope() {
        let mut state = test_state();
        state.rate_limiter.auth = Policy {
            capacity: 1.0,
            refill_per_second: 0.01,
        };
        state.rate_limiter.report_ip = Policy {
            capacity: 1.0,
            refill_per_second: 0.01,
        };
        let app = super::super::build_router(state);
        let send = |path: &str, ip: &str| {
            let mut request = Request::post(path).body(Body::empty()).unwrap();
            request.extensions_mut().insert(axum::extract::ConnectInfo(
                format!("{ip}:12345").parse::<SocketAddr>().unwrap(),
            ));
            app.clone().oneshot(request)
        };

        for (path, ip) in [
            ("/api/login", "198.51.100.11"),
            ("/api/audit/conn", "198.51.100.12"),
        ] {
            assert_ne!(
                send(path, ip).await.unwrap().status(),
                StatusCode::TOO_MANY_REQUESTS
            );
            let rejected = send(path, ip).await.unwrap();
            assert_eq!(rejected.status(), StatusCode::TOO_MANY_REQUESTS, "{path}");
            assert!(rejected.headers().get(RETRY_AFTER).is_some(), "{path}");
            assert_eq!(
                rejected
                    .headers()
                    .get(axum::http::header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok()),
                Some("application/json")
            );
            let body = to_bytes(rejected.into_body(), BODY_PEEK_LIMIT)
                .await
                .unwrap();
            assert_eq!(body.as_ref(), br#"{"error":"Too many requests"}"#);
        }

        let first = send("/api/sysinfo_ver", "198.51.100.13").await.unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let rejected = send("/api/sysinfo_ver", "198.51.100.13").await.unwrap();
        assert_eq!(rejected.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(rejected.headers().get(RETRY_AFTER).is_some());
    }

    #[tokio::test]
    async fn admin_stats_handler_exposes_fixed_category_counts() {
        let state = test_state();
        state.rate_limiter.reject(Class::Auth, 1);
        let admin = AdminUser(crate::auth::Claims {
            sub: 1,
            is_admin: true,
            ver: 0,
            exp: usize::MAX,
            sso_reauth_until: None,
        });
        let Json(counts) = stats(admin, State(state)).await;
        assert_eq!(counts["scope"], "single_api_process");
        assert_eq!(counts["rejected"]["auth"], 1);
        assert!(counts["rejected"].get("198.51.100.1").is_none());
    }

    #[test]
    fn rate_limit_switch_defaults_on_and_only_false_disables() {
        assert!(enabled_from_env(None));
        assert!(enabled_from_env(Some("true")));
        assert!(enabled_from_env(Some("0")));
        assert!(!enabled_from_env(Some("false")));
        assert!(!enabled_from_env(Some(" FALSE ")));
    }

    #[tokio::test]
    async fn explicit_disable_bypasses_middleware_buckets() {
        let mut state = test_state();
        state.rate_limiter.enabled = false;
        state.rate_limiter.auth = Policy {
            capacity: 1.0,
            refill_per_second: 0.01,
        };
        let app = Router::new()
            .route("/api/login", axum::routing::post(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(state, middleware));
        for _ in 0..3 {
            assert_eq!(
                app.clone()
                    .oneshot(Request::post("/api/login").body(Body::empty()).unwrap())
                    .await
                    .unwrap()
                    .status(),
                StatusCode::OK
            );
        }
    }

    fn test_state() -> AppState {
        let cfg = crate::config::Config {
            listen_addr: "127.0.0.1:0".into(),
            database_url: "mysql://user:pass@127.0.0.1/db".into(),
            jwt_secret: "ratelimit-test-secret-at-least-32-characters".into(),
            admin_user: "admin".into(),
            admin_pass: "ratelimit-test-password-123".into(),
            cors_origin: String::new(),
            trusted_proxy_cidrs: Vec::new(),
            relay_host: String::new(),
            id_server: String::new(),
            api_server: String::new(),
            hbbs_public_key: String::new(),
            geoip_db_path: "/tmp/geo.mmdb".into(),
            maxmind_license_key: String::new(),
            geoip_source: "auto".into(),
            saml_redirect_uri: "/api/saml/acs".into(),
            core_token: None,
            build_token: None,
            artifact_dir: None,
            build_retention_days: 30,
            build_quota_bytes: 0,
            recording_dir: "/tmp/recordings".into(),
            secret_encryption_key: None,
        };
        let pool = sqlx::mysql::MySqlPoolOptions::new()
            .connect_lazy(&cfg.database_url)
            .unwrap();
        AppState::new(pool, cfg)
    }
}
