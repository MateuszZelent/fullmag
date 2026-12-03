# Plan C: `dsl_schema.v1`, Podwójna Proweniencja, `crates/fullmag-script-cst`, API v2 i Bezpośrednie `Compute` na `S2_applied` — Plan Wdrożenia

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` (recommended) or `superpowers:executing-plans` to implement this plan task-by-task inside a dedicated task worktree (`using-git-worktrees`). Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Zbudować cały silnik backendowy i Python-introspection dla edytora skryptów: jedno źródło prawdy `dsl_schema.v1`, podwójną proweniencję (`sys._getframe` + CST), nowy crate `crates/fullmag-script-cst` na `tree-sitter-python` połączony z `render-domain-fragment` (Plan B) dla 100% pokrycia domen, 6 tras OpenAPI v2 + WebSocket `script`, serwerowe `S2_applied` z bezpośrednim wykonaniem w `Compute` (Opcja 1A) oraz regenerację typowanego klienta `apps/control-room`.

**Architecture:** Python (`packages/fullmag-py`) dostarcza generowany schemat `dsl_schema.v1` (pilnowany strażnikiem CI) oraz lekki trace wywołań `sys._getframe` z kluczem `("base" | "stage:<id>", entity_id, field_path)`. Rust (`crates/fullmag-script-cst`) używa `tree-sitter` + `tree-sitter-python` dla `<2 ms` analizy statycznej, łączenia proweniencji po `call.func.end_lineno`, klasyfikacji Opcji A, chirurgicznych `TextEdit` in-place, weryfikacji `rebase_check` i wpinania fragmentów `StatementIR` z Planu B. `crates/fullmag-api` utrzymuje 32-rewizyjny bufor pierścieniowy `SceneDocument`, `S2_applied` (wykonywane bezpośrednio przez `live_accepted_execution.rs`), polityki zapisu Docker RO/RW oraz inwalidację `RealtimeResourceName::Script`.

**Tech Stack:** Rust (`edition = "2021"`, `tree-sitter`, `tree-sitter-python`, `axum`, `utoipa`, `sha2`), Python 3.10 (zero nowych paczek pip — `ADR 0047`), OpenAPI v2 (`just docker-dev-codegen`), `pytest`, `cargo test`.

**Spec:** [2026-12-01-python-editor-surgical-sync-design.md](../specs/2026-12-01-python-editor-surgical-sync-design.md) *(wymaga Planu A i Planu B)*

## Global Constraints

- **Docker DEV & Windows (`ADR 0047`, `AGENTS.md`):** zero nowych zewnętrznych paczek pip; wszystkie kompilacje i testy Rust/Python wykonywane wyłącznie w kontenerze `backend` grupy Docker Compose wybranego worktree (nigdy hostowe `cargo`/`cmake`).
- **Bezpieczeństwo R1–R8 (`08-script-open.md`):** `/model/script/analyze` i `/model/script/patch` **nigdy** nie wykonują Pythona (R1); `/model/script/save` i `/apply` nie przyjmują ścieżki pliku z renderera (R2); `/apply` weryfikuje `sha256(req.source) == consent.script_sha256` + `x-fullmag-session-scope` + pin sesyjny Tauri (R3); zapis `user_file` wymaga `expected_disk_sha256`, tworzy kopię w `script-backups/` i stosuje kanoniczną kontrolę zawierania dla `/opt/fullmag/script-output` w Docker DEV (R4).
- **Thin WS (`ADR 0011`):** zdarzenia `RealtimeResourceName::Script` nigdy nie przenoszą treści skryptu ani `SceneDocument` — wyłącznie cienką inwalidację z `script_revision` i `recommended_fetch`.
- **Brak ręcznej edycji plików generowanych OpenAPI:** po zmianach w `crates/fullmag-api` zawsze uruchamiamy `just docker-dev-codegen <source_root>` (`pnpm --dir apps/control-room generate:api`).
- **Niezmienność `project/source/script.py`:** zapis projektu `.fms` modyfikuje wyłącznie `project/source.py` + archiwum `project/source-history/{sha256}.py`, zachowując `project/source/script.py` nietknięte bajt-po-bajcie.

## Review Focus

1. **Wieloliniowe łańcuchy metod w Pythonie 3.10 (59% plików `examples/`, np. `(fm.Cylinder(...) - fm.Cylinder(...)).translate(...)`):** CPython 3.10 raportuje `f_lineno == call.func.end_lineno`, a nie `call.lineno`; łączenie proweniencji w `crates/fullmag-script-cst` musi dopasowywać oba przypadki oraz dwie komendy w jednej linii (`;`). → *Przypięte do Task 2 i Task 3.*
2. **`**kwargs` unpacking (`size_field(d["kind"], **d["params"])`) i pary aliasów (`dt`/`fix_dt`, `tolA`/`tolT`, `hmax`/`maximum_element_size`):** patcher nigdy nie może dopisać duplikatu wywołującego `TypeError: got multiple values` ani zostawić dwóch sprzecznych aliasów w jednym wywołaniu. → *Przypięte do Task 4.*
3. **Polimorficzne formy `fm.Box(x, y, z)` vs `Box((x, y, z))` vs `Box(size=...)` i wyrażenia jednostkowe `20 * NM` z CRLF (pliki z VS Code na Windows):** chirurgiczny patch musi podmienić tylko czynnik liczbowy bez utraty `* NM`, bez konwersji na `size=`, i bez zamiany `\r\n` na `\n` ani wstawiania BOM. → *Przypięte do Task 4 i Task 6.*
4. **Próba zapisu z kontenera Docker DEV spoza `FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR` lub traversal `../`:** `POST /model/script/save { target: "session_script" }` musi zawsze zawieść bezpiecznie (`403 script_path_read_only_in_container`) bez dotykania RO `/opt/fullmag/source`. → *Przypięte do Task 6.*
5. **Wywołanie `Compute` w stanie `SCENE_AHEAD_UNPATCHED` (gdy mutacja UI dotyczyła wyrażenia `0.89 / MU0` lub pętli `for`):** `prepare_live_accepted` musi zwrócić `409 script_scene_unpatched_conflict` zamiast cicho policzyć stare `S2_applied` albo cicho zignorować pętlę z `script_builder`. → *Przypięte do Task 7.*

## File Structure

- **Create:**
  - `packages/fullmag-py/src/fullmag/_schema_meta.py` — bez-zależnościowy `ParamMeta` (PEP 593 `Annotated`).
  - `packages/fullmag-py/src/fullmag/runtime/dsl_schema.py` — ekstraktor `dsl_schema.v1` łączący `fullmag-py` + 89 `public_docs/site/python-api/**/*.source-map.json` + wygenerowany snapshot `packages/fullmag-py/src/fullmag/runtime/dsl_schema.v1.json`.
  - `packages/fullmag-py/src/fullmag/runtime/provenance.py` — `ProvenanceRecorder` oparty na `ContextVar` + `sys._getframe` (ze `scope` i mapą `id(obj)` dla `def build()`).
  - `crates/fullmag-script-cst/` — nowy crate Rust: `Cargo.toml`, `src/lib.rs`, `src/schema.rs`, `src/analyze.rs`, `src/provenance_join.rs`, `src/option_a.rs`, `src/patch.rs`, `src/anchors.rs`, `src/safe_delete.rs`, `tests/examples_corpus.rs`.
  - `crates/fullmag-api/src/router_v2/handlers/model/script_authoring.rs` — handlery HTTP `/v2/platform/dsl-schema` i `/v2/sessions/current/model/script/{analyze,patch,apply,save}`.
- **Modify:**
  - `Cargo.toml:1-49` — dodać `crates/fullmag-script-cst`, `tree-sitter`, `tree-sitter-python`.
  - `packages/fullmag-py/src/fullmag/live/_hooks.py`, `packages/fullmag-py/src/fullmag/__init__.py`, `packages/fullmag-py/src/fullmag/world.py`, `packages/fullmag-py/src/fullmag/runtime/loader.py`, `packages/fullmag-py/src/fullmag/runtime/helper.py` — podpięcie `ParamMeta`/`Literal`/dziedziczenia docstringów, hooków proweniencji (w tym stage builderów) oraz podkomend `export-dsl-schema` i `export-scene-document --with-provenance`.
  - `packages/fullmag-py/tests/test_public_python_api_documentation.py` — strażnik CI przeciw rozjazdowi `dsl_schema.v1`.
  - `crates/fullmag-api/Cargo.toml`, `src/router_v2/mod.rs:50-87,343-351`, `src/router_v2/middleware/development_admission.rs:441-453`, `src/main.rs:550-627,2972-2982,5648-6006`, `src/openapi_v2.rs`, `src/types.rs:907-990,1496-1583`, `src/script.rs:106-405`, `src/live_accepted_execution.rs:1851-2310`, `src/session_persistence.rs:464-547`, `src/schemas/realtime.rs:9-60`, `src/schemas/status.rs:200-219`, `src/handlers/sessions/status.rs:365-399`, `src/handlers/persistence/projects.rs:2505-2660`.
  - Generated OpenAPI v2 artifacts in `apps/control-room/src/kernel/api/generated/**` (wyłącznie przez `just docker-dev-codegen`).

---

### Task 1: Jedno źródło prawdy `dsl_schema.v1` + strażnik CI

**Files:**
- Create: `packages/fullmag-py/src/fullmag/_schema_meta.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/dsl_schema.py`
- Create: `packages/fullmag-py/src/fullmag/runtime/dsl_schema.v1.json`
- Modify: `packages/fullmag-py/src/fullmag/world.py` *(promocja `SUPPORTED_*` do `Literal`, `@inherit_doc` na 48 metodach delegujących `StudyBuilder`, `ParamMeta` przez `Annotated`)*
- Modify: `packages/fullmag-py/src/fullmag/runtime/helper.py:157-430` *(podkomenda `export-dsl-schema`)*
- Modify: `packages/fullmag-py/tests/test_public_python_api_documentation.py`

**Interfaces:**
- Produces:
  - `_schema_meta.py`: `@dataclass(frozen=True) class ParamMeta(unit: str | None = None, min: float | None = None, max: float | None = None, exclusive_min: bool = False, control: str | None = None, group: str | None = None, alias_of: str | None = None, choices_ref: str | None = None, scene_field: str | None = None)` + `def inherit_doc(source: Callable[..., Any]) -> Callable[[_F], _F]`.
  - `dsl_schema.py`: `def build_dsl_schema_v1(repo_root: Path | None = None) -> dict[str, object]` (zawierający `schema_version: "dsl_schema.v1"`, `commands`, `attributes`, `enums`, `param_groups`, `schema_sha256`).
  - `helper.py`: `export-dsl-schema [--out <path>]`.

- [ ] **Step 1: Napisz test strażnika CI w `test_public_python_api_documentation.py` (failing)**
  - Dodaj testy weryfikujące: (a) `build_dsl_schema_v1()` zgadza się bajt-po-bajcie z `dsl_schema.v1.json`, (b) wszystkie publiczne metody `StudyBuilder`, `StudyStagesBuilder`, `MagnetHandle`, `GeometryMeshHandle` i rdzeniowe `fm.*` mają niepusty `summary`, typy parametrów, jednostki SI (z cross-joinu 89 `.source-map.json` + `ParamMeta`) oraz jawne `choices` dla wszystkich `SUPPORTED_*`, (c) `param_groups` istnieją dla `Box`, `b_ext`, `solver`, `add_relax`, `Demag`.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run (w kontenerze `backend`): `/usr/local/bin/python3 -B -m unittest packages/fullmag-py/tests/test_public_python_api_documentation.py -v`
  - Expected: FAIL (`ModuleNotFoundError: fullmag.runtime.dsl_schema`).

- [ ] **Step 3: Zaimplementuj `_schema_meta.py`, adnotacje/dziedziczenie w `fullmag-py`, `dsl_schema.py` i wygeneruj `dsl_schema.v1.json`**
  - Zpromuj rozproszone zbiory `SUPPORTED_*` i lokalne zbiory w `MagnetHandle.visualization()` do modułowych aliasów `Literal[...]`; dodaj `inherit_doc` na metodach delegujących `StudyBuilder`; zaimplementuj cross-join 89 plików `public_docs/site/python-api/**/*.source-map.json`; dodaj `export-dsl-schema` w `helper.py` i zapisz `dsl_schema.v1.json`.

- [ ] **Step 4: Uruchom strażnik CI i testy API**
  - Run: `/usr/local/bin/python3 -B -m unittest packages/fullmag-py/tests/test_public_python_api_documentation.py -v`
  - Expected: PASS (wszystkie komendy pokryte, 0 rozjazdu snapshotu).

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(fullmag-py): add single-source dsl_schema.v1 extractor and CI drift guard"`

