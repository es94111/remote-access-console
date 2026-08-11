---
type: deployment guide
title: Zeabur deployment
description: Zeabur template topology, port forwarding and DNS, persistent RustDesk keys, generated defaults, and client setup.
tags: [zeabur, deployment, rustdesk]
---

# Zeabur deployment

`zeabur/template.yaml` defines a first-class deployment variant with five services: MySQL, `hbbr`, `hbbs`, API, and web. It is configuration evidence rather than executable repository test coverage.

## Wiring and public exposure

MySQL exposes internal TCP 3306 and persists `/var/lib/mysql`. API depends on MySQL and serves HTTP 21114. Web depends on API, receives `PUBLIC_DOMAIN`, exposes HTTP 80, and relies on its nginx image to proxy `/api/` to API.

`hbbs` depends on `hbbr` and starts `hbbs -r ${HBBR_HOST}:21117`. Both RustDesk services enable Zeabur port forwarding and keep **separate** `/root` volumes. `hbbs` forwards TCP 21115, TCP/UDP 21116, and TCP 21118; `hbbr` forwards TCP 21117 and TCP 21119.

Raw TCP/UDP forwarding cannot receive a Zeabur domain directly. After deployment, obtain each forwarded host/port from the platform. Optional `ID_SERVER_DOMAIN` and `RELAY_SERVER_DOMAIN` must have DNS A records pointing at the respective forwarded host; use those domain-plus-forwarded-port pairs in clients. `PUBLIC_DOMAIN` serves the HTTPS web/API coordinate.

## Data, credentials, and key lifecycle

The template generates database, JWT, and admin password defaults using Zeabur `${PASSWORD}` placeholders. Do not assume these are the same value as local Compose configuration; retrieve/manage them using the platform's environment controls.

On first start, hbbs auto-generates `id_ed25519` and `id_ed25519.pub` in its own persisted `/root` volume. Retrieve the public key using the hbbs service shell command `cat id_ed25519.pub`; clients need this key to register. Restart/redeploy preserves it as long as that volume remains. To rotate it, delete both key files from hbbs data and restart hbbs; every client must then receive the new public key.

The template starts hbbr without a key, the upstream default. To make hbbr validate a relay key, manually copy the hbbs pair into hbbr's distinct volume and add an appropriate `-k` command—this is not template default behavior.

## Client setup and divergence

Set the RustDesk client ID Server to the hbbs forwarded host/domain and forwarded 21116 port; set Relay Server similarly from hbbr/21117; set API Server to `https://<PUBLIC_DOMAIN>`; supply the retrieved hbbs public key.

Unlike Compose, hbbs and hbbr do not share a volume and raw ports are platform-forwarded instead of directly host-mapped. Unlike GKE, the template does not use shared static-IP L4 Kubernetes services; DNS must track Zeabur's forwarded hosts after a redeploy if they change. API/web still retain the same custom application topology and database ownership documented in [Runtime architecture](../architecture/overview.md).

Validate a deployment by confirming web login through the public domain, API proxy behavior, visible forwarded hbbs/hbbr ports, persistent hbbs key retrieval after restart, and a client registration with the matching key. No Zeabur-specific automated test exists in the repository.
