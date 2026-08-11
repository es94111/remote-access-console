---
type: wiki entrypoint
title: RustDesk Server code wiki
description: Source-grounded map and task router for the self-hosted RustDesk transport, API, console, persistence, and deployment repository.
tags: [rustdesk, codebase, quickstart]
---

# RustDesk Server code wiki

This repository deploys official open-source RustDesk `hbbs`/`hbbr` alongside a custom Axum API, React administrative console, and MySQL. The custom stack owns identity, address books, device records, audits, and administration; the official RustDesk services own rendezvous/NAT traversal and relay. Start with [Architecture overview](architecture/overview.md) and [Product scope and compatibility](architecture/product-scope.md) to avoid assigning transport-layer behavior to the API.

## Map

| Area | Canonical page | Primary source ownership |
|---|---|---|
| Runtime/topology | [Architecture overview](architecture/overview.md) | `docker-compose.yml`, `api/src/main.rs` |
| API lifecycle/route contract | [API runtime and contract](api/runtime-and-contract.md) | `api/src/main.rs`, `api/src/routes/mod.rs` |
| Identity/authorization/SSO | [Identity and access](api/identity-and-access.md) | `api/src/auth.rs`, `api/src/tfa.rs`, `api/src/routes/` |
| Devices, address books, audits | [Client and audit domains](api/devices-addressbooks-audits.md) | `client.rs`, `admin_ab.rs`, `admin_audits.rs` |
| Generated client setup | [Client configuration](api/client-configuration.md) | `admin_client_config.rs`, `admin_relay.rs` |
| Administration/integrations | [Administration and integrations](api/administration-and-integrations.md) | `admin_*.rs`, `geoip.rs`, `smtp.rs` |
| MySQL model | [Persistence schema](persistence/schema.md) | `api/src/db.rs` |
| React console | [Admin console](web/admin-console.md) | `web/src/App.tsx`, `web/src/api.ts` |
| UI implementation rules | [Design system](web/design-system.md) | `docs/design-system/MASTER.md` |
| Compose/container operations | [Compose and containers](operations/compose-containers.md) | Compose files and Dockerfiles |
| GKE/CI/automation | [GKE deployment and CI](operations/gke-and-ci.md) | `deploy/gke/`, `.github/workflows/` |
| Zeabur | [Zeabur deployment](operations/zeabur.md) | `zeabur/template.yaml` |

## Task router

| Intent | Read/change owners | Focused validation |
|---|---|---|
| Add/change HTTP endpoint | [API runtime](api/runtime-and-contract.md), relevant API domain page, `api/src/routes/mod.rs` | `cd api && cargo test --test api_test -- --test-threads=1` with test MySQL |
| Change login, roles, TOTP, LDAP/OIDC/SAML | [Identity and access](api/identity-and-access.md) | `cd api && cargo test --lib`; integration suite for router behavior |
| Change client config, relay choice, deployment bundle | [Client configuration](api/client-configuration.md) | focused API/helper tests, then integration suite |
| Change address books/devices/audits | [Client and audit domains](api/devices-addressbooks-audits.md), [schema](persistence/schema.md) | serialized API integration suite |
| Add console page or UI behavior | [Admin console](web/admin-console.md), [Design system](web/design-system.md) | `cd web && npm run lint && npm run build` plus manual accessibility states |
| Change tables/schema startup | [Persistence schema](persistence/schema.md) | test MySQL integration suite; assess upgrade idempotence |
| Change Compose/Docker | [Compose and containers](operations/compose-containers.md) | build affected image; check health/proxy/ports |
| Change GKE/CI/automation | [GKE deployment and CI](operations/gke-and-ci.md) | manifest reference review and CI-equivalent checks |
| Change Zeabur template | [Zeabur deployment](operations/zeabur.md) | template wiring, forwarded port, volume, and DNS review |

## Baseline development checks

```bash
cd api && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test --lib
cd web && npm ci && npm run lint && npm run build
```

The API integration suite needs `TEST_DATABASE_URL` pointing at a disposable MySQL database and must be serialized: `cargo test --test api_test -- --test-threads=1`. CI is the canonical complete command sequence in [GKE deployment and CI](operations/gke-and-ci.md).

## Backlog

No evidence-blocked substantial repository areas were deferred. External IdP, LDAP, SMTP, GeoIP-provider, and webhook integrations have implementation/settings coverage but no repository-controlled end-to-end external-service test harness; see [Administration and integrations](api/administration-and-integrations.md).
