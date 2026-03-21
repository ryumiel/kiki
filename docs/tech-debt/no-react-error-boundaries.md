# No React Error Boundaries

## Status

Resolved

## Affected Modules

- `desktop/src/`

## Impact

Any unhandled error during React rendering crashes the entire application to a white screen with no user-facing feedback. The user must force-quit and restart. No error information is captured or logged.

## Why It Exists

The desktop frontend was built rapidly with focus on feature surfaces (views, stores, hooks). Error boundaries are invisible infrastructure that only matter when things go wrong, so they were not prioritized during initial development.

## Suggested Cleanup Direction

1. Add a root `<ErrorBoundary>` wrapping `<App />` in `main.tsx` with a fallback UI that shows the error message and a "Reload" button.
2. Add per-view error boundaries around each major tab/view component so a crash in one view doesn't take down the entire app.
3. Forward caught errors to the Rust backend via a Tauri command for persistent logging.

## Cleanup Trigger

Before any release to external users. A white-screen crash with no feedback is unacceptable for a production desktop application.

## Priority

High

## Resolution

A root `<ErrorBoundary>` now wraps `<App />` in `main.tsx`, catching any
unhandled render error with a full-screen fallback showing the error message and
a Reload button. Each of the 12 view tabs is additionally wrapped with a
per-view `<ErrorBoundary viewName="...">` so a crash in one view shows an inline
fallback with a Retry button instead of taking down the entire app.

Caught errors are forwarded to the Rust backend via a `log_frontend_error` Tauri
command for persistent logging. Tests cover root fallback rendering, view-level
fallback rendering, and recovery after retry.

## Related Docs

- [desktop/README.md](../../desktop/README.md)
- [docs/arch/ui-observability.md](../arch/ui-observability.md)
- [desktop/src/components/ErrorBoundary.tsx](../../desktop/src/components/ErrorBoundary.tsx)
- [crates/kiki-desktop/src/commands/diagnostics.rs](../../crates/kiki-desktop/src/commands/diagnostics.rs)
