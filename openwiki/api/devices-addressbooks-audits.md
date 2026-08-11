---
type: API domain
title: Devices, address books, and audits
description: RustDesk client compatibility flows for device state, address-book sharing, audit events, and client configuration.
tags: [devices, address-books, audit]
---

# Devices, address books, and audits

`routes/client.rs` implements the custom HTTP surface used by RustDesk clients. The custom server does not replace `hbbs`/`hbbr`; it manages the identity-adjacent state that those official transport services do not own.

## Device lifecycle and compatible calls

Successful `/api/login` calls `register_device`, upserting the device's owner, metadata, and last-online time. `POST /api/heartbeat` and `/api/sysinfo` are intentionally unauthenticated compatibility calls that upsert device metadata, `last_online`, and source `last_ip`; their duplicate-update path preserves an existing owner. `/api/sysinfo_ver` accepts loose input and returns `1.0.0`.

JWT-protected `/api/devices/cli` and `/api/devices/deploy` register CLI/deployment devices. Deployment reads the saved preset and can create/update personal-address-book peer/tag/alias/password/note metadata. Console `admin_devices.rs` listing/status/group/delete operations require corresponding `devices:*` permissions; history returns an empty log list for an unknown GUID and clamps `limit` to 1–500 with nonnegative offset. `GET /api/peers` (`accessible_peers`) and `GET /api/device-group/accessible` (`accessible_device_groups`) take a separate admin versus non-admin path: non-admin output is limited to enabled targets granted by ownership, shared user group, directed `group_access`, or direct/group `device_group_access`. Their `current` defaults to 1 and is floored at 1; `pageSize` defaults to 100 and is clamped to 1–500; saturated multiplication prevents an out-of-range offset. `disable_accessible_devices` short-circuits compatible visibility to empty.

## Address-book data model and access

An `address_books` profile has a unique `peers` database row whose `data` is the complete JSON address-book blob. `find_or_create_ab` lazily creates a caller's personal book; legacy `POST /api/ab/get` deliberately returns a double-encoded `data` string and `/api/ab` overwrites that raw compatible payload. Blob normalization ensures object-shaped `peers`, `tags`, and trash collections. Newer profile/tag/peer routes load the same authorized blob.

```mermaid
flowchart TD
  Client["Client or console"] --> Auth["Authenticate and load address book"]
  Auth --> Access["Owner admin or share permission"]
  Access --> Blob["Normalize JSON peer tag and trash blob"]
  Blob --> DB["Persist one peers row"]
  DB --> Client
```

The flow shows the normal authorized mutation path. Legacy client compatibility endpoints and console APIs share the same persisted blob.

Owner/admin access level is 3; shared permissions are strictly validated as `read=1`, `write=2`, or `control=3`. User sharing overrides group sharing, which overrides everyone; strongest permission wins within a chosen scope. `everyone` needs special replacement because MySQL unique indexes do not treat null target IDs as duplicates. Listing/sharing administration requires the appropriate `ab:list`/`ab:share` console permissions; blob writes require access level 2 or greater. Non-admin group sharing is gated by `allow_share_ab_cross_group`. Tag rename updates peer tag references; peer/tag deletion moves items to blob trash, restore rejects active duplicate peer IDs, and purge responds `204`.

## Audits, exports, API tokens, and alarms

`POST /api/audit/{conn,file,alarm,console}` accepts client uploads without JWT. `insert_audit` resolves submitted device ID to known device/owner IDs where possible; caps `action` at 64 characters, serialized `detail` at 4,000, and note at 500; and uses the unique nonce to turn retries into updates rather than duplicate rows. Alarm events asynchronously invoke `admin_alarm_rules::fire` after persistence.

Console readers need `logs:view`; non-admins can see only their records or owned-device records unless `only_admin_can_view_logs` overrides delegated viewing. CSV export restricts kinds and paging and neutralizes cells beginning `=`, `+`, `-`, or `@`. API-token querying uses `X-API-Token`; plaintext exists only in the create response and stored verification uses Argon2 hashes.

Alarm rules match enabled kind and optional severity, deduplicate each device/action for five minutes in process memory, then send configured email and/or webhook asynchronously. Delivery failures do not fail the original audit upload; a rule test endpoint reports immediate send outcomes. Restart clears dedupe state.

## Client configuration and validation

Relay/client configuration is described canonically in [Administration and integrations](administration-and-integrations.md). This domain consumes it to return `config.json`, device-specific relay selection, and deployment bundles.

Named MySQL integration coverage: `unauthenticated_audit_upload_is_visible_and_deduplicated`, `only_admin_log_switch_blocks_delegated_role`, `audit_csv_and_api_token_query`, and `alarm_rules_crud` establish ingestion/retry, log scope, export/query, and alarm-error behavior. `ab_share_permission_flow`, `ab_tags_and_peers_crud`, and `current_client_address_book_protocol` cover sharing/persistence/protocol; recycle-bin tests cover restore/purge. `accessible_group_endpoints_and_device_datetime` and `device_group_access_controls_visibility` cover compatible visibility and grants. Preserve exact response shape—including intentionally empty successful action responses—when changing this surface.
