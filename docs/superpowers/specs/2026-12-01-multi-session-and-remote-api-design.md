# Multi-Session Live Backend & Secure Remote API Connections (ADR 0069 Variant 2)

**Date:** 2026-12-01  
**Status:** Draft — awaiting approval

## 1. Intent & Why

Today, one `fullmag-api` process fronts exactly one live session (`/v2/sessions/current/...`), and multi-tab concurrency relies on ADR 0069's loopback port-scanning (`127.0.0.1:3197-3260`) plus cross-origin `<iframe>` embedding.

That model breaks down for the target HPC / Microlab (`container_admin2`) deployment, where a user launches **one** remote `fullmag-api` backend behind an HTTPS reverse proxy with a path prefix and OAuth/token authentication (for example: `https://www.amucontainers.zfns.eu.org/@mateuszz/fullmag/backend_1`). You cannot scan loopback ports or embed iframes across reverse-proxied HPC endpoints.

This design introduces:
1. **True multi-session support in a single `fullmag-api` process** (`/v2/sessions/{session_id}/...`, keeping `/v2/sessions/current/...` as a backwards-compatible alias).
2. **Secure, iframe-free remote API connections in Control Room**, launched from a new modal in **Home** (supporting Direct TCP/IP / HTTP(S) and Microlab modes with URL + auth token), opening as a **distinctly colored remote tab** with the full FDM/FEM session workflow.
3. **FEM GPU scratch session authoring** enabled in `scratch_authoring_capabilities` so FEM GPU and FDM GPU simulations can both be created and benchmarked E2E from the browser.

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
- Run multiple independent live sessions (e.g., FEM GPU and FDM GPU) concurrently inside **one** `fullmag-api` backend and **one** Control Room frontend — both across separate browser tabs and as tabs within one Control Room window — sharing GPU admission cleanly via `SessionStore` + `RuntimeService` + `HostResourceLedger`.
- Support arbitrary backend base URLs including non-root path prefixes (e.g. `https://host/@user/fullmag/backend_1`) for both REST (`/v2/...`) and WebSocket (`wss://.../v2/sessions/{id}/events/ws`).
- Provide a Home menu action ("Connect remote backend") with a modal for Direct TCP/IP (HTTP/HTTPS) and Microlab (`container_admin2`) endpoints, taking URL, optional auth token, and optional label, opening a visually distinct (color-coded) remote tab with full session creation/selection (FDM/FEM, CPU/GPU).
- Keep `/v2/sessions/current/...` 100% backwards-compatible for CLI, Python DSL (`fm.connect()`), and existing tests/OpenAPI gates.
- Eliminate same-origin `localStorage` cross-tab collisions (`fullmag.visualization.clientId`, `ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY` storage listener).

### Non-Goals (this milestone)
- Direct Microlab (`container_admin2`) container discovery/provisioning API (the modal includes the Microlab mode accepting the container endpoint URL + token/OAuth cookie; automated Microlab API integration is a follow-up).
- Rewriting all 243 Axum `Path(...)` extractors across handler signatures.
- Removing existing ADR 0069 local peer-instance discovery for multi-port local dev.

### Anti-Goals
- **No iframes** for multi-session or remote backend tabs — pure API (`fetch` + `WebSocket`).
- **No token leakage**: auth tokens must never be written to `localStorage`, URL query strings, or browser history (memory / `sessionStorage` only).
- **No cross-session state bleed**: field demand, frozen-spins previews, realtime WS broadcasts, display selection, and accepted-run projections must be strictly isolated per `LiveSessionContext`.

## 3. Approaches Considered

| Approach | Summary | Trade-offs | Decision |
|---|---|---|---|
| **A (Selected)** | Extract `LiveSessionContext` map on `AppState` + URI-prefix rewrite middleware (`/v2/sessions/{id}/...` → internal router with `RequestedSessionTarget` task-local) + parameterized `ControlRoomApi(baseUrl, sessionId, auth)` + iframe-free remote tab in Control Room | Zero duplication of 267 Axum routes and 243 `Path(...)` extractors; clean OpenAPI post-processor; fast path to full E2E verification | **Chosen** |
| **B** | Rewrite all 267 Axum routes and 243 `Path(...)` extractors to explicit `Path((session_id, ...))` | Pure Axum extractors, but massive diff across dozens of files and high regression risk before E2E | Rejected |
| **C (ADR 0069 iframes)** | Multiple backend processes on ports `3197-3260` embedded via `<iframe>` | Incompatible with single remote HPC/Microlab backend behind HTTPS path prefix + OAuth | Rejected |

