---
type: architecture
title: Runtime architecture
description: Service topology and runtime boundaries for the self-hosted RustDesk management stack.
tags: [architecture, rustdesk, deployment]
---

# Runtime architecture

This repository is a deployment and management layer around the official RustDesk connection services. It does **not** implement Server Pro, alter RustDesk binaries, or own the rendezvous/relay protocol. The custom `api` service owns identity, administration, address books, devices, audit records, and configuration; `web` is its React administration client.

```mermaid
flowchart TD
  Client["RustDesk client"] --> HBBS["hbbs ID and rendezvous"]
  Client --> HBBR["hbbr relay"]
  Client --> API["Axum API port 21114"]
  Browser["Administrator browser"] --> Web["nginx and React web"]
  Web --> API
  API --> MySQL["MySQL"]
  API --> GeoIP["GeoIP provider and local database"]
  API --> External["SMTP Zeabur LDAP OIDC SAML webhook"]
```

The diagram shows runtime ownership, not a claim that all external integrations are configured.

## Components and boundaries

| Component | Owner and entrypoint | Responsibility | Boundary |
|---|---|---|---|
| `hbbs` | Official `rustdesk/rustdesk-server` image | ID registration, rendezvous, NAT traversal | Does not know application users, tokens, address books, or MySQL data. |
| `hbbr` | Official image | Relays remote-desktop traffic | Does not persist application data. |
| `api` | `api/src/main.rs`, `routes::build_router` | Custom HTTP protocol and management API | Connects to MySQL; starts GeoIP refresh and audit-retention workers. |
| `web` | `web/src/main.tsx`, `App` | Browser console | Stores bearer session locally and proxies `/api/` through nginx in containers. |
| MySQL | `api/src/db.rs::init_pool` | Application state | Schema is executable migration code, not files under `api/migrations/`. |

## Startup and request ordering

`main` loads fail-closed configuration, opens the SQLx pool, runs schema creation/upgrade checks, ensures an administrator exists if none exists, creates `AppState`, then serves Axum with CORS and tracing. Compose waits for MySQL health before `api`, and waits for API health before `web` and `hbbs`. See [Compose and containers](../operations/compose-containers.md).

A browser request normally traverses `web` nginx → `/api/` proxy → Axum → MySQL. A RustDesk client separately connects to `hbbs`/`hbbr` for transport and calls custom compatibility endpoints for login, address books, device heartbeats, and audit uploads. The API's error contract is always `{"error":"..."}`; this is part of client compatibility.

## Trust boundaries and intentional tradeoffs

- `AuthUser` validates a bearer JWT **and** compares its `ver` claim to `users.token_version`; force logout therefore revokes already-issued tokens.
- Administrative access is server-enforced by `AdminUser`/`ConsoleUser` plus `require_perm`; the web sidebar is only a convenience filter.
- `heartbeat`, `sysinfo`, and client audit uploads intentionally allow no JWT to accommodate RustDesk background behavior. Their submitted device identifiers determine association; treat the public API perimeter accordingly.
- OIDC/SAML login state and alarm notification deduplication are process-local. A restart clears them, and multiple API replicas do not share them.

Focused integration tests construct the real router against a reset MySQL database and prove client login/address-book round trips, authorization failures, public audit retry deduplication, and configuration behavior. Their setup is described in [Schema and persistence](../persistence/schema.md); CI runs them serially.

## Deployment variants

- [Compose and containers](../operations/compose-containers.md): local/default five-service topology with shared hbbs/hbbr key volume.
- [GKE and CI](../operations/gke-and-ci.md): Kubernetes workloads, L4 RustDesk services, persistent claims, and pipeline evidence.
- [Zeabur deployment](../operations/zeabur.md): template-specific port forwarding, domains, independent RustDesk volumes, and key handling.
