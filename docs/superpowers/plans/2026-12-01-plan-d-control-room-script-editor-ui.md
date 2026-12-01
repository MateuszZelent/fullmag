# Plan D: Moduł `script-editor` (CodeMirror 6), 5-Kontekstowy Dynamiczny Inspektor, `Outline`, Maszyna Synchronizacji i Pełne Bramki Kwalifikacji — Plan Wdrożenia

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` (recommended) or `superpowers:executing-plans` to implement this plan task-by-task inside a dedicated task worktree (`using-git-worktrees`). Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Dostarczyć kompletne doświadczenie użytkownika w Control Room i Tauri: 5. zakładkę `Script` na bazie CodeMirror 6 + `@lezer/python`, 5-kontekstowy Dynamiczny Inspektor Poleceń w ujednoliconym 8-slotowym `InspectorTemplate`, 8. zakładkę lewej szyny `Outline`, centralną bramkę spójności (No-Divergence Fence), dwupoziomowe sparowane Undo, bezpieczny zapis obok VS Code (`script_save_and_bind` w Tauri), wygaszenie 42 przejściowych shimów `script_builder` oraz pełną kwalifikację przeglądową w Catppuccin Mocha i Latte z dowodem WebGL.

**Architecture:** Sesyjny zewnętrzny store `scriptEditorStore.ts` (`useSyncExternalStore`) utrzymuje żywy `EditorState` CodeMirror 6 i stan maszyny 4 stanów `(S1, S2, S3, S4)` ponad odmontowywaniem zakładek (`ADR 0070`). Przeglądarkowy `@lezer/python` + `dsl_schema.v1` zapewniają `<1 ms` podpowiedzi, zwijanie `# %%` i rozpoznawanie komend pod kursorem (również niekompletnych), kierując selekcję `script-cursor` do jedynego `InspectorTemplate` w trybie `scriptBuffer` (zero okienek przy klikaniu linii). Centralny interceptor w `ControlRoomApi.ts` chroni przed rozjazdem `BUFFER_AHEAD` dla wszystkich ~25 metod mutujących model, a `AuthoringHistoryController` paruje snapshoty sceny i skryptu.

**Tech Stack:** React 19, Next.js 16 (`output: "export"`), TypeScript 6, CodeMirror 6 (`@codemirror/*`, `@lezer/highlight`), `lucide-react`, Radix UI, Tauri Rust (`apps/desktop/src-tauri`), Vitest, Playwright, `react-doctor`.

**Spec:** [2026-12-01-python-editor-surgical-sync-design.md](../specs/2026-12-01-python-editor-surgical-sync-design.md) *(wymaga Planów A, B i C)*

## Global Constraints

- **Zero raw `#hex` (`scripts/check-architecture-hygiene.mjs:224-245`):** wszystkie kolory składni i edytora (`--fm-syntax-*`, `--fm-editor-*`) definiujemy wyłącznie w `apps/control-room/src/design/styles/theme.css` (Catppuccin Mocha i Latte, kontrast ≥4.5:1 tekst / ≥3:1 UI), podpięte do CodeMirror przez `var(--fm-...)`.
- **Glass & Motion (`.agents/instructions/frontend.md`):** `backdrop-filter` wyłącznie na stabilnych kontenerach paneli, **nigdy** na `.cm-scroller`, `.cm-content`, `.cm-line` ani `.cm-gutters`; respektuj `prefers-reduced-motion` i `prefers-reduced-transparency`.
- **Granice modułów i API (`check-architecture-hygiene.mjs`, `check-api-hygiene.mjs`):** zero importów wewnętrznych między modułami (tylko `@/modules/<id>/public`, kernel, `src/shared`); zero `fetch()` ani ręcznych `"/v2/..."` poza `src/kernel/api/**`; brak Zusta­nda (`useSyncExternalStore` + `useResource`); ribbon używa wyłącznie deklaratywnych `commandId`.
- **WebGL & Pamięć (`ADR 0070`, `audit-viewport-main-tab-memory.mjs`):** `CENTER_TAB_IDS` zaktualizowany o `script-editor`; przełączenie na `Script` odmontowuje nieaktywny `viewport-3d` (`canvasCount === 0`), a podział `3D + Script` utrzymuje 1 żywy canvas WebGL bez strat kontekstu i bez jałowych przerysowań.
- **R2 (brak władzy ścieżki po stronie renderera):** Tauri `script_save_and_bind` otwiera natywny dialog Save i zwraca nieprzezroczyste `WorkspaceItem` ID — renderer nigdy nie podaje arbitralnej ścieżki zapisu.

