---
type: API service
title: API runtime and contract
description: Axum startup, routing, authorization extractors, configuration, and RustDesk-compatible HTTP contract.
tags: [axum, api, rustdesk]
---

# API runtime and contract

The `rustdesk-api` binary is declared by `api/Cargo.toml` and starts at `api/src/main.rs`. It reads `Config`, calls `db::init_pool`, constructs `AppState`, starts GeoIP and retention tasks, builds the router, adds CORS and HTTP tracing, then listens on `LISTEN_ADDR` (default `0.0.0.0:21114`).

## Configuration and startup safety

`Config::from_env` requires `DATABASE_URL`, `JWT_SECRET`, and `ADMIN_PASS`. It rejects an empty JWT secret and the known `change-me-dev-secret` placeholder, so deployment fails closed before serving. It also owns endpoint defaults: `ID_SERVER` falls back to `RELAY_HOST`; client API URL configuration can be derived later from that host. Do not document or log configured credential values.

`AppState` carries only the MySQL pool, copied configuration, and `GeoIpResolver`. [Schema and persistence](../persistence/schema.md) covers its startup database lifecycle.

## Router contract

`routes::build_router` deliberately registers all routes in one Axum router to avoid wildcard-router shadowing. It groups endpoints into:

| Family | Examples | Owner |
|---|---|---|
| Public/client compatibility | `/api/login`, `/api/ab/get`, `/api/heartbeat`, `/api/sysinfo`, `/api/audit/*` | `routes/client.rs` |
| Console/session | `/api/admin/login`, `/api/users`, `/api/devices` | `routes/mod.rs`, `admin_*` modules |
| Managed domains | Address books, groups, roles, strategies, control roles, invites, audits | focused `admin_*.rs` modules |
| Settings/integrations | relay, client config, SMTP, OIDC, LDAP, SAML, branding, alarms | settings and integration modules |
| Public operations | `/api/health`, `/api/branding` | settings/branding modules |

For exact cross-domain behavior, use [Identity and access](identity-and-access.md), [Devices, address books, and audits](devices-addressbooks-audits.md), and [Administration and integrations](administration-and-integrations.md).

## Authentication, errors, and middleware

`AuthUser` parses `Authorization: Bearer`, verifies signature/expiration using `auth::verify_token`, then reads `users.token_version` and rejects a version mismatch. `AdminUser` adds administrator status; `ConsoleUser` allows console users, while individual handlers call `require_perm` for delegated permissions. This makes server checks authoritative even if a browser hides a navigation item.

`ApiError::into_response` makes all errors `{"error":"message"}`. In particular, invalid credentials/tokens are shaped for the official client, which recognizes `Invalid token`. CORS accepts all origins only when `CORS_ORIGIN` is `*`; otherwise it constructs one allowed origin. `TraceLayer` covers served HTTP requests.

## Background tasks

At boot, the GeoIP task loads a current local database or refreshes one, then checks daily and refreshes when at least seven days old. The audit worker reads `audit_retention_days` (90 if unset), deletes old audit rows, and sleeps one hour. Neither worker prevents HTTP startup.

## Focused validation

- `api/src/auth.rs` unit tests prove Argon2 password round trips and reject JWT verification with a different secret.
- `api/tests/api_test.rs` builds `build_router` with real MySQL, verifies admin/client login, malformed-token `401` error envelopes, client address-book protocol, and health/configuration behaviors.
- `cargo test --lib` is narrow for core helpers; run `cargo test --test api_test -- --test-threads=1` with `TEST_DATABASE_URL` for route/database behavior.
