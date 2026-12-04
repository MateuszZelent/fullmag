# Plan B: Przepisanie `script_builder.py` → Modułowy Pakiet `script_builder/` (`AuthoringDoc` + `StatementIR` + `direct_problem.py`) — Plan Wdrożenia

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` (recommended) or `superpowers:executing-plans` to implement this plan task-by-task inside a dedicated task worktree (`using-git-worktrees`). Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Zastąpić 16 513-liniowy monolit `packages/fullmag-py/src/fullmag/runtime/script_builder.py` czystym, 15-modułowym pakietem domenowym `script_builder/` opartym na wspólnym `AuthoringDoc`, typowanym `StatementIR` (100% pokrycia domen dla kanonicznego eksportu i chirurgicznych fragmentów CST) oraz bezpośrednim `direct_problem.py` eliminującym oba tymczasowe wywołania `exec()` i 2 533 linie duplikowanego bootstrap renderera.

**Architecture:** Najpierw zamieniamy pojedynczy plik `script_builder.py` na pakiet `script_builder/__init__.py` z pełną tabelą re-eksportów (6 publicznych + 42 zewnętrznie importowane symbole `_`) i zrywamy cykl importów `script_builder ↔ scene_document` przez `authoring_doc.py`. Następnie wprowadzamy typowany `StatementIR` + jeden formater literałów (`statement_ir.py`, `render.py`), migrujemy domena po domenie wszystkie 9 domen fizycznych z bramkami złotego parytetu na 87 testach i 216 przykładach `examples/`, a na koniec budujemy `direct_problem.py` nad istniejącym `ContextVar`-owym `_WorldStateBinding` w `world.py`, kasując bootstrap renderer i oba tymczasowe `exec()`.

**Tech Stack:** Python 3.10 (Docker DEV `/usr/local/bin/python3 -B`, zero nowych pakietów pip — `ADR 0047`), `pytest` (`-p no:cacheprovider`), Rust round-trip test `explicit_domain_python_roundtrip.rs`.

**Spec:** [2026-12-01-python-editor-surgical-sync-design.md](../specs/2026-12-01-python-editor-surgical-sync-design.md)

## Global Constraints

- **Zero nowych zależności pip (`ADR 0047`):** pakiet `script_builder/` używa wyłącznie stdlib Pythona 3.10 + już zainstalowanych pakietów `packages/fullmag-py`.
- **Kontrakty CLI `helper.py`:** wszystkie 17 istniejących podkomend (`rewrite-script`, `render-scene-document`, `export-scene-document`, `export-scene-ir`, `export-scene-config`, `export-run-config`, `export-builder-draft`, `rewrite-scene-document` itd.) muszą zachować identyczny JSON stdout i kody wyjścia (`exit 2` dla `ScriptLoadRejected` / `IncompletePhysicsError`).
- **Zgodność 110 importerów w repozytorium:** do czasu finalnego sprzątania w Planie D, `script_builder/__init__.py` utrzymuje 100% wstecznej kompatybilności dla wszystkich 6 publicznych symboli i 42 zewnętrznie importowanych symboli `_` (w tym 3 produkcyjnych w `scene_document_ir.py` i 5 w `scripts/*`).
- **RO mount w Docker DEV:** wszystkie komendy `pytest` wewnątrz kontenera `backend` muszą używać `-B`, `-p no:cacheprovider` oraz `TMPDIR=/build/verification-tmp` / `FULLMAG_TEST_TEMP_ROOT=/build/verification-tmp`.
- **Zachowanie niezmienników `world._build_problem`:** `direct_problem.py` musi dokładnie odtwarzać klasyfikację `IncompletePhysicsError`/`elastic_only`/`field_only`/`antenna_field_solve`, obniżanie DMI, `resolve_law_ir`, sekwencjonowanie migawek etapów, kompilację `FunctionIR`, `PinnedFemMeshSourceOutsideRoot` oraz `source_preparation_assets`.

## Review Focus

1. **Izolacja `scoped_world_state` w `direct_problem.py` przy aktywnej sesji live lub współbieżnym wywołaniu:** błąd w trakcie materializacji `SceneDocument` musi zawsze odtworzyć poprzedni token `_state` i `_capture_binding` w `finally`, nigdy nie zanieczyszczając globalnego stanu `world` ani nie odpalając `live/_hooks.py`. → *Przypięte do Task 6.*
2. **Nieskończoności / `NaN` / precyzja zmiennoprzecinkowa w zunifikowanym formaterze literałów (`statement_ir.py`):** zunifikowany formater zastępujący 6 starych funkcji musi odrzucać `NaN`/`±inf` (lub zachowywać dokładny kontrakt round-trip `repr(float)`) oraz nie gubić dokładności `1e-12` / `4e-7 * pi` w testach `1e-9` rel tol. → *Przypięte do Task 2.*
3. **Ścieżki przypiętych siatek FEM spoza `source_root` (`PinnedFemMeshSourceOutsideRoot`) przy braku pliku tymczasowego:** `direct_problem.py` musi zachować dokładnie ten sam wyjątek i walidację ścieżek względnych co ścieżka `load_problem_from_script`. → *Przypięte do Task 6.*
4. **Cykliczny import między `scene_document.py`, `scene_document_ir.py` i `script_builder/__init__.py`:** kolejność importu dowolnego z tych 3 modułów jako pierwszego w czystym procesie Pythona (`python3 -B -c "import ..."`) nie może powodować `ImportError`. → *Przypięte do Task 1.*
5. **Kolejność deterministyczna `StatementIR` i `fm.runtime_metadata(...)` dla wieloetapowych skryptów z ponownym przypisaniem `b_ext` / `solver` / `m`:** przejście z 2 rendererów na 1 `StatementIR` nie może przestawić kolejności mutacji między etapami (np. `fdm_cpu_three_relax_reapply.py`, `scenario_frozen_overlap_m3.py`). → *Przypięte do Task 5.*

## File Structure

- **Replace:** `packages/fullmag-py/src/fullmag/runtime/script_builder.py` → pakiet `packages/fullmag-py/src/fullmag/runtime/script_builder/`:
  - `__init__.py` — cienka fasada publiczna (6 symboli + śledzona tabela re-eksportów 42 symboli `_`).
  - `authoring_doc.py` — znormalizowany `AuthoringDoc` + wspólne dekodery/walidatory (zrywa cykl ze `scene_document.py`).
  - `statement_ir.py` — typowany `ScriptPlan`, `StatementNode` (`ImportStmt`, `AssignStmt`, `CallStmt`, `MethodChainStmt`, `FuncDefStmt`, `CommentBanner`, `MetadataTrailer`) i zunifikowany formater literałów.
  - `render.py` — czysty printer `StatementIR → Python`, `fm.runtime_metadata(...)` oraz `render_domain_fragment(domain, payload, surface, style_hints)`.
  - `direct_problem.py` — bez-`exec()`owy materializer `AuthoringDoc / SceneDocument → LoadedProblem` używający `world.scoped_world_state`.
  - `extractors/` — `extract_problem.py`, `extract_stages.py`, `extract_geometry.py`, `extract_physics.py`.
  - `domains/` — `runtime_solver.py`, `geometry_materials.py`, `couplings_boundaries.py`, `transport_spin.py`, `antennas_fields.py`, `mechanics.py`, `mesh_workflow.py`, `outputs_monitors.py`, `stages.py`.
- **Modify:**
  - `packages/fullmag-py/src/fullmag/world.py:3380-3410` — dodać `@contextmanager def scoped_world_state(...)`.
  - `packages/fullmag-py/src/fullmag/runtime/scene_document.py` — delegować współdzielone dekodery/walidatory do `script_builder/authoring_doc.py`.
  - `packages/fullmag-py/src/fullmag/runtime/scene_document_ir.py:133-314` — przełączyć `_capture_scene_document` na `direct_problem.py` (0 plików tymczasowych, 0 `exec()`).
  - `packages/fullmag-py/src/fullmag/runtime/helper.py:157-746` — dodać podkomendę `render-domain-fragment`.
- **Test (new):**
  - `packages/fullmag-py/tests/test_script_builder_package_compat.py`
  - `packages/fullmag-py/tests/test_script_builder_statement_ir.py`
  - `packages/fullmag-py/tests/test_script_builder_direct_problem_parity.py`

---

### Task 1: Krok S1 — Pakiet `script_builder/` + zerwanie cyklu importów (`authoring_doc.py`)

**Files:**
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/__init__.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/authoring_doc.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/_legacy.py` *(tymczasowy plik przejściowy usuwany w Task 6)*
- Delete: `packages/fullmag-py/src/fullmag/runtime/script_builder.py`
- Modify: `packages/fullmag-py/src/fullmag/runtime/scene_document.py`
- Test: `packages/fullmag-py/tests/test_script_builder_package_compat.py`

**Interfaces:**
- Produces:
  - Pakiet `fullmag.runtime.script_builder` eksportujący wszystkie 6 publicznych symboli (`export_builder_draft`, `render_scene_document_as_script`, `rewrite_loaded_problem_script`, `render_loaded_problem_as_script`, `export_study_pipeline_document`, `PinnedFemMeshSourceOutsideRoot`) oraz jawny słownik `_COMPAT_PRIVATE_EXPORTS` dla 42 prywatnych symboli `_`.
  - `authoring_doc.py`: `AuthoringDoc` dataclass + wspólnie przeniesione dekodery (`decode_conservative_current_source`, `decode_external_lead_preparation`, `scene_pbc_from_ir`, `validate_physics_stack_compatibility`).

- [ ] **Step 1: Napisz test kompatybilności importów w czystych podprocesach (failing — obejmuje Review Focus #4)**
  - W `test_script_builder_package_compat.py` sprawdź: (a) niezależny import każdego z 3 modułów (`script_builder`, `scene_document`, `scene_document_ir`) w osobnym procesie `python3 -B -c`, (b) dostępność wszystkich 6 publicznych i 42 prywatnych symboli z `fullmag.runtime.script_builder`, (c) brak importu `script_builder` w `scene_document.py`.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run (w kontenerze `backend` worktree): `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_package_compat.py`
  - Expected: FAIL (`script_builder` nadal jest pojedynczym plikiem z cyklem importów).

- [ ] **Step 3: Przenieś plik do pakietu i wyodrębnij `authoring_doc.py`**
  - Zmień `script_builder.py` → `script_builder/_legacy.py`, utwórz `authoring_doc.py` ze współdzielonymi dekoderami/walidatorami (re-eksportowanymi przez `scene_document.py`) i thin `__init__.py`.

- [ ] **Step 4: Uruchom testy kompatybilności i pełną suitę Python + Rust roundtrip**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_package_compat.py packages/fullmag-py/tests/test_script_builder_roundtrip.py packages/fullmag-py/tests/test_scene_document_roundtrip.py packages/fullmag-py/tests/test_scene_document_problem_ir.py`
  - Expected: PASS (0 regresji).

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "refactor(fullmag-py): convert script_builder module into package and break scene_document cycle"`

---

### Task 2: Typowany `StatementIR`, zunifikowany formater literałów i `render.py`

**Files:**
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/statement_ir.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/render.py`
- Test: `packages/fullmag-py/tests/test_script_builder_statement_ir.py`

**Interfaces:**
- Produces:
  - `statement_ir.py`: `StyleHints(indent: str = "    ", quote: Literal['"', "'"] = '"', newline: Literal["\n", "\r\n"] = "\n", trailing_comma: bool = True, fm_alias: str = "fm", study_var: str | None = "study")`, `StatementMeta(domain: str, entity_id: str | None, stage_id: str | None, field_path: str | None, surface: Literal["study", "flat", "build_fn"])`, węzły `ImportStmt`, `AssignStmt`, `CallStmt`, `MethodChainStmt`, `FuncDefStmt`, `CommentBanner`, `MetadataTrailer`, `ScriptPlan`, funkcje `format_literal(value, *, style: StyleHints) -> str`, `format_float_roundtrip(value: float) -> str`.
  - `render.py`: `render_script_plan(plan: ScriptPlan, *, style: StyleHints | None = None) -> str`, `render_statement(node: StatementNode, *, style: StyleHints) -> list[str]`, `render_domain_fragment(domain: str, payload: Mapping[str, object], *, surface: Literal["study", "flat", "build_fn"] = "study", style: StyleHints | None = None) -> str`.

- [ ] **Step 1: Napisz testy jednostkowe formatera i `StatementIR` (failing — obejmuje Review Focus #2)**
  - Przetestuj: (a) odrzucenie `float("nan")`, `float("inf")`, `float("-inf")` wyjątkiem `ValueError`, (b) dokładność round-trip floatów (`1e-12`, `4e-7 * math.pi`, `800e3`), (c) adaptację `StyleHints` (`'` vs `"`, 2 vs 4 spacje, `\r\n` vs `\n`, `fm_alias`, `study_var`), (d) parsowalność każdego wyrenderowanego `ScriptPlan` przez `ast.parse()`.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_statement_ir.py`
  - Expected: FAIL (`ModuleNotFoundError`).

- [ ] **Step 3: Zaimplementuj `statement_ir.py` i `render.py`**
  - Zastąp 6 nakładających się formaterów z `_legacy.py` jednym deterministycznym modułem; przekieruj wewnętrzne wywołania formaterów w `_legacy.py` na `statement_ir.py`.

- [ ] **Step 4: Uruchom testy i potwierdź przejście**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_statement_ir.py packages/fullmag-py/tests/test_script_builder_roundtrip.py`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(fullmag-py): add typed StatementIR, unified literal formatter, and deterministic renderer"`

---

### Task 3: Modułowe ekstraktory (`extractors/`) i budowa kanonicznego `AuthoringDoc`

**Files:**
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/extractors/__init__.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/extractors/extract_problem.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/extractors/extract_stages.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/extractors/extract_geometry.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/extractors/extract_physics.py`
- Modify: `packages/fullmag-py/src/fullmag/runtime/script_builder/authoring_doc.py`
- Modify: `packages/fullmag-py/src/fullmag/runtime/script_builder/_legacy.py`
- Modify: `packages/fullmag-py/src/fullmag/runtime/script_builder/__init__.py`

**Interfaces:**
- Consumes: `AuthoringDoc` z Task 1.
- Produces: `authoring_doc_from_loaded_problem(loaded: LoadedProblem, *, overrides: Mapping[str, object] | None = None) -> AuthoringDoc`, `authoring_doc_from_scene_document(scene: Mapping[str, object]) -> AuthoringDoc`, czyste implementacje `export_builder_draft` i `export_study_pipeline_document`.

- [ ] **Step 1: Napisz testy jednostkowe równoważności `AuthoringDoc` (failing)**
  - W `test_script_builder_statement_ir.py` dodaj testy sprawdzające, że `authoring_doc_from_scene_document(scene)` i `authoring_doc_from_loaded_problem(loaded)` produkują znormalizowany `AuthoringDoc` bez utraty pól `objects`, `materials`, `regions`, `couplings`, `antennas`, `transports`, `mechanics`, `mesh`, `stages`, `execution_intent`.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_statement_ir.py`
  - Expected: FAIL.

- [ ] **Step 3: Przenieś logikę ekstrakcji z `_legacy.py` (L298–579, L3951–4734, L13298–14872) do `extractors/*`**
  - Podziel odpowiedzialności na 4 pliki ekstraktorów i zbuduj oba konstruktory `AuthoringDoc`.

- [ ] **Step 4: Uruchom testy ekstraktorów i istniejące testy roundtrip**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_statement_ir.py packages/fullmag-py/tests/test_script_builder_roundtrip.py packages/fullmag-py/tests/test_scene_document_roundtrip.py packages/fullmag-py/tests/test_study_stages.py`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "refactor(fullmag-py): extract LoadedProblem and SceneDocument normalizers into script_builder/extractors"`

---

### Task 4: Pierwsza grupa emiterów domenowych `StatementIR` (zwinięcie 3× rendererów geometrii)

**Files:**
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/__init__.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/runtime_solver.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/geometry_materials.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/couplings_boundaries.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/mechanics.py`
- Modify: `packages/fullmag-py/src/fullmag/runtime/script_builder/render.py`
- Modify: `packages/fullmag-py/src/fullmag/runtime/script_builder/_legacy.py`

**Interfaces:**
- Consumes: `AuthoringDoc` (Task 3), `StatementNode` / `StyleHints` (Task 2).
- Produces: `emit_runtime_solver(doc, surface) -> list[StatementNode]`, `emit_geometry_materials(doc, surface) -> list[StatementNode]`, `emit_couplings_boundaries(doc, surface) -> list[StatementNode]`, `emit_mechanics(doc, surface) -> list[StatementNode]`, zarejestrowane w `DOMAIN_EMITTERS` dla `render_domain_fragment(...)`.

- [ ] **Step 1: Napisz testy złotego parytetu dla 4 domen (failing)**
  - Test sprawdzający identyczność `ProblemIR` i `SceneDocument` po ponownym sparsowaniu wyjścia z nowych emiterów dla geometrii/CSG/Array3D/STL, materiałów/regionów/tekstur, sprzężeń/warstw pochłaniających, runtime/solvera/PBC i mechaniki/magnetoelastyczności, oraz generacji pojedynczego fragmentu przez `render_domain_fragment("geometry_materials", ...)`.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_statement_ir.py -k "domain_group_1"`
  - Expected: FAIL.

- [ ] **Step 3: Zaimplementuj 4 moduły domenowe i usuń ich odpowiedniki z `_legacy.py`**
  - Zwiń `_render_shape_expression`, `_render_geometry_expr_from_override` i `_render_geometry_expr` w jeden czysty emiter w `domains/geometry_materials.py`; podłącz `render.py` i kompatybilnościowe wrappery w `__init__.py`.

- [ ] **Step 4: Uruchom testy parytetu i domeny**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_statement_ir.py packages/fullmag-py/tests/test_script_builder_roundtrip.py packages/fullmag-py/tests/test_magnetoelastic_study_dsl.py packages/fullmag-py/tests/test_scratch_authoring_ui_roundtrip.py packages/fullmag-py/tests/test_llg_solver_contract.py`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "refactor(fullmag-py): unify runtime, geometry, materials, couplings, and mechanics emitters on StatementIR"`

---

### Task 5: Druga grupa emiterów domenowych `StatementIR` (100% domen Fullmaga)

**Files:**
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/transport_spin.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/antennas_fields.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/mesh_workflow.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/outputs_monitors.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/stages.py`
- Modify: `packages/fullmag-py/src/fullmag/runtime/script_builder/render.py`
- Modify: `packages/fullmag-py/src/fullmag/runtime/script_builder/_legacy.py`

**Interfaces:**
- Consumes: `AuthoringDoc` (Task 3), `StatementIR` / `DOMAIN_EMITTERS` (Task 2, 4).
- Produces: kompletne emitery wszystkich 9 domen w `DOMAIN_EMITTERS` + `build_script_plan(doc: AuthoringDoc, *, surface: Literal["study", "flat", "build_fn"] = "study") -> ScriptPlan`.

- [ ] **Step 1: Napisz testy parytetu pozostałych 5 domen i kolejności wieloetapowej (failing — obejmuje Review Focus #5)**
  - Testy dla transportu ładunku/spinu/spin torque/Oersteda, anten (layout, port modes, leads, field solve, spectrum, `_MaskAntennaRenderer`), workflow siatki (`PinnedFemMeshSourceOutsideRoot`), wyjść/monitorów/frozen spins oraz kolejności wieloetapowych przypisań `b_ext`/`solver`/`m` między etapami.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_statement_ir.py -k "domain_group_2"`
  - Expected: FAIL.

- [ ] **Step 3: Zaimplementuj 5 modułów domenowych i `build_script_plan`**
  - Zastąp cały Canonical Renderer #2 z `_legacy.py` wywołaniem `render_script_plan(build_script_plan(doc))`; zachowaj przejściowo w `__init__.py` cienkie delegaty prywatnych symboli `_render_*` do `domains/*`.

- [ ] **Step 4: Uruchom testy domen, skryptów weryfikacyjnych i korpusu `examples/`**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_antenna_stage_workflow.py packages/fullmag-py/tests/test_spin_transport_runtime_roundtrip.py packages/fullmag-py/tests/test_study_stages.py packages/fullmag-py/tests/test_script_builder_roundtrip.py packages/fullmag-py/tests/test_api.py` oraz `python3 -B scripts/check_output_storage_contract.py` i `python3 -B scripts/verify_antenna_lead_authoring.py`.
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "refactor(fullmag-py): migrate transport, antennas, meshing, outputs, and stages to StatementIR"`

---

### Task 6: Krok S3 — `scoped_world_state` + `direct_problem.py` (usunięcie obu temp-file `exec()` i 2 533 linii bootstrap renderera)

**Files:**
- Modify: `packages/fullmag-py/src/fullmag/world.py:3380-3410`
- Create: `packages/fullmag-py/src/fullmag/runtime/script_builder/direct_problem.py`
- Modify: `packages/fullmag-py/src/fullmag/runtime/script_builder/__init__.py`
- Modify: `packages/fullmag-py/src/fullmag/runtime/scene_document_ir.py:133-314`
- Delete: `packages/fullmag-py/src/fullmag/runtime/script_builder/_legacy.py`
- Test: `packages/fullmag-py/tests/test_script_builder_direct_problem_parity.py`

**Interfaces:**
- Consumes: `world._state` (`_WorldStateBinding.bind/reset`), `world._capture_binding`, `world._build_problem`, `world._capture_stage`, `AuthoringDoc` (Task 3).
- Produces:
  - `world.scoped_world_state(source_root: Path | None = None, *, lightweight_assets: bool = False) -> Iterator[_WorldState]`
  - `direct_problem.materialize_loaded_problem(doc: AuthoringDoc, *, source_root: Path | None = None, lightweight_assets: bool = False, source_preparation_assets: Mapping[str, object] | None = None) -> LoadedProblem`
  - `render_scene_document_as_script` i `scene_document_ir._capture_scene_document` działają w 100% w pamięci (0 plików tymczasowych, 0 wywołań `exec()`).

- [ ] **Step 1: Napisz testy parytetu, braku `exec()` i izolacji kontekstu (failing — obejmuje Review Focus #1 i #3)**
  - W `test_script_builder_direct_problem_parity.py`:
    - `test_render_scene_document_and_capture_ir_never_invoke_exec_or_tempdir`: monkeypatch `builtins.exec` i `tempfile.TemporaryDirectory` na błąd — wywołaj `render_scene_document_as_script(scene)` oraz `scene_document_to_problem_ir(scene)` i potwierdź sukces bez `exec()`!
    - `test_direct_problem_matches_rendered_script_ir_across_domains`: sprawdź `direct_problem(scene).to_ir() == load_problem_from_script(render_scene_document_as_script(scene)).to_ir()` dla geometrii, materiałów, tekstur, anten, transportu, mechaniki i wieloetapowych study.
    - `test_scoped_world_state_restores_caller_state_on_exception`: potwierdź brak wycieku stanu `_state` po wyjątku w `direct_problem.py`.
    - `test_direct_problem_rejects_pinned_fem_mesh_outside_source_root`: potwierdź `PinnedFemMeshSourceOutsideRoot`.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_direct_problem_parity.py`
  - Expected: FAIL (`exec` i `TemporaryDirectory` są dziś wywoływane dwukrotnie).

- [ ] **Step 3: Zaimplementuj `scoped_world_state`, `direct_problem.py`, przepnij ścieżki i usuń `_legacy.py`**
  - Dodaj `scoped_world_state` w `world.py` (z `try/finally` resetującym oba `ContextVar` tokeny i wyłączającym `live` hooks na czas materializacji).
  - Zaimplementuj `direct_problem.py` wywołując bezpośrednio konstruktory `fullmag.model.*`, `world._capture_stage` i `world._build_problem` (zachowując wszystkie 5 niezmienników z audytu).
  - Przepnij `render_scene_document_as_script` → `render_script_plan(build_script_plan(authoring_doc_from_scene_document(scene)))` oraz `scene_document_ir._capture_scene_document` → `direct_problem.materialize_loaded_problem(...)`.
  - Usuń `_legacy.py` (2 533 linii bootstrap renderera usunięte!).

- [ ] **Step 4: Uruchom testy parytetu i pełną suitę `packages/fullmag-py/tests`**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_direct_problem_parity.py packages/fullmag-py/tests/test_scene_document_problem_ir.py packages/fullmag-py/tests/test_execution_intent_roundtrip.py`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(fullmag-py): add direct_problem materializer and eliminate double-hop temp-file exec"`

---

### Task 7: Podkomenda `helper.py render-domain-fragment` i pełna bramka regresji Planu B

**Files:**
- Modify: `packages/fullmag-py/src/fullmag/runtime/helper.py:250-300,580-660`
- Test: `packages/fullmag-py/tests/test_script_builder_statement_ir.py`

**Interfaces:**
- Consumes: `script_builder.render.render_domain_fragment` (Task 2, 4, 5).
- Produces: podkomenda CLI `python3 -B -m fullmag.runtime.helper render-domain-fragment --domain <name> --payload-json <file> --surface <study|flat|build_fn> [--style-json <file>]` zwracająca JSON `{ "domain", "surface", "code", "statements": [...] }` (konsumowana przez Plan C dla 100% pokrycia domen przy wstawianiu strukturalnym).

- [ ] **Step 1: Napisz test CLI dla `helper.py render-domain-fragment` (failing)**
  - Wywołaj `helper.main(["render-domain-fragment", ...])` dla domen `geometry_materials`, `antennas_fields`, `transport_spin`, `mechanics`, `stages` i sprawdź poprawność JSON oraz parsowalność `code` przez `ast.parse()`.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_builder_statement_ir.py -k "render_domain_fragment_cli"`
  - Expected: FAIL (`invalid choice: 'render-domain-fragment'`).

- [ ] **Step 3: Dodaj podkomendę w `helper.py`**
  - Dopisz subparser w `build_parser()` i gałąź w `main()`.

- [ ] **Step 4: Uruchom pełną bramkę regresji Planu B (Python + Rust roundtrip + Docker control checks)**
  - Run (w kontenerze `backend` grupy Docker DEV worktree):
    ```
    /usr/local/bin/python3 -B -m pytest -q -p no:cacheprovider packages/fullmag-py/tests
    cargo test --locked -p fullmag-authoring --test explicit_domain_python_roundtrip
    ```
  - oraz `just docker-dev-control-checks <source_root> all`.
  - Expected: wszystkie 87+ plików testów Python, Rust roundtrip i control checks PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(fullmag-py): expose render-domain-fragment helper subcommand and complete script_builder rewrite"`