## 4. Architecture & Detailed Design

### 4.1 Backend (`crates/fullmag-api` & `crates/fullmag-runner`)

1. **`LiveSessionContext` (`crates/fullmag-api/src/types.rs`)**:
   - Move all 25 per-session `current_*` fields from `AppState` (`current_live_state`, `accepted_run_reattach_identity`, `current_live_session_transition`, `current_live_session_epoch`, `current_live_connectivity`, `current_live_last_seen_unix_ms`, `current_live_preparation_receipt`, realtime event/replay/seq/pending/qos/policy fields, display selection/presentation, visualization acks, session clients, workspace selection/ribbon/layout, hysteresis bookmarks, control queue/responses/ledger/events/seq, `current_command_journal_revision`) plus `frozen_spins_previews` and `recent_field_requests` (from `live_field_demand.rs`) into `struct LiveSessionContext`.
   - On `AppState`, replace them with:
     - `live_sessions: Arc<RwLock<HashMap<String, Arc<LiveSessionContext>>>>`
     - `current_session_id: Arc<RwLock<Option<String>>>`
     - `live_session_projectors: Arc<Mutex<HashMap<String, CancellationToken>>>`
   - Keep process-global fields (`submit_store_root`, `readonly_result_archive`, `quantity_data_plane`, `request_scope_instance_id`, `session_previews`, etc.) on `AppState`.

2. **Zero-Duplication Session Routing Middleware (`router_v2/middleware/session_target.rs`)**:
   - Runs before `router_v2` route matching.
   - If request path is `/v2/sessions/current` or `/v2/sessions/current/...`: sets task-local `RequestedSessionTarget::Current`.
   - If request path is `/v2/sessions/<id>` or `/v2/sessions/<id>/...` where `<id>` is neither `"current"` nor `"previews"`: percent-decodes `<id>`, sets `RequestedSessionTarget::Explicit(id)`, and rewrites the URI prefix to `/v2/sessions/current...` so all 267 routes and 243 `Path(...)` extractors work unchanged.
   - `AppState::resolve_live_session()` returns `Result<Arc<LiveSessionContext>, ApiError>` (`404 session_not_found` if explicit ID does not exist).
   - `ensure_current_live_request_scope` validates `x-fullmag-session-scope` against the resolved `LiveSessionContext`.

3. **Session Lifecycle Endpoints**:
   - `POST /v2/sessions`:
     - When `replace_current: false` (or default when creating a new concurrent session), allocates a new `LiveSessionContext` in `live_sessions` without evicting existing sessions! Updates `current_session_id` only if none is set (or when `make_current: true` / `replace_current: true`).
     - When `replace_current: true`, replaces only `current_session_id` (preserving other explicit sessions).
   - `GET /v2/sessions`: returns all active sessions in `live_sessions` (marking the `current_session_id` entry with `current: true`).
   - `DELETE /v2/sessions/{session_id}`: cancels that session's projector task, removes its `LiveSessionContext` from `live_sessions`, and clears `current_session_id` if it pointed to that session.

4. **Per-Session Projector & Execution (`live_accepted_projection.rs`, `live_accepted_execution.rs`)**:
   - Spawn one projector task per `LiveSessionContext` with a `CancellationToken` (instead of one global loop), so two active sessions (FEM GPU + FDM GPU) project their accepted runs independently without blocking each other.
   - `live_accepted_execution` functions operate on `&LiveSessionContext` + `&AppState` (submitting independent `RunIntent`s into the shared `submit_store_root` where `SessionStore` retries `WRITER.lock` and `HostResourceLedger` serializes/schedules GPU access).

