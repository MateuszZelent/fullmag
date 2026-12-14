# Plan implementacji: Tryb zdalny (`remote` / `remote-controlled`), serwerowa przeglądarka plików, zapis/otwieranie projektów `.fms` i upload plików do katalogu sesji

**Cel:** Wdrożyć Podejście A dla wdrożeń zdalnych PCSS/MicroLab (zarówno `remote` same-origin WebUI + API, jak i `remote-controlled` headless backend sterowany z Tauri/Web Remote Tab), wprowadzając jawne tryby serwera, uwięzioną przestrzeń danych (`DataRootPolicy` + Split Local State / Shared HPC `data_root`), serwerowe Open/Save/Save As/Record Outcome projektów `.fms`, zunifikowaną przeglądarkę plików `/v2/fs/*` (`ServerFileBrowserDialog`), gwarantowany izolowany katalog sesji ze strumieniowym uploadem `axum/multipart` oraz pełną migrację frontendu i Tauri CSP.

**Architektura:** Backend Rust (`fullmag-application`, `fullmag-workspace-inspect`, `fullmag-session`, `fullmag-runtime-control`, `fullmag-api`, `fullmag-cli`) realizuje jedyny punkt prawdy dla `ServerDeploymentMode`, `DataRootPolicy`, polityk nadpisywania `.fms` (jedyny writer `ProjectApplication<FileProjectRepository>`), strumieniowego `axum/multipart` (`O(1)` RAM) i zdarzeń WS `SessionFiles`. Kontrakt HTTP/OpenAPI v2 generuje typowanego klienta TypeScript (`just docker-dev-codegen`), a frontend Next.js (`apps/control-room`) używa `useRuntimeContext()` (fail-closed `canUseLocalDesktopFs` / `isRemoteBackend`), `RemoteAuthGate`, cienkiego klienta `ProjectDocumentController`, `ServerFileBrowserDialog` (5 trybów), panelu Explorer `Session Files` oraz 3-stanowego `RemoteBackendWorkspaceHost` (`lobby | project-workspace | live-session`).

**Stos technologiczny:** Rust (`axum 0.7` + `ws` + `multipart`, `tokio`, `utoipa`, `sha2`, `serde`), TypeScript / React 19 / Next.js 16 (`ControlRoomApi`, `openapi-typescript`, Radix UI, Vitest, Playwright), Tauri v2 (`apps/desktop/src-tauri`), Docker DEV worktree (`just`).