---

### Task 2: Podwójna proweniencja w `packages/fullmag-py` (`sys._getframe` + `scope` + `def build()`)

**Files:**
- Create: `packages/fullmag-py/src/fullmag/runtime/provenance.py`
- Modify: `packages/fullmag-py/src/fullmag/live/_hooks.py:18-81`
- Modify: `packages/fullmag-py/src/fullmag/__init__.py:497-535` *(dodać hooki dla stage builderów `StudyStagesBuilder`, `RelaxStageBuilder`, `RunStageBuilder`, `ObjectRegion`, `ObjectRegionMaterialProxy`, fabryk anten)*
- Modify: `packages/fullmag-py/src/fullmag/world.py:4224-4350` *(migawkowanie `scope = "stage:<id>"` w `_capture_stage`)*
- Modify: `packages/fullmag-py/src/fullmag/runtime/loader.py:407-541` *(opcjonalny parametr `capture_provenance: bool = False`)*
- Modify: `packages/fullmag-py/src/fullmag/runtime/helper.py:251-257,584-607` *(flaga `--with-provenance` dla `export-scene-document`)*
- Test: `packages/fullmag-py/tests/test_script_provenance_trace.py`

**Interfaces:**
- Produces:
  - `provenance.py`: `CallSiteRecord(scope: str, entity_id: str | None, field_path: str, file: str, f_lineno: int, callee_name: str, line_ordinal: int, stack_class: Literal["direct_module", "direct_build", "helper_indirected", "loop_or_comprehension"], user_stack: list[tuple[str, int, str]], evaluated_value: object)`, `ProvenanceRecorder`, `@contextmanager def capture_provenance(source_path: Path) -> Iterator[ProvenanceRecorder]`.
  - `LoadedProblem.provenance_trace: list[CallSiteRecord]` (puste gdy `capture_provenance=False`, nigdy nie serializowane do `ProblemIR`).

