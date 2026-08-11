---
type: product boundary
title: Product scope and compatibility boundaries
description: Supported self-hosted RustDesk management capabilities and explicit limits relative to RustDesk Server Pro and transport-layer control.
tags: [product-scope, compatibility, rustdesk]
---

# Product scope and compatibility boundaries

This repository combines official open-source RustDesk `hbbs`/`hbbr` transport with a custom Rust API, React console, and MySQL. It is not RustDesk Server Pro and does not include official licensing, signing, build services, or Pro transport capabilities.

## What the custom stack owns

The API/console manage users, groups, device records, address books, audit ingestion/browsing, TOTP, OIDC/SAML/LDAP configuration, SMTP, relay metadata, branding, invitations, administrative roles, and client configuration bundles. [Runtime architecture](overview.md) separates that data-plane management ownership from the upstream connection transport.

## Explicit non-equivalences

- Strategies and control roles can be created and assigned but are metadata/UI in OSS mode; open-source `hbbs`/`hbbr` do not receive or enforce them.
- Relay choice occurs when configuration is generated/applied, not as continuous Pro-like nearest-relay selection during a session.
- The transport layer does not know custom user/device/permission records, so this stack cannot provide rendezvous ACLs, immediate live-session termination, or connection-layer enforcement from its API state.
- API tokens are limited to read-only audit querying, not a full Pro resource/scope/CLI API.
- The deployment bundle is not a custom-client binary generator and does not modify official executable identity, icon, package identity, signing, or license.
- Browser remote control/Web Client and its TLS/WSS reverse proxy are not supplied merely because WebSocket ports are exposed.

Choose Server Pro or separate controlled upstream build/signing workflows when those features are required. Never claim that locally managed metadata implies enforcement by `hbbs`/`hbbr`.

## Evidence and change review

The boundary is stated in `docs/PRO_FEATURE_GAPS.md` and reflected in `admin_strategies.rs`/`admin_control_roles.rs`. Integration tests validate custom API behavior; they cannot validate unavailable upstream Pro behavior. Any feature proposal that crosses this boundary must name the upstream service/change that would receive and enforce it, rather than adding only console/API persistence.