**Specyfikacja źródłowa:** [2026-12-14-remote-mode-files-and-projects-design.md](file:///home/kkingstoun/git/fullmag/worktrees/remote-mode-files-and-projects/docs/superpowers/specs/2026-12-14-remote-mode-files-and-projects-design.md)
**Izolowane worktree:** `/home/kkingstoun/git/fullmag/worktrees/remote-mode-files-and-projects` (gałąź `antigravity/remote-mode-files-and-projects`, grupa Docker `fullmag-worktree-remote-mode-files-and-projects-1590cdf703c7e8df`)

---

## Global Constraints

1. **Bezwzględny zakaz kompilacji hostowych testów Rust (`CLAUDE.md:21-22`):** Nie wolno uruchamiać `cargo test`, `just test` ani `cargo check --tests` na hoście (ani budować targetów testowych Rusta), dopóki zakaz nie zostanie odwołany. Kompilacja i weryfikacja kodu Rust odbywa się **wyłącznie** wewnątrz kontenera Docker `backend` tego worktree przez oficjalne bramki: `just check-api-source`, `just check-cli-source`, `just docker-dev-codegen`.
2. **Ścisła izolacja worktree:** Wszystkie edycje plików, generacja OpenAPI, uruchamianie kontenerów i commity wykonujemy wyłącznie wewnątrz `/home/kkingstoun/git/fullmag/worktrees/remote-mode-files-and-projects`. Główny checkout `/home/kkingstoun/git/fullmag/fullmag` pozostaje całkowicie nietknięty.
3. **Bramki frontendu i kontraktów:** Po zmianach API uruchamiamy `just docker-dev-codegen`, a na frontendzie `pnpm --dir apps/control-room run typecheck`, `pnpm --dir apps/control-room test`, `just lint-control-room-source` oraz `just check-control-room-production-source`.
4. **Modułowość (~1000 linii jako sygnał przeglądu, `contracts.md:317-321`):** Wszystkie nowe obszary umieszczamy w dedykowanych, małych modułach (`server_mode.rs`, `data_root.rs`, `session_files.rs`, `handlers/fs.rs`, `handlers/persistence/server_projects.rs`, `handlers/sessions/files.rs`, `serve.rs`, `ServerFileBrowserDialog.tsx`, `SessionFilesPanel.tsx`). Nie rozbudowujemy dalej `main.rs`, `workspace_items.rs` ani `persistence/projects.rs`.
5. **Wiążące niezmienniki ADR 0033 (z poprawką), 0038, 0039, 0091 (R1–R3):**
   - Jedynym writerem `.fms` pozostaje `ProjectApplication<FileProjectRepository>`; zakaz tworzenia drugiego serializera ZIP/JSON.
   - `CommitOverwritePolicy::ReplaceExistingWritableProject` pod `.fullmag-writer.lock` bezwarunkowo odrzuca symlinki, projekty `can_write == false` (`409 project_read_only`) i pliki niebędące poprawnymi projektami `.fms` (`409 target_not_writable_project`).
   - Dyskryminacja `.fms`: wyłącznie czyste archiwa sesji (`manifest/session.json` bez `manifest/project.json` i bez `manifest/workspace.json`) zwracają `422 session_archive_requires_import`; starsze projekty z `manifest/workspace.json` zachowują migrację `parse_legacy_archive`.
   - Open/Browse/Read/Upload nigdy nie uruchamiają Pythona, solvera ani sesji runtime (ADR 0033, ADR 0039, ADR 0091 R1).
   - Przepięcie/nadpisanie zbindowanego skryptu zawsze podbija `binding_revision`/`script_revision` i unieważnia starą zgodę (ADR 0091 R3); `project/source/script.py` pozostaje niemutowalne.
6. **Zasady frontendu (`frontend.md`):** Jeden typowany klient `ControlRoomApi` (zero surowego `fetch()` poza `ControlRoomApi`), zasoby przez `useResource` / thin WS invalidation (zero pollingu), brak tokenów w URL lub `localStorage` (token same-origin wyłącznie w `sessionStorage`), brak `backdrop-filter` na scrollowanych wierszach, wsparcie `prefers-reduced-transparency`/`prefers-reduced-motion`, `tabular-nums` dla rozmiarów i postępu.
7. **Język (`AGENTS.md:12`):** Dokumentacja, plany, opisy i raporty po **polsku**; kod, identyfikatory, komentarze w kodzie, komunikaty API i komunikaty commitów po **angielsku**.

---

## Review Focus

Pięć najbardziej podstępnych klas awarii wynikających ze specyfikacji, których weryfikacja jest jawnie przypięta do konkretnych zadań:

1. **RF-1 — Ucieczka poza `DataRootPolicy` przez symlinki, TOCTOU, istniejące wpisy `workspace.db` lub `output_storage`:**
   - *Ryzyko:* Atakujący/błędny link symboliczny wewnątrz `data_root` wskazujący na `/etc/hosts`, wyścig zamiany katalogu na symlink między sprawdzeniem a `create_file`/`rename`, obejście jaila przez stare `workspace_item_id` z `workspace.db` lub ustawienie `output_parent` poza `data_root` (albo domyślny `output_parent` na efemerycznym `$SLURM_TMPDIR` powodujący cichą utratę danych na PCSS).
   - *Przypięte weryfikacje:* **Task 1** (`FileProjectRepository::commit` symlink & non-project rejection), **Task 2** (`DataRootPolicy` `openat(O_NOFOLLOW)`, filtracja `workspace.db`, domyślne `output_parent = <data_root>/results` i `temp_parent = <state_root>/tmp`), **Task 3** (staging `.part` w `dirfd`), **Task 9** (testy HTTP `403 path_outside_data_root` dla `/etc/passwd`, `..`, symlinka, starego `workspace_item_id` i `PUT /v2/platform/output-storage`).
2. **RF-2 — Zakleszczenie Bearer auth na statycznym WebUI w trybie `remote` vs luki CORS/CSRF przy `FULLMAG_ALLOW_INSECURE_NO_AUTH=1`:**
   - *Ryzyko:* Włączenie `FULLMAG_API_AUTH_TOKEN` przy `--mode remote` blokuje `/` i `/_next/*` kodem `401` zanim UI zdąży poprosić o token; albo przeciwnie — wyciek `hostname`/`data_root` przed uwierzytelnieniem, albo umożliwienie cross-site CSRF wywołania Pythona za proxy OAuth MicroLab przy pozostawionym `AllowOrigin::Any` lub brak nagłówka `x-api-contract-version` łamiący preflight XHR uploadów.
   - *Przypięte weryfikacje:* **Task 2** (`auth.rs` wyjątki `/v2/platform/public-context` + statyczne UI tylko w `remote`, `cors.rs` bez `AllowOrigin::Any` w `remote*` + `x-api-contract-version`, strażnik `Origin`/`Sec-Fetch-Site`), **Task 6** (`RemoteAuthGate` w `sessionStorage` bez wycieku do `localStorage`/URL), **Task 9** (testy HTTP `200`/`401`/`403 csrf_origin_rejected` + preflight `OPTIONS` + E2E logowania).
3. **RF-3 — Wyciek natywnych dialogów OS / ścieżek laptopa z Desktop Tauri podłączonego do PCSS + blokada CSP:**
   - *Ryzyko:* Pozostawiony guard `tauriInvoke() !== null` wywołuje okno laptopa w Remote Tab lub przed pobraniem `public-context` (`serverMode === "unknown"`), wysyła ścieżki laptopa do API PCSS, próbuje otworzyć ścieżkę PCSS z `RecentProjects` na laptopie albo zostaje zablokowany przez stare Tauri CSP `connect-src http://localhost:*`.
   - *Przypięte weryfikacje:* **Task 4** (`tauri.conf.json` CSP), **Task 6** (`canUseLocalDesktopFs` fail-closed dla `"unknown"`, testy jednostkowe Vitest wszystkich 4 topologii), **Task 7–8** (audit `rg 'tauriInvoke|invoke\('` w `apps/control-room/src` potwierdzający brak nieosłoniętych wywołań FS), **Task 9** (E2E Remote Tab + `project-workspace`).
4. **RF-4 — Duże (`>96 MiB`) archiwa sesji `.fms` trafiające na `422` oraz cienki klient projektów z `archive_base64 === null`:**
   - *Ryzyko:* Upload `>128 MiB` uderza w globalny `DefaultBodyLimit`, `next.config.ts` albo `window_bridge.rs`; `projects/upload` gubi duży plik sesji przy `422` zamiast wystawić `staged_import_token`; `ProjectDocumentController` wyłącza przycisk Save lub wysyła pusty base64 na `/authoring` gdy `archive_base64 === null`, albo traci osadzone STL / `provenance.json` / miniaturkę / niemutowalny `script.py` przy serwerowym `save`/`save_as`/`record-outcome`.
   - *Przypięte weryfikacje:* **Task 1** (współdzielony writer `provenance.rs` + `window_bridge.rs` limit), **Task 3** (`DefaultBodyLimit::disable()`, scalanie `source_path`, `staged_import_token` w `422`, `preview: { png_base64, colouring }`), **Task 6** (`next.config.ts`, testy Vitest `ProjectDocumentController` przy `archive_base64 === null` i `422` recovery), **Task 9** (upload pliku `>128 MiB`, weryfikacja SHA-256, `413` bez `.part`, 1-klikowe odzyskiwanie `422`, sprawdzenie `provenance.json` i miniaturki).
5. **RF-5 — Własność `<session_dir>`, bezpieczeństwo `?purge_files=true`, ścieżki Pythona/artefaktów i brak utraty plików źródłowych:**
   - *Ryzyko:* Sesja uruchomiona ze skryptu podpina katalog skryptu jako `session_dir` i `?purge_files=true` kasuje źródła użytkownika; sesja scratch nadal ma pusty `artifact_dir` (404 na `/data/artifacts/*` lub CWD w `field-states/imports`); równoległe sesje mieszają pliki; nadpisanie zbindowanego `.py` przez upload nie unieważnia zgody ADR 0091 R3.
   - *Przypięte weryfikacje:* **Task 3** (dedykowane `<session_files_root>/<session_folder_key>/` dla wszystkich typów sesji, `FULLMAG_SESSION_DIR` + kolejność `PYTHONPATH`/`current_dir`, wildcard `*artifact_id` + `?path=`, podbicie `binding_revision`), **Task 7** (panel `Session Files` bezsesyjny `EmptyState` = 0 żądań `/v2/sessions/current/*`), **Task 9** (test dwóch równoległych sesji scratch + sesji ze skryptem + `?purge_files=true` nienaruszającego skryptu użytkownika + `GET .../data/artifacts/...` `200`).

---

## File Structure

### Kolejność wykonania i równoległość (DAG bez konfliktów plikowych)

```text
Faza 1 (równolegle):  Task 1 (core-crates)    ||   Task 2 (api-runtime-fs — czyste moduły, bez main.rs/router_v2/mod.rs)
                            │                            │
                            ├────────────────────────────┘
                            ▼
Faza 2 (równolegle):  Task 3 (api-projects-sessions + spięcie main.rs/router_v2/mod.rs/openapi_v2.rs)
                      Task 4 (cli-desktop-adr — po Task 1, całkowicie rozłączne pliki od Task 3)
                            │
                            ▼
Faza 3 (sekwencyjna): Task 5 (docker-codegen: check-api-source, check-cli-source, docker-dev-codegen)
                            │
                            ▼
Faza 4 (sekwencyjna): Task 6 (fe-core: runtimeContext, RemoteAuthGate, ControlRoomApi, ProjectDocumentController, commands)
                            │
                            ▼
Faza 5 (równolegle):  Task 7 (fe-browser-session-ui: ServerFileBrowserDialog + SessionFilesPanel)
                      Task 8 (fe-caller-migrations: 11 obszarów + RemoteBackendWorkspaceHost 3-stanowy + ImportStlDialog)
                            │   (Task 8 konsumuje zamrożone propsy ServerFileBrowserDialog z sekcji Interfaces Task 7)
                            ▼
Faza 6 (sekwencyjna): Task 9 (e2e-verification: testy API live, Playwright E2E, wszystkie bramki just/pnpm)
```

### Mapa plików per zadanie (rozłączna własność plików)

- **Task 1 (`core-crates`):**
  - Modyfikacja: `crates/fullmag-workspace-inspect/src/provenance.rs`, `crates/fullmag-workspace-inspect/src/lib.rs`
  - Modyfikacja: `crates/fullmag-application/src/repository.rs`, `crates/fullmag-application/src/file_repository.rs`, `crates/fullmag-application/src/application.rs`, `crates/fullmag-application/src/lib.rs`
  - Modyfikacja: `crates/fullmag-runtime-control/src/window_bridge.rs`
  - Modyfikacja: `crates/fullmag-session/src/fms.rs`
- **Task 2 (`api-runtime-fs`):**
  - Nowe: `crates/fullmag-api/src/server_mode.rs`, `crates/fullmag-api/src/data_root.rs`, `crates/fullmag-api/src/schemas/runtime_context.rs`, `crates/fullmag-api/src/schemas/server_fs.rs`, `crates/fullmag-api/src/router_v2/handlers/platform/runtime_context.rs`, `crates/fullmag-api/src/router_v2/handlers/fs.rs`
  - Modyfikacja: `crates/fullmag-api/src/router_v2/middleware/auth.rs`, `crates/fullmag-api/src/router_v2/middleware/cors.rs`, `crates/fullmag-api/src/router_v2/middleware/development_admission.rs`, `crates/fullmag-api/src/router_v2/handlers/platform/output_storage.rs`, `crates/fullmag-api/src/router_v2/handlers/workspace_items.rs`, `crates/fullmag-api/src/router_v2/handlers/workspace_archive.rs`, `crates/fullmag-api/src/router_v2/handlers/analysis/sessionless_data.rs`, `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing.rs`, `crates/fullmag-api/src/imported_geometry_sources.rs`
- **Task 3 (`api-projects-sessions` — spięcie `fullmag-api`):**
  - Nowe: `crates/fullmag-api/src/session_files.rs`, `crates/fullmag-api/src/schemas/session_files.rs`, `crates/fullmag-api/src/schemas/server_projects.rs`, `crates/fullmag-api/src/router_v2/handlers/persistence/server_projects.rs`, `crates/fullmag-api/src/router_v2/handlers/sessions/files.rs`
  - Modyfikacja: `crates/fullmag-api/Cargo.toml`, `crates/fullmag-api/src/lib.rs`, `crates/fullmag-api/src/main.rs`, `crates/fullmag-api/src/types.rs`, `crates/fullmag-api/src/schemas/mod.rs`, `crates/fullmag-api/src/schemas/realtime.rs`, `crates/fullmag-api/src/schemas/status.rs`, `crates/fullmag-api/src/session_persistence.rs`, `crates/fullmag-api/src/script.rs`, `crates/fullmag-api/src/router_v2/mod.rs`, `crates/fullmag-api/src/router_v2/middleware/session_target.rs`, `crates/fullmag-api/src/router_v2/handlers/mod.rs`, `crates/fullmag-api/src/router_v2/handlers/platform.rs`, `crates/fullmag-api/src/router_v2/handlers/persistence.rs`, `crates/fullmag-api/src/router_v2/handlers/persistence/script_project.rs`, `crates/fullmag-api/src/router_v2/handlers/persistence/session.rs`, `crates/fullmag-api/src/router_v2/handlers/sessions.rs`, `crates/fullmag-api/src/router_v2/handlers/sessions/create.rs`, `crates/fullmag-api/src/router_v2/handlers/sessions/status.rs`, `crates/fullmag-api/src/router_v2/handlers/model/script_authoring.rs`, `crates/fullmag-api/src/router_v2/handlers/data/artifacts.rs`, `crates/fullmag-api/src/openapi_v2.rs`
- **Task 4 (`cli-desktop-adr`):**
  - Nowe: `crates/fullmag-cli/src/serve.rs`
  - Modyfikacja: `crates/fullmag-cli/src/args.rs`, `crates/fullmag-cli/src/main.rs`, `apps/desktop/src-tauri/tauri.conf.json`, `apps/desktop/src-tauri/src/provenance.rs`, `docs/adr/0033-project-document-host-save-bridge.md`
- **Task 5 (`docker-codegen`):**
  - Wygenerowane: `apps/control-room/src/kernel/api/generated/openapi-v2.json`, `apps/control-room/src/kernel/api/generated/openapi-v2-types.ts` (oraz pochodne z `just docker-dev-codegen`)
- **Task 6 (`fe-core`):**
  - Nowe: `apps/control-room/src/kernel/runtime/runtimeContext.ts`, `apps/control-room/src/kernel/runtime/useRuntimeContext.ts`, `apps/control-room/src/kernel/runtime/RemoteAuthGate.tsx`, `apps/control-room/src/kernel/api/serverFsApi.ts`, `apps/control-room/src/kernel/api/sessionFilesApi.ts`, `apps/control-room/src/kernel/api/authenticatedMedia.ts`, `apps/control-room/src/kernel/runtime/runtimeContext.test.ts`, `apps/control-room/src/kernel/persistence/ProjectDocumentController.server.test.ts`
  - Modyfikacja: `apps/control-room/next.config.ts`, `apps/control-room/src/kernel/KernelProvider.tsx`, `apps/control-room/src/kernel/KernelContext.tsx` (jeśli eksportuje stan auth/runtime), `apps/control-room/src/kernel/api/ControlRoomApi.ts`, `apps/control-room/src/kernel/api/apiPaths.ts`, `apps/control-room/src/kernel/api/apiTypes.ts`, `apps/control-room/src/kernel/persistence/ProjectDocumentController.ts`, `apps/control-room/src/kernel/persistence/ScriptProjectActivation.ts`, `apps/control-room/src/kernel/persistence/RunOutcomeConnector.tsx`, `apps/control-room/src/kernel/commands/projectWorkspaceCommandPolicy.ts`, `apps/control-room/src/kernel/layout/shellCommands.ts`, `apps/control-room/src/kernel/layout/appMenuModel.tsx`
- **Task 7 (`fe-browser-session-ui`):**
  - Nowe: `apps/control-room/src/shared/files/ServerFileBrowserDialog.tsx`, `apps/control-room/src/shared/files/ServerFileBrowserDialog.model.ts`, `apps/control-room/src/shared/files/useServerDirectoryResource.ts`, `apps/control-room/src/shared/files/ServerFileBrowserDialog.test.tsx`, `apps/control-room/src/design/styles/file-browser.css`, `apps/control-room/src/modules/explorer/session-files/SessionFilesPanel.tsx`, `apps/control-room/src/modules/explorer/session-files/SessionFilesUploadQueue.tsx`, `apps/control-room/src/modules/explorer/session-files/useSessionFilesResource.ts`, `apps/control-room/src/modules/explorer/session-files/SessionFilesPanel.test.tsx`
  - Modyfikacja: `apps/control-room/src/modules/explorer/explorerTypes.ts`, `apps/control-room/src/modules/explorer/explorerTabs.ts`, `apps/control-room/src/modules/explorer/explorerStore.ts`, `apps/control-room/src/modules/explorer/manifest.ts`, `apps/control-room/src/modules/explorer/ExplorerModule.tsx`, `apps/control-room/src/kernel/events/eventTypes.ts`, `apps/control-room/src/kernel/layout/WorkspaceSideRail.model.ts`
- **Task 8 (`fe-caller-migrations`):**
  - Nowe: `apps/control-room/src/modules/inspector/dialogs/ImportStlDialog.tsx`
  - Modyfikacja: `apps/control-room/src/modules/start/StartScreen.tsx`, `apps/control-room/src/modules/start/home/RecentProjects.tsx`, `apps/control-room/src/modules/start/inspector/ProjectDetails.tsx`, `apps/control-room/src/modules/start/inspector/ResultInspector.tsx`, `apps/control-room/src/modules/start/inspector/ScriptInspector.tsx`, `apps/control-room/src/modules/start/ui/ProjectThumb.tsx`, `apps/control-room/src/modules/start/sections/IndexedLocations.tsx`, `apps/control-room/src/modules/start/sections/ImportSection.tsx`, `apps/control-room/src/modules/start/OpenSavedRunForm.tsx`, `apps/control-room/src/modules/start/model/useWorkspaceSource.ts`, `apps/control-room/src/modules/start/model/recentIndexHost.ts`, `apps/control-room/src/modules/start/model/downloadUrl.ts`, `apps/control-room/src/modules/start/model/scriptOpen.ts`, `apps/control-room/src/modules/start/model/thumbnailCache.ts`, `apps/control-room/src/kernel/layout/NewProblemDialog.tsx`, `apps/control-room/src/modules/script-editor/scriptAuthoringBridgeActions.ts`, `apps/control-room/src/modules/analysis-runs/components/DirectoryBrowserDialog.tsx`, `apps/control-room/src/kernel/remote/remoteBackends.ts`, `apps/control-room/src/kernel/layout/RemoteBackendWorkspaceHost.tsx`, `apps/control-room/src/kernel/layout/WorkspaceShellClient.tsx`, `apps/control-room/src/modules/inspector/inspectors/objects/geometry/GeometryShapeSections.tsx`, `apps/control-room/src/modules/inspector/panels/magnetic-texture/MagneticTextureCoreSections.tsx`, `apps/control-room/src/modules/inspector/panels/StudyInspectorDialogs.tsx`, `apps/control-room/src/modules/inspector/inspectors/study/StudyRecoverySpec.tsx`, `apps/control-room/src/modules/analysis-postprocess/components/PostprocessRightToolPanels.tsx`, `apps/control-room/src/modules/inspector/panels/analysis-results/ReferenceImportSection.tsx`, `apps/control-room/src/modules/analysis-plots/components/AbsorptionSpectrumSurface.tsx`
- **Task 9 (`e2e-verification`):**
  - Skrypt weryfikacji API + Playwright E2E (w katalogu `scripts/` lub `apps/control-room/scripts/`, np. `apps/control-room/scripts/smoke-remote-files-and-projects.mjs`), uruchomienie pełnego zestawu bramek.

---

## Zadania implementacyjne

### Task 1 (`core-crates`): Współdzielony writer `provenance`, `CommitOverwritePolicy` w `fullmag-application`, limit `window_bridge.rs` i bezpieczny eksport HPC w `fullmag-session`

**Zależności:** brak (start natychmiastowy; równoległe z Task 2).

**Pliki:**
- Modyfikacja: `crates/fullmag-workspace-inspect/src/provenance.rs`, `crates/fullmag-workspace-inspect/src/lib.rs`
- Modyfikacja: `crates/fullmag-application/src/repository.rs`, `crates/fullmag-application/src/file_repository.rs`, `crates/fullmag-application/src/application.rs`, `crates/fullmag-application/src/lib.rs`
- Modyfikacja: `crates/fullmag-runtime-control/src/window_bridge.rs`
- Modyfikacja: `crates/fullmag-session/src/fms.rs`

**Interfejsy:**
- **Consumes:** istniejący `ProjectEnvelope`, `OpaqueDocument`, `FileProjectRepository`, `ProjectApplication`, `pack_fms` (`crates/fullmag-session/src/fms.rs:473`), `MAX_BRIDGE_REQUEST_BODY_BYTES` (`window_bridge.rs:70`).
- **Produces:**
  - `crates/fullmag-workspace-inspect/src/provenance.rs`:
    ```rust
    pub const THUMBNAIL_PATH: &str = "project/preview/thumb.png";
    pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    pub const MAX_INLINE_THUMBNAIL_BYTES: usize = 256 * 1024;
    pub fn record_save(previous: Option<&[u8]>, identity: &serde_json::Value, at: &str, revision: u64) -> Result<Vec<u8>, String>;
    pub fn record_run(previous: Option<&[u8]>, run: &serde_json::Value, identity: &serde_json::Value, at: &str, revision: u64) -> Result<Vec<u8>, String>;
    pub fn record_preview(previous: &[u8], colouring: &str, run_id: &str, at: &str) -> Result<Vec<u8>, String>;
    pub fn validate_preview(png: &[u8], colouring: &str) -> Result<(), String>;
    pub fn set_document(candidate: &mut fullmag_application::ProjectEnvelope, path: &str, bytes: Vec<u8>) -> Result<(), String>;
    pub fn carry_thumbnail(candidate: &mut fullmag_application::ProjectEnvelope, stored: Option<&fullmag_application::OpaqueDocument>);
    pub fn stamp_envelope(candidate: &mut fullmag_application::ProjectEnvelope, stored: Option<&fullmag_application::OpaqueDocument>, identity: &serde_json::Value, at: &str, revision: u64);
    ```
  - `crates/fullmag-application/src/repository.rs` & `file_repository.rs` & `application.rs`:
    ```rust
    #[derive(Clone, Debug, Default, Eq, PartialEq)]
    pub enum CommitOverwritePolicy {
        #[default]
        CreateOnly,
        UpdateExistingSameProject,
        ReplaceExistingWritableProject,
    }
    // Dodane pole do `RepositoryCommitRequest` (domyślnie CreateOnly gdy expected_project_id == None,
    // lub UpdateExistingSameProject gdy expected_project_id == Some(..)):
    pub overwrite_policy: CommitOverwritePolicy,
    // W `SaveAsProjectRequest`:
    pub overwrite_policy: CommitOverwritePolicy,
    // Nowy wariant błędu w `FileRepositoryError`:
    TargetNotWritableProject { path: PathBuf, reason: String },
    TargetReadOnly { path: PathBuf, reason: String },
    ```
  - `crates/fullmag-session/src/fms.rs`:
    ```rust
    pub struct StagedExportDurability {
        pub data_file_synced: bool,
        pub parent_directory_synced: bool,
        pub power_loss_qualified: bool,
    }
    pub fn pack_fms_via_local_staging_to_target(
        local_temp_dir: &Path,
        target_path: &Path,
        store: &SessionStore,
        session: &FmsSessionManifest,
        workspace: &FmsWorkspaceManifest,
        export_profile: &FmsExportProfile,
        documents: &HashMap<String, Vec<u8>>,
        opts: &PackOptions,
    ) -> Result<StagedExportDurability>;
    ```
  - `crates/fullmag-runtime-control/src/window_bridge.rs`:
    ```rust
    pub fn max_bridge_body_bytes_for_path(path: &str, configured_upload_limit: usize) -> usize;
    ```

**Kroki:**
- [ ] Przenieść logikę zapisu z `apps/desktop/src-tauri/src/provenance.rs` (`record_save`, `record_run`, `record_preview`, `validate_preview`, `set_document`, `carry_thumbnail`, `stamp_envelope` + stałe PNG) do `crates/fullmag-workspace-inspect/src/provenance.rs` i wyeksportować w `lib.rs` (bez dotykania jeszcze `apps/desktop/src-tauri/src/provenance.rs`, który należy do Task 4).
- [ ] W `crates/fullmag-application/src/{repository.rs,file_repository.rs,application.rs}` dodać `CommitOverwritePolicy` (zachowując wsteczną kompatybilność domyślnych wywołań CLI/Tauri).
- [ ] **[RF-1, RF-4]** W `FileProjectRepository::commit` (`file_repository.rs:140-186`) pod `.fullmag-writer.lock` zaimplementować pełną obsługę `CommitOverwritePolicy::ReplaceExistingWritableProject`:
  - odrzucić symlinki/reparse points na każdym komponencie ścieżki celu;
  - jeśli plik docelowy istnieje, otworzyć go przez `self.open(...)` przed zapisem i bezwarunkowo zwrócić `TargetReadOnly` gdy `can_write == false` (nowszy schemat) oraz `TargetNotWritableProject` gdy plik nie jest poprawnym archiwum projektu FullMag `.fms` (uszkodzony plik, czyste archiwum sesji, losowy plik binarny);
  - wzbogacić komunikat błędu zajętego locka `.fullmag-writer.lock` o ścieżkę pliku locka oraz metadane właściciela (PID/host) dla diagnostyki na HPC FS po `SIGKILL`;
  - opublikować plik przez `.part` + `sync_all` + atomowy `rename` + `sync_parent` z uczciwym `power_loss_qualified: false` na NFS/Lustre/GPFS.
- [ ] W `ProjectApplication::save_as` (`application.rs:483-546`) zezwolić na `overwrite_policy: CommitOverwritePolicy::ReplaceExistingWritableProject` dla jawnego Save As na inny zapisywalny plik (nadal generując nowy `ProjectId` i zwracając `previous_project_id`), a przy próbie zapisu na tę samą ścieżkę z tym samym projektem przekierować semantycznie do ścieżki in-place `UpdateExistingSameProject` (lub odrzucić bez jawnego `overwrite_policy`).
- [ ] W `crates/fullmag-session/src/fms.rs` dodać `pack_fms_via_local_staging_to_target`: pakowanie w `local_temp_dir` (gdzie `require_local_filesystem` przechodzi), a następnie publikacja do `target_path` przez staging `.part` w `target_path.parent()` (bez wywołania `require_local_filesystem` na docelowym HPC FS, ale z `reject_link`, `sync_all`, `rename` i uczciwym `power_loss_qualified: false` gdy docelowy FS nie jest lokalny).
- [ ] **[RF-4]** W `crates/fullmag-runtime-control/src/window_bridge.rs` wprowadzić `max_bridge_body_bytes_for_path`: zachować `128 MiB` dla JSON, a dla tras multipart upload (`/files/upload`, `/v2/fs/upload`, `/v2/persistence/projects/upload`, `/v2/persistence/imports/upload`) podnieść limit mostka spójnie z `FULLMAG_MAX_UPLOAD_BYTES` (domyślnie `512 MiB`, zakres `1 MiB ..= 16 GiB`) bez buforowania całego payloadu w RAM.

**Weryfikacja:**
- Statyczna weryfikacja kompilacji wszystkich zmodyfikowanych crate'ów w Task 5 przez `just check-api-source` i `just check-cli-source` (bez hostowego `cargo test`).
- Przegląd kodu potwierdzający: zero nowych wywołań `classify_local_filesystem` w `FileProjectRepository`, zero możliwości nadpisania `can_write == false` ani symlinka.

---

### Task 2 (`api-runtime-fs`): `ServerDeploymentMode`, `DataRootPolicy`, utwardzenie `auth.rs`/`cors.rs`, `runtime-context`, `/v2/fs/*` i jail na istniejących endpointach

**Zależności:** brak (równoległe z Task 1; **nie modyfikuje** `lib.rs`, `main.rs`, `router_v2/mod.rs`, `openapi_v2.rs` — te spina Task 3).

**Pliki:**
- Nowe: `crates/fullmag-api/src/server_mode.rs`, `crates/fullmag-api/src/data_root.rs`, `crates/fullmag-api/src/schemas/runtime_context.rs`, `crates/fullmag-api/src/schemas/server_fs.rs`, `crates/fullmag-api/src/router_v2/handlers/platform/runtime_context.rs`, `crates/fullmag-api/src/router_v2/handlers/fs.rs`
- Modyfikacja: `crates/fullmag-api/src/router_v2/middleware/auth.rs`, `crates/fullmag-api/src/router_v2/middleware/cors.rs`, `crates/fullmag-api/src/router_v2/middleware/development_admission.rs`, `crates/fullmag-api/src/router_v2/handlers/platform/output_storage.rs`, `crates/fullmag-api/src/router_v2/handlers/workspace_items.rs`, `crates/fullmag-api/src/router_v2/handlers/workspace_archive.rs`, `crates/fullmag-api/src/router_v2/handlers/analysis/sessionless_data.rs`, `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing.rs`, `crates/fullmag-api/src/imported_geometry_sources.rs`

**Interfejsy:**
- **Consumes:** `fullmag_session::repository_path::validate_relative_path`, `fullmag_session::writer::classify_local_filesystem`, wzorzec `openat(O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)` z `router_v2/handlers/model/script_authoring/disk.rs:145-228`, `AppState`, `ApiError`, `axum::extract::Multipart` (cecha `multipart` w `crates/fullmag-api/Cargo.toml` włączana w Task 3 przed wspólną kompilacją w Task 5).
- **Produces:**
  - `crates/fullmag-api/src/server_mode.rs`:
    ```rust
    #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, ToSchema)]
    #[serde(rename_all = "kebab-case")]
    pub enum ServerDeploymentMode { Local, Remote, RemoteControlled }

    #[derive(Clone, Debug)]
    pub struct ServerRuntimeConfig {
        pub server_mode: ServerDeploymentMode,
        pub lock_data_root: bool,
        pub allow_insecure_no_auth: bool,
        pub static_ui_enabled: bool,
        pub max_upload_bytes: u64,
        pub max_text_read_bytes: u64,
        pub author_identity: serde_json::Value,
        pub cors_allow_origins: Vec<String>,
    }
    impl ServerRuntimeConfig {
        pub fn from_env_and_bind(bind_ip: std::net::IpAddr, has_auth_token: bool) -> Result<Self, String>;
    }
    ```
  - `crates/fullmag-api/src/data_root.rs`:
    ```rust
    pub struct DataRootPolicy { /* immutable roots + locked flag + state_root + session_files_root */ }
    pub struct ResolvedServerPath { pub canonical: PathBuf, pub root_id: String, pub relative_to_root: PathBuf }
    pub struct ResolvedNewTarget { pub parent_canonical: PathBuf, pub leaf_relative: PathBuf, pub full_target: PathBuf, pub root_id: String }
    impl DataRootPolicy {
        pub fn from_env(config: &ServerRuntimeConfig, workspace_root: &Path) -> Result<Self, String>;
        pub fn is_locked(&self) -> bool;
        pub fn primary_data_root(&self) -> &Path;
        pub fn extra_data_roots(&self) -> &[PathBuf];
        pub fn session_files_root(&self) -> &Path;
        pub fn default_output_parent(&self) -> PathBuf;      // <data_root>/results w remote*
        pub fn default_temp_parent(&self) -> Option<PathBuf>; // Some(<state_root>/tmp) w remote*
        pub fn resolve_existing_entry(&self, raw: &str, session_dir: Option<&Path>) -> Result<ResolvedServerPath, ApiError>;
        pub fn resolve_new_target(&self, raw: &str, session_dir: Option<&Path>) -> Result<ResolvedNewTarget, ApiError>;
        pub fn resolve_relative_in_dir(anchor: &Path, rel: &str) -> Result<PathBuf, ApiError>;
        pub fn validate_temp_parent(&self, raw: &str) -> Result<PathBuf, ApiError>; // <state_root>/tmp lub DataRootPolicy
        pub fn is_path_within_policy(&self, path: &Path, session_dir: Option<&Path>) -> bool;
        pub fn resolve_hpc_safe_state_dirs(config: &ServerRuntimeConfig) -> Result<(PathBuf, PathBuf), String>;
        pub fn seed_workspace_roots_and_scan_async(&self);
    }
    ```
  - `crates/fullmag-api/src/router_v2/middleware/auth.rs`:
    ```rust
    #[derive(Clone)]
    pub struct BearerAuthState {
        pub expected_token: Option<Arc<str>>,
        pub server_mode: ServerDeploymentMode,
        pub static_ui_enabled: bool,
    }
    pub async fn bearer_auth_middleware(State(auth): State<BearerAuthState>, req: Request, next: Next) -> Response;
    pub fn verify_remote_csrf_origin(headers: &HeaderMap, allowed_origins: &[String]) -> Result<(), ApiError>;
    ```
  - `crates/fullmag-api/src/router_v2/middleware/cors.rs`:
    ```rust
    pub fn build_cors_layer(server_mode: ServerDeploymentMode, allow_origins: Option<&str>, legacy_origin: Option<&str>) -> CorsLayer;
    ```
  - `crates/fullmag-api/src/router_v2/handlers/platform/runtime_context.rs`:
    - `GET /v2/platform/public-context` → `Json<PublicRuntimeContextResource>` (`schema_version`, `server_mode`, `auth_required`, `static_ui_enabled`)
    - `GET /v2/platform/runtime-context` → `Json<RuntimeContextResource>`
  - `crates/fullmag-api/src/router_v2/handlers/fs.rs`:
    - `GET /v2/fs/roots`
    - `GET /v2/fs/browse?path=&include_hidden=&filter_ext=`
    - `POST /v2/fs/mkdir`
    - `POST /v2/fs/rename`
    - `DELETE /v2/fs/entry?path=&recursive=`
    - `GET /v2/fs/read?path=&max_bytes=`
    - `GET /v2/fs/download?path=`
    - `POST /v2/fs/upload` (streaming `axum::extract::Multipart` z `.part` + `Sha256` + `conflict_policy: fail | overwrite | auto_rename`)

**Kroki:**
- [ ] Zaimplementować `server_mode.rs`: parsowanie `FULLMAG_SERVER_MODE`, `FULLMAG_LOCK_DATA_ROOT` (fail-fast jeśli `0` w `remote*`), `FULLMAG_MAX_UPLOAD_BYTES` (`1 MiB ..= 16 GiB`, domyślnie `512 MiB`), `FULLMAG_ALLOW_INSECURE_NO_AUTH`, `FULLMAG_DISABLE_STATIC_CONTROL_ROOM` (zawsze `1` w `remote-controlled`), `FULLMAG_AUTHOR_IDENTITY` (fallback `<os_user>@<hostname>`) oraz fail-closed strażnik non-loopback auth w `from_env_and_bind`.
- [ ] **[RF-1]** Zaimplementować `data_root.rs`:
  - kanoniczny domyślny `data_root` w `remote*` = `$PWD` z fallbackiem na `$HOME` tylko gdy `$PWD` to `/` lub katalog systemowy/niezapisywalny;
  - `resolve_existing_entry`, `resolve_new_target`, `resolve_relative_in_dir` z odrzucaniem `..`, NUL, nazw zastrzeżonych Windows, sprawdzaniem każdego prefiksu `symlink_metadata` oraz `openat(O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)` na Unix (`403 path_outside_data_root`);
  - auto-detekcję HPC FS przez `classify_local_filesystem` dla `state_root`/`workspace_state_dir` (fallback `$SLURM_TMPDIR/fullmag-state` → `/tmp/fullmag-state-<uid>`) oraz nieblokujące zasiewanie `workspace.db` korzeniami `data_root` + `extra_data_roots` i startowy skan.
- [ ] **[RF-2]** Zaktualizować `auth.rs` i `cors.rs`:
  - w `auth.rs`: zwolnić `/v2/platform/public-context` (obok `/healthz` i `OPTIONS`) oraz w trybie `server_mode == Remote && static_ui_enabled` zwolnić statyczne zasoby WebUI (`/` oraz ścieżki NIE zaczynające się od `/v1/`, `/v2/`, `/ws` i bez nagłówka `Upgrade: websocket`) z wymogu Bearer auth; dodać `verify_remote_csrf_origin` (`Sec-Fetch-Site` in `{"same-origin","none"}` i zgodność `Origin` z `Host` lub `FULLMAG_CORS_ALLOW_ORIGINS`, inaczej `403 csrf_origin_rejected`);
  - w `cors.rs`: dodać `x-api-contract-version` do `explicit_headers` (`cors.rs:78-94`); w trybach `Remote` i `RemoteControlled` wyłączyć fallback `AllowOrigin::Any` (`cors.rs:140-145`) gdy nie ustawiono jawnych originów.
- [ ] Dodać `/v2/platform/public-context` i `/v2/platform/runtime-context` do białej listy odczytów diagnostycznych w `development_admission.rs:580-588` oraz zaimplementować `schemas/runtime_context.rs` i `handlers/platform/runtime_context.rs`.
- [ ] Zaimplementować `schemas/server_fs.rs` oraz `handlers/fs.rs` (`/v2/fs/{roots,browse,mkdir,rename,entry,read,download,upload}` z parametrami query `?path=...`, `MAX_BROWSE_ENTRIES = 2000`, `truncated`, zakazem usuwania korzeni `DataRootPolicy`/`state_root` → `403 protected_root`, strumieniowym `ReaderStream` 64 KiB i strumieniowym `Multipart` z RAII `.part`).
- [ ] **[RF-1, RF-5]** Utwardzić istniejące endpointy przez `DataRootPolicy`:
  - `handlers/platform/output_storage.rs:111-129`: w `remote*` domyślny `output_parent = <data_root>/results`, `temp_parent = Some(<state_root>/tmp)`, walidacja `FULLMAG_PROJECT_STORAGE_ROOT` w `DataRootPolicy` oraz egzekwowanie `DataRootPolicy` na `PUT /v2/platform/output-storage`;
  - `handlers/workspace_items.rs` & `workspace_archive.rs`: delegacja `browse_directory` do `DataRootPolicy`, jail na `put_roots`/`post_scan`/`post_item`, filtrowanie out-of-jail wierszy na `list_items`/`get_roots` oraz `403 path_outside_data_root` na bezpośrednich odczytach (`get_item`, `get_item_thumbnail`, `get_item_archive`, `get_item_frames`, `get_item_playback*`) + dwa nowe endpointy `GET /v2/workspace/items/:id/content` (UTF-8 ≤8 MiB) i `GET /v2/workspace/items/:id/download` (streaming);
  - `handlers/analysis/sessionless_data.rs` (sidecar `GET`/`PUT` + `folder_path`) oraz `handlers/analysis/trajectory_postprocessing.rs` (`scan-folder`, `inspect`, `run`, `frame`): jail przez `DataRootPolicy` (+ katalog aktywnej sesji);
  - `imported_geometry_sources.rs`: rozszerzenie allowlisty źródeł STL o wszystkie korzenie `DataRootPolicy` oraz `session_dir`.

**Weryfikacja:**
- Spięcie modułów i kompilacja w Task 3 + Task 5 (`just check-api-source`).
- Kontrola statyczna: wszystkie ścieżkowe handlery w zmodyfikowanych plikach przechodzą przez `state.data_root_policy`, brak `AllowOrigin::Any` w gałęzi `Remote`/`RemoteControlled`.

---

### Task 3 (`api-projects-sessions`): Serwerowe `.fms`, zdalne skrypty, dedykowany `<session_dir>`, strumieniowy upload sesji i spięcie `fullmag-api`

**Zależności:** Task 1 i Task 2.

**Pliki:**
- Nowe: `crates/fullmag-api/src/session_files.rs`, `crates/fullmag-api/src/schemas/session_files.rs`, `crates/fullmag-api/src/schemas/server_projects.rs`, `crates/fullmag-api/src/router_v2/handlers/persistence/server_projects.rs`, `crates/fullmag-api/src/router_v2/handlers/sessions/files.rs`
- Modyfikacja: `crates/fullmag-api/Cargo.toml`, `crates/fullmag-api/src/lib.rs`, `crates/fullmag-api/src/main.rs`, `crates/fullmag-api/src/types.rs`, `crates/fullmag-api/src/schemas/mod.rs`, `crates/fullmag-api/src/schemas/realtime.rs`, `crates/fullmag-api/src/schemas/status.rs`, `crates/fullmag-api/src/session_persistence.rs`, `crates/fullmag-api/src/script.rs`, `crates/fullmag-api/src/router_v2/mod.rs`, `crates/fullmag-api/src/router_v2/middleware/session_target.rs`, `crates/fullmag-api/src/router_v2/handlers/mod.rs`, `crates/fullmag-api/src/router_v2/handlers/platform.rs`, `crates/fullmag-api/src/router_v2/handlers/persistence.rs`, `crates/fullmag-api/src/router_v2/handlers/persistence/script_project.rs`, `crates/fullmag-api/src/router_v2/handlers/persistence/session.rs`, `crates/fullmag-api/src/router_v2/handlers/sessions.rs`, `crates/fullmag-api/src/router_v2/handlers/sessions/create.rs`, `crates/fullmag-api/src/router_v2/handlers/sessions/status.rs`, `crates/fullmag-api/src/router_v2/handlers/model/script_authoring.rs`, `crates/fullmag-api/src/router_v2/handlers/data/artifacts.rs`, `crates/fullmag-api/src/openapi_v2.rs`

**Interfejsy:**
- **Consumes:** `CommitOverwritePolicy`, `fullmag_workspace_inspect::provenance::*`, `pack_fms_via_local_staging_to_target` (Task 1); `ServerRuntimeConfig`, `DataRootPolicy`, `BearerAuthState`, `verify_remote_csrf_origin`, `build_cors_layer`, handlery `runtime_context` i `fs` (Task 2).
- **Produces:**
  - `crates/fullmag-api/Cargo.toml`: `axum = { workspace = true, features = ["multipart"] }`
  - `crates/fullmag-api/src/schemas/realtime.rs`: `RealtimeResourceName::SessionFiles` (`"session_files"`) + `RealtimeResourceRevisionMap.session_files_revision: u64`.
  - `crates/fullmag-api/src/types.rs` & `schemas/status.rs`: `SessionManifest.session_dir: String` + `SessionSummary.session_dir: String`.
  - `crates/fullmag-api/src/router_v2/handlers/persistence/server_projects.rs`:
    - `POST /v2/persistence/projects/open-path` → `ServerProjectDocumentResource` (`422 session_archive_requires_import` wyłącznie dla czystych archiwów sesji)
    - `POST /v2/persistence/projects/save` → `ProjectServerSaveResource` (scalanie `source_path`, `CommitOverwritePolicy`, stemplowanie `provenance.json`, indeks `workspace.db`)
    - `POST /v2/persistence/projects/record-outcome` → `ProjectServerSaveResource` (z `preview?: { png_base64, colouring }`, współdzielony writer `provenance`)
    - `POST /v2/persistence/projects/upload` (`.layer(DefaultBodyLimit::disable())`, temp w `<state_root>/tmp/project-uploads/<uuid>/` z `server_path: null`, retencja `staged_import_token` przy `422` w `<state_root>/tmp/staged-imports/<token>.fms`)
    - `GET /v2/persistence/projects/download?path=<abs>`
    - `POST /v2/persistence/imports/upload` (`.layer(DefaultBodyLimit::disable())`, zwraca `{ staged_import_token, inspection }`)
    - `POST /v2/persistence/imports/inspections/from-path` (przyjmuje `path` LUB `staged_import_token`)
    - `POST /v2/sessions/current/persistence/imports/from-path` (przyjmuje `path` LUB `staged_import_token`)
  - `crates/fullmag-api/src/router_v2/handlers/sessions/files.rs` (lustrzane dla `/v2/sessions/{session_id}/files/*` przez `session_target.rs` + `openapi_v2.rs`):
    - `GET /v2/sessions/current/files?path=<rel_dir>`
    - `POST /v2/sessions/current/files/upload` (`.layer(DefaultBodyLimit::disable())`, `axum::extract::Multipart`, `conflict_policy: fail | overwrite | auto_rename`, emituje WS `SessionFiles`, podbija `binding_revision` przy nadpisaniu `script_path`)
    - `POST /v2/sessions/current/files/mkdir`
    - `POST /v2/sessions/current/files/rename`
    - `DELETE /v2/sessions/current/files?path=<rel_path>&recursive=false`
    - `GET /v2/sessions/current/files/download?path=<rel_path>`
    - `GET /v2/sessions/current/files/read?path=<rel_path>`
    - `POST /v2/sessions/current/persistence/assets/import-from-session`
  - `crates/fullmag-api/src/router_v2/handlers/model/script_authoring.rs`:
    - `POST /v2/sessions/current/model/script/save-as`
    - rozszerzony `POST /v2/sessions/current/model/script/bind` (`server_path` opcjonalnie)
    - zaktualizowany `verify_desktop_authoring_pin` (Bearer / compute-operator / CSRF guard w `remote` + `FULLMAG_ALLOW_INSECURE_NO_AUTH=1`)
  - `crates/fullmag-api/src/router_v2/handlers/data/artifacts.rs`:
    - `GET /v2/sessions/current/data/artifacts/*artifact_id` + `GET /v2/sessions/current/data/artifacts/content?path=<rel_path>` (streaming `ReaderStream`, `O_NOFOLLOW`)

**Kroki:**
- [ ] Włączyć `multipart` w `crates/fullmag-api/Cargo.toml` (`axum = { workspace = true, features = ["multipart"] }`).
- [ ] Podpiąć `ServerRuntimeConfig` i `DataRootPolicy` do `AppState` w `lib.rs` i `main.rs`; zaktualizować `cold_runtime_diagnostic_only_middleware` (`main.rs:6739-6744`) o `/v2/platform/public-context` i `/v2/platform/runtime-context`; wywołać auto-detekcję HPC FS, sprzątanie starych `.part` / przeterminowanych `project-uploads` i `staged-imports` oraz `seed_workspace_roots_and_scan_async()` przy starcie `fullmag-api`; przekazać `BearerAuthState` i `build_cors_layer(server_mode, ...)` do stosu middleware w `main.rs:6615-6648`.
- [ ] **[RF-1, RF-4]** Zaimplementować `schemas/server_projects.rs` i `handlers/persistence/server_projects.rs`:
  - wstępna inspekcja wpisów ZIP: czyste archiwum sesji (`manifest/session.json` bez `project.json` i bez `workspace.json`) → `422 session_archive_requires_import` (+ retencja `staged_import_token` dla uploadu); starsze archiwum z `workspace.json` → `FileProjectRepository::open` (`parse_legacy_archive`);
  - `save`: scalanie `source_path` (STL, opaque docs, `provenance.json`, miniaturka, niemutowalny `project/source/script.py`), weryfikacja `expected_revision` na źródle, mapowanie na `CommitOverwritePolicy`, stemplowanie `provenance::stamp_envelope` z `state.server_config.author_identity`, best-effort aktualizacja `workspace.db`;
  - `record-outcome`: walidacja `preview: { png_base64, colouring }`, zapis `record_run` + `record_preview` + `project/preview/thumb.png` przez `FileProjectRepository::commit`;
  - `upload` i `imports/upload`: strumieniowy zapis `.part` z `DefaultBodyLimit::disable()`, `state.server_config.max_upload_bytes`, `server_path: null` dla temp uploadu projektu, `staged_import_token` dla `imports/from-path`;
  - w `handlers/persistence/session.rs` (`export_session` z `save_to_source: true` / `target_path`): użyć `DataRootPolicy` + `pack_fms_via_local_staging_to_target` (Task 1) zamiast bezpośredniego `require_local_filesystem` na HPC `data_root`.
- [ ] Zaktualizować `handlers/persistence/script_project.rs` (`from-script` i `sessions/previews/from-script`) o odczyt po `script_item_id` (z `workspace.db` + `DataRootPolicy`) i `server_path` (≤8 MiB, zachowując `consent.executed_by_user == true` i `allowed_roots` = katalog skryptu + `session_dir`).
- [ ] **[RF-2]** Zaktualizować `handlers/model/script_authoring.rs`: dodać `save-as` (`DataRootPolicy::resolve_new_target`, `O_NOFOLLOW`, podbicie `binding_revision`, wpis `workspace.db`), rozszerzyć `bind` o `server_path`, oraz w `verify_desktop_authoring_pin` zastosować pełną macierz autoryzacji (local pin vs Bearer/operator vs `verify_remote_csrf_origin` w `remote` + `FULLMAG_ALLOW_INSECURE_NO_AUTH=1`).
- [ ] **[RF-5]** Zaimplementować `session_files.rs`, `schemas/session_files.rs`, `handlers/sessions/files.rs`, `schemas/realtime.rs` (`SessionFiles`):
  - przydzielić dedykowane `<session_files_root>/<session_folder_key>/` (z ukrytym `.fullmag/artifacts/`, `.fullmag/exports/`) dla **każdego** typu sesji w `sessions/create.rs`, ścieżkach startu ze skryptu, CLI attach i imporcie `.fms` (nigdy katalog skryptu użytkownika!);
  - dodać `session_dir` do `SessionManifest` i `SessionSummary`, zawsze wypełniać niepusty `artifact_dir = <session_dir>/.fullmag/artifacts`, egzekwować `DataRootPolicy` na `output_storage` w `POST /v2/sessions` i mutacjach sceny;
  - zaktualizować `DELETE /v2/sessions/{id}` o opcjonalny query `?purge_files=true` (domyślnie `false`; gdy `true`, usuwa wyłącznie dedykowany `<session_dir>` zweryfikowany jako potomek `session_files_root`);
  - zaktualizować uruchamianie Pythona (`script.rs`, helpery `apply_authoring_script` / `export_scene_document` / `accepted_study_worker`): dla sesji scratch `logical_script_path = <session_dir>/.fullmag/scene_document.py`, `current_dir = <session_dir>`, `PYTHONPATH` z `<session_dir>` na początku; dla sesji skryptowej `current_dir = <script_dir>`, `PYTHONPATH = [<script_dir>, <session_dir>, ...]`; w obu przypadkach `FULLMAG_SESSION_DIR = <session_dir>`;
  - naprawić `handlers/data/artifacts.rs` (wildcard `*artifact_id` + `/content?path=`, streaming `ReaderStream`, `O_NOFOLLOW`) oraz `session_persistence.rs:resolve_session_artifact_ref` (szukanie w `artifact_dir`, potem `session_dir`, nigdy pusty `""` → CWD).
- [ ] Zarejestrować wszystkie nowe trasy w `router_v2/mod.rs` (z osobną podgrupą `.layer(DefaultBodyLimit::disable())` dla 4 tras multipart upload), zweryfikować automatyczne lustrzane mapowanie `/v2/sessions/{session_id}/files/*` w `session_target.rs`, oraz dopisać wszystkie nowe ścieżki i schematy w `openapi_v2.rs`.

**Weryfikacja:**
- Sprawdzenie w Task 5 przez `just check-api-source` i `just docker-dev-codegen` (OpenAPI eksportuje wszystkie nowe trasy i schematy bez brakujących komponentów).

---

### Task 4 (`cli-desktop-adr`): `fullmag serve`, Tauri CSP, delegacja `provenance.rs` i poprawka ADR 0033

**Zależności:** Task 1 (dla współdzielonego `fullmag_workspace_inspect::provenance`); niezależne od Task 2/3 (rozłączne pliki).

**Pliki:**
- Nowe: `crates/fullmag-cli/src/serve.rs`
- Modyfikacja: `crates/fullmag-cli/src/args.rs`, `crates/fullmag-cli/src/main.rs`
- Modyfikacja: `apps/desktop/src-tauri/tauri.conf.json`, `apps/desktop/src-tauri/src/provenance.rs`
- Modyfikacja: `docs/adr/0033-project-document-host-save-bridge.md`

**Interfejsy:**
- **Consumes:** zmienne środowiskowe `FULLMAG_SERVER_MODE`, `FULLMAG_DATA_ROOT`, `FULLMAG_EXTRA_DATA_ROOTS`, `FULLMAG_STATE_ROOT`, `FULLMAG_WORKSPACE_STATE_DIR`, `FULLMAG_MAX_UPLOAD_BYTES`, `FULLMAG_API_AUTH_TOKEN`, `FULLMAG_ALLOW_INSECURE_NO_AUTH`, `FULLMAG_CORS_ALLOW_ORIGINS`, `FULLMAG_DISABLE_STATIC_CONTROL_ROOM`, `FULLMAG_WEB_STATIC_DIR` (Task 2); `fullmag_workspace_inspect::provenance::*` (Task 1).
- **Produces:**
  - Podkomenda CLI `fullmag serve` z flagami `--mode`, `--bind`, `--port`, `--data-root`, `--extra-data-root`, `--state-root`, `--workspace-state-dir`, `--max-upload-bytes`, `--static-web-dir`, `--auth-token-env`, `--generate-auth-token`, `--cors-allow-origins`, `--allow-insecure-no-auth`, `--no-runtime-service`.
  - Zaktualizowane CSP Tauri: `default-src 'self'; connect-src 'self' http: https: ws: wss:; img-src 'self' data: blob:; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-eval'`.
  - Sekcja poprawki `## Amendment (2026-12-14): Server-Side Project I/O within DataRootPolicy` w `docs/adr/0033-project-document-host-save-bridge.md`.

**Kroki:**
- [ ] W `crates/fullmag-cli/src/{args.rs,serve.rs,main.rs}` dodać podkomendę `fullmag serve`:
  - walidacja niespójnych flag (`--static-web-dir` odrzucane w `--mode remote-controlled`);
  - `--generate-auth-token`: generuje kryptograficznie losowy 256-bitowy token (`rand`/OS CSPRNG, base64url), wypisuje go dokładnie raz na `stderr` (lub do pliku `0600`) i przekazuje do procesu potomnego przez `FULLMAG_API_AUTH_TOKEN`;
  - domyślnie uruchamia i nadzoruje zarówno `fullmag-runtime-service`, jak i `fullmag-api` (z czystym zamykaniem obu na `SIGINT`/`SIGTERM`), a flaga `--no-runtime-service` uruchamia wyłącznie `fullmag-api`;
  - wypisuje przy starcie blok diagnostyczny bez ujawniania wartości tokena po wydruku jednorazowym.
- [ ] **[RF-3]** Zaktualizować `apps/desktop/src-tauri/tauri.conf.json:13` do docelowego CSP zezwalającego na zdalne HTTPS/WSS i zachowującego ścisłe `img-src 'self' data: blob:`.
- [ ] Zamienić duplikat logiki zapisu w `apps/desktop/src-tauri/src/provenance.rs` na cienkie re-eksporty z `fullmag_workspace_inspect::provenance` (zachowując istniejące funkcje pomocnicze specyficzne dla hosta desktopowego, np. `author_identity()`).
- [ ] Dopisać zakresowaną poprawkę do `docs/adr/0033-project-document-host-save-bridge.md` dokumentującą dozwolenie serwerowego Open/Save/Save As/Record Outcome wyłącznie wewnątrz `DataRootPolicy` przez jedynego writera `ProjectApplication<FileProjectRepository>` i `CommitOverwritePolicy`.

**Weryfikacja:**
- `just check-cli-source` (w Task 5).
- Kontrola JSON w `apps/desktop/src-tauri/tauri.conf.json`: `python3 -m json.tool apps/desktop/src-tauri/tauri.conf.json >/dev/null`.

---

### Task 5 (`docker-codegen`): Weryfikacja kompilacji Rust w Docker worktree i regeneracja kontraktów OpenAPI + TypeScript

**Zależności:** Tasks 1, 2, 3, 4.

**Pliki:**
- Wygenerowane: `apps/control-room/src/kernel/api/generated/openapi-v2.json`, `apps/control-room/src/kernel/api/generated/openapi-v2-types.ts` (oraz wszelkie pliki generowane przez `just docker-dev-codegen`).

**Interfejsy:**
- **Consumes:** wszystkie nowe trasy i schematy `utoipa::ToSchema` z `crates/fullmag-api`.
- **Produces:** zaktualizowany kontrakt OpenAPI v2 oraz wygenerowane typy/klient TypeScript dla Tasks 6–8.

**Kroki:**
- [ ] Uruchomić w katalogu worktree `/home/kkingstoun/git/fullmag/worktrees/remote-mode-files-and-projects`:
  - `just check-api-source`
  - `just check-cli-source`
- [ ] Uruchomić lub zsynchronizować izolowany stos Docker DEV worktree na wolnym porcie loopback (np. z preflightu `#26`) i wywołać `just docker-dev-codegen "$PWD"`.
- [ ] Zweryfikować, że w `apps/control-room/src/kernel/api/generated/openapi-v2.json` obecne są ścieżki:
  - `/v2/platform/public-context`, `/v2/platform/runtime-context`
  - `/v2/fs/roots`, `/v2/fs/browse`, `/v2/fs/mkdir`, `/v2/fs/rename`, `/v2/fs/entry`, `/v2/fs/read`, `/v2/fs/download`, `/v2/fs/upload`
  - `/v2/persistence/projects/open-path`, `/v2/persistence/projects/save`, `/v2/persistence/projects/record-outcome`, `/v2/persistence/projects/upload`, `/v2/persistence/projects/download`
  - `/v2/persistence/imports/upload`, `/v2/persistence/imports/inspections/from-path`, `/v2/sessions/current/persistence/imports/from-path`
  - `/v2/sessions/current/files`, `/v2/sessions/{session_id}/files`, `/v2/sessions/current/files/upload`, `/v2/sessions/{session_id}/files/upload`, `/v2/sessions/current/model/script/save-as`, `/v2/workspace/items/{id}/content`, `/v2/workspace/items/{id}/download`.
- [ ] Naprawić ewentualne błędy kompilacji lub brakujące `#[derive(ToSchema)]` / rejestracje `openapi_v2.rs` przed odblokowaniem Tasks 6–8.

**Weryfikacja:**
- `just check-api-source` (exit 0)
- `just check-cli-source` (exit 0)
- `just docker-dev-codegen "$PWD"` (exit 0)
- `python3 -c 'import json; d=json.load(open("apps/control-room/src/kernel/api/generated/openapi-v2.json")); p=d["paths"]; req=["/v2/platform/public-context","/v2/platform/runtime-context","/v2/fs/browse","/v2/persistence/projects/open-path","/v2/persistence/projects/save","/v2/persistence/imports/upload","/v2/sessions/current/files","/v2/sessions/{session_id}/files/upload"]; missing=[k for k in req if k not in p]; assert not missing, missing; print("OK", len(p))'`

---

### Task 6 (`fe-core`): `useRuntimeContext`, `RemoteAuthGate`, rozszerzenia `ControlRoomApi`, `next.config.ts` i cienki klient `ProjectDocumentController`

**Zależności:** Task 5.

**Pliki:**
- Nowe: `apps/control-room/src/kernel/runtime/runtimeContext.ts`, `apps/control-room/src/kernel/runtime/useRuntimeContext.ts`, `apps/control-room/src/kernel/runtime/RemoteAuthGate.tsx`, `apps/control-room/src/kernel/api/serverFsApi.ts`, `apps/control-room/src/kernel/api/sessionFilesApi.ts`, `apps/control-room/src/kernel/api/authenticatedMedia.ts`, `apps/control-room/src/kernel/runtime/runtimeContext.test.ts`, `apps/control-room/src/kernel/persistence/ProjectDocumentController.server.test.ts`
- Modyfikacja: `apps/control-room/next.config.ts`, `apps/control-room/src/kernel/KernelProvider.tsx`, `apps/control-room/src/kernel/KernelContext.tsx`, `apps/control-room/src/kernel/api/ControlRoomApi.ts`, `apps/control-room/src/kernel/api/apiPaths.ts`, `apps/control-room/src/kernel/api/apiTypes.ts`, `apps/control-room/src/kernel/persistence/ProjectDocumentController.ts`, `apps/control-room/src/kernel/persistence/ScriptProjectActivation.ts`, `apps/control-room/src/kernel/persistence/RunOutcomeConnector.tsx`, `apps/control-room/src/kernel/commands/projectWorkspaceCommandPolicy.ts`, `apps/control-room/src/kernel/layout/shellCommands.ts`, `apps/control-room/src/kernel/layout/appMenuModel.tsx`

**Interfejsy:**
- **Consumes:** wygenerowane typy OpenAPI v2 z Task 5 (`apps/control-room/src/kernel/api/generated/openapi-v2-types.ts`).
- **Produces:**
  - `runtimeContext.ts` / `useRuntimeContext.ts`:
    ```ts
    export type ServerDeploymentMode = "local" | "remote" | "remote-controlled" | "unknown";
    export interface ResolvedRuntimeContext {
      readonly hasTauriBridge: boolean;
      readonly isExplicitRemote: boolean;
      readonly isLoopbackApiBase: boolean;
      readonly isLoopbackWindowOrigin: boolean;
      readonly serverMode: ServerDeploymentMode;
      readonly authRequired: boolean;
      readonly authenticated: boolean;
      readonly hostname: string | null;
      readonly platformOs: string | null;
      readonly pathSeparator: "/" | "\\";
      readonly dataRoot: string | null;
      readonly extraDataRoots: readonly string[];
      readonly browseRootLocked: boolean;
      readonly maxUploadBytes: number;
      readonly maxTextReadBytes: number;
      readonly capabilities: {
        readonly serverFileBrowser: boolean;
        readonly serverProjectIo: boolean;
        readonly sessionFiles: boolean;
        readonly multipartUpload: boolean;
        readonly streamingDownload: boolean;
      };
    }
    export function canUseLocalDesktopFs(ctx: ResolvedRuntimeContext): boolean;
    export function isRemoteBackend(ctx: ResolvedRuntimeContext): boolean;
    export function useRuntimeContext(): ResolvedRuntimeContext;
    ```
  - `ControlRoomApi.ts` (delegujące do `serverFsApi.ts`, `sessionFilesApi.ts`, `authenticatedMedia.ts`):
    ```ts
    export interface UploadProgressEvent { readonly loaded: number; readonly total: number | null; }
    export interface StreamingUploadHandle<T> { readonly promise: Promise<T>; readonly abort: () => void; }
    // Pola na `ControlRoomApi`:
    readonly platform: { getPublicContext(): Promise<PublicRuntimeContextResource>; getRuntimeContext(): Promise<RuntimeContextResource>; };
    readonly fs: ServerFsApi;
    readonly sessionFiles: SessionFilesApi;
    readonly persistenceProjects: ServerProjectsApi; // openPath, saveToServer, recordOutcomeOnServer, uploadArchive, downloadArchive, uploadSessionImport, inspectImportFromPath, commitImportFromPath
    downloadBinaryToDevice(path: string, fallbackFileName: string, options?: { signal?: AbortSignal }): Promise<void>;
    fetchAuthenticatedBlob(path: string, options?: { signal?: AbortSignal }): Promise<Blob>;
    ```
  - `authenticatedMedia.ts`:
    ```ts
    export function useAuthenticatedBlobUrl(api: ControlRoomApi, path: string | null): string | null;
    ```
  - `ProjectDocumentController.ts`:
    ```ts
    export type ProjectStorageLocation =
      | { readonly kind: "server"; readonly path: string; readonly workspaceItemId?: string | null }
      | { readonly kind: "local_host"; readonly path: string }
      | null;
    // Nowe / rozszerzone metody:
    openFromServerPath(target: { path?: string; workspaceItemId?: string }): Promise<ProjectDocumentResource>;
    saveToServer(options?: { targetPath?: string; saveAs?: boolean; overwrite?: boolean; forceReplaceDifferentProject?: boolean }): Promise<void>;
    uploadArchiveToServer(file: File, options?: { targetDir?: string; open?: boolean; onProgress?: (e: UploadProgressEvent) => void }): StreamingUploadHandle<...>;
    ```
  - Nowa komenda: `workspace.save-project-as` (`Ctrl+Shift+S` / `Cmd+Shift+S`) w `projectWorkspaceCommandPolicy.ts`, `shellCommands.ts`, `appMenuModel.tsx` oraz odsprzęglony callback/intent `requestServerFileBrowser(mode, options)` w `shellCommands.ts` (aby Task 6 kompilował się czysto przed powstaniem komponentu UI w Task 7 i jego zamontowaniem w `WorkspaceShellClient.tsx` w Task 8).

**Kroki:**
- [ ] **[RF-4]** Zaktualizować `apps/control-room/next.config.ts:416`: `proxyClientMaxBodySize: process.env.FULLMAG_PROXY_MAX_BODY_SIZE ?? "512mb"`.
- [ ] **[RF-2, RF-3]** Zaimplementować `runtimeContext.ts`, `useRuntimeContext.ts`, `RemoteAuthGate.tsx` i podpiąć dwuetapowy rozruch w `KernelProvider.tsx`:
  - najpierw `GET /v2/platform/public-context` (bez auth), potem — gdy `!authRequired` lub istnieje token z profilu Remote Tab / `sessionStorage` — `GET /v2/platform/runtime-context`;
  - w same-origin `remote` przy `authRequired && 401` wyświetlić `RemoteAuthGate`, zapisując token **wyłącznie** w `sessionStorage` per origin (zero `localStorage`, zero URL) + przycisk `Sign out`;
  - `canUseLocalDesktopFs` zwraca `true` wyłącznie gdy `hasTauriBridge && !isExplicitRemote && isLoopbackApiBase && serverMode === "local"` (zawsze `false` dla `"unknown"`).
- [ ] Zaimplementować `serverFsApi.ts`, `sessionFilesApi.ts`, `authenticatedMedia.ts` i podpiąć w `ControlRoomApi.ts` oraz `apiPaths.ts` / `apiTypes.ts`:
  - uploady `multipart/form-data` przez `XMLHttpRequest` zamknięty wyłącznie wewnątrz `ControlRoomApi` (`upload.onprogress`, `xhr.abort()`, `Authorization: Bearer`, `withCredentials`, `x-fullmag-session-scope`, `x-api-contract-version`, przepisywanie prefiksu `/v2/sessions/{id}/...`);
  - `downloadBinaryToDevice` i `useAuthenticatedBlobUrl` z bezpiecznym `URL.revokeObjectURL` i zwalnianiem pamięci cache.
- [ ] **[RF-4]** Zrefaktoryzować `ProjectDocumentController.ts`, `ScriptProjectActivation.ts` i `RunOutcomeConnector.tsx`:
  - wprowadzić `storageLocation: ProjectStorageLocation` (z kompatybilnym getterem pomocniczym gdzie potrzebny);
  - dla `storageLocation.kind === "server"` i `archive_base64 === null`: włączyć `canSave()` (gdy `mode === "read_write"`), w `synchronizeAuthoring()` utrzymywać brudne `scene_document`/`applied_source` lokalnie (bez wywołania `/v2/persistence/projects/authoring`), a w `save()`/`saveAs()` wysyłać je wprost do `POST /v2/persistence/projects/save` z `source_path`, `expected_project_id`, `expected_revision`;
  - obsłużyć `409 file_already_exists` / `409 project_identity_conflict` / `409 project_revision_conflict` (czytelne błędy dla dialogu potwierdzenia) oraz `422 session_archive_requires_import` z `staged_import_token` (akcja 1-klikowego importu sesji);
  - w `RunOutcomeConnector.tsx` dla `storageLocation.kind === "server"` wywoływać `POST /v2/persistence/projects/record-outcome` z pełnym `preview: { png_base64, colouring }`;
  - w `ScriptProjectActivation.ts:71-94` zamienić niekompatybilne ścieżki `output_storage` (np. ścieżka z Windows na serwerze Linux lub poza `data_root`) na `outputStorageDefaults()` serwera z powiadomieniem toast.
- [ ] Zarejestrować `workspace.save-project-as` (`Ctrl+Shift+S`) i podpiąć przepływ `Save` / `Save As` / `Open Project` w `projectWorkspaceCommandPolicy.ts`, `shellCommands.ts`, `appMenuModel.tsx` (wzywając otwarcie `ServerFileBrowserDialog` zamiast Tauri gdy `!canUseLocalDesktopFs(ctx)`).
- [ ] Napisać testy jednostkowe Vitest: `runtimeContext.test.ts` (wszystkie 4 topologie + stan `"unknown"` fail-closed) i `ProjectDocumentController.server.test.ts` (`archive_base64 === null`, `canSave`, skip `/authoring`, `save`/`saveAs` z `409`, `record-outcome`, `422` + `staged_import_token`).

**Weryfikacja:**
- `pnpm --dir apps/control-room run typecheck`
- `pnpm --dir apps/control-room test src/kernel/runtime/runtimeContext.test.ts src/kernel/persistence/ProjectDocumentController.server.test.ts`

---

### Task 7 (`fe-browser-session-ui`): Zunifikowany `ServerFileBrowserDialog` (5 trybów) oraz zakładka Explorer `Session Files` (`"session-files"`)

**Zależności:** Task 6 (równoległe z Task 8 — Task 8 importuje poniższy zamrożony kontrakt `ServerFileBrowserDialogProps`).

**Pliki:**
- Nowe: `apps/control-room/src/shared/files/ServerFileBrowserDialog.tsx`, `apps/control-room/src/shared/files/ServerFileBrowserDialog.model.ts`, `apps/control-room/src/shared/files/useServerDirectoryResource.ts`, `apps/control-room/src/shared/files/ServerFileBrowserDialog.test.tsx`, `apps/control-room/src/design/styles/file-browser.css`, `apps/control-room/src/modules/explorer/session-files/SessionFilesPanel.tsx`, `apps/control-room/src/modules/explorer/session-files/SessionFilesUploadQueue.tsx`, `apps/control-room/src/modules/explorer/session-files/useSessionFilesResource.ts`, `apps/control-room/src/modules/explorer/session-files/SessionFilesPanel.test.tsx`
- Modyfikacja: `apps/control-room/src/modules/explorer/explorerTypes.ts`, `apps/control-room/src/modules/explorer/explorerTabs.ts`, `apps/control-room/src/modules/explorer/explorerStore.ts`, `apps/control-room/src/modules/explorer/manifest.ts`, `apps/control-room/src/modules/explorer/ExplorerModule.tsx`, `apps/control-room/src/kernel/events/eventTypes.ts`, `apps/control-room/src/kernel/layout/WorkspaceSideRail.model.ts`

**Interfejsy:**
- **Consumes:** `useRuntimeContext`, `canUseLocalDesktopFs`, `isRemoteBackend`, `ControlRoomApi.{fs, sessionFiles, downloadBinaryToDevice}` (Task 6).
- **Produces:**
  - `apps/control-room/src/shared/files/ServerFileBrowserDialog.tsx` (kontrakt publiczny dla Task 8):
    ```ts
    export type ServerFileBrowserMode =
      | "open-project"
      | "save-project"
      | "pick-directory"
      | "pick-file"
      | "browse";

    export interface ServerFileBrowserSelection {
      readonly path: string;
      readonly entry?: ServerFsEntryResource;
      readonly overwriteConfirmed?: boolean;
      readonly forceReplaceDifferentProject?: boolean;
    }

    export interface ServerFileBrowserDialogProps {
      readonly open: boolean;
      readonly mode: ServerFileBrowserMode;
      readonly title?: string;
      readonly initialPath?: string | null;
      readonly defaultFileName?: string;
      readonly acceptExtensions?: readonly string[];
      readonly allowBundleDirs?: boolean;
      readonly onOpenChange: (open: boolean) => void;
      readonly onConfirm: (selection: ServerFileBrowserSelection) => void | Promise<void>;
      readonly onRequestNativeSystemDialog?: () => void; // renderowane WYŁĄCZNIE gdy canUseLocalDesktopFs(ctx) === true
    }
    ```
  - Zakładka Explorer `"session-files"` (`label: "Files"`, ikona `FolderOpen`, komenda `explorer.open-session-files`).

**Kroki:**
- [ ] Zaimplementować `ServerFileBrowserDialog.model.ts`, `useServerDirectoryResource.ts`, `file-browser.css` i `ServerFileBrowserDialog.tsx`:
  - wszystkie 5 trybów (`open-project`, `save-project` z automatycznym `.fms` + `AlertDialog` nadpisania, `pick-directory`, `pick-file` z `acceptExtensions`/`allowBundleDirs`, `browse` z `New folder`/`Rename`/`Delete` + `AlertDialog`);
  - nagłówek z plakietką zakresu (`REMOTE · <label>` vs `LOCAL · Data Root`), klikalne breadcrumbs zakotwiczone na korzeniu jaila, edytowalne pole ścieżki (`JetBrains Mono`), `Up`, `Refresh`, `New folder`, filtr tekstowy;
  - lewy pasek skrótów (`Current Session`, `Data Root`, `Workspace Roots`, `Recent Locations` zapisywane w `localStorage` **z kluczem po `apiBaseUrl`**);
  - tabela wpisów z pełną nawigacją klawiaturą (`ArrowUp`/`Down`, `Enter`, `Backspace`, `Esc`), rozmiarami w `tabular-nums`, bez `backdrop-filter` na wierszach (tylko kontener dialogu + `prefers-reduced-transparency`/`prefers-reduced-motion`);
  - stopka: po lewej `Upload from computer…`, `Download copy to computer` oraz przycisk `System dialog…` **ukryty bezwarunkowo gdy `!canUseLocalDesktopFs(ctx)`**.
- [ ] **[RF-5]** Zaimplementować `useSessionFilesResource.ts` (podpięty pod thin WS `session_files`, zero pollingu), `SessionFilesUploadQueue.tsx` (wstępna walidacja `maxUploadBytes`, bajty `tabular-nums`, `Cancel` per plik, obsługa kolizji `409 file_exists`: `Overwrite` / `Keep both` / `Cancel` + `Apply to all`) oraz `SessionFilesPanel.tsx`:
  - w stanie bezsesyjnym (ADR 0039): `EmptyState` bez kontrolek mutacji, przycisk `Browse Server Files…`, **zero** wywołań `/v2/sessions/current/*`;
  - w aktywnej sesji: breadcrumb względny, `Upload files…`, pełnopanelowy Drag & Drop, `New folder`, `Refresh`, `Open in Server Browser`, akcje per wpis (`Copy relative path`, uwierzytelniony `Download`, kontekstowe `Use in workspace`, `Rename`, `Delete` z `AlertDialog`).
- [ ] Zarejestrować `"session-files"` w `explorerTypes.ts`, `explorerTabs.ts`, `explorerStore.ts`, `explorer/manifest.ts`, `ExplorerModule.tsx`, `eventTypes.ts` i `WorkspaceSideRail.model.ts` (`LIVE_ZONE2_EXPLORER_TAB_IDS`) + komendę `explorer.open-session-files`.
- [ ] Napisać testy Vitest `ServerFileBrowserDialog.test.tsx` (wszystkie 5 trybów, ukrycie `System dialog…` w trybie zdalnym, breadcrumbs w korzeniu jaila) oraz `SessionFilesPanel.test.tsx` (stan bezsesyjny = 0 wywołań API sesji; kolejka uploadu + obsługa `409`).

**Weryfikacja:**
- `pnpm --dir apps/control-room run typecheck`
- `pnpm --dir apps/control-room test src/shared/files/ServerFileBrowserDialog.test.tsx src/modules/explorer/session-files/SessionFilesPanel.test.tsx`

---

### Task 8 (`fe-caller-migrations`): Migracja wszystkich 11 obszarów wywołań, 3-stanowy `RemoteBackendWorkspaceHost` i `ImportStlDialog`

**Zależności:** Task 6 (i kontrakt `ServerFileBrowserDialogProps` z Task 7).

**Pliki:**
- Nowe: `apps/control-room/src/modules/inspector/dialogs/ImportStlDialog.tsx`
- Modyfikacja: wszystkie pliki wylistowane dla Task 8 w sekcji `File Structure` (`StartScreen`, `RecentProjects`, `ProjectDetails`, `ResultInspector`, `ScriptInspector`, `ProjectThumb`, `IndexedLocations`, `ImportSection`, `OpenSavedRunForm`, `useWorkspaceSource`, `recentIndexHost`, `downloadUrl`, `scriptOpen`, `thumbnailCache`, `NewProblemDialog`, `scriptAuthoringBridgeActions`, `DirectoryBrowserDialog`, `remoteBackends`, `RemoteBackendWorkspaceHost`, `WorkspaceShellClient`, `GeometryShapeSections`, `MagneticTextureCoreSections`, `StudyInspectorDialogs`, `StudyRecoverySpec`, `PostprocessRightToolPanels`, `ReferenceImportSection`, `AbsorptionSpectrumSurface`).

**Interfejsy:**
- **Consumes:** `useRuntimeContext`, `canUseLocalDesktopFs`, `ControlRoomApi`, `useAuthenticatedBlobUrl`, `ProjectDocumentController` (Task 6); `ServerFileBrowserDialog` (Task 7).
- **Produces:**
  - `apps/control-room/src/kernel/remote/remoteBackends.ts`:
    ```ts
    export type RemoteBackendViewMode = "lobby" | "project-workspace" | "live-session";
    // Rozszerzenie `RemoteBackendConnection`:
    readonly viewMode?: RemoteBackendViewMode;
    readonly activeProjectPath?: string | null;
    readonly activeProjectWorkspaceItemId?: string | null;
    ```
  - `apps/control-room/src/modules/inspector/dialogs/ImportStlDialog.tsx`: modal z zakładkami `Server / Session File` (`importAssetFromSession` / ścieżka z `ServerFileBrowserDialog`) i `Upload from Computer` (`multipart/form-data`) + jednostka/skala, naprawiający komendę `geometry.import-stl` z Ribbona i Explorera.

**Kroki:**
- [ ] **[RF-3]** Zmigrować Start Screen i inspektory (`StartScreen.tsx`, `RecentProjects.tsx`, `ProjectDetails.tsx`, `ResultInspector.tsx`, `ScriptInspector.tsx`, `IndexedLocations.tsx`, `ImportSection.tsx`, `OpenSavedRunForm.tsx`, `useWorkspaceSource.ts`, `recentIndexHost.ts`, `scriptOpen.ts`):
  - `openRecent` dla `origin === "api"` wywołuje `ProjectDocumentController.openFromServerPath`;
  - `Browse…`, `Add file by path…`, `Open script…`, `IndexedLocations` i `OpenSavedRunForm` używają `ServerFileBrowserDialog`;
  - odczyt skryptów przez `GET /v2/workspace/items/:id/content` / `GET /v2/fs/read` gdy `!canUseLocalDesktopFs`;
  - w trybie zdalnym zamiast Tauri `reveal_in_file_manager` wyświetlać `Browse folder on server` + `Copy path` + uwierzytelniony `Download`;
  - `ImportSection` używa streamingowego `POST /v2/persistence/imports/upload` / `imports/from-path` dla dużych `.fms`.
- [ ] Zmigrować `downloadUrl.ts`, `ProjectThumb.tsx` i `thumbnailCache.ts` na `api.downloadBinaryToDevice` oraz `useAuthenticatedBlobUrl` (zero `<a href>` / `<img src>` bez Bearer auth).
- [ ] Zmigrować `NewProblemDialog.tsx` (`Browse…` otwiera `ServerFileBrowserDialog(mode="pick-directory")` gdy `capabilities.serverFileBrowser`), `scriptAuthoringBridgeActions.ts` (`save-as` przez `POST /v2/sessions/current/model/script/save-as` + `ServerFileBrowserDialog`, `scriptRunHost` ściśle za `canUseLocalDesktopFs`) oraz `DirectoryBrowserDialog.tsx` (cienki wrapper nad `ServerFileBrowserDialog` bez wycieku `Native Picker` w trybie zdalnym).
- [ ] Zmigrować `remoteBackends.ts`, `RemoteBackendWorkspaceHost.tsx` i `WorkspaceShellClient.tsx`:
  - 3-stanowa maszyna widoków `lobby | project-workspace | live-session`;
  - w `RemoteBackendLobby`: plakietka `server_mode` + `data_root`, przyciski `Open Project (.fms)…` i `Browse Server Files…`, picker `output_dir` w Create Simulation, lista `Recent Projects & Results` z `useWorkspaceItems()`;
  - otwarcie `.fms` z lobby przechodzi do `project-workspace` (montując bezsesyjny `UnifiedWorkspaceShell` bez tworzenia sesji runtime — ADR 0033/0039).
- [ ] Zbudować `ImportStlDialog.tsx` i podpiąć go do `geometry.import-stl` (Ribbon/Explorer) oraz zmigrować wszystkie pozostałe pickery zasobów: `GeometryShapeSections.tsx` (`meshAssetPath`), `MagneticTextureCoreSections.tsx` (`fieldSourcePath` z rozszerzeniem `.ovf`), `StudyInspectorDialogs.tsx`, `StudyRecoverySpec.tsx` (naprawa niespójności `.ovf`/`.npz` vs `.fms`), `PostprocessRightToolPanels.tsx` (`reference_m0_path`), `ReferenceImportSection.tsx`, `AbsorptionSpectrumSurface.tsx` (wtórne `Pick from server / session…` + wybór `Save to server…` / `Download` przy eksporcie).
- [ ] **[RF-3]** Wykonać audyt `rg` w `apps/control-room/src` na wszystkie wywołania Tauri FS (`open_project_archive_dialog`, `save_project_archive`, `pick_output_directory`, `pick_script_dialog`, `reveal_in_file_manager`, `script_save_and_bind`, `project_record_outcome`), potwierdzając że 100% jest osłonięte przez `canUseLocalDesktopFs(ctx)`.

**Weryfikacja:**
- `pnpm --dir apps/control-room run typecheck`
- `pnpm --dir apps/control-room test`
- `just lint-control-room-source`
- `just check-control-room-production-source`

---

### Task 9 (`e2e-verification`): Weryfikacja live HTTP/API i E2E w przeglądarce dla trybów `remote` i `remote-controlled` + końcowe bramki

**Zależności:** Tasks 1–8.

**Pliki:**
- Nowe: `apps/control-room/scripts/smoke-remote-files-and-projects.mjs` (skrypt weryfikacyjny API + Playwright E2E uruchamiany przeciwko izolowanemu Docker DEV worktree).

**Interfejsy:**
- **Consumes:** działający stos Docker DEV worktree (`backend` + `frontend`) oraz binarki `fullmag-api` / `fullmag` zbudowane w kontenerze `backend`.
- **Produces:** powtarzalny raport weryfikacji wszystkich 5 obszarów `Review Focus` (RF-1..RF-5) oraz zielone wszystkie bramki źródeł.

**Kroki:**
- [ ] **[RF-1, RF-2, RF-4, RF-5] Weryfikacja HTTP/API w kontenerze Docker worktree (tryby `remote` + Bearer, `remote` + `FULLMAG_ALLOW_INSECURE_NO_AUTH=1`, `remote-controlled` + Bearer):**
  - `DataRootPolicy`: `/etc/passwd`, `../`, symlink wskazujący na `/etc/hosts`, stare `workspace_item_id` spoza jaila, `PUT /v2/analysis/persistence/sidecar` i `PUT /v2/platform/output-storage` poza jail → `403 path_outside_data_root`; domyślny `output_parent` == `<data_root>/results`, `temp_parent` == `<state_root>/tmp`.
  - Auth / CORS / CSRF: w `remote` z Bearer `/` i `/v2/platform/public-context` → `200` (bez `hostname`/`data_root`), `/v2/platform/runtime-context` → `401` bez tokena / `200` z Bearer; `OPTIONS` z `x-api-contract-version` → `200`; brak `Access-Control-Allow-Origin: *` bez `FULLMAG_CORS_ALLOW_ORIGINS`; w `remote` + `FULLMAG_ALLOW_INSECURE_NO_AUTH=1` mutacja skryptu same-origin przechodzi, a cross-site z obcym `Origin` → `403 csrf_origin_rejected`.
  - Projekty `.fms`: `open-path` → `save` (z weryfikacją zachowania STL, `provenance.json`, `author_identity`, `script.py`) → `409 project_revision_conflict` → `save_as` (`409 file_already_exists` bez `overwrite`; `409 project_read_only` / `409 target_not_writable_project` dla pliku `can_write == false` i losowego pliku) → `record-outcome` z `preview: { png_base64, colouring }` → `projects/download` z Bearer.
  - Duże archiwa i `422`: upload multipart `>128 MiB` (np. `160 MiB`) do `/v2/sessions/{id}/files/upload` i `/v2/persistence/imports/upload` → `201`/`200` + zgodny SHA-256; przekroczenie `FULLMAG_MAX_UPLOAD_BYTES` → `413 upload_too_large` i brak osieroconych `.part`; upload czystego archiwum sesji przez `projects/upload` → `422 session_archive_requires_import` + `staged_import_token` → udany import przez `imports/from-path` bez ponownego uploadu; legacy `.fms` z `manifest/workspace.json` otwiera się przez `parse_legacy_archive`.
  - Sesje i `session_dir`: dwie równoległe sesje scratch (izolacja plików, wgranie `disk.stl` + skrypt `"disk.stl"` → `apply` `200`, `GET .../data/artifacts/...` `200`); sesja ze skryptu użytkownika + `DELETE /v2/sessions/{id}?purge_files=true` usuwa `<session_dir>`, pozostawiając plik skryptu użytkownika nienaruszony.
  - CLI: `fullmag serve --mode remote-controlled --bind 0.0.0.0` bez tokena odmawia startu; z `--generate-auth-token` startuje z `static_ui_enabled: false`.
- [ ] **[RF-2, RF-3, RF-4, RF-5] Weryfikacja E2E w przeglądarce (Playwright):**
  - Topologia `remote` (same-origin + Bearer): wejście na `/` → `RemoteAuthGate` (`sessionStorage`, brak tokena w `localStorage`) → Start Screen → `Open Project` przez `ServerFileBrowserDialog` → edycja sceny (z `archive_base64 === null`) → `Save` → `Save As` (nowy katalog + `AlertDialog` nadpisania) → odświeżenie Start Screen i weryfikacja miniaturki `blob:` w `Recent Projects`.
  - Topologia `remote-controlled` (Remote Tab): `ConnectRemoteBackendDialog` → otwarcie `.fms` z `RemoteBackendLobby` w bezsesyjnym `project-workspace` (zero żądań `POST /v2/sessions`) → powrót do lobby i utworzenie sesji z pickerem `output_dir` → zakładka Explorer `Files` → upload `.stl` i `.ovf` (pasek postępu, `409` → `Keep both`, `Copy relative path`, `Download`, `Delete`) → import `.stl` przez `ImportStlDialog`.
  - Tryb bezsesyjny (ADR 0039): zakładka `Files` pokazuje `EmptyState` i wykonuje 0 żądań `/v2/sessions/current/*`.
- [ ] Uruchomić komplet końcowych bramek źródeł i zweryfikować czysty stan repozytorium:
  - `just check-api-source`
  - `just check-cli-source`
  - `pnpm --dir apps/control-room run typecheck`
  - `pnpm --dir apps/control-room test`
  - `just lint-control-room-source`
  - `just check-control-room-production-source`

**Weryfikacja:**
- Wszystkie powyższe polecenia kończą się kodem wyjścia `0`, a skrypt `smoke-remote-files-and-projects.mjs` raportuje 100% zaliczonych asercji dla RF-1..RF-5.

---

## Autokontrola planu (5-point Self-Review)

1. **Pokrycie specyfikacji (100%):** Zweryfikowano pokrycie wszystkich 12 sekcji [2026-12-14-remote-mode-files-and-projects-design.md](file:///home/kkingstoun/git/fullmag/worktrees/remote-mode-files-and-projects/docs/superpowers/specs/2026-12-14-remote-mode-files-and-projects-design.md) oraz wszystkich 9 rozstrzygnięć z builder-checka (`#21`–`#23`): rozdzielony `public-context`/`runtime-context` + `RemoteAuthGate`, `CommitOverwritePolicy` + zachowanie `parse_legacy_archive`, fail-closed CORS/CSRF + `x-api-contract-version`, cienki `ProjectDocumentController` + współdzielony `provenance` + `preview: { png_base64, colouring }`, trwały `output_parent = <data_root>/results` + jail `workspace.db`, 3-stanowy `RemoteBackendWorkspaceHost`, temp uploads + `imports/upload` + `422` `staged_import_token`, niezmienniki startowe w `fullmag-api` + domyślny nadzór `fullmag serve`, dedykowany `<session_dir>` dla wszystkich sesji + retencja/bezpieczeństwo `?purge_files=true`.
2. **Brak nakładania plików w równoległych zadaniach:** Mapa plików gwarantuje rozłączność dla każdej pary równoległych zadań: (Task 1 ⊥ Task 2), (Task 3 ⊥ Task 4), (Task 7 ⊥ Task 8 — ze wspólnym zamrożonym kontraktem `ServerFileBrowserDialogProps`). Pliki integrujące (`main.rs`, `router_v2/mod.rs`, `openapi_v2.rs`, `lib.rs`) mają jednego właściciela (Task 3).
3. **Weryfikacja ścieżek w rzeczywistym worktree:** Wszystkie istniejące ścieżki źródłowe zostały zweryfikowane w `/home/kkingstoun/git/fullmag/worktrees/remote-mode-files-and-projects` (m.in. `crates/fullmag-api/src/imported_geometry_sources.rs`, `crates/fullmag-api/src/session_persistence.rs`, `crates/fullmag-api/src/router_v2/handlers/analysis/sessionless_data.rs`, dokładne ścieżki pod `apps/control-room/src/`).
4. **Brak naruszenia ograniczeń repozytorium:** Plan nie zawiera żadnego wywołania hostowego `cargo test` ani `just test`; wszystkie kompilacje Rusta kieruje przez `just check-api-source`, `just check-cli-source` i `just docker-dev-codegen` w izolowanym worktree Docker.
5. **Spójność interfejsów `Consumes` ↔ `Produces`:** Każdy nowy typ/endpoint produkowany przez wcześniejsze zadanie (`CommitOverwritePolicy`, `provenance::*`, `DataRootPolicy`, `PublicRuntimeContextResource`, `ServerFileBrowserDialogProps`, `ProjectStorageLocation`) ma dokładnego konsumenta w zadaniu kolejnym bez nieokreślonych luk czy ukrytych założeń.
