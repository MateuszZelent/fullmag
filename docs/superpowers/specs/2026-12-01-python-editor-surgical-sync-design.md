# Projekt architektury: Przepisanie `script_builder`, Wbudowany Edytor Pythona, Split-Screen, Dynamiczny Inspektor Poleceń i Chirurgiczna Synchronizacja

**Data:** 2026-12-01  
**Status:** Finalny Design Doc zatwierdzony do wdrożenia (po przeglądzie `builder-check`, audycie 16 513 linii `script_builder.py` oraz decyzjach użytkownika: **Opcja A**, **Opcja 1**, **Podejście 1**, **1A**, **pełne przepisanie `script_builder` i 100% pokrycia domen**)  
**Ścieżka w repozytorium:** `docs/superpowers/specs/2026-12-01-python-editor-surgical-sync-design.md`  
**Powiązany ADR:** [`docs/adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md`](../../adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md) (aktualizuje [`docs/adr/0001-physics-first-python-api.md`](../../adr/0001-physics-first-python-api.md))  
**Plan wdrożenia:** [`docs/superpowers/plans/2026-12-01-implementation-plan-index.md`](../plans/2026-12-01-implementation-plan-index.md)  
**Makieta referencyjna UI:** `python-editor-mockup.html` *(artefakt sesji projektowej)*

---

## 1. Intencja i uzasadnienie (Why)

Badacz pracujący w Fullmagu łączy dwa naturalne tryby pracy:
1. **Skrypty pisane w VS Code / Jupyterze** — bogate w komórki `# %%`, stałe jednostkowe (`NM = 1e-9`, `MU0 = 4e-7 * math.pi`), wyrażenia fizyczne (`0.89 / MU0`), zmienne środowiskowe (`os.environ.get`), funkcje pomocnicze, pętle `for`, komentarze i zakomentowane warianty eksperymentów.
2. **Skrypty wygenerowane przez UI Fullmaga** — które użytkownik chce dalej rozwijać, dopracowywać i przeglądać bezpośrednio w wbudowanym edytorze w Control Room, przełączając się płynnie między kodem, dynamicznym Inspektorem poleceń a widokiem 3D.

