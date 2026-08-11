---
type: API domain
title: Administration and integrations
description: Managed settings, policy metadata, relay selection, outbound services, federation configuration, and operational limits.
tags: [settings, integrations, administration]
---

# Administration and integrations

This page is the canonical home for the administrative settings modules registered in `routes::build_router`. Every managed endpoint requires administrator or delegated `ConsoleUser` permissions; sensitive GET responses intentionally expose status flags rather than stored secrets.

## Managed administration domains

| Domain | Route module and persisted owner | Change invariant |
|---|---|---|
| Dashboard/users/devices | `admin_dashboard`, `admin_users`, `admin_devices` | Permission keys are server enforced and console actions are audit logged. |
| Strategies | `admin_strategies`, `strategies` + assignments | `settings` must parse as JSON; one strategy per user/device/device group; duplicate copies settings, not assignments. |
| Control roles | `admin_control_roles`, `control_roles` + `user_control_roles` | Permission state JSON uses `default`, `enabled`, or `disabled`; one control role per user. |
| General settings | `admin_settings`, `settings` | Password policy, audit retention, TFA, visibility/sharing switches, deployment preset, import/export. Import upserts and does not delete existing data. |
| API tokens/alarms | `admin_apitokens`, `admin_alarm_rules` | Tokens shown once and hashed; rule sends are decoupled from audit ingestion. |

Strategies and control roles are management metadata only. Source explicitly states OSS mode does not push either to clients through `hbbs`; do not represent them as enforced remote-control policy.

## Settings backup and restore

`GET /api/admin/settings/export` requires the settings-management authorization and returns a downloadable JSON attachment. Its `SettingsBackup` contains only `settings`, `admin_roles`, `strategies`, `control_roles`, and `alarm_rules`: it intentionally excludes users, devices, address books, audit logs, API tokens, and other business records. Export records a console audit event.

`POST /api/admin/settings/import` requires the same authority and is additive/non-destructive. It upserts settings by key, roles/strategies/control roles by GUID, and alarm rules by GUID without restoring database IDs. Entries missing a required GUID or name are skipped; import never deletes pre-existing rows. `settings_export_import_roundtrip` proves restoration of settings and alarm rules after deletion, while `settings_export_requires_auth` proves the protected boundary.

## Relay, GeoIP, and client configuration

Relay arrays persist in `settings.relay_servers`, with `RELAY_SERVERS` environment fallback. Hosts must be nonblank, ports nonzero, and regions normalize uppercase. Client selection priority is device-group `relay_region`, then device `last_ip` GeoIP country, then first configured relay, then legacy `RELAY_HOST` fallback.

`GeoIpResolver` reads a local mmdb database under an async lock. Refresh serializes updates, validates temporary downloads before rename, prefers MaxMind with a license and falls back to DB-IP, and leaves existing data intact on failure. Status exposes source/age/path and presence of a license, never its value.

Client configuration writes RustDesk keys such as `custom-rendezvous-server`, `relay-server`, `api-server`, `key`, and `custom-app-name`. The encoded configuration is reverse-base64url JSON compatible with client `ServerConfig.encode()`. Bundle generation returns config plus scripts/readme/manifest; it does not build, rename, sign, or include a RustDesk executable. Input validation forbids unsafe hosts/control characters and non-HTTP(S) explicit API URLs.

## SMTP, branding, and SSO settings

SMTP/Zeabur configuration reads database values first and environment fallback second. A blank secret update preserves existing secret. SMTP send runs blocking transport off the async runtime; Zeabur uses its HTTP service. Both record email logs, while public branding controls web login presentation, email subject branding, and client `custom-app-name`.

OIDC, LDAP, and SAML settings similarly redact secret/password/certificate fields. OIDC test reads discovery; LDAP test validates connection/bind; SAML test fetches/extracts metadata. They are diagnostics, not full external-login simulations. Refer to [Identity and access](identity-and-access.md) for actual federation login lifecycle.

## Focused validation

Tests cover strategy create/assign/update/duplicate, control-role assignment, settings policy and secret redaction, invalid blank relay rejection and region normalization, relay selection/client config generation, deployment bundle helpers, and alarm-rule error handling. They do not make real SMTP, provider, LDAP, OIDC, SAML, or GeoIP network calls. For each addition, add a route-level MySQL test when behavior changes and preserve redaction for secret-bearing GET payloads.
