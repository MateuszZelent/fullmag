# Multi-Layer GPU Selection & Session Reservation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans / TDD discipline task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Zaimplementować kompletny, spójny wielowarstwowy system inteligentnego wyboru i rezerwacji GPU (Python DSL, CLI, IR, planner, runner, host scheduler, API v2, Control Room UI) wspierający wybór na etapie Compute oraz tryb rezerwacji przy tworzeniu sesji.

**Architecture:** Kanoniczne `GpuResourcesIR` (rozszerzone o `selection_policy` i `allocation_mode`) łączy Python DSL, `SceneDocument`, `ProblemIR`, planner i eksport skryptów. Wspólny silnik inwentaryzacji/scoringu i plikowo-blokowany rejestr rezerwacji w `fullmag-runner` koordynują przydziały między procesami i instancjami Control Room, a OpenAPI v2 wystawia zasoby `/v2/platform/gpus`, `/v2/platform/gpus/recommend` i `/v2/sessions/current/gpu-reservation` dla jednego, spójnego UI w `apps/control-room`.

**Tech Stack:** Rust (`fullmag-ir`, `fullmag-plan`, `fullmag-authoring`, `fullmag-runner`, `fullmag-runtime-control`, `fullmag-api`, `fullmag-cli`), Python 3 (`packages/fullmag-py`, `docker/all-in-one/entrypoint.py`), TypeScript / React / Next.js 16 / Radix / shadcn (`apps/control-room`), OpenAPI v2 (`utoipa` + `openapi-typescript`).

**Spec:** `docs/superpowers/specs/2026-12-02-multi-gpu-selection-design.md`, `docs/adr/0090-multi-gpu-selection-and-session-reservation.md`

## Global Constraints

- Jeden publiczny Python DSL (`packages/fullmag-py`), jeden `ProblemIR`, jeden klient API v2, jeden szablon Inspectora, brak cichego fallbacku GPU → CPU.
- Wszystkie buildy i testy wykonywane wyłącznie w przypisanej grupie Docker Compose `fullmag-worktree-multi-gpu-selection-1e67dec308b101d9`.
- Brak ręcznej edycji wygenerowanych plików OpenAPI (`apps/control-room/src/kernel/api/generated/*`, `packages/fullmag-py/src/fullmag/client/_generated/*`).
- Zero bezpośrednich `fetch()` w komponentach React; pełna dostępność WCAG (4.5:1 tekst, 3:1 UI), oba motywy (dark + light) i wąski panel.
- Komunikaty commitów, komentarze kodu i identyfikatory po angielsku; dokumenty, raporty i plany po polsku.

## Review Focus

1. Heterogeniczny host (`sm_86` + `sm_75` przy buildzie `86-real`): `auto` musi odfiltrować niezgodną architekturę i nie wolno jej wybrać; wymuszenie niezgodnej karty musi dać czytelny błąd fail-closed.
2. Konflikt rezerwacji między dwoma właścicielami vs promocja własnej rezerwacji tej samej sesji na etapie Compute.
3. Osierocone rezerwacje po awarii procesu lub upływie TTL muszą być automatycznie sprzątane przy odczycie/zapisie pod blokadą plikową.
4. Pełny round-trip `SceneDocument` ↔ `ProblemIR` ↔ eksport kanonicznego skryptu Python przy jednoczesnym zachowaniu wstecznej kompatybilności istniejących scen/IR bez nowych pól.
5. Idempotencja i stabilność UI (`NewProblemDialog`, `Study > Execution`, Topbar Compute Popover): brak layout shift na kartach wyboru, brak zbędnego remountu Inspectora, pełna obsługa klawiatury i dostępności.

---

### Task 1: Dokumentacja kontraktów (`ADR 0090`, specyfikacja, `capability-matrix-v0.md`, `resource-first-control-room-api-v2.md`)

