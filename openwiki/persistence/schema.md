---
type: data model
title: Schema and persistence
description: MySQL ownership, executable schema evolution, entity relationships, and persistence invariants.
tags: [mysql, schema, persistence]
---

# Schema and persistence

`api/src/db.rs::init_pool` owns the MySQL schema. It opens a SQLx pool capped at 10 connections, executes `run_migrations`, then runs `ensure_admin`. There are no SQL files under `api/migrations/`: schema evolution is executable `CREATE TABLE IF NOT EXISTS`, `ensure_column`, and `ensure_index` code. Treat changes there as production migrations.

```mermaid
erDiagram
  USERS ||--o{ DEVICES : owns
  USERS ||--o{ ADDRESS_BOOKS : owns
  ADDRESS_BOOKS ||--|| PEERS : stores_blob
  ADDRESS_BOOKS ||--o{ ADDRESS_BOOK_PERMISSIONS : shares
  USERS ||--o{ AUDIT_LOGS : creates
  DEVICES ||--o{ AUDIT_LOGS : associates
  USERS }o--|| ADMIN_ROLES : assigned
  USERS }o--|| USER_GROUPS : assigned
  DEVICES }o--|| DEVICE_GROUPS : assigned
  STRATEGIES ||--o{ USER_STRATEGIES : assigns
  CONTROL_ROLES ||--o{ USER_CONTROL_ROLES : assigns
```

The diagram omits nullable and derived relationships, but each entity and relationship comes from `run_migrations`.

## Ownership by domain

| Tables | Purpose and key constraints |
|---|---|
| `users`, `admin_roles`, `user_groups`, `invites`, `tfa_backup_codes`, `email_codes` | Identity and delegated authorization. User name/guid and invite token are unique; `token_version` supports revocation. |
| `devices`, `device_groups`, `group_access`, `device_group_access` | Device inventory and visibility. User deletion nulls device ownership; grants are unique by target tuple. |
| `address_books`, `peers`, `address_book_permissions` | One `peers` row per address book contains its JSON blob; sharing is relational. |
| `audit_logs`, `api_tokens`, `alarm_rules`, `email_logs` | Events and automation. `audit_logs.nonce` uniquely deduplicates retries; API-token plaintext is never stored. |
| `settings` | Global key/value configuration, including integrations and security policy. |
| `strategies`, assignment tables, `control_roles`, `user_control_roles` | Managed policy metadata. Assignment primary keys enforce one modeled strategy/control role per target. |

## Lifecycle and change rules

`run_migrations` is repeatable and uses information-schema checks for upgrades. `ensure_admin` creates a password-hashed configured admin only when no administrator exists. The seeded `Default` control role uses client-setting state values.

Retention is stored as `settings.audit_retention_days`; the worker in `main.rs` deletes expired `audit_logs` hourly and defaults to 90 days. Strategies and control roles are persisted management metadata, not a push channel to OSS `hbbs`.

1. Preserve unique constraints behind idempotency and cardinality: audit nonce, one peer blob, and assignments.
2. Put upgrade-safe changes in `run_migrations`; an uncalled SQL file is not a migration.
3. Re-check foreign-key cascades and set-null rules before deleting owners.
4. Do not expose stored integration secrets from settings APIs.

`api/tests/api_test.rs` resets tables in dependency-aware order, re-seeds the admin, and needs serialized execution (`--test-threads=1`). Its tests prove nonce deduplication, invitation one-time use, assignments, and persistence-backed authorization. Run: `cd api && TEST_DATABASE_URL=... cargo test --test api_test -- --test-threads=1`.
