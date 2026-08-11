---
type: design system
title: Admin console design system
description: Source-backed visual, interaction, accessibility, and responsive implementation contract for the React console.
tags: [frontend, design-system, accessibility]
---

# Admin console design system

`docs/design-system/MASTER.md` is the governing frontend contract for `web/`. Use it before creating a page/component; a documented page-specific exception takes precedence. The console is intentionally a dense, minimal administration surface with dark mode treated as a first-class mode, not decorative UI.

## Tokens and shared components

Use semantic CSS variables from `web/src/styles/tokens.css`; pages and components must not hard-code hex colors or invent shadows. Use `--bg`/surface/text tokens, `--primary`, status token families, and navigation tokens. Status must include text/icon rather than color alone. Use system fonts—never remote Google Fonts—and monospace styling for IDs, GUIDs, IP/CIDR, keys, and backup codes.

| Need | Required owner |
|---|---|
| Icons | `components/Icon.tsx`; no emoji icons |
| Page/card/status | `components/Page.tsx` |
| Loading/error/empty/data | `components/Feedback.tsx`, especially `AsyncSection` |
| Labeled controls | `components/Form.tsx` |
| Dialog lifecycle | `components/Modal.tsx` |
| Overflow row actions | `components/ActionMenu.tsx` |

Every data region must represent loading, error with retry, empty with next action, and populated states through `AsyncSection`; do not leave a blank table or create an unstructured async state. One primary CTA per page; destructive actions require confirmation and danger styling.

## Accessibility and responsiveness

Keep visible `:focus-visible` treatment, 44×44px target size, visible labels, field-local errors with ARIA linkage, keyboard-operable controls, and a clear statement that one-time values are displayed once. Tables need a screen-reader caption and column scopes. `App.tsx` already provides the skip link, `aria-current` navigation, mobile drawer, and route-change focus to `#main`; new routes must preserve those assumptions.

Respect `prefers-reduced-motion`. At 900px the sidebar becomes a drawer; at 640px form controls prevent mobile zoom. Place wide tables in `.table-wrap`; never allow the page to scroll horizontally. Use `100dvh` rather than `100vh`.

## Theme lifecycle and checks

Theme is `system`, `light`, or `dark`; `index.html` applies it before the bundle, while `main.tsx` calls `initTheme` before first render. Verify contrast independently in both themes, including status/error UI.

Before delivery: check a 375px viewport for no horizontal scroll, all four async states, keyboard and focus behavior, no hard-coded colors/emoji/ad hoc shadows, and `npm run build`. The repository has build/lint CI but no browser interaction suite; these manual checks close that gap.

See [Admin console architecture](admin-console.md) for routing/session ownership.