**Files:**
- Create: `docs/adr/0090-multi-gpu-selection-and-session-reservation.md`
- Create: `docs/superpowers/specs/2026-12-02-multi-gpu-selection-design.md`
- Create: `docs/superpowers/plans/2026-12-02-multi-gpu-selection.md`
- Modify: `docs/specs/capability-matrix-v0.md`
- Modify: `docs/specs/resource-first-control-room-api-v2.md`

- [ ] Zaktualizuj sekcje wyboru GPU i nowych zasobów API v2 w `capability-matrix-v0.md` oraz `resource-first-control-room-api-v2.md`.
- [ ] Zweryfikuj linki i spójność dokumentów.
- [ ] Commit: `docs(adr): add ADR 0090 and specs for multi-GPU selection and session reservation`.

### Task 2: `crates/fullmag-ir`, `crates/fullmag-plan`, `crates/fullmag-authoring` — kanoniczne IR, planowanie i provenance

**Files:**
- Modify: `crates/fullmag-ir/src/compute_resources.rs`, `crates/fullmag-ir/src/plan.rs`, `crates/fullmag-ir/src/lib.rs`, `crates/fullmag-ir/src/compute_resources_tests.rs`
- Modify: `crates/fullmag-plan/src/compute_resources.rs`, `crates/fullmag-plan/src/fdm.rs`, `crates/fullmag-plan/src/fem.rs`, `crates/fullmag-plan/src/lib.rs`, `crates/fullmag-plan/tests/compute_resources_contract.rs`
- Modify: `crates/fullmag-runner/src/capabilities.rs` (scratch authoring capabilities dla `fem gpu double` i `auto`)

**Interfaces:**
- Produces: `GpuSelectionPolicyIR`, `GpuAllocationModeIR`, `GpuSelectionProvenanceIR`, `FdmPlanIR::{gpu_device_index, gpu_device_uuid}`, `FemPlanIR::gpu_device_uuid`.

- [ ] Dodaj enumy `GpuSelectionPolicyIR`, `GpuAllocationModeIR` z `#[serde(default)]` do `GpuResourcesIR` oraz `GpuSelectionProvenanceIR` do `ProvenancePlanIR`.
- [ ] Rozszerz `FdmPlanIR` i `FemPlanIR` o `gpu_device_index` / `gpu_device_uuid` i propaguj je w `fullmag-plan` (usuwając przejściową blokadę pojedynczego GPU w `compute_resources.rs`, zachowując fail-closed dla `devices_per_task > 1`, `target != Local`, `parallelism != SingleProcess`, RAM/scratch i niezgodności `cpu + gpu`).
- [ ] Rozszerz `scratch_authoring_capabilities` o `("fem", "gpu", "double")` oraz `("fdm"|"fem", "auto", "double")`.
- [ ] Dodaj testy jednostkowe i kontraktowe dla wszystkich trybów i przypadków brzegowych.
- [ ] Commit: `feat(ir,plan): support typed single-GPU selection policy, allocation mode, and plan provenance`.

### Task 3: `crates/fullmag-runner`, `crates/fullmag-runtime-control`, `crates/fullmag-cli`, `entrypoint.py` — inwentaryzacja, inteligentny wybór GPU, rejestr rezerwacji i zniesienie barier 1-GPU

**Files:**
- Create: `crates/fullmag-runner/src/gpu_inventory.rs`
- Create: `crates/fullmag-runner/src/gpu_selector.rs`
- Create: `crates/fullmag-runner/src/gpu_reservations.rs`
- Modify: `crates/fullmag-runner/src/lib.rs`, `crates/fullmag-runner/src/solver_runtime/selection.rs`, `crates/fullmag-runner/src/dispatch.rs`, `crates/fullmag-runner/src/types.rs`
- Modify: `crates/fullmag-runtime-control/src/host_allocation.rs`, `crates/fullmag-runtime-control/src/host_runtime.rs`, `crates/fullmag-runtime-control/src/compute_node_probe.rs`
- Modify: `crates/fullmag-api/src/runtime_service_main.rs`, `crates/fullmag-api/src/accepted_scheduler_main.rs`
- Modify: `crates/fullmag-cli/src/args.rs`, `crates/fullmag-cli/src/main.rs`, `crates/fullmag-cli/src/python_bridge.rs`
- Modify: `docker/all-in-one/entrypoint.py`

