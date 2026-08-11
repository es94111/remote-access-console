---
type: security domain
title: Identity and access control
description: Authentication, token revocation, TOTP, delegated permissions, visibility, invitations, and federation boundaries.
tags: [authentication, authorization, sso]
---

# Identity and access control

This domain joins `auth.rs`, `tfa.rs`, `routes/mod.rs`, `routes/client.rs`, and `admin_users`, `admin_roles`, `admin_groups`, `admin_tfa`, `admin_invites`, `admin_oidc`, `admin_ldap`, and `admin_saml` route modules. It controls both web-console and RustDesk-compatible login.

```mermaid
sequenceDiagram
  participant User
  participant API
  participant DB as MySQL
  User->>API: POST login credentials
  API->>DB: Load user and policy
  API->>API: Verify password and optional TOTP
  API->>DB: Check status IP rule token version
  API->>API: Sign seven day JWT
  API-->>User: token and user permissions
```

The sequence applies to successful local login; OIDC, SAML, LDAP, and email-code paths have additional external dependencies.

## Local credentials and tokens

Passwords use Argon2id. JWT claims are `sub`, `is_admin`, `ver`, and `exp`; local/admin login signs seven-day tokens. Every authenticated request rechecks `token_version` from the database, so `POST /api/users/:guid/force-logout` invalidates all earlier tokens by incrementing it. Disabling an account sets `status=0` and blocks login.

Both `/api/admin/login` and `/api/login` return a `tfa_required` continuation without a token when TOTP is enabled and no code is present. TOTP accepts a ±30-second window and alternatively consumes a one-time Argon2-hashed backup code. Global `tfa_enforced` denies users that have not enrolled. Reporting considers a TOTP enrollment older than 180 days expired; reviewed login logic does not reject it solely for that age.

The flows are intentionally similar, not identical. Client `/api/login` locates a local user by name **or email**, tries LDAP fallback/provisioning when local lookup/password verification does not succeed, and then applies disabled-status rejection, login-lock policy, required/enabled TOTP, and its `ClientIp` allowlist before device registration and token emission. It records failed login events; an IP/CIDR mismatch records an `ip_whitelist` alarm audit. Console `/api/admin/login` looks up by name only, has no LDAP/IP-allowlist branch, verifies password, then checks the five-minute login lock, disabled status, global/individual TFA state, and finally signs its response. Its success payload additionally loads delegated permissions. Both use seven-day JWTs; console success is `{access_token, type:"access_token", user:{name,display_name,is_admin,permissions}}`.

### TOTP administration lifecycle

`POST /api/admin/users/:guid/tfa/generate` stores a generated Base32 secret and returns that secret with an `otpauth://` provisioning URI, but does **not** enable TFA. `.../enable` requires a valid TOTP, then sets `tfa_enabled` and `tfa_enabled_at`; legacy enabled rows without that timestamp are not reported expired. Backup-code generation deletes prior rows, creates eight non-ambiguous 10-character codes, persists only hashes, and returns plaintext only in that response. Login consumes a matching unused code by marking it used. `.../disable` clears enabled state, secret, and timestamp and deletes every backup-code row.

## Delegation, groups, and device visibility

Administrators bypass permission checks. A non-admin's `users.role_id` points to `admin_roles.perms`, a comma-separated permission list loaded into login response and checked by `require_perm`. Keep web visibility in sync with the catalog, but never rely on it as access control.

Device/client visibility allows a non-admin when they own the target, share an owner group, have `group_access` from their group to the owner's group, or receive an explicit `device_group_access` grant as user/group. `disable_accessible_devices` returns no compatible visible peers/groups. Cross-group self access is rejected; grant insertion is idempotent. Details of device API output are in [Devices, address books, and audits](devices-addressbooks-audits.md).

## Invitations and federation

Invites store a random token, requested identity/role/group/admin state, expiry, and used flag. Registration requires a valid unused unexpired invite and current password policy, creates the account, then marks the invite used.

LDAP configuration is settings-first with environment fallback. Client password login can search/bind LDAP, safely escapes filter values, and auto-provisions or fills a local non-admin account after successful bind. OIDC and SAML are browser flows: both use process-local state with ten-minute expiry, provision/find local users, issue local JWTs, and deliver result data to `sessionStorage` for `LoginPage`. OIDC uses discovery/token/userinfo; SAML verifies the signed assertion before parsing its selected assertion identity. Process-local state is not shared between replicas.

## Focused tests and safe changes

Named integration coverage: `force_logout_invalidates_token` proves a formerly valid protected call becomes `401`; `ip_whitelist_blocks_login` proves deny then recovery after clearing; `tfa_enforced_blocks_login` covers global enrollment enforcement; `admin_login_requires_tfa_when_enabled` guards the web continuation; `tfa_generate_and_enable`, `tfa_status_includes_expired_flag`, and `tfa_wrong_code_returns_traditional_chinese` cover TOTP activation, status, and failure response. No dedicated integration test names backup-code consumption or TFA disable cleanup in the inspected suite; those source-backed transitions must receive focused coverage if changed. The suite also proves disabled users cannot log in, delegated roles receive allowed device access but `403` for ungranted user operations, and invites cannot be reused. Settings tests verify secret-bearing OIDC/LDAP reads are redacted; external IdP/LDAP calls are not end-to-end mocked. Update client and console login together when changing response type/field names.