## Review Focus

1. **Pętla zwrotna focusu między `3D`/`Explorer` a `Script` w trybie Split-Screen:** wybór obiektu w `3D` musi przewinąć i podświetlić odpowiadający zakres linii w `Script` **bez** kradzieży focusu edytora i bez nadpisania `SelectionController` z powrotem na `script.command`. → *Przypięte do Task 3.*
2. **Przechwytywanie skrótów klawiszowych (`Ctrl+Z`, `Ctrl+Y`, `Ctrl+Enter`, `Ctrl+S`, `Alt+Z`, `1/W/E/R/F`):** pisanie w CodeMirror (`contenteditable="true"`) nie może odpalać skrótów 3D (`1/W/E/R/F`), `Ctrl+Z` w edytorze cofa wyłącznie transakcje bufora (do granicy `IN_SYNC`), a `Ctrl+Enter` uruchamia `Apply to Scene` zarówno z focusu w edytorze, jak i w Inspektorze. → *Przypięte do Task 2 i Task 4.*
3. **Przełączenie sesji, `New Problem` lub `Open Saved Results` przy niezaaplikowanych edycjach `BUFFER_AHEAD`:** `PendingFormRegistry` w trybie `scriptBuffer` musi wymusić potwierdzenie użytkownika zamiast cichego `reset()` i wyczyścić `scriptEditorStore` po zatwierdzonym porzuceniu. → *Przypięte do Task 4.*
4. **Usunięcie obiektu z UI z referencjami krzyżowymi (np. używanego w `couplings` lub w pętli `for`):** UI nie może wykonać cichego uszkodzonego patcha — musi wyświetlić `PatchPreview` z listą dotkniętych linii przed zatwierdzeniem. → *Przypięte do Task 6.*
5. **Statyczny eksport Tauri (`next build` z `output: "export"`) i CSP `worker-src 'self' blob:`:** pakiety CodeMirror 6 muszą budować się czysto bez błędów SSR (`window is not defined`), bez ładowania zewnętrznych CDN i bez naruszania CSP. → *Przypięte do Task 1 i Task 7.*

## File Structure

- **Create:**
  - `apps/control-room/src/modules/script-editor/manifest.ts`, `public.ts`, `scriptEditorStore.ts`, `ScriptEditorModule.tsx`, `cmTheme.ts`, `cmGutter.ts`, `cmCellsFold.ts`, `cmDslAutocomplete.ts`, `cmDiffView.ts`, `ScriptConflictBanners.tsx`, `NoDivergenceFenceDialog.tsx`, `DeleteScriptImpactDialog.tsx`.
  - `apps/control-room/src/modules/inspector/routes/scriptCommandRoutes.tsx` & `apps/control-room/src/modules/inspector/panels/script-command/ScriptCommandInspectorSpec.tsx` — 5-kontekstowy Dynamiczny Inspektor przez jedyny `InspectorTemplate`.
  - `apps/control-room/src/modules/explorer/ScriptOutlinePanel.tsx` — 8. zakładka lewej szyny `Outline`.
- **Modify:**
  - `apps/control-room/package.json` & `pnpm-lock.yaml` — pakiety CodeMirror 6 + `@codemirror/lang-python` + `@lezer/highlight`.
  - `apps/control-room/src/design/styles/theme.css` — tokeny `--fm-syntax-*` i `--fm-editor-*` (Catppuccin Mocha i Latte).
  - `apps/control-room/src/kernel/api/apiPaths.ts`, `ControlRoomApi.ts` (metody skryptowe + centralny interceptor `beforeModelMutation`), `src/kernel/realtime/RealtimeInvalidationBridge.ts`.
  - `apps/control-room/src/modules/registry.ts:28-35`, `src/kernel/layout/ViewportTabHost.tsx:28-33`, `src/kernel/layout/shellCommands.ts:535-545`, `src/kernel/layout/appMenuModel.tsx:52-63,168`, `src/modules/ribbon/ribbonContributions.tsx:764-771,872-885`, `scripts/audit-viewport-main-tab-memory.mjs:6-17`.
  - `apps/control-room/src/kernel/selection/selectionTypes.ts`, `src/modules/inspector/inspectorRouteCatalog.tsx:42-48`, `src/modules/inspector/InspectorDirtySelectionGuard.tsx:53-57`, `src/modules/inspector/template/types.ts:420-471`.
  - `apps/control-room/src/modules/explorer/explorerTypes.ts:29-36`, `explorerTabs.ts:15-23`, `explorerStore.ts:25-44`, `ExplorerModule.tsx:1056-1060`.
  - `apps/control-room/src/kernel/authoring/PendingFormRegistry.ts:1-407`, `studyComputeDraftGuard.ts:3-28`, `AuthoringHistoryController.ts:104-363`.
  - `apps/desktop/src-tauri/src/script_save.rs`, `apps/desktop/src-tauri/src/main.rs:84-122`, `apps/control-room/src/modules/start/model/workspaceHost.ts:114-130`.
  - `packages/fullmag-py/src/fullmag/runtime/script_builder/__init__.py` + migracja 41 test/script prywatnych importów `_`.

