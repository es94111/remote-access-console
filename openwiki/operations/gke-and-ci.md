---
type: operations guide
title: GKE deployment and CI
description: Kubernetes workload/network topology and the CI, image publishing, and security validation pipeline.
tags: [gke, ci, kubernetes]
---

# GKE deployment and CI

`deploy/gke/` is a Kubernetes deployment variant, while `.github/workflows/` provides the verification and delivery pipeline. Read this with [Compose and containers](compose-containers.md) and [Zeabur deployment](zeabur.md), because their RustDesk networking and key persistence choices differ.

## GKE topology

`workloads.yaml` creates `mysql`, `api`, `web`, and a single `rustdesk-core` deployment. MySQL and RustDesk core use `Recreate` with ReadWriteOnce PVCs (`mysql-data` 10Gi and `rustdesk-data` 1Gi), so scaling/replacement must respect single-writer storage. API and web are one replica each in this manifest; their probes use `/api/login-options` and `/` respectively.

`networking.yaml` defines three external regional L4 services sharing `rustdesk-server-ip`: hbbs TCP (21115, 21116, 21118), hbbs UDP (21116), and hbbr TCP (21117, 21119). `externalTrafficPolicy: Local` preserves local traffic handling. The core container exposes all these ports and mounts its persistent RustDesk data at `/data`.

GKE secret/config references are deployment inputs, not repository values. Maintain exact secret keys and config-map keys when changing environments; do not copy operational secrets into docs or manifests.

## HTTPS administrative edge and lifecycle

`admin-edge.yaml.example` is an optional Caddy edge intended to share `rustdesk-server-ip` with the L4 RustDesk services. Before applying it, replace `REPLACE_WITH_PUBLIC_DOMAIN` and ensure public DNS resolves to that IP so Caddy can obtain certificates. It exposes TCP 80/443, reverse-proxies to `web:80`, applies HSTS, `nosniff`, `DENY` frame policy, and strict referrer policy, and persists Caddy data at `/data` through the `caddy-data` ReadWriteOnce PVC. Its `Recreate` strategy is therefore a deliberate single-writer constraint.

For a controlled update, back up MySQL and the persistent RustDesk core data first; record deployed image digests; update one service; wait for its rollout/probes; validate web/API and RustDesk registration/relay paths; then update the checked-in image reference. Prefer immutable tags/digests to `latest`. `kubectl rollout undo` cannot guarantee a prior image when both revisions use a mutable tag; MySQL version reversions may require restore rather than rollback. These procedures are sourced from `docs/GKE_DOCKER_IMAGE_UPDATE.md`; adapt cluster/domain values rather than copying example environment-specific values.

## CI and release evidence

`ci.yml` runs on pushes to `main` and pull requests:

1. Starts MySQL 8 with a test database.
2. In `api`, runs `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`, `cargo test --lib`, then serialized `cargo test --test api_test -- --test-threads=1` with `TEST_DATABASE_URL`.
3. Runs `cargo audit`.
4. In `web`, runs `npm ci`, `npm run lint`, `npm run build`, and high-severity `npm audit`.

The integration suite is meaningful deployment evidence because it uses `db::init_pool`, resets/seeds MySQL, builds the actual router, and asserts route contracts including authorization, retries, and configuration behavior.

`docker-publish.yml` builds both API and web contexts on main, tags latest/short SHA and tags on version refs, logs in to Docker Hub using GitHub secrets, then scans the produced images with Trivy and fails on unfixed HIGH/CRITICAL findings.

## Repository maintenance automation

`dependabot-auto-merge.yml` runs on `pull_request_target`, only when `github.actor` is `dependabot[bot]`. It has pull-request/content write permissions and approves plus enables squash auto-merge only for semver minor or patch metadata. Major/dependency changes outside that condition remain for human review; because the trigger has repository write scope, preserve the actor and update-type guards when editing it.

`openwiki-update.yml` runs manually and daily. It checks out full history, installs pinned Node/OpenWiki/Mermaid/jsdom tooling, runs `openwiki code --update --print` with repository secrets, then creates/updates the `openwiki/update` PR. Its add-paths include `openwiki`, `AGENTS.md`, `CLAUDE.md`, and the workflow itself, so reviewers should inspect the generated documentation and these maintenance artifacts before merge. It is documentation automation, not application validation.

## Safe change routing

- Change Kubernetes ports, probes, claims, or service selectors: inspect `workloads.yaml` and `networking.yaml`, then validate YAML/environment references against deployment docs.
- Change API/web behavior: run focused local checks first, then the CI-equivalent suite.
- Change image build inputs: build the affected Dockerfile and confirm publishing matrix context still matches it.

The pinned GKE images and Compose image/tag policy are independently maintained configuration; avoid assuming they release in lockstep.