Obecny `packages/fullmag-py/src/fullmag/runtime/script_builder.py` urósł do **16 513 linii** (435 węzłów najwyższego poziomu, 388 funkcji/klas) i cierpi na głębokie patologie architektoniczne:
- zawiera **2 pełne renderery skryptu** (Bootstrap Renderer #1 L1418–3950 dublujący Canonical Renderer #2),
- zawiera **3 oddzielne renderery geometrii** (953 linie) oraz zduplikowane renderery regionów, etapów, momentów spinowych i stanów początkowych,
- wykonuje **dwukrotne `exec()` plików tymczasowych** (Hop 1 w `render_scene_document_as_script`, Hop 2 w `scene_document_ir._capture_scene_document`),
- zawsze nadpisuje cały plik od zera z szablonu, niszcząc komentarze, formatowanie, wyrażenia i pętle.

Zamiast doklejać częściowy patcher obok 16,5-tysięcznego monolitu, **przepisujemy `script_builder` od nowa raz a porządnie** jako czystą, modułową paczkę domenową ze wspólnym **`AuthoringDoc` + typowanym `StatementIR` + bez-`exec()`owym `direct_problem.py`**, sprzężoną z niskolatencyjnym silnikiem CST w Rust (`crates/fullmag-script-cst`) oraz wbudowanym edytorem CodeMirror 6 + uogólnionym Split-Screenem + Dynamicznym Inspektorem Poleceń w Control Room.

---

## 2. Cele, Non-Goals i Anti-Goals

### Cele (Goals)
1. **Czyste przepisanie `script_builder.py` → modułowy pakiet `fullmag/runtime/script_builder/` (100% pokrycia domen):**
   - rozbicie monolitu 16 513 linii na ~14 wyspecjalizowanych modułów domenowych (500–900 linii każdy),
   - likwidacja duplikacji (3× geometria → 1, 2× pełny renderer → 1, 6× formater literałów → 1, rozbicie cyklu importów `script_builder ↔ scene_document`),
   - całkowita eliminacja obu tymczasowych wywołań `exec()` dla `render_scene_document_as_script` i `scene_document_ir._capture_scene_document` poprzez `direct_problem.py` i instancjonowalny `WorldState` (usunięcie 2 533 linii bootstrap renderera),
   - jedno typowane `StatementIR` zasilające **jednocześnie** kanoniczny eksport skryptu oraz chirurgiczne wstawianie/edycję fragmentów dla **100% domen Fullmaga** (geometria, materiały, tekstury, sprzężenia, transport ładunku i spinu, anteny, momenty spinowe, Oersted, mechanika/magnetoelastyczność, siatki, monitory, wszystkie etapy).
2. **5. zakładka środka `Script` + uogólniony Split-Screen:** pełnoszerokościowy edytor Pythona (CodeMirror 6 + `@lezer/python`) oraz pierwszoklasowe dzielenie środkowego obszaru (`Single`, `Kolumny / beside`, `Góra-Dół / below`, `Zamień`, wybór dowolnej pary z 5 zakładek, `Alt+Click`) bez niszczenia kontekstu WebGL przy przełączaniu podziału.
3. **Dynamiczny Inspektor poleceń przez ujednolicony `InspectorTemplate`:** obsługa wszystkich 5 kontekstów kursora (rozpoznane polecenie DSL, niekompletne wywołanie, stała/symbol, nagłówek `# %%`, przegląd dokumentu + Quick-Insert) oraz 8. zakładka lewej szyny `Outline`.
4. **Chirurgiczna synchronizacja z ochroną niestandardowego kodu (Opcja A — decyzja użytkownika):**
   - literały i wyrażenia jednostkowe (`20 * NM`, `10 * fm.units.nm`) aktualizowane chirurgicznie z zachowaniem konwencji jednostek, stylu liczb, cudzysłowów, wcięć, średników `;`, końcowych przecinków, CRLF/LF i komentarzy,
   - stałe/symbole z góry pliku (`MS_PY = 800e3`) z jawnym wyborem (*Edytuj definicję `MS_PY` (N użyć)* vs *Nadpisz lokalnie*),
   - złożone wyrażenia (`0.89 / MU0`), `os.environ`, pętle `for`, funkcje pomocnicze i `**kwargs` chronione przed cichym nadpisaniem (wartość SI + skok do linii + jawna akcja opt-in).
5. **Bezpośrednie wykonanie `S2_applied` podczas `Compute` (Opcja 1A — decyzja użytkownika):** gdy zastosowany skrypt jest w stanie `IN_SYNC` ze sceną (w tym po chirurgicznych patchach z UI), `Compute` wykonuje dokładnie ten skrypt przez `live_accepted_execution.rs` + `accepted_source_capture.py`.
6. **Hybrydowa synchronizacja dwubiegowa + bezpieczny zapis obok VS Code (Opcja 1 — decyzja użytkownika):** maszyna 4 stanów `(Dysk, Bufor, SceneDocument, ProblemIR/Run)`, centralny interceptor No-Divergence Fence, dwupoziomowe sparowane Undo, kontrola `DISK_CONFLICT` (SHA-256) oraz zgodność z Docker DEV (`read_only: true`) i Tauri.
7. **Podwójna proweniencja (Runtime Trace + CST)** dla wszystkich 3 stylów DSL (`StudyBuilder`, `def build() -> Problem`, `flat`) i wieloetapowych skryptów.
8. **Jedno źródło prawdy schematu DSL (`dsl_schema.v1`):** generowane z `packages/fullmag-py`, 89 manifestów `public_docs/site/python-api/**/*.source-map.json` i kanonicznego katalogu wielkości z `crates/fullmag-quantities`, pilnowane w CI.

### Non-Goals
- Pełny serwer Python LSP (`pyright`/`jedi`), debugger krokowy, wbudowany terminal ani uruchamianie pojedynczych komórek Jupytera (kernel IPython) wewnątrz Control Room — do pełnego środowiska IDE/notebooka nadal służy VS Code/Jupyter.
- Statyczne wykonywanie lub symulowanie dowolnego Pythona w Rust — autorytatywne obniżanie skryptu użytkownika do `ProblemIR` zawsze pozostaje po stronie wykonania Pythona (`exec()`).
- Automatyczne uruchamianie Pythona (`exec()`) na każdym naciśnięciu klawisza albo ciche nadpisywanie zewnętrznego pliku `.py` użytkownika.
- Modyfikacje fizyki solverów FDM/FEM CPU/GPU albo wprowadzanie osobnego drzewa UI dla FDM vs FEM.

### Anti-Goals (kryteria porażki)
- Regresja któregokolwiek z 87 plików testowych `packages/fullmag-py/tests/`, 216 przykładów `examples/`, testów `explicit_domain_python_roundtrip.rs` lub kontraktów `helper.py` podczas przepisania `script_builder`.
- Ciche policzenie innej fizyki w `Compute` niż to, co użytkownik zastosował w skrypcie `S2_applied`.
- Ciche usunięcie lub przeformatowanie komentarza, komórki `# %%`, wcięcia, średnika, wyrażenia jednostkowego, pętli lub zakomentowanego bloku eksperymentalnego użytkownika.
- Cicha utrata niezaaplikowanego szkicu kodu przy `New Problem`, `Open Project` lub `Open Saved Results`.
- Wyskakiwanie okienek *„Masz niezapisane zmiany”* przy przesuwaniu kursora między liniami kodu w zakładce `Script`.
- Odmontowywanie / utrata kontekstu WebGL przy przełączaniu Split-Screen albo łamanie `ADR 0070` (ukryty canvas w DOM nieaktywnej zakładki).
- Ręcznie utrzymywana druga kopia schematu DSL w TypeScript albo drugi oddzielny serializer domenowy obok `script_builder/domains/*`.
- Surowe kolory `#hex` poza `apps/control-room/src/design/styles/` albo `backdrop-filter` na przewijanych wierszach kodu.

---

## 3. Twarde ograniczenia i kontrakty

| Obszar | Wiążący kontrakt | Konsekwencja dla projektu |
|---|---|---|
| Bezpieczeństwo skryptów | `docs/design/start-screen/docs/08-script-open.md` (R1–R8) | Brak wykonania Pythona podczas otwierania, podglądu, pisania, analizy statycznej i atomowego `/restore` (R1). Renderer nigdy nie wysyła ścieżki pliku do API (R2). Wykonanie wymaga jawnej zgody przypiętej do `(script_binding_id / path_key, binding_revision, sha256, session_scope)` oraz pinu Tauri (R3). Zewnętrzny `user_file` nigdy nie jest nadpisywany po cichu (R4). Jeden resolver interpretera `-X utf8` (R5). |
| Architektura DSL / IR | `ADR 0001` (aktualizowany przez `ADR 0091`), `ADR 0024` | `ProblemIR` ze skryptu użytkownika pochodzi z wykonania Pythona; `SceneDocument → ProblemIR` używa bezpośredniego `direct_problem.py` równoważnego z wygenerowanym kanonicznym skryptem (pilnowane testami parytetu CI). `ADR 0091` jawnie zezwala na niewykonujące parsowanie CST wyłącznie dla edytora, diagnostyki i bezstratnych patchy. `object_id` jest niezmienne; `name`/`type` nie aktywują fizyki. |
| Zgodność wsteczna `script_builder` | 110 importerów w repo (6 publicznych + 42 prywatne `_` symbole, kontrakty CLI `helper.py`) | Przepisanie `script_builder.py` → pakiet `script_builder/__init__.py` musi utrzymać zielone wszystkie 110 plików importerów (tymczasowa tabela re-eksportów dla 42 prywatnych symboli do czasu migracji testów/skryptów) oraz 100% zgodność wyjścia JSON i kodów wyjścia wszystkich podkomend `helper.py`. |
| API v2 i Realtime | `ADR 0011`, `docs/specs/resource-first-control-room-api-v2.md` | Jedna typowana fasada `ControlRoomApi` wygenerowana z OpenAPI v2 (`pnpm --dir apps/control-room generate:api`). 3-częściowy `x-fullmag-session-scope`. WebSocket służy wyłącznie cienkiej inwalidacji (nigdy nie przesyła treści skryptu ani sceny). |
| Blokada biegu | `ADR 0053` (F8 `scene_execution_input_identity`) | Aktywne obliczenia blokują mutacje fizyczne (`409 accepted_execution_input_locked`); edycja bufora, analiza CST i zapis na dysk pozostają zawsze dozwolone. |
| Docker DEV & Windows | `compose.dev.yaml`, `AGENTS.md`, `ADR 0047` | Kontener `backend` ma `read_only: true`, `/opt/fullmag/source` jest RO, `/opt/fullmag/script-output` RW (gdy skonfigurowane), `pids_limit: 512`. Pakowany Windows ma izolowany CPython 3.12 (`-I -u`, locked `python312._pth`) — zero nowych zewnętrznych pakietów pip w runtime Pythona. |
| Frontend & WebGL | `.agents/instructions/frontend.md`, `ADR 0070`, `docs/design/inspector-redesign/` | Brak Zusta­nda (`useSyncExternalStore` + `useResource`), zero raw `#hex` poza `src/design/styles/` (`check-architecture-hygiene.mjs`), Catppuccin Mocha i Latte ≥4.5:1 / ≥3:1, `audit-viewport-main-tab-memory.mjs` (`canvasCount === 0` gdy `3D` nieaktywne), Next.js 16 + `output: "export"` (Tauri). |

---

## 4. Rozważane podejścia (Approaches)

### Podejście 1 *(Wybrane i zatwierdzone przez użytkownika)* — Czysty pakiet `script_builder/` (`AuthoringDoc` + `StatementIR` + `direct_problem.py`) + Dwustopniowe CST (`@lezer/python` + Rust `tree-sitter-python`) + `dsl_schema.v1`
- **Modułowy `script_builder/` w Pythonie (0 tymczasowych `exec()`, 0 nowych paczek pip):** jedno `AuthoringDoc` i jedno typowane `StatementIR` dzielone między kanoniczne generowanie skryptu a fragmenty wstawiane przez chirurgiczny patcher dla **100% domen Fullmaga**, plus bezpośredni `direct_problem.py` usuwający oba wywołania temp-file `exec()`.
- **Przeglądarka (`<1 ms`, zero RTT):** CodeMirror 6 + `@codemirror/lang-python` (`@lezer/python`) + buforowany `dsl_schema.v1` dla natychmiastowego kolorowania, zwijania `# %%`, autouzupełniania, 5-kontekstowego Inspektora poleceń i atomowych patchy lokalnych.
- **Backend Rust (`<2 ms`, nowy crate `crates/fullmag-script-cst`):** `tree-sitter` + `tree-sitter-python` dla autorytatywnej analizy statycznej, klasyfikacji Opcji A, szybkich in-place `TextEdit` (skalary, wyrażenia jednostkowe, kwargs, transformacje, aliasy), weryfikacji `rebase_check` oraz bezstratnego wpinania fragmentów `StatementIR` w kotwice CST istniejącego skryptu.
- **Python helper (asynchronicznie, tylko na jawne `Apply` i `Compute`):** lekki trace `sys._getframe` dla podwójnej proweniencji oraz bezpośrednie wykonanie `S2_applied` przy `Compute`.
- **Zalety:** usuwa 16,5-tysięczny dług techniczny u źródła, daje 100% pokrycia domen bez drugiego serializera, świetne error recovery na niekompletnym Pythonie, zero zmian w paczce Pythona Docker/Windows (`ADR 0047`), stabilne crates.io semver (bez git-zależności na monorepo `ruff`).

### Podejście 2 *(Odrzucone)* — Stały worker Python (`LibCST` + `jedi` przez JSON-RPC) bez przebudowy `script_builder`
- **Kompromisy decydujące o odrzuceniu:** `LibCST` rzuca `ParserSyntaxError` na każdym niekompletnym wierszu (Inspektor przestaje działać w trakcie pisania), wymaga nowych natywnych pakietów Pythona w Dockerze i Windows CPython bundle (`ADR 0047`), ~100 MiB RAM + IPC, a dodatkowo pozostawia 16,5-tysięczny monolit `script_builder.py` nietknięty.

### Podejście 3 *(Odrzucone)* — Patcher wyłącznie w przeglądarce (`@lezer/python` / `tree-sitter` WASM)
- **Kompromisy decydujące o odrzuceniu:** duplikuje logikę authoringu i serializacji domenowej w TypeScript poza backendem, uniemożliwia współdzielenie z CLI / `fullmag.connect()` / zapisem projektów i nie rozwiązuje problemu 16,5-tysięcznego `script_builder.py`.

---

## 5. Szczegółowy projekt architektury

### 5.1 Przepisanie `script_builder.py` → Modułowy pakiet `fullmag/runtime/script_builder/`

#### Architektura przepływu (0 plików tymczasowych, 0 `exec()` przy renderze i lowering `SceneDocument`)
```text
LoadedProblem (+ overrides) ──▶ extractors/* ──┐
                                               ├──▶ AuthoringDoc (jedna znormalizowana prawda + wspólna walidacja)
SceneDocument (scene.v2) ──────────────────────┘          │
                                                          ├──▶ direct_problem.py (WorldState) ──▶ LoadedProblem ──▶ ProblemIR
                                                          │      (0 temp files, 0 exec()! Zastępuje Hop 1 i Hop 2)
                                                          │
                                                          └──▶ domains/* ──▶ StatementIR (typowane węzły z domain/entity_id/stage_id/field_path/surface)
                                                                                  │
                                                                                  ├──▶ render.py ──▶ Kanoniczny skrypt .py (0 temp files, 0 exec()!)
                                                                                  └──▶ render_domain_fragment(...) ──▶ Fragmenty dla Rust CST (100% domen!)
```

#### Dekompozycja na 15 wyspecjalizowanych modułów (`packages/fullmag-py/src/fullmag/runtime/script_builder/`)
1. **`statement_ir.py`** — Typowany `ScriptPlan` i węzły `StatementNode` (`ImportStmt`, `AssignStmt`, `CallStmt`, `MethodChainStmt`, `FuncDefStmt`, `CommentBanner`, `MetadataTrailer`) opatrzone metadanymi `(domain, entity_id, stage_id, field_path, surface: "study" | "flat" | "build_fn")` + **jeden zunifikowany formater literałów/wyrażeń** (zastępuje 6 nakładających się formaterów z L14873–16006).
2. **`authoring_doc.py`** — Kanoniczny, znormalizowany model `AuthoringDoc` łączący `SceneDocument` i `LoadedProblem + overrides`; przejmuje wspólną walidację i dekodery rozproszone dotąd między `scene_document.py` i `script_builder.py` (zrywa cykliczny import między tymi modułami).
3. **`extractors/`** (`extract_problem.py`, `extract_stages.py`, `extract_geometry.py`, `extract_physics.py`) — Czysta ekstrakcja `LoadedProblem → ScriptBuilderState / StudyPipelineDocument / AuthoringDoc` (zastępuje L298–579, L3951–4734 i L13298–14872).
4. **`domains/runtime_solver.py`** — Runtime, `execution_intent`, `compute_resources`, FDM/FEM discretization, PBC, solver/integrator/timestep.
5. **`domains/geometry_materials.py`** — **Jeden** emiter geometrii/CSG/Array3D/importowanych zasobów + materiałów/assetów/regionów/tekstur/stanu początkowego (zwija wszystkie 3 oddzielne renderery geometrii i zduplikowane renderery regionów).
6. **`domains/couplings_boundaries.py`** — Sprzężenia (exchange/RKKY/interlayer), exchange bias, anizotropia międzyfazowa, bariery tunelowe, obwody zewnętrzne, warstwy pochłaniające.
7. **`domains/transport_spin.py`** — Transport ładunku/prądu, conservative current view, external lead preparation, transport spinu, momenty spinowe / obwiednie SOT, pole Oersteda.
8. **`domains/antennas_fields.py`** — Układy anten, port modes, field solves, spectrum requests, solved drives, field drives, `_MaskAntennaRenderer` / `FunctionIR`, analiza wzbudzeń.
9. **`domains/mechanics.py`** — Sprężystość, sprzężenia magnetoelastyczne, warunki brzegowe mechaniki, napędy akustyczne, mechanika równowagowa.
10. **`domains/mesh_workflow.py`** — Siatki globalne, per-object, thin-film, airbox, przypięte źródła FEM i `PinnedFemMeshSourceOutsideRoot`.
11. **`domains/outputs_monitors.py`** — Storage wyjściowy, autosave, `tableautosave`, `tableadd`, monitory planarne, frozen spins.
12. **`domains/stages.py`** — Zunifikowany emiter wszystkich typów etapów (`relax`, `run`, `minimize`, `hysteresis`, `eigenmodes`, `k-space`, `frequency_response`, `spin-wave`, przemiatania MTJ, etapy antenowe).
13. **`render.py`** — Czysty, deterministyczny printer `StatementIR → kanoniczny Python` + `fm.runtime_metadata(...)` + eksport `render_domain_fragment(domain, payload, surface, style_hints)` dla chirurgicznego patchera CST.
14. **`direct_problem.py`** — Bezpośredni materializer `AuthoringDoc / SceneDocument → LoadedProblem` w pamięci, wykorzystujący te same konstruktory `fullmag.model.*` i logikę `world._build_problem` wydzieloną do instancjonowalnego kontekstu `WorldState` (publiczne API `fm.*` nadal deleguje do aktywnego `WorldState` bez żadnych zmian kontraktu DSL). Zachowuje 100% niezmienników obecnych `exec()` (klasyfikacja `IncompletePhysicsError` / `elastic_only` / `field_only` / `antenna_field_solve`, obniżanie DMI, `resolve_law_ir`, sekwencjonowanie migawek etapów, kompilacja `FunctionIR`, walidacja `PinnedFemMeshSourceOutsideRoot` i `source_preparation_assets`).
15. **`__init__.py`** — Cienka fasada publiczna zachowująca wszystkie 6 publicznych symboli oraz śledzoną tabelę kompatybilności dla 42 prywatnych symboli `_` importowanych przez `scene_document_ir.py` (3), `scripts/*` (5) i testy jednostkowe (36+), aż do ich czystego przełączenia na publiczne API `domains/*`.

#### Bezregresyjna ścieżka migracji `script_builder/` (z bramkami równoważności)
1. **Krok S1 (Mechaniczny podział + wspólny formater, 0 zmian zachowania):** zamiana pliku `script_builder.py` na pakiet `script_builder/` z re-eksportami w `__init__.py` i zerwaniem cyklu importów przez `authoring_doc.py`. Bramka: wszystkie 87 plików `packages/fullmag-py/tests/` + Rust `explicit_domain_python_roundtrip.rs` zielone.
2. **Krok S2 (Unifikacja na `StatementIR` domena po domenie):** przepisanie wszystkich domen (zaczynając od Oersted/mechanics, potem geometry/materials, transport/antennas, mesh/outputs, stages) do emitowania `StatementIR`, kasując duplikaty 3× geometrii i 2× rendererów. Bramka na domenę: test złotego parytetu `reparse(new_render) == reparse(old_render)` (identyczne `ProblemIR` i `SceneDocument`) na wszystkich 87 testach i **216 plikach `examples/`**.
3. **Krok S3 (Eliminacja podwójnego `exec()` i usunięcie 2 533 linii bootstrap renderera):** wydzielenie `WorldState` w `world.py`, uruchomienie `direct_problem.py`, przełączenie `render_scene_document_as_script` oraz `scene_document_ir._capture_scene_document` na ścieżkę bez plików tymczasowych; test parytetu CI `direct_problem(scene).to_ir() == load_problem_from_script(render_scene_document_as_script(scene)).to_ir()`.
4. **Krok S4 (Podpięcie `StatementIR` pod chirurgiczny patcher CST i wygaszenie 42 prywatnych shimów):** wystawienie `render_domain_fragment` i migracja wywołań w `scene_document_ir.py`, `scripts/*` oraz testach na czyste API pakietu.

---

### 5.2 Powłoka Control Room, 5. zakładka `Script` i uogólniony Split-Screen

#### Rejestracja zakładki `Script`
- Nowy moduł `apps/control-room/src/modules/script-editor/` z `manifest.ts` zarejestrowany w `src/modules/registry.ts` w slocie `viewport-main` jako 5. zakładka w kolejności:
  `3D Viewport` (`viewport-3d`) | `2D View` (`field-map`) | `Live Charts` (`live-charts`) | `Analysis` (`analysis-plots`) | **`Script`** (`script-editor`, ikona `FileCode2`).
- Promocja `workspace.script-view` z `disabledPlaceholder` i usunięcie z `HIDDEN_PLACEHOLDER_COMMAND_IDS` (`shellCommands.ts`, `appMenuModel.tsx`); aktywacja przycisków `Sync Script` na ribbonie `Study` i `Automation` przez deklaratywne `commandId`.

#### Uogólniony Split-Screen środka (`ViewportTabHost` + `LayoutController`)
- **Naprawa błędu odmontowywania WebGL i natywnego kierunku przeciągania (`ViewportTabHost.tsx`):** zawsze renderować stałe drzewo `<ResizablePanelGroup>` wewnątrz `.fm-viewport-tabs__surface` w natywnej kolejności wizualnej (slot 0 = lewy/górny, slot 1 = prawy/dolny; zero CSS `row-reverse` / `column-reverse`, dzięki czemu przeciąganie separatora i strzałki klawiatury w `react-resizable-panels` v4 działają natywnie), a wszystkie widoczne instancje `<MountedModule>` utrzymywać w jednej stabilnej liście React (kluczowanej `moduleId`) i portalować przez `createPortal` do odpowiedniego slotu DOM. Przełączanie `Single ↔ Split`, zmiana orientacji (`beside ↔ below`), `Swap` (`viewportCompanion.reversed`), zamknięcie panelu głównego (`Analysis | 3D → 3D`) i zamknięcie towarzysza NIGDY nie zmieniają rodzica React ocalałego modułu i nie odmontowują `viewport-3d` ani `script-editor`.
- **Kontrolki Split-Screen w `fm-viewport-tabs__bar`:** `Single`, `Split Right (Kolumny / beside)`, `Split Down (Góra-Dół / below)`, `Swap (Zamień)` i wybór dowolnej drugiej zakładki + `Alt+Click` na zakładce i menu kontekstowe. Domyślny partner: dla `Script` → `lastSpatialViewportMainModuleId` (`3D`/`2D`); dla `3D`/`2D` → `Script`. Gdy podział jest aktywny, każdy panel ma 28px pasek nagłówkowy z `focusedCenterPane: "primary" | "companion"` (aktualizowanym przez kliknięcie oraz klawiszowy `onFocusCapture`), selektorem zakładki i `×`; moduły środka korzystają ze wspólnego `isCenterModuleVisible(layout, moduleId)` (więc np. `2D View` w panelu towarzysza aktywnie pobiera i renderuje dane). Trwałość `viewportCompanion` i `reversed` w `controlRoomUiState.ts`.
- **Zgodność z `ADR 0070` i stanem edytora:** nieaktywne `3D` (poza primary i companionem) nadal zwalnia zasoby (`canvasCount === 0`), a `scripts/audit-viewport-main-tab-memory.mjs` rozszerzamy o `script-editor` w `CENTER_TAB_IDS`. `EditorState` CodeMirror 6 żyje w zewnętrznym store sesji `scriptEditorStore.ts` (`useSyncExternalStore`), więc przełączenie `Script ↔ 3D` zachowuje bufor, kursor, zwinięcia i historię `Ctrl+Z`.

#### Ergonomia CodeMirror 6, `Outline` i zgodność wizualna CI
- **Przewijanie poziome domyślnie (`wrap = false`)** + przełącznik `Wrap (Alt+Z)` (lokalna preferencja UI).
- **4-kolumnowy gutter:** (1) kropka domeny / kółko ochrony Opcji A / ikona błędu (`16px`), (2) pasek diffu (`3px`), (3) numery linii (`tabular-nums`), (4) zwijanie (`14px`, własny `foldService` dla `# %%`, `def` i wieloliniowych wywołań).
- **8. zakładka lewej szyny `Outline` (`id: "script-outline"`):** komórki `# %%`, stałe i funkcje z licznikiem użyć, powiązane komendy wg domen, klikalna diagnostyka; drzewo `Model` pozostaje nienaruszone i dostaje akcję *„Pokaż w skrypcie”*.
- **Tokeny Catppuccin Mocha & Latte:** `--fm-syntax-*` i `--fm-editor-*` wyłącznie w `src/design/styles/theme.css` podpięte przez `var(--fm-...)` (zero `#hex` w TS/TSX). `backdrop-filter` wyłącznie na stabilnych kontenerach paneli, **nigdy** na `.cm-scroller`, `.cm-content`, `.cm-line` ani `.cm-gutters`.

---

### 5.3 Ujednolicony Dynamiczny Inspektor Poleceń (`InspectorTemplate`) i dwupoziomowe Undo

- **Selekcja `script-cursor` bez walki focusu:** rodzaje `script.command`, `script.incomplete`, `script.constant`, `script.cell`, `script.document`. Kursor w `Script` aktualizuje `SelectionController` tylko gdy edytor ma focus (klik natychmiast, strzałki ~30 ms debounce). Wybór w `3D`/`Explorer` podświetla i przewija linię w `Script` bez kradzieży focusu; kursor w `Script` pasywnie podświetla obiekt w `3D`.
- **5 kontekstów w jednym 8-slotowym `InspectorTemplate`:**
  1. `script.command` — domenowy kolor, formularz z `dsl_schema.v1`, jednostki SI, symbole STIX, powiadomienia Opcji A, sekcja `+ / × Optional parameters`.
  2. `script.incomplete` — error-tolerant `@lezer/python` odzyskuje nazwę i wpisane argumenty mimo błędu składni + przycisk *„Dokończ szablon wywołania”*.
  3. `script.constant` — edycja stałej z listą wszystkich miejsc użycia i ostrzeżeniem o współdzieleniu.
  4. `script.cell` — edycja tytułu `# %%`, spis poleceń w komórce, zwijanie.
  5. `script.document` — przegląd skryptu + karty **Quick-Insert** dopasowane do stylu pliku (`study`/`fm`/`build()`).
- **Dwupoziomowe Undo i `PendingFormRegistry` `[Decyzja architektoniczna]`:**
  - **Poziom 1 (Inspektor poleceń → Bufor):** tryb `scriptBuffer` wyłączony z `InspectorDirtySelectionGuard` — każda zmiana w Inspektorze to natychmiastowa, atomowa transakcja CodeMirror (`userEvent: "inspector.patch"`, coalescing suwaków ~300 ms). Zero okienek przy klikaniu między liniami; jedno `Ctrl+Z` / `Ctrl+Y` dla pisania i Inspektora.
  - **Poziom 2 (Bufor → Scena):** jeden wpis `scriptBuffer` w `PendingFormRegistry`. `Compute` przy `BUFFER_AHEAD` wyświetla 2-przyciskowe potwierdzenie (*`Apply Script & Compute`* domyślnie | *`Compute last applied scene (ignore buffer)`*); przejścia niszczące sesję (`New Problem`, `Open Project`, `Open Saved Results`, `ScriptProjectActivation`) wymagają jawnego potwierdzenia zamiast cichego `reset()`. `Ctrl+Enter` działa identycznie w edytorze i Inspektorze.
  - **Sparowane Undo (`AuthoringHistoryController`):** każdy zatwierdzony wpis (limit 50, `<1 MiB`) zapisuje `{ scene_before, scene_after, script_before, script_after, source }`; cofnięcie/ponowienie wywołuje atomowy endpoint serwerowy `POST /v2/sessions/current/model/script/restore` (`{ expected_scene_revision, expected_script_revision, target_scene_revision | scene_document, applied_source, applied_source_sha256, bindings? }`), który bez ponownego wykonywania Pythona przywraca naraz `SceneDocument` (`S3`) oraz dokładne historyczne bajty `S2_applied` z kontrolą optymistycznej współbieżności (`409` przy niezgodności rewizji), podbija obie rewizje i emituje cienką inwalidację WS (`SceneDocument` + `Script`).
  - **Hybrydowa ścieżka szybka (Opcja 1):** w stanie `IN_SYNC` edycja prostego literału / wyrażenia jednostkowego z Inspektora poleceń wykonuje jednocześnie chirurgiczny patch bufora (`<2 ms`), typowaną transakcję na `SceneDocument` i aktualizację `S2_applied` (natychmiastowy podgląd 3D bez `exec()`).

---

### 5.4 Maszyna 4 stanów, własność `S2_applied`, autorytatywne `Compute` i bezpieczeństwo dysku

#### Cztery źródła stanu i własność sesyjna `[Decyzja architektoniczna]`
1. **S1 — Dysk `.py`** (`disk_sha256`, `origin ∈ {none, generated, user_file, project}`).
2. **S2 — Bufor edytora** + **serwerowy `S2_applied`** przechowywany w stanie aktywnej sesji (`fullmag-api` + `session-store`) wraz z aktualnymi `bindings`. `GET /model/script` zwraca `S2_applied` (z `unsaved_to_disk: true`, oddzielnie od dysku S1). Dla sesji scratch (`origin: "none"`) otwarcie `Script` leniwie renderuje czysty skrypt startowy przez nowy `script_builder/` (`origin: "generated"`, bez 400). Dla otwartego projektu `.fms` (`origin: "project"`) `project/source/script.py` pozostaje **ściśle niemutowalną proweniencją archiwalną**, a edytor modyfikuje robocze `project/source.py` (z archiwizacją do `project/source-history/{sha256}.py` przy zapisie projektu).
3. **S3 — Żywy `SceneDocument`** (`scene.v2`, `revision: u64`) + **bufor pierścieniowy ostatnich 32 rewizji `SceneDocument`** w pamięci sesji (`~2–5 MiB`) dla serwerowego diffu `SCENE_AHEAD`.
4. **S4 — `ProblemIR` / Aktywny bieg** (`scene_execution_input_identity`).

#### Autorytatywne źródło `ProblemIR` podczas `Compute` (Opcja 1A — decyzja użytkownika)
- Gdy istnieje `S2_applied` i jest **`IN_SYNC` z `S3`** (po `Apply to Scene` albo po czystych chirurgicznych patchach `UI → S2_applied`), **`Compute` wykonuje dokładnie `S2_applied`** przez `live_accepted_execution.rs` i `accepted_source_capture.py` (z zamrożeniem domknięcia zasobów i pełną proweniencją `sha256`).
- Gdy mutacja z UI trafi na konstrukcję chronioną Opcją A (`unpatchable`: wyrażenie złożone / pętla / `**kwargs`), stan przechodzi w `SCENE_AHEAD_UNPATCHED`, a `Compute` zatrzymuje się z jawnym wyborem: *(a) Rozwiąż diff w skrypcie i kliknij `Apply`* vs *(b) Policz kanoniczną kopię `SceneDocument` (z ostrzeżeniem, że logika skryptu spoza `SceneDocument` nie zostanie użyta)*.
- Czyste sesje UI bez skryptu (`S2_applied == None`) korzystają z bezpośredniego `direct_problem.py` bez plików tymczasowych.

#### Stany `(S2 vs S3)` i centralna Bramka Spójności (No-Divergence Fence) `[Decyzja architektoniczna]`
- Stany: `IN_SYNC`, `BUFFER_AHEAD`, `SCENE_AHEAD` (automatyczny patch `S3 → S2` + `S2_applied`), `SCENE_AHEAD_UNPATCHED`, `DIVERGED`, plus flagi ortogonalne `DISK_CONFLICT` (stat+hash przy API + lekki 1–2 s stat-poll jednego aktywnego `script_path`) i `RUN_LOCKED` (`409 accepted_execution_input_locked`).
- **Centralny interceptor w `ControlRoomApi`:** bramka No-Divergence Fence owija centralnie wszystkie ~25 mutujących metod `ControlRoomApi.model.*` oraz `POST /model/transactions` (bez refaktoru 25 endpointów). Podczas `BUFFER_AHEAD` podgląd/obracanie 3D działa natychmiast, a próba mutacji modelu oferuje: (1) *`Apply Script First`* (domyślne), (2) *`Disjoint-Span Rebase`* (gdy `POST /model/script/patch { mode: "rebase_check", proposed_target_paths | proposed_target_scene }` udowodni rozłączność bajtową i bezpieczeństwo Opcji A), (3) *`Discard Script Edits & Apply UI Change`*.

#### Środowisko wykonania `Apply`, zapis na dysk i R1–R4 `[Decyzja architektoniczna]`
- **`POST /model/script/apply`:** szybkie `export-scene-document --source-snapshot <tmp> --script <session_script_path>` (`<1 s`, zachowuje `source_path.parent` dla względnych STL/importów, bez 90 s `accepted_source_capture` zastrzeżonego dla `Compute`).
- **Zgoda R3 i pin Tauri:** zgoda R3 na `Apply` jest wiązana nie tylko z `(script_sha256, session_scope)` i sesyjnym pinem Tauri (`prepare_for_authoring`), ale również z **serwerową tożsamością aktywnego pliku i rewizją wiązania (`script_binding_id` / `path_key` + `binding_revision`)** (`consent: { executed_by_user: true, script_sha256, script_binding_id, binding_revision }`, zgodnie z `08-script-open.md`). Dzięki temu dwa różne pliki o identycznych bajtach (rozwiązujące inne względne zasoby/STL) oraz ponowne podpięcie innego pliku w tej samej sesji ZAWSZE wymagają świeżego, jawnego modalu zgody (obok pierwszego wykonania zewnętrznego pliku z dysku i każdego `DISK_CONFLICT`); kolejne `Apply (Ctrl+Enter)` na tym samym przypiętym pliku i `binding_revision` w otwartej sesji stanowią jawny gest R1/R3.
- **`disk_write_policy`:** `direct` (`/state` RW) | `explicit_save_only` (RW host lub w Docker DEV poddrzewo `FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR` tłumaczone ściśle do `/opt/fullmag/script-output/...` z kontrolą `expected_disk_sha256`, backupem w `script-backups/` i atomowym zapisem UTF-8 bez BOM z zachowaniem CRLF/LF) | `export_copy_only` (RO `/opt/fullmag/source/...` poza `FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR`, `403` dla `session_script`) | `host_dialog_required` (Tauri: `script_save_new` + nowa zgodna z R2 komenda `script_save_and_bind` zwracająca nieprzezroczyste `workspace_item_id`).

---

### 5.5 Podwójna proweniencja i dwubiegowy silnik chirurgicznego patchowania (100% domen)

1. **Podwójna proweniencja (Runtime `sys._getframe` + CST):**
   - Lekki trace w `loader.py` / `_hooks.py` (~2.16 µs/wywołanie w Pythonie 3.10, dozwolone przez audit hook) obejmuje wszystkie uchwyty (`StudyBuilder`, `MagnetHandle`, `GeometryMeshHandle`, `StudyStagesBuilder`, `RelaxStageBuilder`, `RunStageBuilder`, `ObjectRegion*`, anteny, flat API oraz tymczasową mapę `id(obj)` dla `def build() -> fm.Problem:`).
   - Klucz proweniencji zawiera zakres etapu: `("base" | "stage:<stage_id>", entity_id, field_path)`, migawkowany w `_capture_stage()`.
   - Łączenie z CST omija brak PEP 657 `co_positions()` w Pythonie 3.10 poprzez dopasowanie po `(file, f_lineno == call.func.end_lineno)` + nazwie metody/atrybutu + kolejności w linii (obsługując wieloliniowe łańcuchy `.translate()` z 59% plików `examples/`).
   - Klasyfikacja pochodzenia stosu użytkownika (`direct_module`, `direct_build`, `helper_indirected`, `loop_or_comprehension`) + klasyfikacja wyrażenia Opcji A w CST (`literal`, `unit_scaled_literal`, `single_const_ref`, `complex_expr`, `env_read`, `dict_lookup`, `loop_generated`, `unpacked_kwargs`, `branch_bound`, `helper_indirected`, `unmapped`).
2. **Dwubiegowy silnik patchowania (`crates/fullmag-script-cst` + `script_builder/domains/*`):**
   - **Szybka ścieżka in-place (`<2 ms`, czysty Rust `tree-sitter-python`):** wszystkie edycje istniejących skalarów, napisów, wyrażeń jednostkowych (`20 * NM → 25 * NM`), argumentów pozycyjnych/nazwanych (polimorficzne `Box`/`b_ext`), par aliasów (`dt`/`fix_dt`, `tolA`/`tolT`, `hmax`/`maximum_element_size`), wstawiania/usuwania pojedynczych opcjonalnych kwargs, łańcuchów `.translate()`, linii ze średnikami `;` oraz weryfikacja `rebase_check`. Zachowuje cudzysłowy, notację liczb (`800e3` vs `50_000`), wcięcia, końcowe przecinki, komentarze i CRLF/LF. Chroni `**kwargs` przed duplikacją (`TypeError`).
   - **Ścieżka fragmentów domenowych (`StatementIR`, 0 temp-file `exec()`, 100% domen Fullmaga):** dla wstawienia lub pełnej podmiany nowej encji/modułu/etapu z UI (w tym anten, transportu ładunku/spinu, momentów spinowych, Oersteda, mechaniki/magnetoelastyczności, zaawansowanych regionów i monitorów) `fullmag-api` pobiera dokładnie ten sam typowany fragment z `script_builder.render.render_domain_fragment(...)`, a `crates/fullmag-script-cst` wpina go w deterministyczną kotwicę CST (wykrywając `fm_alias`, `study_var`, `entry_mode`, `# %%` i wcięcie; w `def build():` przed `return fm.Problem(...)`).
   - **Bezpieczne usuwanie:** skan własnych instrukcji + statyczny skan referencji krzyżowych po wszystkich 10 powierzchniach (`couplings`, `field_drives`, `planar_monitors`, `FrozenSpins`/selekcje, transporty, anteny, `fdm(per_magnet=...)`, przypisania międzyetapowe, pętle) zwracający `PatchPreview` do potwierdzenia.

---

### 5.6 Jedno źródło prawdy schematu DSL (`dsl_schema.v1`)

Łączy 3 autorytatywne źródła w repo:
1. **`packages/fullmag-py`:** bez-zależnościowy `ParamMeta` w `fullmag/_schema_meta.py` (PEP 593 `typing.Annotated[...]`), promocja rozproszonych `SUPPORTED_*` do `Literal[...]` oraz dziedziczenie docstringów delegujących metod `StudyBuilder` z funkcji flat (pokrycie `StudyBuilder` rośnie z 19% → 86%).
2. **`public_docs/site/python-api/**/*.source-map.json`:** cross-join 89 istniejących manifestów (935 parametrów z `si_unit`, `validation`, `meaning`, `problem_ir`, już pilnowanych w CI).
3. **`crates/fullmag-quantities/src/catalog.rs`:** kanoniczny katalog `QuantitySpec`.

Deterministyczne mapowanie na kontrolki `InspectorTemplate` (`switch`, `segmented`, `select`, `quantity`, `integer`, `vector3`, `expression`) + `param_groups` dla komend polimorficznych. Artefakt `dsl_schema.v1` JSON (pilnowany strażnikiem CI w `test_public_python_api_documentation.py`) serwowany w `<1 ms` przez `GET /v2/platform/dsl-schema` z `ETag` / `schema_sha256`.

---

### 5.7 Kontrakt OpenAPI v2, WebSocket i plan ADR / specyfikacji

- **Endpointy HTTP (`crates/fullmag-api`):**
  1. `GET /v2/platform/dsl-schema` (`ETag`, bez wymogu sesji) + `capabilities.script_authoring` w `GET /v2/sessions/current/status`.
  2. Rozszerzony `GET /v2/sessions/current/model/script` (`script_revision`, `scene_revision`, `script_binding_id`, `binding_revision`, `source_sha256`, `disk_sha256`, `disk_write_policy`, `unsaved_to_disk`, `disk_drift`, `bindings`; zwraca `S2_applied` lub leniwie generuje startowy skrypt dla `origin: "none"`).
  3. `POST /v2/sessions/current/model/script/analyze` (`<5 ms` Rust CST, niewykonujące).
  4. `POST /v2/sessions/current/model/script/patch` (`preview | rebase_check`, przyjmuje `target_scene_revision` albo `proposed_target_scene` / `proposed_target_paths`, `<5 ms` in-place lub `StatementIR` fragment dla nowych encji).
  5. `POST /v2/sessions/current/model/script/apply` (asynchroniczne, `x-fullmag-session-scope`, zgoda R3 przypięta do `(script_binding_id, binding_revision, script_sha256)` + pin Tauri, mutuje S3 i zapisuje `S2_applied`).
  6. `POST /v2/sessions/current/model/script/save` (R2/R4 bez ścieżki, `target: "session_script" | "managed_copy"`, `expected_disk_sha256`, `403`/`409`).
  7. `POST /v2/sessions/current/model/script/restore` (atomowe serwerowe sparowane Undo/Redo: `{ expected_scene_revision, expected_script_revision, target_scene_revision | scene_document, applied_source, applied_source_sha256, bindings? }`; bez wykonania Pythona przywraca jednocześnie `S3` i historyczne bajty `S2_applied` z kontrolą `409` na niezgodność rewizji, podbija rewizje i emituje cienką inwalidację WS `SceneDocument` + `Script`).
  8. Usunięcie nieudokumentowanego `PUT /v2/sessions/current/model/script`; pozostawienie `POST /model/syncs` jako kanoniczny eksport kopii.
- **WebSocket (`fullmag.live.v1`):** `script_revision: u64` w `RealtimeResourceRevisionMap`, `RealtimeResourceName::Script` (`"script"`, czysta inwalidacja) oraz wyrównanie `docs/specs/asyncapi/fullmag-live-realtime-v1.json`.
- **ADR i specyfikacje:** nowy **`docs/adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md`** (aktualizacja `ADR 0001`) + aktualizacja `resource-first-control-room-api-v2.md`, `fullmag-live-realtime-v1.json`, `scene-document-authoring-v1.md`, `python-live-client-v1.md`, `10-shell-menu-and-navigation.md`, `13-inspector-and-property-editing.md`.

---

## 6. Fazy wdrożenia i kryteria weryfikacji

1. **Faza 0 — Kontrakty i uogólniony Split-Screen powłoki:** `ADR 0091` + specyfikacje; stałe drzewo `ResizablePanelGroup` w `ViewportTabHost.tsx` (`splitReversed`, kontrolki `Single / Kolumny / Góra-Dół / Swap`, `Alt+Click`, trwałość w `controlRoomUiState.ts`) + dowód przeglądarkowy WebGL (0 remountów, brak utraty kontekstu).
2. **Faza 1 — Czyste przepisanie `script_builder.py` → `script_builder/` (Kroki S1–S3):** podział pakietu + `authoring_doc.py` + `StatementIR` dla wszystkich 100% domen + `WorldState` i `direct_problem.py` (usunięcie 2 533 linii bootstrap renderera i obu tymczasowych `exec()`). Bramka: 100% z 87 testów `packages/fullmag-py/tests/`, złoty parytet na 216 `examples/` i Rust `explicit_domain_python_roundtrip.rs`.
3. **Faza 2 — `dsl_schema.v1`, crate `crates/fullmag-script-cst`, podwójna proweniencja i API v2 + `S2_applied` Compute (1A):** ekstraktor `dsl_schema.v1` + strażnik CI; parser/analizator/patcher na `tree-sitter-python` połączony z `render_domain_fragment` z `script_builder/` (100% pokrycia domen); trace `sys._getframe` z `scope` i `call.func.end_lineno`; bufor 32 rewizji `SceneDocument`, `S2_applied`, bezpośrednie wykonanie `S2_applied` w `live_accepted_execution.rs`, endpointy `/v2/platform/dsl-schema` i `/model/script/{analyze,patch,apply,save}` + WS `script` + regeneracja OpenAPI w `apps/control-room`.
4. **Faza 3 — Moduł `script-editor` (CodeMirror 6), 5-kontekstowy Dynamiczny Inspektor i `Outline`:** instalacja CodeMirror 6 + `@codemirror/lang-python` (w grupie Docker DEV), tokeny `--fm-syntax-*`/`--fm-editor-*` (Mocha i Latte), `scriptEditorStore.ts`, 4-kolumnowy gutter, autouzupełnianie i hover z `dsl_schema.v1`, trasy `script.*` w `InspectorTemplate`, zakładka `Outline`, centralny interceptor No-Divergence Fence w `ControlRoomApi`, tryb `scriptBuffer` w `PendingFormRegistry`, dwupoziomowe sparowane Undo, Tauri `script_save_and_bind` oraz obsługa `DISK_CONFLICT` / `RUN_LOCKED` / `disk_write_policy`.
5. **Faza 4 — Strukturalne wstawianie/usuwanie 100% domen, sprzątanie shimów i pełne bramki kwalifikacji:** kotwice wstawiania + 10-powierzchniowy podgląd usuwania, migracja 42 prywatnych importów `_` i zdjęcie shimów z `script_builder/__init__.py`, pełny komplet bramek: testy Rust/Python/Vitest, złota regresja na korpusie `examples/`, `typecheck`, `lint --max-warnings=0`, `check:architecture-hygiene`, `check:api-hygiene`, `react-doctor`, zaktualizowany `audit-viewport-main-tab-memory.mjs`, testy przeglądowe w **Mocha i Latte** oraz wąskim Inspektorze z dowodem WebGL.

---

## 7. Decyzje pozostawione zespołowi implementacyjnemu (What's left to the builder)

- Wewnętrzna organizacja modułów pomocniczych wewnątrz `crates/fullmag-script-cst` i `apps/control-room/src/modules/script-editor/`.
- Detale animacji flashu spatchowanego zakresu (z poszanowaniem `prefers-reduced-motion`) i dokładny dobór ikon `lucide-react` dla kontrolek Split-Screen i `Outline`.
- Dokładne parametry buforów operacyjnych (proponowane: 50 wpisów sparowanej historii w `AuthoringHistoryController`, 32 rewizje w serwerowym buforze pierścieniowym `SceneDocument`, ~300 ms okno coalescingu suwaków Inspektora).
- Konkretna organizacja testów snapshotowych na korpusie `examples/` (byle pokrywały wszystkie 3 style DSL, klasy Opcji A, 100% domen nowego `script_builder/`, 10 powierzchni referencji przy usuwaniu oraz CRLF/LF).