- [ ] **Step 1: Napisz testy proweniencji (failing — obejmuje Review Focus #1)**
  - W `test_script_provenance_trace.py` przetestuj: (a) `StudyBuilder` z wieloliniowym łańcuchem `(fm.Cylinder(...) - fm.Cylinder(...)).translate(...)` raportującym dokładne `f_lineno` i `callee_name == "translate"`, (b) dwie instrukcje w jednej linii (`film.Aex = 13e-12 ; film.alpha = 0.01`) rozróżnione przez `line_ordinal`, (c) wieloetapowe `b_ext`/`m` przypisywane do osobnych `scope = "base"` vs `"stage:relax_2"`, (d) pętlę `for ring in (r1, r2): ring.alpha = 0.01` klasyfikowaną jako `loop_or_comprehension`, (e) funkcję pomocniczą `def make_ring():` jako `helper_indirected`, (f) `def build() -> fm.Problem:` przez mapę `id(obj)`, (g) brak narzutu i wpływu na tryb `live` gdy recorder jest wyłączony.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_provenance_trace.py`
  - Expected: FAIL.

- [ ] **Step 3: Zaimplementuj `provenance.py` i podłącz w `_hooks.py`, `world.py`, `loader.py`, `helper.py`**
  - Dodaj `_provenance_recorder: ContextVar[ProvenanceRecorder | None]` w `live/_hooks.py`; rozszerz listę klas hookowanych o stage buildery i region proxies; dodaj tymczasową mapę `id(obj)` w `provenance.py` dla `def build() -> Problem` (czyszczoną w `finally`).

- [ ] **Step 4: Uruchom testy proweniencji i istniejące testy `live`**
  - Run: `pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_provenance_trace.py packages/fullmag-py/tests/test_live_client.py`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(fullmag-py): add lightweight ContextVar call-site provenance trace for scripts"`

---

### Task 3: Nowy crate `crates/fullmag-script-cst` — parser `tree-sitter-python`, analiza statyczna, `# %%`, łączenie proweniencji i klasyfikacja Opcji A

**Files:**
- Modify: `Cargo.toml:1-49`
- Create: `crates/fullmag-script-cst/Cargo.toml`
- Create: `crates/fullmag-script-cst/src/lib.rs`
- Create: `crates/fullmag-script-cst/src/schema.rs`
- Create: `crates/fullmag-script-cst/src/analyze.rs`
- Create: `crates/fullmag-script-cst/src/provenance_join.rs`
- Create: `crates/fullmag-script-cst/src/option_a.rs`
- Test: `crates/fullmag-script-cst/tests/analyze_and_classify.rs`

**Interfaces:**
- Consumes: `dsl_schema.v1` (Task 1), `CallSiteRecord` JSON (Task 2), `fullmag_quantities::quantity_catalog()`.
- Produces (w `crates/fullmag-script-cst/src/lib.rs`):
  - `pub enum EditabilityClass { Literal, UnitScaledLiteral { factor_symbol: String, scale_si: f64 }, SingleConstRef { symbol: String, def_span: ByteRange, usage_count: usize }, ComplexExpr, EnvRead, DictLookup, LoopGenerated, UnpackedKwargs, BranchBound, HelperIndirected, Unmapped }`
  - `pub enum CursorContextKind { Command, Incomplete, Constant, Cell, Document }`
  - `pub struct ScriptEntityBinding { pub scope: String, pub entity_id: Option<String>, pub field_path: String, pub span: ByteRange, pub value_span: ByteRange, pub editability: EditabilityClass, pub evaluated_value: Option<serde_json::Value> }`
  - `pub fn analyze_script(source: &str, cursor_byte: Option<usize>, schema: &DslSchema, runtime_trace: Option<&[RuntimeCallSite]>) -> ScriptAnalysis`

- [ ] **Step 1: Utwórz szkielet crate'a i napisz testy analizatora (failing — obejmuje Review Focus #1)**
  - W `tests/analyze_and_classify.rs` przetestuj: (a) odzyskiwanie po błędach składni na wpół napisanego `study.stages.add_run(duration=2e-9, ` (`CursorContextKind::Incomplete`, rozpoznane `callee == "study.stages.add_run"`), (b) parsowanie komórek `# %%` i stałych z licznikiem użyć (`MS_PY`), (c) łączenie `f_lineno == call.func.end_lineno` dla wieloliniowego `(fm.Cylinder(...) - fm.Cylinder(...)).translate(...)`, (d) rozróżnianie średnika `;` na jednej linii, (e) klasyfikację wszystkich 11 wariantów `EditabilityClass` (`20 * NM` → `UnitScaledLiteral`, `MS_PY` → `SingleConstRef`, `0.89 / MU0` → `ComplexExpr`, `os.environ.get` → `EnvRead`, `**d["params"]` → `UnpackedKwargs`).

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run (w kontenerze `backend`): `cargo test --locked -p fullmag-script-cst` *(po dodaniu `tree-sitter` i `tree-sitter-python` do `Cargo.lock` w kontenerze)*
  - Expected: FAIL (`unimplemented!()`).

- [ ] **Step 3: Zaimplementuj `schema.rs`, `analyze.rs`, `provenance_join.rs`, `option_a.rs`**
  - Użyj `tree_sitter::Parser` + `tree_sitter_python::LANGUAGE`; przejdź CST w jednym przebiegu budując komórki `# %%`, mapę definicji i użyć stałych, kontekst kursora i łączenie z `runtime_trace` po `end_lineno` + `callee_name` + `line_ordinal`.

- [ ] **Step 4: Uruchom testy i potwierdź przejście (oraz czas `<2 ms` dla pliku 1000-liniowego)**
  - Run: `cargo test --locked -p fullmag-script-cst --test analyze_and_classify`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(script-cst): add tree-sitter-python analyzer, end_lineno provenance join, and Option-A classifier"`

---

### Task 4: `crates/fullmag-script-cst` — chirurgiczny silnik `TextEdit`, kotwice wstawiania, 10-powierzchniowe usuwanie i `rebase_check`

**Files:**
- Create: `crates/fullmag-script-cst/src/patch.rs`
- Create: `crates/fullmag-script-cst/src/anchors.rs`
- Create: `crates/fullmag-script-cst/src/safe_delete.rs`
- Modify: `crates/fullmag-script-cst/src/lib.rs`
- Test: `crates/fullmag-script-cst/tests/surgical_patch_and_corpus.rs`

**Interfaces:**
- Consumes: `analyze_script`, `ScriptEntityBinding`, `EditabilityClass` (Task 3), `DomainFragmentProvider` (odpowiadający `helper.py render-domain-fragment` z Planu B).
- Produces:
  - `pub struct TextEdit { pub byte_start: usize, pub byte_end: usize, pub replacement: String }`
  - `pub trait DomainFragmentProvider { fn render_fragment(&self, domain: &str, payload: &serde_json::Value, surface: ScriptSurface, style: &DetectedStyle) -> Result<String, String>; }`
  - `pub fn compute_surgical_patch(source: &str, ops: &[ScenePatchOp], bindings: &[ScriptEntityBinding], mode: PatchMode, edited_ranges: &[ByteRange], fragments: &dyn DomainFragmentProvider) -> SurgicalPatchResult`
  - `pub fn scan_delete_references(source: &str, entity_id: &str, handle_var: Option<&str>, region_ids: &[String]) -> DeleteImpactPreview`

- [ ] **Step 1: Napisz testy jednostkowe i korpusowe (failing — obejmuje Review Focus #2 i #3)**
  - W `tests/surgical_patch_and_corpus.rs` przetestuj:
    - zachowanie `'` vs `"`, `800e3` vs `50_000`, `20 * NM → 25 * NM` w `fm.Box(300*NM, 100*NM, 20*NM)` bez konwersji na `size=`, zachowanie `\r\n` (CRLF) i komentarzy `#`,
    - pary aliasów (`dt`/`fix_dt`, `tolA`/`tolT`, `hmax`/`maximum_element_size`) — edycja istniejącego aliasu, usunięcie sprzecznego przy zmianie trybu,
    - `**kwargs` unpacking — klasyfikacja jako `unpatchable` zamiast wstrzyknięcia duplikatu,
    - wstawianie/usuwanie opcjonalnych kwargs w wywołaniu 1-liniowym i wieloliniowym (wcięcie + końcowy przecinek + zachowanie komentarzy sąsiadów),
    - `.translate()` łańcuchy (owinięcie CSG `(a - b).translate(...)` i zdjęcie przy `(0,0,0)`),
    - wstawianie całych encji przez `DomainFragmentProvider` w kotwicach (`StudyBuilder` przed `build_domain_mesh()`/etapami, `def build():` przed `return fm.Problem(...)`),
    - 10-powierzchniowy `scan_delete_references` (sprzężenia, napędy, monitory, `FrozenSpins`, transporty, anteny, `fdm(per_magnet=...)`, pętle),
    - `rebase_check` zwracające `rebase_safe: true` dla rozłącznych zakresów i `false` przy kolizji lub błędzie składni,
    - regresję na reprezentatywnych plikach z `examples/` (`permalloy_layer_cofeb_rings_relax_300nm.py`, `arch_skyrmion_relax_50nm.py`, `stno_vortex_mtj_workflow.py`, `fem_antenna_sushruth_2020_gsg.py`, `exchange_relax.py`).

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `cargo test --locked -p fullmag-script-cst --test surgical_patch_and_corpus`
  - Expected: FAIL.

- [ ] **Step 3: Zaimplementuj `patch.rs`, `anchors.rs`, `safe_delete.rs`**
  - Zadbaj o walidację nieprzekrywania się i sortowania malejącego `TextEdit` przy nakładaniu na bajty źródła, dzięki czemu wszystkie offsety pozostają dokładne w jednej transakcji.

- [ ] **Step 4: Uruchom testy i potwierdź przejście**
  - Run: `cargo test --locked -p fullmag-script-cst`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(script-cst): implement surgical TextEdit engine, anchors, 10-surface safe delete, and rebase_check"`

---

### Task 5: Stan sesji w `fullmag-api` (bufor 32 rewizji, `S2_applied`, `GET /v2/platform/dsl-schema`, WS `Script`, usunięcie `PUT /model/script`)

**Files:**
- Modify: `crates/fullmag-api/Cargo.toml` *(dodać `fullmag-script-cst`)*
- Modify: `crates/fullmag-api/src/types.rs:907-990,1496-1583`
- Modify: `crates/fullmag-api/src/main.rs:550-627,2972-2982,5890-5975`
- Modify: `crates/fullmag-api/src/router_v2/mod.rs:50-87,343-351`
- Modify: `crates/fullmag-api/src/router_v2/middleware/development_admission.rs:441-453`
- Modify: `crates/fullmag-api/src/schemas/realtime.rs:9-60`
- Modify: `crates/fullmag-api/src/schemas/status.rs:200-219`
- Modify: `crates/fullmag-api/src/router_v2/handlers/sessions/status.rs:365-399`
- Modify: `crates/fullmag-api/src/script.rs:340-405`
- Create: `crates/fullmag-api/src/router_v2/handlers/model/script_authoring.rs`

**Interfaces:**
- Consumes: `fullmag_script_cst::DslSchema`, `fullmag_quantities::quantity_catalog()`.
- Produces:
  - `AppliedScriptSnapshot { source: String, source_sha256: String, scene_revision: u64, bindings: Vec<ScriptEntityBinding>, unpatched_scene_drift: bool }` oraz `scene_history: VecDeque<SceneDocument>` (cap 32) i `script_revision: u64` na `SessionStateResponse`.
  - `GET /v2/platform/dsl-schema` (z `ETag` i dozwolone w `development_admission.rs:445` i `main.rs:2978`).
  - Rozszerzony `ScriptSourceResponse` (`script_revision`, `scene_revision`, `script_binding_id`, `binding_revision`, `source_sha256`, `disk_sha256`, `disk_write_policy`, `unsaved_to_disk`, `disk_drift`, `bindings`; leniwie generuje startowy skrypt dla `origin: "none"`).
  - `RealtimeResourceName::Script`, `RealtimeResourceRevisionMap.script_revision`, `CapabilityMap.script_authoring`, usunięty nieudokumentowany `PUT /model/script`.

- [ ] **Step 1: Napisz testy API w `crates/fullmag-api` (failing)**
  - Testy: `GET /v2/platform/dsl-schema` (zwraca `200`, `ETag`, zawiera pełny kanoniczny katalog `QuantitySpec` i komendy DSL bez aktywnej sesji), `PUT /v2/sessions/current/model/script` zwraca `405 Method Not Allowed`, `GET /v2/sessions/current/model/script` w sesji scratch (`origin: "none"`) zwraca `200` ze startowym skryptem, ring buffer zachowuje dokładnie 32 najnowsze rewizje `SceneDocument`, a zmiana `script_revision` emituje `RealtimeResourceName::Script` bez treści skryptu.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run (w kontenerze `backend`): `RUST_MIN_STACK=16777216 cargo test --locked -p fullmag-api --bin fullmag-api script_authoring_state`
  - Expected: FAIL.

- [ ] **Step 3: Zaimplementuj rozszerzenia stanu sesji, `GET /v2/platform/dsl-schema`, WS `Script` i `GET /model/script`**
  - W `main.rs:5899` dopisz push do `scene_history` (cap 32); usuń `.put(handlers::model::sync_authoring_script)` z `router_v2/mod.rs:346`.

- [ ] **Step 4: Uruchom testy i potwierdź przejście**
  - Run: `RUST_MIN_STACK=16777216 cargo test --locked -p fullmag-api --bin fullmag-api script_authoring_state`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(fullmag-api): add dsl-schema route, 32-rev scene ring buffer, S2_applied state, and WS script invalidation"`

---

### Task 6: Endpointy `POST /v2/sessions/current/model/script/{analyze,patch,apply,save,restore}`, Docker `FULLMAG_SCRIPT_OUTPUT_DIRECTORY`, stat-poll `DISK_CONFLICT` i `.fms`

**Files:**
- Modify: `crates/fullmag-api/src/router_v2/handlers/model/script_authoring.rs`
- Modify: `crates/fullmag-api/src/router_v2/mod.rs:343-355`
- Modify: `crates/fullmag-api/src/script.rs:106-405,761-787`
- Modify: `crates/fullmag-api/src/session_persistence.rs:464-547`
- Modify: `crates/fullmag-api/src/router_v2/handlers/persistence/projects.rs:2505-2660`

**Interfaces:**
- Consumes: `fullmag_script_cst::{analyze_script, compute_surgical_patch, scan_delete_references}` (Task 3, 4), `SessionStateResponse` z Task 5, `helper.py export-scene-document --with-provenance` (Task 2) i `render-domain-fragment` (Plan B Task 7).
- Produces:
  - `POST /v2/sessions/current/model/script/analyze` (`<5 ms` Rust CST, bez `exec()`)
  - `POST /v2/sessions/current/model/script/patch` (`preview | rebase_check`, obsługuje `target_scene_revision` z 32-rev ring buffera albo `proposed_target_scene` / `proposed_target_paths`)
  - `POST /v2/sessions/current/model/script/apply` (R3 `consent: { executed_by_user, script_sha256, script_binding_id, binding_revision }` przypięte do serwerowej tożsamości aktywnego pliku i `binding_revision` + `x-fullmag-session-scope` + Tauri session pin, szybkie `export-scene-document --source-snapshot --with-provenance`, aktualizuje `S3` + `S2_applied` + `script_revision` + WS `Script`)
  - `POST /v2/sessions/current/model/script/save` (R2/R4 bez ścieżki, `expected_disk_sha256` → `409 script_disk_conflict`, Docker DEV `FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR` → `/opt/fullmag/script-output/...` z kontrolą zawierania, kopia w `script-backups/`, atomowy zapis UTF-8 bez BOM z zachowaniem CRLF/LF; 1–2s lekki stat-poll aktywnego `script_path` emitujący WS `Script` `disk_changed`).
  - `POST /v2/sessions/current/model/script/restore` (atomowe serwerowe sparowane Undo/Redo: `{ expected_scene_revision, expected_script_revision, target_scene_revision | scene_document, applied_source, applied_source_sha256, bindings? }`; bez wykonania Pythona przywraca jednocześnie `SceneDocument` (`S3`) i dokładne historyczne bajty `S2_applied`, weryfikuje `sha256` + kontrolę optymistyczną `409` na obu rewizjach + blokadę `409 accepted_execution_input_locked`, podbija rewizje i emituje WS `SceneDocument` + `Script`).
  - `projects.rs`: zapis `S2_applied` do `project/source.py` + `project/source-history/{sha256}.py` z zachowaniem niemutowalności `project/source/script.py`.

- [ ] **Step 1: Napisz testy integracyjne wszystkich 5 tras i bezpieczeństwa (failing — obejmuje Review Focus #3 i #4)**
  - Przetestuj: (a) `/analyze`, `/patch` i `/restore` nie uruchamiają subprocessu Pythona dla edycji in-place / przywracania, a `/analyze` i `/patch` działają podczas `RUN_LOCKED`, (b) `/apply` odrzuca brak/niezgodność `consent.script_sha256` (`400`), niezgodność `consent.script_binding_id` lub `consent.binding_revision` (`400`/`409` — w tym dwa różne pliki o identycznych bajtach lub po re-bindowaniu pliku w tej samej sesji), stary `base_scene_revision` (`409`), aktywny bieg z fizyczną zmianą (`409 accepted_execution_input_locked`), a przy poprawnym wywołaniu zapisuje `S2_applied` i zwraca `bindings`, (c) `/restore` atomowo przywraca `SceneDocument` (`S3`) i bajty `S2_applied` bez `exec()`, podbija `scene_revision` + `script_revision`, emituje WS `SceneDocument` + `Script` oraz zwraca `409` przy niezgodności `expected_scene_revision` lub `expected_script_revision`, (d) `/save` przy zmianie z dysku zwraca `409 script_disk_conflict { actual_disk_sha256, disk_source }`, zachowuje CRLF, tworzy backup w `script-backups/`, a w trybie Docker RO lub przy próbie `../` poza `FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR` zwraca `403 script_path_read_only_in_container`, (e) zapis `.fms` nie narusza `project/source/script.py`.

- [ ] **Step 2: Uruchom testy i potwierdź porażkę**
  - Run: `RUST_MIN_STACK=16777216 cargo test --locked -p fullmag-api --bin fullmag-api script_authoring_routes`
  - Expected: FAIL.

- [ ] **Step 3: Zaimplementuj 5 handlerów, stat-poll, mapowanie Docker RW i integrację `.fms`**
  - Użyj `resolve_session_output_target_for_mapping` (`session_persistence.rs:494-547`) do bezpiecznej translacji `/opt/fullmag/source/<rel>` → `/opt/fullmag/script-output/<rel>`; dla Tauri sprawdź nagłówek/pin sesyjny z `prepare_for_authoring`.

- [ ] **Step 4: Uruchom testy i potwierdź przejście**
  - Run: `RUST_MIN_STACK=16777216 cargo test --locked -p fullmag-api --bin fullmag-api script_authoring_routes`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(fullmag-api): add script analyze, patch, apply, and safe save endpoints with conflict and container guards"`

---

### Task 7: Bezpośrednie wykonanie `S2_applied` w `Compute` (`live_accepted_execution.rs` — Opcja 1A)

**Files:**
- Modify: `crates/fullmag-api/src/live_accepted_execution.rs:1851-2310`
- Modify: `crates/fullmag-api/src/router_v2/handlers/runs.rs` *(przekazanie `applied_script` i opcjonalnego `allow_canonical_scene_fallback: bool`)*
- Test: `crates/fullmag-api/src/live_accepted_execution.rs` *(testy jednostkowe/integracyjne)*

**Interfaces:**
- Consumes: `AppliedScriptSnapshot` na `SessionStateResponse` (Task 5).
- Produces: rozszerzony `prepare_live_accepted(..., applied_script: Option<AppliedScriptSnapshot>, allow_canonical_scene_fallback: bool)` wykonujący bezpośrednio zweryfikowane bajty `S2_applied` (przez `capture_startup_script_scene` / `accepted_source_capture.py`) gdy `IN_SYNC`, oraz zwracający `409 script_scene_unpatched_conflict` gdy `unpatched_scene_drift == true && !allow_canonical_scene_fallback`.

- [ ] **Step 1: Napisz testy bezpośredniego `Compute` na `S2_applied` i blokady `SCENE_AHEAD_UNPATCHED` (failing — obejmuje Review Focus #5)**
  - Test 1: skrypt z pętlą `for` zastosowany przez `Apply` → `Compute` wykonuje bajty `S2_applied` (zweryfikowany `source_hash` w `ProblemIR` i `accepted_provenance` równy `applied.source_sha256`, bez utraty fizyki pętli).
  - Test 2: po chirurgicznym patchu `UI → S2_applied` (`IN_SYNC`) `Compute` wykonuje spatchowane `S2_applied`.
  - Test 3: w stanie `unpatched_scene_drift == true` (`SCENE_AHEAD_UNPATCHED`) `Compute` bez jawnej flagi zwraca `409 script_scene_unpatched_conflict`; z `allow_canonical_scene_fallback: true` używa ścieżki `SceneDocument` z jawną notą w proweniencji.

- [ ] **Step 2: Uruchom test i potwierdź porażkę**
  - Run: `RUST_MIN_STACK=16777216 cargo test --locked -p fullmag-api --bin fullmag-api applied_script_compute`
  - Expected: FAIL.

- [ ] **Step 3: Podepnij `applied_script` w `prepare_live_accepted` i handlerze `Compute`**
  - Zmaterializuj `S2_applied` do prywatnego katalogu tymczasowego z zachowaniem oryginalnego `asset_root`, przekaż do `capture_startup_script_scene` / `export-run-config` i zweryfikuj zgodność `sha256`.

- [ ] **Step 4: Uruchom testy i potwierdź przejście**
  - Run: `RUST_MIN_STACK=16777216 cargo test --locked -p fullmag-api --bin fullmag-api applied_script_compute`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "feat(fullmag-api): execute S2_applied directly during Compute with unpatched-drift guard"`

---

### Task 8: Rejestracja OpenAPI v2, regeneracja klienta TypeScript i bramki Planu C

**Files:**
- Modify: `crates/fullmag-api/src/openapi_v2.rs`
- Modify (generated): `apps/control-room/src/kernel/api/generated/**` *(wyłącznie przez `just docker-dev-codegen`)*

**Interfaces:**
- Produces: aktualna specyfikacja OpenAPI v2 i wygenerowane typy TypeScript dla wszystkich 7 endpointów skryptowych i `RealtimeResourceName::Script` gotowe do konsumpcji w Planie D.

- [ ] **Step 1: Zarejestruj wszystkie nowe ścieżki i DTO w `openapi_v2.rs`**
  - Dodaj `get_dsl_schema`, `analyze_authoring_script`, `patch_authoring_script`, `apply_authoring_script`, `save_authoring_script`, `restore_authoring_script` oraz wszystkie powiązane struktury `#[derive(ToSchema)]` do `#[openapi(paths(...), components(schemas(...)))]`.

- [ ] **Step 2: Wygeneruj OpenAPI i typy frontendu oficjalną receptą**
  - Run: `just docker-dev-codegen <source_root>` (lub w grupie kontenerowej `pnpm --dir apps/control-room generate:api`).
  - Expected: wygenerowane typy w `apps/control-room` zawierają `/v2/platform/dsl-schema` i `/v2/sessions/current/model/script/{analyze,patch,apply,save,restore}`, a `PUT /v2/sessions/current/model/script` nie istnieje.

- [ ] **Step 3: Uruchom pełny zestaw testów Planu C**
  - Run (w grupie Docker DEV worktree):
    ```
    cargo test --locked -p fullmag-script-cst
    cargo test --locked -p fullmag-quantities --lib
    RUST_MIN_STACK=16777216 cargo test --locked -p fullmag-api --bin fullmag-api
    /usr/local/bin/python3 -B -m unittest packages/fullmag-py/tests/test_public_python_api_documentation.py -v
    /usr/local/bin/python3 -B -m pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_script_provenance_trace.py
    ./scripts/ci/contract_guard.sh --strict
    pnpm --dir apps/control-room typecheck
    ```
  - Expected: PASS (0 błędów).

- [ ] **Step 4: Commit**
  - Sprawdź `git diff --cached --name-only`, następnie:
  - `git commit -m "chore(api): export OpenAPI v2 schema and regenerate Control Room script authoring types"`