---

### Task 1: Pakiety CodeMirror 6, tokeny Mocha/Latte, fasada `ControlRoomApi`, WS `RealtimeInvalidationBridge` i `scriptEditorStore.ts`

**Files:**
- Modify: `apps/control-room/package.json` & `pnpm-lock.yaml` *(instalacja w grupie Docker DEV)*
- Modify: `apps/control-room/src/design/styles/theme.css:120-182,300-365`
- Modify: `apps/control-room/src/kernel/api/apiPaths.ts:800-845`
- Modify: `apps/control-room/src/kernel/api/ControlRoomApi.ts:3425-3455`
- Modify: `apps/control-room/src/kernel/realtime/RealtimeInvalidationBridge.ts:532-702,1023-1075`
- Create: `apps/control-room/src/modules/script-editor/scriptEditorStore.ts`
- Test: `apps/control-room/src/modules/script-editor/scriptEditorStore.test.ts`

**Interfaces:**
- Consumes: wygenerowane typy OpenAPI v2 z Planu C Task 8.
- Produces:
  - `ControlRoomApi`: `platform.dslSchema()`, `model.analyzeScript(req)`, `model.patchScript(req)`, `model.applyScript(req)`, `model.saveScript(req)`, `model.restoreScript(req)`.
  - `scriptEditorStore.ts`: `ScriptSyncState = "IN_SYNC" | "BUFFER_AHEAD" | "SCENE_AHEAD" | "SCENE_AHEAD_UNPATCHED" | "DIVERGED"`, `useScriptEditorState(selector)` (SSR-safe `useSyncExternalStore`), metody `hydrateFromServer`, `dispatchBufferEdit`, `applySurgicalPatchFromServer`, `markApplied`, `markDiskConflict`, `resetForSessionChange`.