**Interfaces:**
- Produces: `discover_host_gpus`, `select_gpu`, `evaluate_gpu_candidates`, `GpuReservationRegistry`, `ScopedGpuReservation`, `GpuInventorySnapshot`, `GpuSelectionDecision`, `GpuSelectionError`.

- [ ] Zaimplementuj `gpu_inventory.rs` (łączenie `nvidia-smi`, CUDA Driver API UUID/ordynałów, wkompilowanych celów architektur, polityki węzła i rezerwacji).
- [ ] Zaimplementuj `gpu_selector.rs` (deterministyczny scoring dla `auto`, `most_free_vram`, `least_utilized`, `highest_compute_capability`, fail-closed przy braku zgodnej karty, promocja własnej rezerwacji).
- [ ] Zaimplementuj `gpu_reservations.rs` (plikowo-blokowany atomowy JSON, TTL/heartbeat, sprzątanie martwych PID, detekcja konfliktów, `ScopedGpuReservation`).
- [ ] Podepnij wybór i rezerwację w `solver_runtime/selection.rs`, `dispatch.rs`, `types.rs` (provenance + poprawka `FemGpuMinimizerExecutionReceipt::validate_identity`), `host_runtime.rs` i `accepted_scheduler_main.rs`.
- [ ] Znieś twarde założenie `count == 1` w `compute_node_probe.rs`, `runtime_service_main.rs` i `entrypoint.py` przy zachowaniu 100% wstecznej zgodności dla pojedynczego GPU.
- [ ] Dodaj flagi CLI `--device`, `--gpu`, `--gpu-policy` oraz podkomendę `fullmag runtime gpus [--json]`.
- [ ] Dodaj pełny zestaw testów jednostkowych (heterogeniczne GPU, konflikty rezerwacji, TTL/PID cleanup, promocja własnej rezerwacji, CLI parsing).
- [ ] Commit: `feat(runner,runtime,cli): add smart multi-GPU selector, durable reservation registry, and CLI GPU controls`.

### Task 4: `crates/fullmag-api` — zasoby GPU i rezerwacje sesyjne w API v2 + OpenAPI

**Files:**
- Create: `crates/fullmag-api/src/schemas/gpu.rs`
- Create: `crates/fullmag-api/src/router_v2/handlers/platform/gpus.rs`
- Create: `crates/fullmag-api/src/router_v2/handlers/sessions/gpu_reservation.rs`
- Modify: `crates/fullmag-api/src/schemas/mod.rs`, `crates/fullmag-api/src/schemas/sessions.rs`, `crates/fullmag-api/src/schemas/authoring.rs`, `crates/fullmag-api/src/schemas/commands.rs`, `crates/fullmag-api/src/schemas/status.rs`, `crates/fullmag-api/src/schemas/compute_profiles.rs`
- Modify: `crates/fullmag-api/src/router_v2/mod.rs`, `crates/fullmag-api/src/router_v2/handlers/platform.rs`, `crates/fullmag-api/src/router_v2/handlers/sessions/mod.rs`, `crates/fullmag-api/src/router_v2/handlers/sessions/create.rs`, `crates/fullmag-api/src/router_v2/handlers/sessions/status.rs`, `crates/fullmag-api/src/router_v2/handlers/model/authoring.rs`, `crates/fullmag-api/src/router_v2/handlers/simulation/commands.rs`, `crates/fullmag-api/src/live_accepted_execution.rs`, `crates/fullmag-api/src/openapi_v2.rs`, `crates/fullmag-api/src/main.rs`, `crates/fullmag-api/src/types.rs`

