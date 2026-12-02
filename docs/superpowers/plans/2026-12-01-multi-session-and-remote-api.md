# Multi-Session Live Backend & Secure Remote API Implementation Plan

> **For agentic workers:** Execute backend (Tasks 1–5) and frontend (Tasks 6–10) in parallel on disjoint trees (`crates/` vs `apps/control-room/`), then run OpenAPI codegen sync (Task 11) and full E2E browser verification + PPTX report (Task 12).

**Goal:** Enable multiple concurrent live sessions in one `fullmag-api` process (`/v2/sessions/{session_id}/...` + backwards-compatible `/v2/sessions/current/...`), unlock FEM GPU scratch authoring, and add iframe-free secure Remote Backend API connections (Direct TCP/IP & Microlab `container_admin2`) with color-coded remote tabs and zero inactive-tab resource burn in Control Room.

**Architecture:** Extract all per-session state from `AppState` into `LiveSessionContext` stored in `RwLock<HashMap<String, Arc<LiveSessionContext>>>`, fronted by a URI-prefix rewrite + task-local `RequestedSessionTarget` middleware so all 267 routes and 243 `Path(...)` extractors remain zero-duplication. On the frontend, parameterize `ControlRoomApi` and `RealtimeClient` with `(baseUrl, sessionId, authToken, credentialsMode)` supporting arbitrary path prefixes (`https://host/prefix/v2/sessions/{id}/...`), add the Home "Connect Remote Backend" modal and distinctly colored remote tab (no iframes), and isolate same-origin cross-tab storage.

**Tech Stack:** Rust (`axum 0.7`, `tokio`, `tower-http`, `utoipa`), TypeScript/React 19 (`Next.js 16`, `openapi-fetch`, `vitest`).

**Spec:** `docs/superpowers/specs/2026-12-01-multi-session-and-remote-api-design.md`

## Global Constraints
- Keep `/v2/sessions/current/...` 100% backwards-compatible for CLI, Python DSL, and OpenAPI gates (`generate-openapi-v2.mjs`, `generate-v2-client.mjs`).
- Zero iframes for multi-session or remote tabs; pure API (`fetch` + `WebSocket`).
- Never store auth tokens in `localStorage`, URL query strings, or browser history (memory / `sessionStorage` only).
- Never hold the outer `live_sessions` map lock across `.await` or I/O.
- Keep `pnpm run check:api-hygiene` green (no hand-built `"/v2/` strings or `fetch(` outside `src/kernel/api/**`).

## Review Focus
- Explicit `session_id` with URL-encoded characters or unknown ID must cleanly return `404 session_not_found` without touching `current_session_id`.
- Creating a second session (`POST /v2/sessions` with `replace_current: false` or default) must NOT evict the first session's state, display, or projector.
- Remote `baseUrl` with a non-root path prefix (e.g. `https://www.amucontainers.zfns.eu.org/@mateuszz/fullmag/backend_1/`) must normalize trailing slashes and produce valid REST (`.../v2/...`) and WS (`wss://.../v2/sessions/{id}/events/ws`) URLs.
- Switching away from a tab must pause/unmount its WebGL viewport and close its WS stream so inactive tabs burn zero GPU/network resources.
- Two browser tabs on the same origin must have distinct visualization `client_id`s and independent analysis views.

---

### Backend Track (`crates/fullmag-runner`, `crates/fullmag-api`)

- [ ] **Task 1: Unlock FEM GPU scratch authoring**
  - Modify: `crates/fullmag-runner/src/capabilities.rs` (`scratch_authoring_capabilities`: add `("fem", "gpu", "double") => Some(capabilities_for_fem_engine(FemEngine::NativeGpu))`)
  - Modify: `crates/fullmag-api/src/router_v2/handlers/sessions/create.rs` (update error message)
  - Update test: `crates/fullmag-api/src/router_v2/tests.rs`

- [ ] **Task 2: Extract `LiveSessionContext` & per-session map on `AppState`**
  - Modify: `crates/fullmag-api/src/types.rs` (define `LiveSessionContext`, add `live_sessions: Arc<RwLock<HashMap<String, Arc<LiveSessionContext>>>>`, `current_session_id: Arc<RwLock<Option<String>>>`, `live_session_projectors: Arc<Mutex<HashMap<String, CancellationToken>>>`)
  - Modify: `crates/fullmag-api/src/live_field_demand.rs` (move `RECENT_FIELD_REQUESTS` per-session or key by `session_id`)
  - Provide helper methods on `AppState` (`resolve_live_session()`, `get_live_session(id)`, `current_live_session()`, `insert_live_session(...)`, `remove_live_session(id)`) so locks are only held for `Arc::clone`.

- [ ] **Task 3: Add `session_target` URI-rewrite middleware, session CRUD, and per-session projector**
  - Create: `crates/fullmag-api/src/router_v2/middleware/session_target.rs` (inspect `/v2/sessions/<id>/...`, set task-local `RequestedSessionTarget`, rewrite URI prefix to `/v2/sessions/current...` for non-`current`/non-`previews` IDs)
  - Modify: `crates/fullmag-api/src/router_v2/handlers/sessions/create.rs` (allow creating concurrent live sessions without evicting existing ones when `replace_current: false`; add `DELETE /v2/sessions/{session_id}`)
  - Modify: `crates/fullmag-api/src/router_v2/mod.rs` (`GET /v2/sessions` lists all live slots; wire `DELETE /v2/sessions/:session_id` and middleware)
  - Modify: `crates/fullmag-api/src/live_accepted_projection.rs` & `src/live_accepted_execution.rs` (run projector per `LiveSessionContext` with cancellation token)

