# Plan A: Kontrakty (`ADR 0091` + Specyfikacje) i Uogólniony Split-Screen Środka — Plan Wdrożenia

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` (recommended) or `superpowers:executing-plans` to implement this plan task-by-task inside a dedicated task worktree (`using-git-worktrees`). Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Zamrozić architekturę dwukierunkowego edytora Pythona w `ADR 0091` oraz towarzyszących specyfikacjach, a następnie udostępnić uogólniony, bezremountowy Split-Screen środkowego obszaru Control Room dla dowolnej pary zakładek (`3D`, `2D`, `Live Charts`, `Analysis`, a po Planie D także `Script`).

**Architecture:** Najpierw aktualizujemy dokumenty kontraktowe (`ADR 0091`, poprawka `ADR 0001`, OpenAPI/AsyncAPI/UI specs) jako źródło prawdy dla Planów B–D. Następnie naprawiamy w `ViewportTabHost.tsx` błąd zmiany kształtu drzewa React, utrzymując stałe `<ResizablePanelGroup>` (1 lub 2 panele bez odmontowywania `viewport-3d`), dodajemy `reversed` / `focusedCenterPane` w `LayoutController` i persystencję w `controlRoomUiState.ts` oraz pełny zestaw kontrolek Split-Screen i komend w `View`.

**Tech Stack:** TypeScript 6, React 19, Next.js 16 (`apps/control-room`), `react-resizable-panels` v4, Vitest, Playwright (`audit:viewport-main-tab-memory`), Markdown/JSON specs (`contract_guard.sh`).

**Spec:** [2026-12-01-python-editor-surgical-sync-design.md](../specs/2026-12-01-python-editor-surgical-sync-design.md)

## Global Constraints

- **Worktree & Docker DEV (`AGENTS.md`):** cała implementacja i weryfikacja odbywa się w dedykowanym worktree `worktrees/<task-id>` na branchu `codex/<task-id>`, a buildy i uruchomienia wyłącznie w grupie Docker Compose tego worktree (`fullmag-worktree-<worktree_id>`).
- **WebGL Lifecycle (`ADR 0070`, `docs/specs/frontend-v2/01-module-kernel-architecture.md:54`):** nie wolno ukrywać `viewport-3d` przez `display: none` ani `forceMount` gdy nie jest aktywną zakładką ani companionem (`canvasCount === 0`, `rootCount === 0`, `contextLosses === 0`). Przełączanie podziału ON/OFF oraz zamiana stron `Swap` nie mogą odmontować aktywnego `viewport-3d`.
- **Zero raw `#hex` (`scripts/check-architecture-hygiene.mjs:224-245`):** zero literałów `#hex` w `apps/control-room/src/**/*.ts(x)` poza `src/design/styles/`.
- **Brak Zusta­nda i brak `fetch` poza `src/kernel/api/`:** stan klienta przez zewnętrzne store'y + `useSyncExternalStore`; ribbon używa wyłącznie deklaratywnych `commandId`.
- **Bramki frontendu:** `typecheck`, `lint` (`--max-warnings=0`), `check:architecture-hygiene`, `check:api-hygiene`, Vitest, `react-doctor`, weryfikacja w przeglądarce w Catppuccin **Mocha i Latte** z dowodem WebGL.

## Review Focus

1. **Uszkodzony lub samozapętlony stan zapisany w `controlRoomUiState.ts` (`viewportCompanion.moduleId === activeViewportMainModuleId` lub nieznany `moduleId`):** `readLayoutState` musi odrzucić/wyczyścić niepoprawny `viewportCompanion` zamiast renderować dwa razy ten sam moduł albo rzucić wyjątek przy starcie. → *Przypięte do Task 2.*
2. **Kliknięcie zakładki będącej aktualnie companionem w trybie podziału (lub kliknięcie `Alt+Click` na aktywnej zakładce):** przełączenie zakładki nie może pozostawić duplikatu ani przypadkowo zniszczyć otwartego podziału bez spójnej reguły (`focusedCenterPane` decyduje, który panel dostaje nową zakładkę; kliknięcie istniejącego partnera zamienia panele przez `reversed` bez remountu). → *Przypięte do Task 2 i Task 3.*
3. **Wyłączanie i włączanie podziału z aktywnym `viewport-3d` (oraz zmiana orientacji `beside ↔ below` i `Swap`):** liczba montowań `viewport-3d` musi pozostać równa `1` (brak remountu WebGL i brak utraty kontekstu). → *Przypięte do Task 3 i Task 5.*
4. **Zamiana stron (`reversed: true`) z klawiaturą / `ResizableHandle`:** separator zmiany rozmiaru musi nadal działać poprawnie i nie blokować zdarzeń myszy w `horizontal` (`row-reverse`) oraz `vertical` (`column-reverse`). → *Przypięte do Task 3.*
5. **Niespójność enumu `RealtimeResourceName` w `docs/specs/asyncapi/fullmag-live-realtime-v1.json`:** aktualizacja AsyncAPI w Task 1 musi utrzymać poprawność JSON Schema i zgodność z `./scripts/ci/contract_guard.sh --strict` (bez łamania istniejących konsumentów). → *Przypięte do Task 1.*

