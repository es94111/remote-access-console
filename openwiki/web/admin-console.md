---
type: frontend application
title: Web administration console
description: React console composition, browser session behavior, route ownership, and API integration rules.
tags: [react, frontend, administration]
---

# Web administration console

`web/src/main.tsx` initializes the saved theme before first render, mounts React StrictMode, and supplies `BrowserRouter`. `App.tsx` is the composition root; `web/src/api.ts` is the sole typed API client for console pages.

## Routes and ownership

`App` permits `/login` and `/register` without a local token. All other paths render `Layout` only when its external-store session snapshot has a token; otherwise they navigate to `/login`.

| Route/page family | Primary API/domain |
|---|---|
| `/`, `/users`, `/devices`, `/audits` | Dashboard, account/device administration, and audit browsing |
| `/addressbooks`, `/groups`, `/roles` | Sharing, visibility grants, and delegated administration |
| `/strategies`, `/control-roles` | Persisted policy/control-role management |
| `/alarm-rules`, `/invites` | Notifications and onboarding |
| `/settings` | Auth/integration, relay, branding, bundle, and backup settings |

Each page consumes methods from `api`, not raw `fetch` directly, except blob downloads where `api.ts` still owns request creation. [Administration and integrations](../api/administration-and-integrations.md) maps these feature owners.

## Session and authorization

`api.ts` keeps the bearer JWT, permissions, admin bit, and display name under `rustdesk_admin_*` localStorage keys. Its `request` helper attaches `Authorization: Bearer ...`; on any `401`, it clears the local session. `subscribeSessionChanged` also observes storage changes from other browser tabs.

The navigation list in `App.tsx` hides destinations whose required permission is absent, while administrators see all. This is not security: routes still call API handlers that use server-side `ConsoleUser`/`require_perm`; a direct request without permission must yield `403`. This distinction is exercised in API integration tests for delegated device access versus forbidden user listing.

`LoginPage` supports local login and the TOTP continuation response (`type: "tfa_required"`). OIDC/SAML callback pages write one-time result material into `sessionStorage`; the login page reads it, commits the normal localStorage session, then navigates home.

## Branding and delivery

`BrandingProvider` fetches public `/api/branding`, applies document title and `--brand-primary`, and falls back to built-in branding when the request fails. It is deliberately available before login. `web/nginx.conf` serves the SPA fallback and proxies `/api/` to `api:21114`; Vite proxies the same prefix to `localhost:21114` for development.

## Validation

Use `cd web && npm run lint` for TypeScript checking and `cd web && npm run build` for the production bundle. CI runs `npm ci`, both commands, and `npm audit --audit-level=high`. There are no frontend test files in the inspected inventory; behavior-level console contracts are covered primarily through the API integration suite and type/build checks.