5. **OpenAPI Spec (`crates/fullmag-api/src/openapi_v2.rs`)**:
   - Add `add_explicit_session_id_paths(&mut doc)` post-processor before `normalize_operation_ids` to clone every `/v2/sessions/current{rest}` path to `/v2/sessions/{session_id}{rest}` with required path parameter `session_id`, plus `DELETE /v2/sessions/{session_id}`.

6. **Optional Remote Auth & CORS (`router_v2/middleware/auth.rs`, `cors.rs`)**:
   - If `FULLMAG_API_AUTH_TOKEN` is set in env, require matching `Authorization: Bearer <token>` on `/v2/*` HTTP requests (excluding `OPTIONS` preflight and `/healthz`) and accept `fullmag.auth.<token>` subprotocol (or `Authorization` header) on WebSocket upgrades.
   - Ensure `CorsLayer` allows `Authorization`, `x-fullmag-session-scope`, `x-request-id`, `x-fullmag-api-instance`, and reflects origin + `allow_credentials(true)` when configured for remote cross-origin clients.

7. **FEM GPU Scratch Authoring (`crates/fullmag-runner/src/capabilities.rs`)**:
   - Add `("fem", "gpu", "double") => Some(capabilities_for_fem_engine(FemEngine::NativeGpu))` to `scratch_authoring_capabilities` and update `create.rs` error message + `router_v2/tests.rs`.

### 4.2 Frontend (`apps/control-room`)

1. **Path-Prefix-Safe & Auth-Aware `ControlRoomApi` + `RealtimeClient`**:
   - Parameterize `ControlRoomApi` with `{ baseUrl, sessionId, authToken, credentialsMode }`.
   - Normalize `baseUrl` cleanly (strip trailing slash, preserve path prefix like `/@mateuszz/fullmag/backend_1`), joining `/v2/...` without clobbering the prefix.
   - Inside the 8 private transport helpers + `requestBinaryResource`, when `sessionId` is set, rewrite `/v2/sessions/current` → `/v2/sessions/${encodeURIComponent(sessionId)}`.
   - Attach `Authorization: Bearer <token>` when `authToken` is present, and `credentials: "include"` when enabled (for OAuth reverse proxies).
   - `RealtimeConnector` connects to `<wsBaseUrl>/v2/sessions/${encodeURIComponent(sessionId)}/events/ws` (converting `https://` → `wss://`, preserving path prefix, passing optional `fullmag.auth.<token>` subprotocol).
   - `RealtimeInvalidationBridge` normalizes `/v2/sessions/<id>/` ↔ canonical `/v2/sessions/current/` when matching resource prefixes.

2. **Home "Connect Remote Backend" Modal & Remote Tab UX**:
   - Add a launch tile / menu button in `HomeSection.tsx` / `LaunchTiles.tsx`: **"Connect Remote Backend"** ("Połącz ze zdalnym backendem").
   - Modal fields:
     - **Connection type**: `Direct TCP/IP (HTTP/HTTPS)` | `Microlab (container_admin2)`
     - **Backend URL**: e.g. `https://www.amucontainers.zfns.eu.org/@mateuszz/fullmag/backend_1` or `http://127.0.0.1:8081`
     - **Auth token (optional)**: password-masked Bearer token input (+ checkbox "Send browser cookies / OAuth credentials", checked by default for Microlab)
     - **Label (optional)**: custom tab name (defaults to hostname/path tail)
     - **"Test & Connect"** action: validates `GET <baseUrl>/v2/sessions` (with token/credentials), shows latency/status or actionable error, and opens a **Remote Tab**.
   - **Visual distinction for Remote Tabs** (`InstanceTabStrip.tsx`):
     - Remote tabs render with a distinct accent color (e.g., teal/cyan border + remote server badge/icon + `host` label) so users can immediately distinguish remote HPC tabs from local tabs.
     - Selecting a remote tab mounts a dedicated `KernelProvider` bound to that remote `RemoteBackendConnection` (no iframe!), showing a remote Home / session-picker view (Active Sessions on that backend + Create New Simulation FDM/FEM CPU/GPU) and opening directly into the full workspace once a session is created or selected.

   ```text
   Tab Strip:
   [ Home ] [ ● py-fem-gpu (local) ] [ ● py-fdm-gpu (local) ] [ 🌐 backend_1 · py-hpc (remote - teal accent) ] [ + Remote ]
   ```