## File Structure

- **Create:**
  - `docs/superpowers/specs/2026-12-01-python-editor-surgical-sync-design.md` — repozytoryjna kopia zatwierdzonego Design Docu.
  - `docs/adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md` — wiążący ADR (aktualizuje `ADR 0001`).
  - `apps/control-room/src/kernel/layout/ViewportTabHost.test.tsx` — testy jednostkowe/renderowania stałego drzewa, 0 remountów WebGL, `Alt+Click`, `Swap`, `beside`/`below`.
- **Modify:**
  - `docs/adr/0001-physics-first-python-api.md` — dopisek o aktualizacji przez `ADR 0091`.
  - `docs/specs/resource-first-control-room-api-v2.md`, `docs/specs/asyncapi/fullmag-live-realtime-v1.json`, `docs/specs/scene-document-authoring-v1.md`, `docs/specs/python-live-client-v1.md`, `docs/specs/frontend-v2/10-shell-menu-and-navigation.md`, `docs/specs/frontend-v2/13-inspector-and-property-editing.md` — kontrakty API/WS/UI.
  - `apps/control-room/src/kernel/layout/layoutTypes.ts:34-73` — `ViewportCompanion.reversed`, `LayoutState.focusedCenterPane`.
  - `apps/control-room/src/kernel/layout/LayoutController.ts:32-203` — metody `openCenterSplit`, `swapViewportSplit`, `toggleViewportSplitPlacement`, `setFocusedCenterPane`, zachowanie focusu przy zmianie zakładki.
  - `apps/control-room/src/kernel/layout/useLayout.ts:10-34` — eksport nowych akcji podziału.
  - `apps/control-room/src/kernel/persistence/controlRoomUiState.ts:90-123` — serializacja i walidacja `viewportCompanion` + `reversed`.
  - `apps/control-room/src/kernel/layout/ViewportTabHost.tsx:28-164` & `apps/control-room/src/design/styles/viewport-tabs.css` — stałe drzewo `ResizablePanelGroup`, kontrolki Split-Screen, 28px nagłówki paneli w podziale, `Alt+Click`, menu kontekstowe zakładki.
  - `apps/control-room/src/kernel/layout/shellCommands.ts:89-542` & `apps/control-room/src/kernel/layout/appMenuModel.tsx:111-134` — komendy `workspace.split-*` i podmenu `View → Split View`.

---

### Task 1: `ADR 0091` (aktualizacja `ADR 0001`), kopia Design Docu i aktualizacje specyfikacji

**Files:**
- Create: `docs/superpowers/specs/2026-12-01-python-editor-surgical-sync-design.md`
- Create: `docs/adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md`
- Modify: `docs/adr/0001-physics-first-python-api.md:1-30`
- Modify: `docs/specs/resource-first-control-room-api-v2.md`
- Modify: `docs/specs/asyncapi/fullmag-live-realtime-v1.json:155-180`
- Modify: `docs/specs/scene-document-authoring-v1.md`
- Modify: `docs/specs/python-live-client-v1.md`
- Modify: `docs/specs/frontend-v2/10-shell-menu-and-navigation.md`
- Modify: `docs/specs/frontend-v2/13-inspector-and-property-editing.md`

**Interfaces:**
- Produces: zamrożone kontrakty `ADR 0091`, nazw endpointów `/v2/platform/dsl-schema` i `/v2/sessions/current/model/script/{analyze,patch,apply,save}`, `RealtimeResourceName::Script` (`"script"`), `script_revision`, trybu `scriptBuffer` oraz 5. zakładki `script-editor` + uogólnionego Split-Screenu dla Planów B, C i D.