- [ ] **Step 1: Napisz testy maszyny 4 stanów w `scriptEditorStore.test.ts` (failing — obejmuje Review Focus #5 SSR snapshot)**
  - Przetestuj przejścia: `IN_SYNC → BUFFER_AHEAD` po edycji bufora, `IN_SYNC → SCENE_AHEAD → IN_SYNC` po chirurgicznym patchu, `BUFFER_AHEAD + external scene rev bump → DIVERGED`, ortogonalne flagi `DISK_CONFLICT` i `RUN_LOCKED`, czyszczenie przy zmianie sesji oraz `getServerSnapshot()` bez dostępu do `window`.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pnpm --dir apps/control-room exec vitest run src/modules/script-editor/scriptEditorStore.test.ts`
  - Expected: FAIL.

- [ ] **Step 3: Zainstaluj pakiety CodeMirror 6 (w grupie Docker DEV), dodaj tokeny w `theme.css`, rozszerz `ControlRoomApi`/`RealtimeInvalidationBridge` i zaimplementuj `scriptEditorStore.ts`**
  - Dodaj `--fm-syntax-{keyword,function,string,number,constant,property,comment,cell}` i `--fm-editor-{bg,gutter,active-line,diff-add,diff-mod,diff-del,flash}` dla obu motywów Mocha i Latte w `theme.css`.

- [ ] **Step 4: Uruchom testy i sprawdź brak surowych `#hex` oraz `check:api-hygiene`**
  - Run: `pnpm --dir apps/control-room exec vitest run src/modules/script-editor/scriptEditorStore.test.ts && pnpm --dir apps/control-room check:architecture-hygiene && pnpm --dir apps/control-room check:api-hygiene`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(control-room): add CodeMirror 6 tokens, script API methods, WS invalidation, and scriptEditorStore"`

---

### Task 2: 5. zakładka środka `Script` (`script-editor` module) z CodeMirror 6, 4-kolumnowym gutterem, `# %%` i autouzupełnianiem `dsl_schema.v1`

**Files:**
- Create: `apps/control-room/src/modules/script-editor/manifest.ts`
- Create: `apps/control-room/src/modules/script-editor/public.ts`
- Create: `apps/control-room/src/modules/script-editor/cmTheme.ts`
- Create: `apps/control-room/src/modules/script-editor/cmGutter.ts`
- Create: `apps/control-room/src/modules/script-editor/cmCellsFold.ts`
- Create: `apps/control-room/src/modules/script-editor/cmDslAutocomplete.ts`
- Create: `apps/control-room/src/modules/script-editor/cmDiffView.ts`
- Create: `apps/control-room/src/modules/script-editor/ScriptEditorModule.tsx`
- Modify: `apps/control-room/src/modules/registry.ts:28-35`
- Modify: `apps/control-room/src/kernel/layout/ViewportTabHost.tsx:28-33`
- Modify: `apps/control-room/src/kernel/layout/shellCommands.ts:535-545`
- Modify: `apps/control-room/src/kernel/layout/appMenuModel.tsx:52-63,168`
- Modify: `apps/control-room/src/modules/ribbon/ribbonContributions.tsx:764-771,872-885`
- Modify: `apps/control-room/scripts/audit-viewport-main-tab-memory.mjs:6-17`
- Test: `apps/control-room/src/modules/script-editor/ScriptEditorModule.test.tsx`

**Interfaces:**
- Consumes: `scriptEditorStore` (Task 1), `useLayoutActions()` (Plan A Task 2), `dsl_schema.v1` przez `useResource`.
- Produces: pełnoprawna 5. zakładka `script-editor` (`Script`) z zachowywaniem `EditorState` przy odmontowaniu, `Wrap: OFF` (`Alt+Z`), 4-kolumnowym gutterem, zwijaniem `# %%`, autouzupełnianiem i podglądem hover z `dsl_schema.v1`, trybem inline Diff oraz skrótem `Ctrl+Enter` → `Apply to Scene`.

- [ ] **Step 1: Napisz testy komponentu i rozszerzeń CodeMirror (failing — obejmuje Review Focus #2)**
  - Przetestuj: (a) odmontowanie i ponowne zamontowanie `ScriptEditorModule` (symulacja przełączenia `Script → 3D → Script`) zachowuje tekst, kursor i stos `Ctrl+Z`, (b) `cmCellsFold` zwija zakresy między nagłówkami `# %%`, (c) `cmDslAutocomplete` zwraca metody z `dsl_schema.v1` wraz z jednostkami i sygnaturami, (d) `Alt+Z` przełącza `EditorView.lineWrapping`, (e) `Ctrl+Enter` w edytorze wywołuje `applyToScene()`, (f) pisanie pojedynczych znaków (`1`, `w`, `f`) nie uruchamia globalnych skrótów viewportu (`isEditableShortcutTarget`).

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pnpm --dir apps/control-room exec vitest run src/modules/script-editor/ScriptEditorModule.test.tsx`
  - Expected: FAIL.

- [ ] **Step 3: Zaimplementuj moduł `script-editor` i zarejestruj go w powłoce**
  - Podłącz wyłącznie zmienne CSS `var(--fm-...)` w `cmTheme.ts`; usuń `workspace.script-view` z `disabledPlaceholder` i `HIDDEN_PLACEHOLDER_COMMAND_IDS`; odblokuj przyciski `Sync Script` na ribbonie `Study`/`Automation` deklaratywnymi `commandId`; dodaj `"script-editor": "Script"` do `CENTER_TAB_IDS` i `CENTER_TAB_TITLES` w `audit-viewport-main-tab-memory.mjs`.

- [ ] **Step 4: Uruchom testy i hygiene**
  - Run: `pnpm --dir apps/control-room exec vitest run src/modules/script-editor/ScriptEditorModule.test.tsx && pnpm --dir apps/control-room check:architecture-hygiene`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(control-room): add Script center tab with CodeMirror 6, 4-column gutter, #%% folding, and DSL autocomplete"`

---

### Task 3: 5-kontekstowy Dynamiczny Inspektor Poleceń (`InspectorTemplate`) i 8. zakładka lewej szyny `Outline`

**Files:**
- Modify: `apps/control-room/src/kernel/selection/selectionTypes.ts:312-330,970-1532`
- Modify: `apps/control-room/src/modules/inspector/inspectorRouteCatalog.tsx:42-48`
- Modify: `apps/control-room/src/modules/inspector/InspectorDirtySelectionGuard.tsx:53-57`
- Create: `apps/control-room/src/modules/inspector/routes/scriptCommandRoutes.tsx`
- Create: `apps/control-room/src/modules/inspector/panels/script-command/ScriptCommandInspectorSpec.tsx`
- Modify: `apps/control-room/src/modules/explorer/explorerTypes.ts:29-36`
- Modify: `apps/control-room/src/modules/explorer/explorerTabs.ts:15-23`
- Modify: `apps/control-room/src/modules/explorer/explorerStore.ts:25-44`
- Create: `apps/control-room/src/modules/explorer/ScriptOutlinePanel.tsx`
- Modify: `apps/control-room/src/modules/explorer/ExplorerModule.tsx:1056-1060`
- Test: `apps/control-room/src/modules/inspector/panels/script-command/ScriptCommandInspectorSpec.test.tsx`
- Test: `apps/control-room/src/modules/explorer/ScriptOutlinePanel.test.tsx`

**Interfaces:**
- Consumes: `scriptEditorStore` (Task 1), `dsl_schema.v1`, `InspectorTemplate` (istniejący 8-slotowy szablon).
- Produces: trasy `script.command`, `script.incomplete`, `script.constant`, `script.cell`, `script.document` w `INSPECTOR_ROUTES` renderujące natywne `PropertyRow` (z trybem `immediate` / brakiem okienek `InspectorDirtySelectionGuard`), opcjami Opcji A (`Edit <CONST>` vs `Override locally`, chronione wyrażenia/pętle, `+ / × Optional parameters`, quick-complete dla niekompletnych wywołań, Quick-Insert dla pustych linii), oraz zakładkę `script-outline` w Explorerze + akcję `Go to Script` na drzewie `Model`.

- [ ] **Step 1: Napisz testy wszystkich 5 kontekstów kursora, braku pętli focusu i `Outline` (failing — obejmuje Review Focus #1)**
  - W `ScriptCommandInspectorSpec.test.tsx`: (a) sprawdź renderowanie wszystkich 5 rodzajów `script.*` przez `InspectorTemplate` (domenowe kolory, `PropertyRow`, brak modalu przy zmianie linii z edycją), (b) edycja kontrolki wysyła atomową transakcję `inspector.patch` do `scriptEditorStore` (z coalescingiem suwaków), (c) dla `SingleConstRef` wyświetla oba przyciski *Edit `MS_PY`* i *Override locally*, (d) dla `ComplexExpr`/`LoopGenerated` nie nadpisuje automatycznie, (e) wybór obiektu w `3D`/`Explorer` przewija `Script` **bez** wywołania zwrotnej selekcji `script.command` (brak pętli focusu!).
  - W `ScriptOutlinePanel.test.tsx`: kliknięcie komórki `# %%`, stałej lub błędu CST skacze kursorem do dokładnej linii w `Script`.

- [ ] **Step 2: Uruchom testy i potwierdź porażkę**
  - Run: `pnpm --dir apps/control-room exec vitest run src/modules/inspector/panels/script-command/ScriptCommandInspectorSpec.test.tsx src/modules/explorer/ScriptOutlinePanel.test.tsx`
  - Expected: FAIL.

- [ ] **Step 3: Zaimplementuj selekcję `script-cursor`, 5-kontekstowy Inspektor i `ScriptOutlinePanel`**
  - Dodaj `ScriptCursorSelectionRef` w `selectionTypes.ts` (i gałąź w `selectionRefEquals`); zarejestruj `SCRIPT_COMMAND_ROUTES` w `inspectorRouteCatalog.tsx`; dodaj zakładkę `script-outline` do `EXPLORER_TABS` (lewa szyna `WorkspaceSideRail` wyrenderuje ją automatycznie!).

- [ ] **Step 4: Uruchom testy i potwierdź przejście**
  - Run: `pnpm --dir apps/control-room exec vitest run src/modules/inspector/panels/script-command/ScriptCommandInspectorSpec.test.tsx src/modules/explorer/ScriptOutlinePanel.test.tsx`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(control-room): add 5-context Dynamic Command Inspector and Script Outline explorer tab"`

---

### Task 4: Centralny interceptor No-Divergence Fence (`ControlRoomApi`), `PendingFormRegistry` `scriptBuffer`, sparowane Undo i ścieżka szybka

**Files:**
- Modify: `apps/control-room/src/kernel/api/ControlRoomApi.ts:4259-4485` *(centralny hook `beforeModelMutation`)*
- Create: `apps/control-room/src/modules/script-editor/NoDivergenceFenceDialog.tsx`
- Modify: `apps/control-room/src/kernel/authoring/PendingFormRegistry.ts:1-407` *(tryb `"scriptBuffer"`)*
- Modify: `apps/control-room/src/kernel/authoring/studyComputeDraftGuard.ts:3-28`
- Modify: `apps/control-room/src/kernel/authoring/AuthoringHistoryController.ts:104-363` *(sparowane `{ scene_before/after, script_before/after }`, limit 50)*
- Test: `apps/control-room/src/kernel/authoring/ScriptSyncGuardsAndHistory.test.ts`

**Interfaces:**
- Consumes: `scriptEditorStore` (Task 1), `api.model.patchScript({ mode: "rebase_check" })`, `api.model.applyScript` i `api.model.restoreScript` (Plan C Task 6).
- Produces:
  - `ControlRoomApi.registerBeforeModelMutationGuard(guard)` przechwytujący wszystkie ~25 mutujących wywołań `/v2/sessions/current/model/...` i `/meshing/...` (z wyłączeniem `/model/script/*`) i pokazujący 3-opcyjny `NoDivergenceFenceDialog` (`Apply Script First` | `Disjoint-Span Rebase` | `Discard Script Edits`).
  - `PendingFormMode = "staged" | "liveViewport" | "immediate" | "scriptBuffer"` chroniący `Compute` (2-przyciskowe potwierdzenie) oraz `New Problem` / `Open Project` / `Open Saved Results` / `ScriptProjectActivation` przed cichym `reset()`.
  - Sparowane Undo/Redo w `AuthoringHistoryController` wywołujące atomowy endpoint `POST /v2/sessions/current/model/script/restore` (przywracający jednocześnie `SceneDocument` `S3` i dokładne historyczne bajty `S2_applied` na serwerze bez `exec()`, z obsługą `409`), plus szybka ścieżka z Inspektora poleceń w stanie `IN_SYNC`.

- [ ] **Step 1: Napisz testy guardów i sparowanego Undo (failing — obejmuje Review Focus #2 i #3)**
  - Przetestuj: (a) mutacja dowolnego z REST endpointów `api.model.*` podczas `BUFFER_AHEAD` uruchamia `beforeModelMutation` i respektuje wszystkie 3 wybory (`Apply First`, `Disjoint-Span Rebase` tylko gdy `rebase_safe === true`, `Discard`), (b) `PendingFormRegistry.prepareTransition({ applyPendingChanges: false })` NIE robi cichego `reset()` na brudnym `scriptBuffer`, lecz zwraca stan wymagający potwierdzenia, (c) `studyComputeDraftBlockedReason` zwraca dedykowany powód dla `scriptBuffer`, (d) `AuthoringHistoryController.undo()` wywołuje atomowy `api.model.restoreScript(...)` z `expected_scene_revision`, `expected_script_revision`, `applied_source`, `applied_source_sha256` i przywraca dokładny `script_before` z komentarzami bez ponownego wykonania Pythona.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pnpm --dir apps/control-room exec vitest run src/kernel/authoring/ScriptSyncGuardsAndHistory.test.ts`
  - Expected: FAIL.

- [ ] **Step 3: Zaimplementuj centralny interceptor, `NoDivergenceFenceDialog`, tryb `scriptBuffer` i sparowane Undo**
  - Podepnij `beforeModelMutation` w `postJson`/`patchJson`/`putJson`/`deleteJson*` w `ControlRoomApi.ts` oraz zaktualizuj `AuthoringHistoryController.ts`.

- [ ] **Step 4: Uruchom testy i potwierdź przejście**
  - Run: `pnpm --dir apps/control-room exec vitest run src/kernel/authoring/ScriptSyncGuardsAndHistory.test.ts`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(control-room): wire central No-Divergence Fence, scriptBuffer draft guards, and paired Scene+Script undo"`

---

### Task 5: UX konfliktów (`DISK_CONFLICT`, `RUN_LOCKED`, `SCENE_AHEAD_UNPATCHED`), zgoda R3 i Tauri `script_save_and_bind`

**Files:**
- Create: `apps/control-room/src/modules/script-editor/ScriptConflictBanners.tsx`
- Modify: `apps/control-room/src/modules/script-editor/ScriptEditorModule.tsx`
- Modify: `apps/desktop/src-tauri/src/script_save.rs:27-337`
- Modify: `apps/desktop/src-tauri/src/main.rs:84-122`
- Modify: `apps/control-room/src/modules/start/model/workspaceHost.ts:114-130`
- Test: `apps/control-room/src/modules/script-editor/ScriptConflictBanners.test.tsx`
- Test: `apps/desktop/src-tauri/src/script_save.rs` *(unit testy Tauri)*

**Interfaces:**
- Consumes: `api.model.saveScript`, `api.model.applyScript`, `disk_write_policy`, `409 script_disk_conflict`, `409 accepted_execution_input_locked`, `409 script_scene_unpatched_conflict` (Plan C Task 6, 7).
- Produces:
  - Komponenty UI dla `DISK_CONFLICT` (`Compare Diff` / `Reload` / `Keep buffer`), `RUN_LOCKED`, `SCENE_AHEAD_UNPATCHED` oraz modal zgody R3 przypięty do `(script_binding_id, binding_revision, script_sha256, session_scope)` (wymagany przy pierwszym uruchomieniu pliku z dysku, po każdym `DISK_CONFLICT`, przy innym pliku o identycznych bajtach oraz po re-bindowaniu innego pliku w tej samej sesji; bez powtarzania dla własnych edycji w otwartej sesji na tym samym `script_binding_id` + `binding_revision`).
  - Komenda Tauri `#[tauri::command] pub async fn script_save_and_bind(...) -> Result<Option<WorkspaceItem>, String>` zgodna z R2 (zapisuje przez natywny dialog Save i rejestruje nieprzezroczyste `WorkspaceItem` do podpięcia pod aktywną sesję).

- [ ] **Step 1: Napisz testy frontendowe banerów/zgody R3 i unit testy Rust dla `script_save_and_bind` (failing)**
  - Frontend: przetestuj wszystkie 4 `disk_write_policy` (`direct`, `explicit_save_only`, `export_copy_only`, `host_dialog_required`), ponowne pytanie R3 po `DISK_CONFLICT`, pierwszym wykonaniu zewnętrznego hasha, innym `script_binding_id` z tym samym `sha256` oraz zmianie `binding_revision`, oraz obsługę `409 script_scene_unpatched_conflict`.
  - Rust (`script_save.rs`): przetestuj `save_and_bind` (atomowy zapis UTF-8 bez BOM, odmowa nadpisania bez potwierdzenia dialogu, brak zaufania do ścieżki z renderera).

- [ ] **Step 2: Uruchom testy i potwierdź porażkę**
  - Run: `pnpm --dir apps/control-room exec vitest run src/modules/script-editor/ScriptConflictBanners.test.tsx` oraz `cargo test --locked --manifest-path apps/desktop/src-tauri/Cargo.toml script_save`
  - Expected: FAIL.

- [ ] **Step 3: Zaimplementuj `ScriptConflictBanners.tsx`, `script_save_and_bind` i bridge w `workspaceHost.ts`**
  - Zarejestruj `script_save::script_save_and_bind` w `apps/desktop/src-tauri/src/main.rs:121`.

- [ ] **Step 4: Uruchom testy i potwierdź przejście**
  - Run: `pnpm --dir apps/control-room exec vitest run src/modules/script-editor/ScriptConflictBanners.test.tsx` oraz `cargo test --locked --manifest-path apps/desktop/src-tauri/Cargo.toml script_save`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(control-room,desktop): add script conflict banners, R3 consent flow, and Tauri script_save_and_bind"`

---

### Task 6: Dialog podglądu 10-powierzchniowego usuwania strukturalnego + wygaszenie 42 prywatnych shimów `script_builder`

**Files:**
- Create: `apps/control-room/src/modules/script-editor/DeleteScriptImpactDialog.tsx`
- Modify: `apps/control-room/src/modules/script-editor/ScriptEditorModule.tsx`
- Modify: `packages/fullmag-py/src/fullmag/runtime/script_builder/__init__.py` *(usunięcie `_COMPAT_PRIVATE_EXPORTS`)*
- Modify: `packages/fullmag-py/src/fullmag/runtime/scene_document_ir.py`, `scripts/verify_antenna_lead_*.py`, `scripts/check_output_storage_contract.py`, `packages/fullmag-py/tests/*.py` *(migracja prywatnych importów `_` na czyste API `domains/*` / `extractors/*`)*
- Test: `apps/control-room/src/modules/script-editor/DeleteScriptImpactDialog.test.tsx`

**Interfaces:**
- Consumes: `DeleteImpactPreview` z `POST /model/script/patch` (Plan C Task 4, 6).
- Produces: czyste API pakietu `script_builder/` bez legacy shimów oraz UI potwierdzające usuwanie encji z referencjami krzyżowymi.

- [ ] **Step 1: Napisz test dialogu usuwania z referencjami krzyżowymi (failing — obejmuje Review Focus #4)**
  - Przetestuj wyświetlenie dokładnych linii powiązanych (np. `couplings`, `for ring in ...`) oraz dwie akcje: *Usuń obiekt + N zależnych instrukcji* vs *Zostaw do edycji ręcznej*.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pnpm --dir apps/control-room exec vitest run src/modules/script-editor/DeleteScriptImpactDialog.test.tsx`
  - Expected: FAIL.

- [ ] **Step 3: Zaimplementuj `DeleteScriptImpactDialog.tsx` oraz zmigruj 42 prywatne importy `_` i usuń `_COMPAT_PRIVATE_EXPORTS`**
  - Zaktualizuj wywołania w `scene_document_ir.py`, 5 skryptach w `scripts/` i testach jednostkowych na czyste publiczne moduły `script_builder/domains/*` i `script_builder/extractors/*`, a następnie usuń tabelę shimów z `script_builder/__init__.py`.

- [ ] **Step 4: Uruchom testy UI i pełną suitę `packages/fullmag-py/tests`**
  - Run: `pnpm --dir apps/control-room exec vitest run src/modules/script-editor/DeleteScriptImpactDialog.test.tsx` oraz (w kontenerze `backend`) `/usr/local/bin/python3 -B -m pytest -q -p no:cacheprovider packages/fullmag-py/tests`
  - Expected: PASS (0 regresji).

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(control-room,fullmag-py): add cross-reference delete preview and retire legacy script_builder shims"`

---

### Task 7: Pełna bramka kwalifikacji końcowej (Rust + Python + Frontend + Browser WebGL Mocha & Latte + `react-doctor`)

**Files:**
- Test / Weryfikacja końcowa całego rozwiązania w grupie Docker DEV worktree (bez zmian kodu, chyba że bramki wykryją usterkę).

- [ ] **Step 1: Uruchom wszystkie bramki backendu (Rust + Python + kontrakty)**
  - Run (w kontenerze `backend` grupy Docker DEV worktree):
    ```
    cargo test --locked -p fullmag-script-cst
    cargo test --locked -p fullmag-authoring --test explicit_domain_python_roundtrip
    RUST_MIN_STACK=16777216 cargo test --locked -p fullmag-api --bin fullmag-api
    /usr/local/bin/python3 -B -m pytest -q -p no:cacheprovider packages/fullmag-py/tests
    /usr/local/bin/python3 -B -m unittest packages/fullmag-py/tests/test_public_python_api_documentation.py -v
    ./scripts/ci/contract_guard.sh --strict
    ```
  - Expected: PASS.

- [ ] **Step 2: Uruchom wszystkie bramki frontendu i build produkcyjny (`output: "export"` — obejmuje Review Focus #5)**
  - Run:
    ```
    pnpm --dir apps/control-room typecheck
    pnpm --dir apps/control-room lint
    pnpm --dir apps/control-room check:architecture-hygiene
    pnpm --dir apps/control-room check:api-hygiene
    pnpm --dir apps/control-room check:design
    pnpm --dir apps/control-room test
    pnpm --dir apps/control-room build
    ```
  - Uruchom skill `react-doctor` na zmienionych komponentach React.
  - Expected: PASS (0 ostrzeżeń ESLint, 0 naruszeń hygiene, czysty build).

- [ ] **Step 3: Uruchom audyt pamięci zakładek i pełny smoke przeglądarkowy w Catppuccin Mocha i Latte**
  - Run: `pnpm --dir apps/control-room audit:viewport-main-tab-memory` (obejmuje teraz wszystkie 5 zakładek wraz ze `script-editor`).
  - W przeglądarce (oba motywy **Mocha dark** i **Latte light** + wąski panel Inspektora):
    1. Zweryfikuj 5. zakładkę `Script`, podział `3D | Script` i `3D / Script`, `Swap`, widoczny canvas WebGL, niezerowy drawing buffer i `contextLosses === 0`.
    2. Zweryfikuj kliknięcie wszystkich 5 kontekstów kursora (w tym niekompletne wywołanie), edycję `20 * NM → 25 * NM`, wybór na stałej `MS_PY`, ochronę `0.89 / MU0`, dodanie opcjonalnego kwarga w `add_relax()`, przełączenie na `3D` i wywołanie No-Divergence Fence, `Apply to Scene`, `Compute` na `S2_applied` oraz stabilność Object/Airbox Inspectora.
  - Expected: PASS bez błędów konsoli w obu motywach.