3. **Multi-Session Local Tabs & Browser Tabs**:
   - URL supports `/session/<session_id>` (plus `?session=<session_id>` fallback).
   - Opening two browser tabs to `/session/<id-1>` and `/session/<id-2>` (or opening Home in Tab 2 and creating a new simulation) creates two independent live sessions on the same backend without replacing each other.
   - `ActiveSessions.tsx` enables "Open simulation" (and "Open in new tab" / "Close session") for **every** active live session in `GET /v2/sessions`, not just `session.current`.
   - `confirmedSessionResourceIdentity` matches the tab's bound `sessionId` against `collection.sessions` instead of requiring `current.length === 1`.

4. **Same-Origin Cross-Tab Isolation**:
   - `src/kernel/visualization/useVisualizationClientAck.ts`: switch `fullmag.visualization.clientId` from `localStorage` to `sessionStorage`.
   - `src/kernel/workspace/useAnalysisViewPreferencesHydration.ts`: remove cross-tab `window.addEventListener("storage", ...)` mutation so Tab 1's analysis view never overwrites Tab 2's live view.
   - Remote connection configs (and tokens) live in `sessionStorage` (or memory), never `localStorage` or URL query parameters.

### 4.3 UI & Backend Performance / Computational Efficiency

- **Single active WebGL & realtime stream per browser tab**: Switching in-app tabs cleanly unmounts/pauses the inactive tab's WebGL viewport, closes/pauses its live WebSocket stream, and halts its polling timers — zero background GPU/CPU/network burn from hidden tabs.
- **Scoped resource caching without invalidation storms**: `sharedResourceRuntimeStore` keys include `(apiBaseUrl, sessionId, epoch)`, so switching back to a previously opened session rehydrates cleanly without evicting or refetching unrelated sessions.
- **Lock-free hot path on the backend**: `AppState.live_sessions` map lock is held only for an `Arc::clone` lookup (never across `.await`, solver I/O, or serialization). Each `LiveSessionContext` owns its own independent locks and broadcast channel.
- **Zero-idle-churn projectors**: Per-session `live_accepted_projection` tasks back off when idle and cancel immediately on `DELETE /v2/sessions/{session_id}`; content-addressed `quantity_data_plane` and `DECODED_FIELD_CACHE` remain shared across sessions to avoid duplicate decoding.

## 5. Verification & E2E Plan

1. **Backend tests**: `cargo test -p fullmag-api` + `cargo test -p fullmag-runner` covering:
   - Creating 2 concurrent live sessions via `POST /v2/sessions` without eviction.
   - Reading/mutating `/v2/sessions/{id_a}/...` and `/v2/sessions/{id_b}/...` with zero cross-session bleed (state, display, WS events, field demand).
   - Backwards-compatible `/v2/sessions/current/...`.
   - Optional Bearer token auth middleware + CORS.
   - `scratch_authoring_capabilities("fem", "gpu", "double")` returning `Some(...)`.
2. **Frontend tests & gates**: `pnpm run generate:api`, `pnpm run check:api-hygiene`, `pnpm run typecheck`, `pnpm run test`.
3. **Browser E2E Benchmark (1 backend + 1 frontend, 2 tabs)**:
   - Tab 1: **FEM on GPU** — Permalloy (Py) 300 × 300 × 5 nm (1 cell through thickness), external field Bx = 5 mT → `relax`, then `rk45` for 1 ns.
   - Tab 2: **FDM on GPU** — Permalloy (Py) 300 × 300 × 5 nm (1 cell through thickness), external field Bx = 5 mT → `relax`, then `rk45` for 1 ns.
   - Executed sequentially (not simultaneously) across the two open tabs to verify resource sharing and zero conflicts.
   - Also verify the new "Connect Remote Backend" modal (testing against the running backend URL / token) and remote tab rendering.
   - Record all bugs/UX issues found, fix them, re-verify, and compile screenshots + benchmark comparison into a `.pptx` report.