- [ ] **Step 1: Zapisz Design Doc i `ADR 0091` (zgodnie ze skillem `adr-check`)**
  - Skopiuj zatwierdzony Design Doc do `docs/superpowers/specs/2026-12-01-python-editor-surgical-sync-design.md`.
  - Utwórz `docs/adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md` zawierający: status `Accepted`, jawną poprawkę do `ADR 0001:18` (niewykonujące CST `tree-sitter-python` + `@lezer/python` dla edytora i bezstratnego patchowania, przy zachowaniu `ProblemIR` z wykonania Pythona / równoważnego `direct_problem.py`), przepisanie `script_builder/` (`AuthoringDoc` + `StatementIR`), bezpośrednie `Compute` na `S2_applied` (1A), maszynę 4 stanów + No-Divergence Fence, `disk_write_policy` (Docker RO vs RW `/opt/fullmag/script-output` vs Tauri R2), usunięcie nieudokumentowanego `PUT /model/script` oraz `RealtimeResourceName::Script`.
  - W `docs/adr/0001-physics-first-python-api.md` dodaj krótką notę `Amended by ADR 0091` przy zapisie o braku fazy parsowania AST.

- [ ] **Step 2: Zaktualizuj 6 towarzyszących specyfikacji**
  - `docs/specs/asyncapi/fullmag-live-realtime-v1.json`: dodaj brakujące warianty `planar_monitors`, `planar_fields`, `events`, `script` do enumu zasobów oraz pole `script_revision`.
  - `docs/specs/resource-first-control-room-api-v2.md`: udokumentuj 6 tras skryptowych i usunięcie `PUT /model/script`.
  - `docs/specs/scene-document-authoring-v1.md` & `python-live-client-v1.md`: udokumentuj serwerowe `S2_applied`, bufor 32 rewizji oraz sparowane Undo.
  - `docs/specs/frontend-v2/10-shell-menu-and-navigation.md` & `13-inspector-and-property-editing.md`: udokumentuj 5. zakładkę `Script`, uogólniony Split-Screen (`beside`/`below`/`reversed`), zakładkę `Outline` oraz 5 kontekstów `script.*` w `InspectorTemplate` z trybem `scriptBuffer`.

- [ ] **Step 3: Zweryfikuj kontrakty i JSON**
  - Run: `python3 -m json.tool docs/specs/asyncapi/fullmag-live-realtime-v1.json > /dev/null && ./scripts/ci/contract_guard.sh --strict`
  - Expected: exit code `0`, zero naruszeń kontraktu.

- [ ] **Step 4: Commit**
  - Sprawdź `git diff --cached --name-only` w osobnym poleceniu, następnie:
  - `git commit -m "docs(adr): add ADR 0091 and update specs for Python editor, surgical sync, and split-screen"`

---

### Task 2: Model stanu i persystencja uogólnionego Split-Screen (`LayoutController` + `controlRoomUiState`)

**Files:**
- Modify: `apps/control-room/src/kernel/layout/layoutTypes.ts:34-73`
- Modify: `apps/control-room/src/kernel/layout/LayoutController.ts:32-203`
- Modify: `apps/control-room/src/kernel/layout/useLayout.ts:10-34`
- Modify: `apps/control-room/src/kernel/persistence/controlRoomUiState.ts:90-123`
- Test: `apps/control-room/src/kernel/layout/LayoutController.test.ts`
- Test: `apps/control-room/src/kernel/persistence/controlRoomUiState.test.ts`

**Interfaces:**
- Produces:
  - `interface ViewportCompanion { moduleId: ModuleId; placement: ViewportCompanionPlacement; reversed?: boolean; }`
  - `LayoutState.focusedCenterPane?: "primary" | "companion"`
  - `LayoutController`: `openCenterSplit(placement: ViewportCompanionPlacement, companionModuleId?: ModuleId): void`, `swapViewportSplit(): void`, `toggleViewportSplitPlacement(): void`, `setFocusedCenterPane(pane: "primary" | "companion"): void`, `selectCenterTabForFocusedPane(moduleId: ModuleId): void`
  - `useLayoutActions()` eksportuje wszystkie 5 nowych metod.
  - `layoutStateToJson` / `readLayoutState` serializują i walidują `viewportCompanion` (`moduleId`, `placement`, `reversed`).

