---
type: operations guide
title: Compose and containers
description: Default Docker Compose topology, public ports, persistent data, local image builds, and service health ordering.
tags: [docker, compose, operations]
---

# Compose and containers

`docker-compose.yml` is the default local/self-hosted topology. It runs official RustDesk `hbbs` and `hbbr`, custom `api` and `web` images, and MySQL 8.4.11 on a bridge network. The base Compose file pulls published images; `docker-compose.build.yml` overlays local source builds.

## Services and exposed ports

| Service | Public ports | Persistent mount | Dependency/health |
|---|---|---|---|
| `hbbs` | 21115 TCP, 21116 TCP/UDP, 21118 TCP | `./data/hbbs:/root` | Waits for healthy API. |
| `hbbr` | 21117 TCP, 21119 TCP | same `./data/hbbs:/root` | Shares hbbs keys. |
| `api` | 21114 TCP | `./data/geoip:/data/geoip` | Waits for healthy MySQL; probes `/api/health`. |
| `web` | 8080 host to 80 | none | Waits for healthy API; probes `/`. |
| `mysql` | no host mapping | `./data/mysql:/var/lib/mysql` | `mysqladmin ping` healthcheck. |

`hbbs` uses `hbbs` without `-r`, deliberately avoiding a container-local relay name being sent to remote clients. `hbbr` shares the hbbs `/root` key volume. The custom services have no authority over relay transport data. See [Runtime architecture](../architecture/overview.md) for ownership boundaries.

## Configuration and safety

The compose environment passes database connection values, required JWT/admin credentials, CORS, SMTP/provider fields, public ID/API/relay coordinates, GeoIP behavior, and federation/LDAP fallback values into `api`. Copy `.env.example` to a private `.env` and set secret-bearing values without committing them. The application refuses startup when `JWT_SECRET` or `ADMIN_PASS` is absent/unsafe.

API health is `GET /api/health`; Compose service ordering is based on health conditions, not merely container start. Check that endpoint, web root, and MySQL health before exposing external ports after rollout.

## Build and validation

The API Dockerfile compiles release Rust in a `rust:1.96` builder then runs a copied binary in `debian:bookworm-slim`. The web Dockerfile runs `npm run build` in Node 22 then serves static output through nginx, whose `/api/` proxy targets `api:21114`.

For source changes:

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build
```

The narrow checks are `cd api && cargo test --lib`, the database-backed integration command in [API runtime and contract](../api/runtime-and-contract.md), and `cd web && npm run build`. CI adds linting/audits; see [GKE and CI](gke-and-ci.md). Docker Compose behavior itself is configuration evidence; no Compose integration test was found.