- [ ] Zdefiniuj schematy `utoipa` dla `PlatformGpuInventoryResource`, `PlatformGpuDeviceResource`, `GpuReservationResource`, `GpuSelectionRequestSchema`, `GpuRecommendationRequest`, `GpuRecommendationResource`, `SessionGpuReservationSummary`.
- [ ] Zaimplementuj `GET /v2/platform/gpus`, `POST /v2/platform/gpus/recommend`, `GET/PUT/DELETE /v2/sessions/current/gpu-reservation`.
- [ ] Rozszerz `POST /v2/sessions` (obsługa `auto`, `fem gpu double`, `gpu_selection`, opcjonalna rezerwacja `session_reserved`, atomowe zwalnianie przy `replace_current`).
- [ ] Rozszerz `GET/PATCH /v2/sessions/current/model/study` o `gpu_selection` i `StructuredCommandRequest` (`run`/`relax`/`solve`) o `gpu_override`.
- [ ] Dodaj cienkie `gpu_reservation` do `LiveStatus` i zarejestruj wszystkie nowe ścieżki/schematy w `openapi_v2.rs`.
- [ ] Napisz testy router_v2 dla wszystkich nowych endpointów i przypadków błędów (`409` konflikt, `400` niezgodna architektura, zwolnienie przy `replace_current`).
- [ ] Commit: `feat(api): expose v2 platform GPU inventory, smart recommendations, and session GPU reservations`.

### Task 5: `packages/fullmag-py` — Python DSL, Live Session, Client i eksport skryptów

**Files:**
- Create: `packages/fullmag-py/src/fullmag/gpu.py`
- Modify: `packages/fullmag-py/src/fullmag/__init__.py`, `packages/fullmag-py/src/fullmag/model/compute_resources.py`, `packages/fullmag-py/src/fullmag/world.py`, `packages/fullmag-py/src/fullmag/runtime/scene_document.py`, `packages/fullmag-py/src/fullmag/runtime/script_builder.py`, `packages/fullmag-py/src/fullmag/runtime/cli.py`, `packages/fullmag-py/src/fullmag/client/client.py`, `packages/fullmag-py/src/fullmag/live/__init__.py`, `packages/fullmag-py/src/fullmag/live/_session.py`
- Create: `packages/fullmag-py/tests/test_multi_gpu_selection.py`

- [ ] Zaimplementuj `fullmag/gpu.py`: `GpuDeviceInfo`, `GpuRecommendation`, `GpuReservationLease`, `list_gpus()`, `recommend_gpu()`, `reserve_gpu()` (z file-lockowym dostępem do tego samego `gpu-reservations.v1.json` oraz obsługą serwera live!).
- [ ] Rozszerz `GpuResources` o `selection_policy` i `allocation_mode`.
- [ ] Dodaj `StudyBuilder.gpu(...)` i `fm.gpu(...)` oraz pełny round-trip w `scene_document.py` i `script_builder.py`.
- [ ] Rozszerz `Client`, `fm.connect(...)` i `LiveSession` o konfigurację/rezerwację/zwalnianie GPU i `gpu_override` na `submit`.
- [ ] Dodaj testy `pytest` w `tests/test_multi_gpu_selection.py` (discovery, smart scoring, reservation context manager, konflikty, DSL → IR → script export round-trip, live client).
- [ ] Commit: `feat(py): add multi-GPU discovery, smart selection, session reservations, and study.gpu() DSL`.

### Task 6: Build Docker DEV, regeneracja OpenAPI i testy backend/Python w kontenerze