- [ ] **Step 1: Napisz testy jednostkowe (failing)**
  - W `LayoutController.test.ts` dodaj testy:
    - `test("openCenterSplit picks default spatial/non-spatial partner and never duplicates active module")`
    - `test("swapViewportSplit flips viewportCompanion.reversed without changing activeViewportMainModuleId")`
    - `test("selectCenterTabForFocusedPane updates companion when companion pane is focused and swaps via reversed if picking existing primary")`
  - W `controlRoomUiState.test.ts` dodaj testy (w tym Review Focus #1):
    - `test("readLayoutState round-trips viewportCompanion including placement and reversed")`
    - `test("readLayoutState drops self-paired or malformed viewportCompanion cleanly")`

- [ ] **Step 2: Uruchom testy i potwierdź porażkę**
  - Run: `pnpm --dir apps/control-room exec vitest run src/kernel/layout/LayoutController.test.ts src/kernel/persistence/controlRoomUiState.test.ts`
  - Expected: FAIL (brak nowych metod i brak serializacji `viewportCompanion`).

- [ ] **Step 3: Zaimplementuj rozszerzenia stanu i persystencji**
  - Zaktualizuj `layoutTypes.ts`, `LayoutController.ts` (`sameCompanion` uwzględnia `reversed`, `openCenterSplit` dobiera domyślnego partnera z `lastSpatialViewportMainModuleId` lub pierwszego innego modułu), `useLayout.ts` oraz `controlRoomUiState.ts` (odrzuca `companion.moduleId === activeViewportMainModuleId` oraz nieprawidłowe `placement`).

- [ ] **Step 4: Uruchom testy i potwierdź przejście**
  - Run: `pnpm --dir apps/control-room exec vitest run src/kernel/layout/LayoutController.test.ts src/kernel/persistence/controlRoomUiState.test.ts`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(control-room): generalize center split-screen layout state and persistence"`

---

### Task 3: Bezremountowe stałe drzewo `ResizablePanelGroup` i kontrolki Split-Screen w `ViewportTabHost.tsx`

**Files:**
- Modify: `apps/control-room/src/kernel/layout/ViewportTabHost.tsx:28-164`
- Modify: `apps/control-room/src/design/styles/viewport-tabs.css`
- Test: `apps/control-room/src/kernel/layout/ViewportTabHost.test.tsx`

**Interfaces:**
- Consumes: `useLayoutActions()` z Task 2 (`openCenterSplit`, `swapViewportSplit`, `toggleViewportSplitPlacement`, `setFocusedCenterPane`, `selectCenterTabForFocusedPane`, `setViewportCompanion`).
- Produces: uogólniony `ViewportTabHost` ze stałym drzewem `<ResizablePanelGroup>` (0 remountów modułu primary), paskiem kontrolek `Single / Kolumny / Góra-Dół / Zamień / Companion Picker`, `Alt+Click` na zakładkach, menu kontekstowym zakładki i 28px nagłówkami aktywnego panelu w podziale.

- [ ] **Step 1: Napisz testy renderowania i braku remountu (failing — obejmuje Review Focus #2, #3, #4)**
  - W `ViewportTabHost.test.tsx` zamontuj szpiegujący komponent `viewport-3d` liczący `mountCount` w `useEffect`:
    - `test("toggling split beside, below, swap, and closing split keeps primary viewport-3d mountCount === 1")`
    - `test("Alt+Click on an inactive center tab opens it directly as split companion without unmounting primary")`
    - `test("reversed split applies data-reversed='true' CSS order while keeping ResizableHandle interactive")`
    - `test("pane header selector changes companion module cleanly and highlights focusedCenterPane")`

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pnpm --dir apps/control-room exec vitest run src/kernel/layout/ViewportTabHost.test.tsx`
  - Expected: FAIL (`mountCount` rośnie do `2+` przy włączeniu podziału, brak kontrolek Split-Screen).

- [ ] **Step 3: Zaimplementuj stałe drzewo `ResizablePanelGroup` i UI Split-Screen**
  - W `ViewportTabHost.tsx:121-160`: usuń rozgałęzienie między bare `<MountedModule>` a `<ResizablePanelGroup>`. Zawsze renderuj `<ResizablePanelGroup direction={placement === "below" ? "vertical" : "horizontal"} panelCount={isSplit ? 2 : 1} autoSaveId={isSplit ? ... : undefined} data-reversed={reversed ? "true" : undefined}>` ze stabilnym pierwszym dzieckiem `<ResizablePanel id="viewport-main:primary" minSize={25}>`.
  - W `viewport-tabs.css`: dodaj reguły `[data-reversed="true"]` (`flex-direction: row-reverse` dla horizontal, `column-reverse` dla vertical), stylowanie 28px paska nagłówkowego panelu w podziale oraz przyciski `Single / Split Right / Split Down / Swap / Companion Select` używając wyłącznie tokenów `--fm-*` (zero `#hex`, zero `backdrop-filter` na wnętrzu paneli).
  - Dodaj `Alt+Click` oraz Radix `ContextMenu` na każdej zakładce w `fm-viewport-tabs__bar`.

- [ ] **Step 4: Uruchom testy i potwierdź przejście**
  - Run: `pnpm --dir apps/control-room exec vitest run src/kernel/layout/ViewportTabHost.test.tsx`
  - Expected: PASS (`mountCount === 1`).

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(control-room): keep ResizablePanelGroup stable across split toggles and add center split controls"`

---

### Task 4: Komendy powłoki i menu `View → Split View` (`shellCommands.ts`, `appMenuModel.tsx`)

**Files:**
- Modify: `apps/control-room/src/kernel/layout/shellCommands.ts:89-542`
- Modify: `apps/control-room/src/kernel/layout/appMenuModel.tsx:111-134`
- Test: `apps/control-room/src/kernel/layout/shellCommands.test.ts`
- Test: `apps/control-room/src/kernel/layout/appMenuModel.test.tsx`

**Interfaces:**
- Consumes: `LayoutController` split methods z Task 2.
- Produces: komendy `workspace.split-beside`, `workspace.split-below`, `workspace.split-swap`, `workspace.split-flip`, `workspace.split-close` zarejestrowane w `SHELL_COMMANDS` oraz podpięte w menu `View` (i dostępne w `Command search`).

- [ ] **Step 1: Napisz testy dla komend i menu (failing)**
  - Sprawdź wywołanie każdej komendy `workspace.split-*` w `shellCommands.test.ts` oraz obecność pozycji podziału w drzewie `View` w `appMenuModel.test.tsx`.

- [ ] **Step 2: Uruchom testy i potwierdź porażkę**
  - Run: `pnpm --dir apps/control-room exec vitest run src/kernel/layout/shellCommands.test.ts src/kernel/layout/appMenuModel.test.tsx`
  - Expected: FAIL.

- [ ] **Step 3: Zarejestruj komendy i podmenu `View`**
  - Dodaj 5 komend w `SHELL_COMMANDS` (`shellCommands.ts`) i podepnij je deklaratywnie w sekcji `view` w `appMenuModel.tsx`.

- [ ] **Step 4: Uruchom testy i potwierdź przejście**
  - Run: `pnpm --dir apps/control-room exec vitest run src/kernel/layout/shellCommands.test.ts src/kernel/layout/appMenuModel.test.tsx`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(control-room): expose center split-screen commands in command palette and View menu"`

---

### Task 5: Bramka weryfikacyjna Planu A (hygiene + przeglądarka WebGL w Mocha i Latte)

**Files:**
- Test: cała suita `apps/control-room` + audyt pamięci i przeglądarka (bez edycji kodu, chyba że bramki wykryją usterkę).

- [ ] **Step 1: Uruchom statyczne bramki frontendu i testy jednostkowe**
  - Run:
    ```
    pnpm --dir apps/control-room typecheck
    pnpm --dir apps/control-room lint
    pnpm --dir apps/control-room check:architecture-hygiene
    pnpm --dir apps/control-room check:api-hygiene
    pnpm --dir apps/control-room test
    ```
  - Expected: 0 błędów, 0 ostrzeżeń ESLint, wszystkie testy Vitest zielone.

- [ ] **Step 2: Uruchom bramkę WebGL i weryfikację wizualną w uruchomionym Docker DEV worktree**
  - Run: `pnpm --dir apps/control-room audit:viewport-main-tab-memory` oraz smoke w przeglądarce dla **Catppuccin Mocha (dark)** i **Catppuccin Latte (light)**: otwórz `3D Viewport`, przełącz `Split Right`, `Split Down`, `Swap`, `Single` — zweryfikuj widoczny canvas, niezerowy drawing buffer, `contextLosses === 0` i brak błędów konsoli.
  - Expected: PASS w obu motywach.