- [ ] **Task 4: Optional Bearer token auth middleware + CORS + OpenAPI post-processor**
  - Create: `crates/fullmag-api/src/router_v2/middleware/auth.rs` (enforce `FULLMAG_API_AUTH_TOKEN` when set on `/v2/*` HTTP + WS `fullmag.auth.<token>` subprotocol)
  - Modify: `crates/fullmag-api/src/router_v2/middleware/cors.rs` (allow `Authorization`, `x-fullmag-session-scope`, `x-request-id`, `x-fullmag-api-instance`, credentials when origin configured)
  - Modify: `crates/fullmag-api/src/openapi_v2.rs` (`add_explicit_session_id_paths` cloning `/v2/sessions/current*` → `/v2/sessions/{session_id}*`)

- [ ] **Task 5: Backend unit & integration tests**
  - Add tests in `crates/fullmag-api/src/router_v2/tests.rs` verifying 2 concurrent live sessions, explicit `/v2/sessions/{id}/...` isolation, `DELETE /v2/sessions/{id}`, Bearer auth middleware, and FEM GPU scratch creation.
  - Run `cargo test --locked -p fullmag-api --lib` and `cargo test --locked -p fullmag-runner --lib`.

---

### Frontend Track (`apps/control-room`)

- [ ] **Task 6: Path-prefix-safe, session-scoped, auth-aware `ControlRoomApi` & `RealtimeClient`**
  - Modify: `apps/control-room/src/kernel/api/apiRuntimeTarget.ts` (path-prefix-safe URL builder for REST + WS `wss://.../prefix/v2/...`)
  - Modify: `apps/control-room/src/kernel/api/ControlRoomApi.ts` (accept `sessionId`, `authToken`, `credentialsMode`; rewrite `/v2/sessions/current` → `/v2/sessions/{sessionId}` in the private transport wrappers + `requestBinaryResource`; attach `Authorization: Bearer` and `credentials`)
  - Modify: `apps/control-room/src/kernel/realtime/RealtimeClient.ts`, `RealtimeInvalidationBridge.ts`, `KernelProvider.tsx` (connect WS to `/v2/sessions/{sessionId}/events/ws` with optional `fullmag.auth.<token>` subprotocol; normalize `/v2/sessions/<id>/` in invalidation bridge; scope cache keys by `(apiBaseUrl, sessionId)`)

- [ ] **Task 7: Cross-tab `localStorage` isolation fixes**
  - Modify: `apps/control-room/src/kernel/visualization/useVisualizationClientAck.ts` (`localStorage` → `sessionStorage` for `fullmag.visualization.clientId`)
  - Modify: `apps/control-room/src/kernel/workspace/useAnalysisViewPreferencesHydration.ts` (remove live cross-tab `storage` listener)

- [ ] **Task 8: Multi-session local tabs & URL routing (`/session/<session_id>`)**
  - Modify: `apps/control-room/src/kernel/layout/tabRoutes.ts`, `TabRouteSync.tsx`, `WorkspaceShellClient.tsx`
  - Modify: `apps/control-room/src/kernel/resources/useSessionCollection.ts`, `sessionResourceIdentity.ts` (match bound `sessionId` against `collection.sessions` instead of requiring `current.length === 1`)
  - Modify: `apps/control-room/src/modules/start/home/ActiveSessions.tsx` (enable Open / Open in new tab / Close for all live sessions)

- [ ] **Task 9: Iframe-free Remote Backend connection store, Home modal, and color-coded Remote Tab**
  - Create: `apps/control-room/src/kernel/remote/remoteBackends.ts` (`RemoteBackendConnection` store in `sessionStorage`, never `localStorage`/URL; `testRemoteBackendConnection` via `ControlRoomApi`)
  - Create: `apps/control-room/src/modules/start/home/ConnectRemoteBackendDialog.tsx` (modal with Direct TCP/IP vs Microlab `container_admin2` modes, URL input with REST path preview, masked auth token, OAuth `credentials: "include"` toggle, custom label, Test & Connect)
  - Create: `apps/control-room/src/kernel/layout/RemoteBackendWorkspaceHost.tsx` (mounts a dedicated `KernelProvider` bound to the remote backend API — no iframe! — showing remote lobby with FDM/FEM GPU session creation + active sessions, and switching into full workspace; unmounts cleanly when tab is inactive so WebGL/WS = 0 in background)
  - Modify: `apps/control-room/src/modules/start/home/LaunchTiles.tsx`, `HomeSection.tsx`, `apps/control-room/src/kernel/layout/InstanceTabStrip.tsx` (add "Connect Remote Backend" tile, `+ Remote` button, and distinctly colored teal/cyan remote tabs with remote badge)

- [ ] **Task 10: Frontend verification**
  - Run `pnpm --dir apps/control-room run check:api-hygiene`, `pnpm --dir apps/control-room run typecheck`, `pnpm --dir apps/control-room run test`.

---

### Integration & E2E Track

- [ ] **Task 11: Sync OpenAPI (`pnpm run generate:api`) and build backend (CUDA + FEM GPU) + frontend**
- [ ] **Task 12: Run full E2E browser test (2 tabs: FEM GPU & FDM GPU on Py 300×300×5 nm, Bx = 5 mT, relax + rk45 1 ns), fix any discovered bugs, and generate PPTX report with screenshots.**