- [ ] Uruchom `just docker-dev-toolchain` i `just docker-dev` dla worktree `/home/kkingstoun/git/worktrees/multi-gpu-selection`.
- [ ] Uruchom `just docker-dev-codegen` aby zregenerować `openapi-v2.json`, typy TS, klienta TS i modele Pythona.
- [ ] Uruchom testy Rust (`cargo test` dla dotkniętych crate'ów wewnątrz kontenera backend) i `pytest` dla `packages/fullmag-py`.
- [ ] Commit wygenerowanych artefaktów OpenAPI: `chore(api): regenerate OpenAPI v2 schemas, TS client, and Python client models`.

### Task 7: `apps/control-room` — UI wyboru i rezerwacji GPU

**Files:**
- Modify: `apps/control-room/src/kernel/api/apiPaths.ts`, `apiTypes.ts`, `ControlRoomApi.ts`
- Modify: `apps/control-room/src/kernel/resources/studyRuntimeResources.ts`, `apps/control-room/src/kernel/realtime/RealtimeInvalidationBridge.ts`
- Create: `apps/control-room/src/shared/compute/gpuSelectionModel.ts`
- Create: `apps/control-room/src/shared/compute/GpuTargetPicker.tsx`
- Create: `apps/control-room/src/shared/compute/GpuTargetPicker.css`
- Create: `apps/control-room/src/shared/compute/GpuAllocationModeControl.tsx`
- Create: `apps/control-room/src/shared/compute/ComputeGpuPopover.tsx`
- Modify: `apps/control-room/src/kernel/layout/newProblemExecution.ts`, `NewProblemDialog.tsx`, `AppMenuBar.tsx`
- Modify: `apps/control-room/src/modules/inspector/inspectors/study/StudyExecutionSpec.tsx`, `StudyExecutionModelAndSolver.tsx`, `panels/study/StudyGlobalAuthoringModel.ts`, `panels/study/useConnectedStudyAuthoring.ts`
- Modify: `apps/control-room/src/modules/status-bar/StatusBarModule.tsx`, `statusBarModel.ts`
- Modify: `apps/control-room/src/modules/footer/FooterDiagnostics.tsx`, `FooterDiagnostics.model.ts`
- Modify: `apps/control-room/src/modules/start/rail/ComputeEnvironmentWidget.tsx`, `model/useComputeProbe.ts`
- Create/Update Vitest tests: `gpuSelectionModel.test.ts`, `GpuTargetPicker.test.tsx`, `NewProblemDialog.test.tsx`, `StudyExecutionSpec.test.tsx`

- [ ] Rozszerz `ControlRoomApi`, resource hooks i inwalidację WS.
- [ ] Zaimplementuj współdzielone komponenty `GpuTargetPicker`, `GpuAllocationModeControl`, `ComputeGpuPopover` z zachowaniem Modern Web Guidance (karty wyboru `<label>` + `:has(:checked)` + `@container`, dostępna walidacja `aria-invalid` + polite live region) i tokenów `--fm-*` w obu motywach.
- [ ] Zintegruj z `NewProblemDialog` (wybór Device `Auto/GPU/CPU`, `FEM GPU double`, GPU target + tryb `On Compute` / `Reserve for Session`), `Study > Execution` Inspector (draft + immediate reserve/release), Topbar Compute GPU Popover, Status Bar, Engine Dock i Start Screen.
- [ ] Uruchom `pnpm --dir apps/control-room typecheck`, `lint`, `check:api-hygiene`, `vitest` (wewnątrz kontenera frontend) oraz weryfikację w przeglądarce (dark + light + wąski panel).
- [ ] Commit: `feat(control-room): add multi-GPU selector, smart recommendation, and session reservation UI`.

### Task 8: Weryfikacja końcowa, review, PR, merge i sprzątanie worktree

- [ ] Pełna weryfikacja (Rust, Python, Frontend, Docker DEV API live endpoints na tym 3-GPU hoście, browser QA w obu motywach).
- [ ] Samodzielny przegląd diffu (`google-eng-review-practices`) i usunięcie ewentualnych usterek.
- [ ] Push `codex/multi-gpu-selection`, utworzenie PR do `master`, kontrola CI, merge PR (jeśli bramki pozwolą; w przeciwnym razie zapisz stan `review`/`blocked`).
- [ ] Aktualizacja głównego checkoutu `master` (fast-forward), zatrzymanie grupy Compose worktree (drain), `worktree-finish ... completed`, niezależna inwentaryzacja Docker, `git worktree remove`, aktualizacja rejestru i raport końcowy po polsku.
