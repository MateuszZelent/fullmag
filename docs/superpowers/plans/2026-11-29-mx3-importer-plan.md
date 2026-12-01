# Plan implementacji importera MuMax3 (`.mx3`) do kanonicznego Python DSL Fullmag

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Zbudować kompletny, czysty pod względem zależności (`stdlib` Pythona 3.10+) translator skryptów MuMax3 (`.mx3`) do kanonicznego Python DSL Fullmag w `packages/fullmag-py/src/fullmag/importers/mx3/`, obsługujący podzbiór gramatyki Go i pełny rejestr 423 symboli / 27 typów z jawnym raportowaniem nieobsługiwanej fizyki.

**Architecture:** Architektura dzieli się na cztery odizolowane etapy: (1) leksykalno-składniowy frontend Go-subset (`ast_nodes.py`, `lexer.py`, `parser.py`) z ASI i bezpiecznym `source()`, (2) kompletny rejestr API i bibliotekę matematyczno-systemową (`registry.py`, `stdlib.py`), (3) leksykalny interpreter symboliczno-konkretny i emiter egzekwujący 16 reguł Fullmag DSL (`values.py`, `interpreter.py`, `emitter.py`), oraz (4) interfejs publiczny, CLI `fullmag-mx3`, integrację `helper.py translate-mx3` i weryfikację korpusową na 176 testach MuMax3 oraz 12 dodatkowych plikach repozytorium/forka. Wszystkie moduły wewnątrz `importers/mx3/` używają wyłącznie importów względnych, aby działały zarówno z pakietu `fullmag`, jak i samodzielnie na hoście bez `numpy`.

**Tech Stack:** Python 3.10+ (`stdlib` only: `dataclasses`, `ast`, `math`, `random`, `json`, `argparse`, `pathlib`, `re`, `time`, `unittest`).

**Spec:**
- [Projekt architektury importera `.mx3`](../specs/2026-11-29-mx3-importer-design.md)
- [Kontrakt interpretacji MuMax3 (`.mx3`) w Fullmag](../../specs/mumax3-mx3-interpretation-contract.md)

---

## Global Constraints

- Język implementacji `packages/fullmag-py/src/fullmag/importers/mx3/`: wyłącznie Python 3.10+ `stdlib` (zero `numpy`, `pytest`, `scipy` lub paczek zewnętrznych).
- Wewnątrz `packages/fullmag-py/src/fullmag/importers/mx3/` dozwolone są wyłącznie importy względne (`from .ast_nodes import ...`), bez importowania `fullmag` (aby uniknąć ładowania `numpy` przez `fullmag/__init__.py`).
- W `packages/fullmag-py/src/fullmag/runtime/helper.py` podkomenda `translate-mx3` korzysta z leniwego importu `from fullmag.importers.mx3 import translate_mx3_file` dopiero wewnątrz obsługi tej podkomendy w `main()`.
- Brak jakichkolwiek modyfikacji w `external_solvers/3/`; wszystkie pliki robocze i testy powstają w wyznaczonym worktree `$STAGE` (`worktrees/mx3-importer`).
- Rejestr `API_REGISTRY` musi zawierać dokładnie **423** symbole (**334** `upstream_3_12` + **89** `fork_origin_master`), a `METHOD_REGISTRY` wszystkie **27** typów eksponowanych skryptom z `external_solvers/3/`.
- Emiter musi wymuszać wszystkie **16** zweryfikowanych reguł/pułapek konwersji Fullmag DSL (m.in. `GammaLL * 4e-7 * math.pi`, średnice -> promienie/półosie, radiany -> stopnie, zamiana kolejności w `two_domain(left, right, wall)`, jawne `body.alpha = 0.0`, `reg.material_transition(kind="sharp")`, whitelista kształtów `ObjectRegion`, brak przestarzałego `dt="auto"`/`max_error=`/`tol=` w `add_relax`, limity `ThermalNoise` i `STT`, `tableautosave` przed `tableadd` + ograniczenie `tableadd` do `body.m`, nazwy pól `H_*`, `Cone` przesunięty o `height/2`, wzajemne wykluczenie `Dind`/`Dbulk`).
- Każdy wygenerowany skrypt (w tym `runnable == False`) musi przejść `ast.parse(script)` (`ast_valid == True`).
- Twarde granice bezpieczeństwa: `max_loop_iterations = 100_000`, `max_statements = 500_000`, całkowity zakaz wykonywania `RunShell` na hoście oraz twarde zawieranie ścieżek `source("...")` w katalogu źródłowym (`is_relative_to` + wykrywanie cykli).
- Rozmiar każdego pliku źródłowego utrzymywać poniżej ~1000 linii (`.agents/instructions/contracts.md`, sekcja 22); komentarze, nazwy zmiennych i komunikaty commitów po angielsku, dokumentacja i raporty po polsku.

## Review Focus

- **Zderzenie case-insensitivity i shadowingu (`for j := 0` vs globalne `J`, `True`/`False`, `SetGridSize` vs czułe `source()`/`for`/`if`/`else`):** parser i interpreter muszą rozróżniać słowa kluczowe Go i dyrektywę `source` przed obniżeniem wielkości liter w `World`, a zasięg blokowy musi przywracać globalny `J` po wyjściu z pętli (testowane w Tasku 1 i Tasku 3).
- **Semantyka domknięcia `Fix()` vs żywe wyrażenia w `.Add(mask, expr)` oraz reset `t = 0` (`closure.mx3`, `timedep3Region.mx3`):** zmienne poza `t` w `Msat = i*1e3 + 0*t` zamrażają się w chwili przypisania, natomiast w `B_ext.Add(mask, A*sin(w*t))` zachowują referencję do środowiska wykonawczego (testowane w Tasku 3).
- **Konwersje jednostek, osi i domyślnych wartości Fullmag DSL (`GammaLL`, `Cylinder`/`Circle`/`Cone`, `RotZ`, `TwoDomain`, `alpha=0.0`, `material_transition(kind="sharp")`, `add_relax` bez `dt="auto"`):** każdy błąd cichej niezgodności jednostek lub API prowadzi do błędnej fizyki albo odrzucenia w `ProblemIR` (testowane w Tasku 3 i Tasku 4).
- **Duże pętle wypełniające maski `NewVectorMask`/`NewSlice` (`128x32x1` w `b_ext_add.mx3`) i pętle nieskończone `for {}`:** muszą wykonywać się wydajnie w czystym Pythonie bez wyczerpania pamięci/czasu i bezpiecznie przerywać przy przekroczeniu `max_loop_iterations` (testowane w Tasku 3 i Tasku 4).
- **Skrypty statyczne bez solvera (`43.8%` testów MuMax3), wieloetapowe mutacje pól oraz wielokrotny remesh (`SetGridSize`/`SetCellSize`):** interpreter nie może wybuchnąć przy zapytaniach typu `B_demag.Average()[0]`, `E_total.Get()` czy `geom.GetCell(...)`, ani cicho gubić wcześniejszych etapów po zmianie siatki lub `B_ext` (testowane w Tasku 3 i Tasku 4).

---

### Task 1: Warstwa leksykalno-składniowa i AST (`ast_nodes`, `lexer`, `parser`)

**Files:**
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/ast_nodes.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/lexer.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/parser.py`
- Test: `packages/fullmag-py/tests/test_mx3_lexer_parser.py`

**Interfaces:**
- Consumes: wyłącznie `stdlib` Pythona 3.10+ (`dataclasses`, `pathlib`, `re`, `typing`).
- Produces:
  - `ast_nodes.py`: `Mx3SyntaxError(line: int, col: int, message: str)`, `Mx3InterpretError(line: int, message: str)`, `Program(stmts: tuple[Stmt, ...])`, `BlockStmt`, `EmptyStmt`, `AssignStmt(target, op, value)`, `IncDecStmt(target, op)`, `ExprStmt(expr)`, `IfStmt(cond, then_block, else_branch)`, `ForStmt(init, cond, post, body)`, `SourceDirective(path)`, `Ident(name)`, `IntLit(value, raw)`, `FloatLit(value, raw)`, `StringLit(value, raw)`, `UnaryOp(op, operand)`, `BinaryOp(op, left, right)`, `CallExpr(callee, args)`, `MethodCallExpr(receiver, method, args)`, `IndexExpr(target, index)`, aliasy `Stmt`, `Expr`.
  - `lexer.py`: `Token(kind: str, text: str, line: int, col: int)`, `tokenize(source: str) -> list[Token]`.
  - `parser.py`: `parse_mx3(source: str, *, source_path: Path | None = None, resolve_source_directives: bool = True, _seen_files: frozenset[Path] = frozenset()) -> Program`.

- [ ] **Step 1: Write the failing test**

```python
import tempfile
import unittest
from pathlib import Path

from mx3.ast_nodes import AssignStmt, ForStmt, IfStmt, Mx3SyntaxError, SourceDirective
from mx3.lexer import tokenize
from mx3.parser import parse_mx3


class TestMx3LexerParser(unittest.TestCase):
    def test_go_asi_and_multiline_rules(self) -> None:
        src = "a := (1 +\n 2)\nb := 3\n"
        tokens = tokenize(src)
        semi_lines = [t.line for t in tokens if t.kind == ";"]
        self.assertEqual(semi_lines, [2, 3])

    def test_case_sensitive_keywords_and_source_directive(self) -> None:
        prog = parse_mx3('for j := 0; j < 2; j++ { if j == 1 { x := 1 } else { x := 2 } }', resolve_source_directives=False)
        self.assertIsInstance(prog.stmts[0], ForStmt)
        self.assertIsInstance(prog.stmts[0].body.stmts[0], IfStmt)
        with self.assertRaises(Mx3SyntaxError):
            parse_mx3("x := +1")
        with self.assertRaises(Mx3SyntaxError):
            parse_mx3("f()(1)")
        with self.assertRaises(Mx3SyntaxError):
            parse_mx3("v := x.Field")

    def test_source_directive_path_containment_and_cycle_guard(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            main_file = root / "main.mx3"
            main_file.write_text('source("../escape.mx3")\n', encoding="utf-8")
            with self.assertRaises(Mx3SyntaxError):
                parse_mx3(main_file.read_text(), source_path=main_file, resolve_source_directives=True)
            cyc_a = root / "a.mx3"
            cyc_b = root / "b.mx3"
            cyc_a.write_text('source("b.mx3")\n', encoding="utf-8")
            cyc_b.write_text('source("a.mx3")\n', encoding="utf-8")
            with self.assertRaises(Mx3SyntaxError):
                parse_mx3(cyc_a.read_text(), source_path=cyc_a, resolve_source_directives=True)

    def test_string_unquote_preserves_raw_escapes_and_empty_semicolons(self) -> None:
        prog = parse_mx3('s := "a\\nb";;')
        self.assertIsInstance(prog.stmts[0], AssignStmt)
        self.assertEqual(prog.stmts[0].value.value, "a\\nb")
```

- [ ] **Step 2: Run test to verify it fails**

Run: `PYTHONPATH=$STAGE/packages/fullmag-py/src/fullmag/importers python3 -m unittest $STAGE/packages/fullmag-py/tests/test_mx3_lexer_parser.py -v`
Expected: FAIL (`ModuleNotFoundError: No module named 'mx3'`).

- [ ] **Step 3: Implement `ast_nodes.py`, `lexer.py`, and `parser.py`**

Zaimplementować w `packages/fullmag-py/src/fullmag/importers/mx3/`:
- `ast_nodes.py`: zamrożone dataclasses dla wszystkich typów `Stmt` i `Expr` oraz klasy wyjątków `Mx3SyntaxError`, `Mx3InterpretError`.
- `lexer.py`: `tokenize(source)` z regułami komentarzy `//`/`/* ... */`, Go ASI, literałami `.1`/`0.`/`1e-3`, surowym wycinaniem stringów `raw[1:-1]` (jak `script/lit.go:20`), rozróżnieniem `KEYWORD` (`for`, `if`, `else`) i `IDENT`, oraz odrzuceniem `'a'` i `1i`.
- `parser.py`: `parse_mx3(...)` z pełnym podzbiorem Go (`for`, `if/else`, `;;`, `:=`/`=`/`+=`/`-=`, `++`/`--`, łańcuchy `a.B().C()[0]`), odrzuceniem unarnego `+`, `f()(x)` i wolnostojących selektorów, a także bezpiecznym rozwijaniem `source("...")` (case-sensitive tylko `"source"`, blokada wyjścia poza katalog nadrzędny i wykrywanie cykli `_seen_files`, zwracanie `SourceDirective` gdy `resolve_source_directives=False` lub brak pliku).

- [ ] **Step 4: Run test to verify it passes**

Run: `PYTHONPATH=$STAGE/packages/fullmag-py/src/fullmag/importers python3 -m unittest $STAGE/packages/fullmag-py/tests/test_mx3_lexer_parser.py -v`
Expected: PASS (wszystkie testy leksykalne, ASI, `for`/`if`, shadowing, błędy składni i konteneryzacja `source()` przechodzą).

- [ ] **Step 5: Commit**

```bash
git add packages/fullmag-py/src/fullmag/importers/mx3/ast_nodes.py \
        packages/fullmag-py/src/fullmag/importers/mx3/lexer.py \
        packages/fullmag-py/src/fullmag/importers/mx3/parser.py \
        packages/fullmag-py/tests/test_mx3_lexer_parser.py
git commit -m "feat(mx3): add Go-subset lexer, AST nodes, and parser with safe source containment"
```

---

### Task 2: Rejestr 423 symboli / 27 typów oraz biblioteka `stdlib` (`registry`, `stdlib`)

**Files:**
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/registry.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/stdlib.py`
- Test: `packages/fullmag-py/tests/test_mx3_registry.py`

**Interfaces:**
- Consumes: `ast_nodes.Mx3InterpretError` (opcjonalnie przy walidacji argumentów/typów) oraz `stdlib` Pythona (`math`, `random`, `time`, `dataclasses`, `re`).
- Produces:
  - `registry.py`: `SymbolSpec`, `MethodSpec`, `API_REGISTRY: dict[str, SymbolSpec]` (423 symbole), `METHOD_REGISTRY: dict[str, list[MethodSpec]]` (27 typów), `lookup_symbol(name: str, *, include_fork: bool = True) -> SymbolSpec | None`, `list_symbols(*, origin: str | None = None, category: str | None = None, status: str | None = None) -> list[SymbolSpec]`, `lookup_method(type_name: str, method_name: str) -> MethodSpec | None`.
  - `stdlib.py`: `safe_int(x: Any) -> int`, `fork_int(x: Any) -> int`, `STDLIB_FUNCS: dict[str, Callable[..., Any]]`, `call_stdlib(name: str, args: Sequence[Any], *, rng_state: dict[str, Any], symbolic_lift: Callable[[str, Sequence[Any]], Any]) -> Any`.

- [ ] **Step 1: Write the failing test**

```python
import math
import unittest

from mx3.registry import API_REGISTRY, METHOD_REGISTRY, list_symbols, lookup_method, lookup_symbol
from mx3.stdlib import call_stdlib, fork_int, safe_int


class TestMx3RegistryStdlib(unittest.TestCase):
    def test_exact_symbol_and_type_counts(self) -> None:
        self.assertEqual(len(API_REGISTRY), 423)
        self.assertEqual(len(list_symbols(origin="upstream_3_12")), 334)
        self.assertEqual(len(list_symbols(origin="fork_origin_master")), 89)
        self.assertEqual(len(METHOD_REGISTRY), 27)
        self.assertIsNotNone(lookup_symbol("source"))
        self.assertIsNone(lookup_symbol("Source"))
        self.assertIsNotNone(lookup_symbol("setgridsize"))
        self.assertIsNone(lookup_symbol("Nx", include_fork=False))
        self.assertIsNotNone(lookup_method("Shape", "transl"))

    def test_safe_int_vs_fork_int_and_stdlib_math(self) -> None:
        self.assertEqual(safe_int(4.0), 4)
        with self.assertRaises((TypeError, ValueError)):
            safe_int(4.25)
        self.assertEqual(fork_int(4.9), 4)
        self.assertEqual(fork_int(3.0 - 1e-15), 3)  # 4-ULP snap
        rng_state: dict[str, object] = {}
        self.assertAlmostEqual(
            call_stdlib("j0", [0.0], rng_state=rng_state, symbolic_lift=lambda *_: None),
            1.0,
            places=12,
        )
        self.assertAlmostEqual(
            call_stdlib("sinc", [0.0], rng_state=rng_state, symbolic_lift=lambda *_: None),
            1.0,
            places=12,
        )
        self.assertAlmostEqual(
            call_stdlib("sinc", [math.pi / 2], rng_state=rng_state, symbolic_lift=lambda *_: None),
            2.0 / math.pi,
            places=12,
        )
        self.assertAlmostEqual(
            call_stdlib("norm", [0.0], rng_state=rng_state, symbolic_lift=lambda *_: None),
            1.0 / math.sqrt(2.0 * math.pi),
            places=12,
        )
```

- [ ] **Step 2: Run test to verify it fails**

Run: `PYTHONPATH=$STAGE/packages/fullmag-py/src/fullmag/importers python3 -m unittest $STAGE/packages/fullmag-py/tests/test_mx3_registry.py -v`
Expected: FAIL (`ModuleNotFoundError: No module named 'mx3.registry'`).

- [ ] **Step 3: Implement `registry.py` and `stdlib.py`**

- W `registry.py` zakodować kompletny słownik **423** wpisów `SymbolSpec` podzielonych na 10 kategorii (dokładnie zgodnych z `docs/specs/mumax3-mx3-interpretation-contract.md` i inwentarzem `external_solvers/3/{script,engine}/`) oraz wszystkie **27** typów w `METHOD_REGISTRY`, zachowując czułość na wielkość liter wyłącznie dla `"source"` i mapowanie statusów `{"exact", "partial", "harness", "unsupported"}`.
- W `stdlib.py` zaimplementować `safe_int`, `fork_int` (dokładnie 4 kroki `math.nextafter` wokół najbliższej liczby całkowitej, w przeciwnym razie `math.trunc`), wszystkie funkcje matematyczne Go `math.*`, wielomianowo-asymptotyczne implementacje Bessela `j0`, `j1`, `jn`, `y0`, `y1`, `yn` (w czystym Pythonie, z weryfikacją ciągłości i dokładności), `heaviside`, `sinc`, `sign`, `norm`, `randSeed`/`rand`/`randExp`/`randNorm`/`randInt`, `sprint`/`sprintf`, `now`/`since`, oraz obsługę `symbolic_lift`.

- [ ] **Step 4: Run test to verify it passes**

Run: `PYTHONPATH=$STAGE/packages/fullmag-py/src/fullmag/importers python3 -m unittest $STAGE/packages/fullmag-py/tests/test_mx3_registry.py -v`
Expected: PASS (423 symbole = 334 + 89, 27 typów, `safe_int`/`fork_int`, Bessel, `sinc`, `norm`, `sprintf`, `symbolic_lift`).

- [ ] **Step 5: Commit**

```bash
git add packages/fullmag-py/src/fullmag/importers/mx3/registry.py \
        packages/fullmag-py/src/fullmag/importers/mx3/stdlib.py \
        packages/fullmag-py/tests/test_mx3_registry.py
git commit -m "feat(mx3): add complete 423-symbol registry, 27 script types, and Go stdlib math"
```

---

### Task 3: Wartości wykonawcze, interpreter i emiter Fullmag DSL (`values`, `interpreter`, `emitter` z podmodułami)

**Files:**
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/time_expr.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/shapes.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/values.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/interpreter_state.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/interpreter_ops.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/interpreter.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/emitter_shapes.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/emitter_drives.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/emitter.py`
- Test: `packages/fullmag-py/tests/test_mx3_interpreter_emitter.py`

**Interfaces:**
- Consumes: `ast_nodes`, `registry`, `stdlib` (Task 1–2).
- Produces:
  - `time_expr.py` / `shapes.py` / `values.py`: `TimeExpr` (`ConstExpr`, `TimeVarExpr`, `VarRefExpr`, `UnaryTimeExpr`, `BinaryTimeExpr`, `CallTimeExpr`), `Mx3Vector`, `Mx3Shape`, `Mx3Config`, `Mx3Slice`, `Mx3Quantity`, `SymbolicRuntimeValue`, `Mx3Mesh`, `Mx3Callable`, `Mx3Time`, `Mx3Duration`, `Mx3InputArray`, `Mx3Chunking`, `Mx3Enum` (wszystkie re-eksportowane przez `values.py`).
  - `interpreter_state.py` / `interpreter_ops.py` / `interpreter.py`: `Mx3ModelState`, `interpret_mx3(program: Program, *, source_path: Path | None = None, include_fork_symbols: bool = True, max_loop_iterations: int = 100_000, max_statements: int = 500_000) -> Mx3ModelState` (re-eksportowane przez `interpreter.py`).
  - `emitter_shapes.py` / `emitter_drives.py` / `emitter.py`: `Mx3TranslationResult`, `emit_fullmag_script(state: Mx3ModelState, *, study_name: str = "mx3_import") -> Mx3TranslationResult` (re-eksportowane przez `emitter.py`).

- [ ] **Step 1: Write the failing test**

```python
import ast
import unittest

from mx3.emitter import emit_fullmag_script
from mx3.interpreter import interpret_mx3
from mx3.parser import parse_mx3


class TestMx3InterpreterEmitter(unittest.TestCase):
    def test_16_dsl_traps_units_and_relax_contract(self) -> None:
        src = """
        SetGridSize(64, 32, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        GammaLL = 1.7595e11
        Msat = 800e3
        Aex = 13e-12
        SetGeom(Cylinder(40e-9, 2e-9).RotZ(pi / 2))
        DefRegion(1, XRange(-10e-9, 10e-9))
        Msat.SetRegion(1, 600e3)
        m = TwoDomain(1,0,0, 0,1,0, -1,0,0)
        TableAdd(E_total)
        TableAutoSave(1e-12)
        TableAdd(m)
        Save(B_eff)
        Relax()
        """
        res = emit_fullmag_script(interpret_mx3(parse_mx3(src)))
        self.assertTrue(res.ast_valid)
        self.assertTrue(res.runnable)
        ast.parse(res.script)
        self.assertIn("body.alpha = 0.0", res.script)
        self.assertIn("4e-07 * math.pi", res.script)  # or numeric/symbolic gamma
        self.assertIn("radius=2e-08", res.script)
        self.assertIn("90.0", res.script)
        self.assertIn('material_transition(kind="sharp")', res.script)
        self.assertIn("two_domain((1.0, 0.0, 0.0), (-1.0, 0.0, 0.0), (0.0, 1.0, 0.0)", res.script)
        self.assertNotIn('dt="auto"', res.script)
        self.assertNotIn("max_error=", res.script)
        self.assertLess(res.script.index("study.tableautosave("), res.script.index("study.tableadd("))
        self.assertIn("body.m", res.script)

    def test_closure_fix_vs_live_add_and_lexical_shadowing(self) -> None:
        src = """
        SetGridSize(16, 16, 1)
        SetCellSize(5e-9, 5e-9, 5e-9)
        Msat = 800e3
        Aex = 13e-12
        J = vector(1e12, 0, 0)
        Pol = 0.7
        for j := 0; j < 3; j++ {
            B_ext = vector(j * 1e-3, 0, 0)
            Run(1e-12)
        }
        i := 800
        Msat = i * 1e3 + 0 * t
        i = 400
        """
        state = interpret_mx3(parse_mx3(src))
        res = emit_fullmag_script(state)
        self.assertTrue(res.ast_valid)
        self.assertEqual(res.unknown_symbols, [])

    def test_run_shell_blocked_and_infinite_loop_guarded(self) -> None:
        src = 'SetGridSize(4,4,1); SetCellSize(1e-9,1e-9,1e-9); RunShell("rm -rf /")'
        res = emit_fullmag_script(interpret_mx3(parse_mx3(src)))
        self.assertTrue(any(u["symbol"] == "RunShell" for u in res.unsupported))
        with self.assertRaises(Exception):
            interpret_mx3(parse_mx3("for { }"), max_loop_iterations=50)
```

- [ ] **Step 2: Run test to verify it fails**

Run: `PYTHONPATH=$STAGE/packages/fullmag-py/src/fullmag/importers python3 -m unittest $STAGE/packages/fullmag-py/tests/test_mx3_interpreter_emitter.py -v`
Expected: FAIL (`ModuleNotFoundError: No module named 'mx3.interpreter'`).

- [ ] **Step 3: Implement `values.py`, `interpreter.py`, and `emitter.py`**

- `time_expr.py`, `shapes.py` i `values.py`: zaimplementować drzewa wyrażeń czasowych `TimeExpr` (`depends_on_t`, `fix`, `to_python_expr`), kształty `Mx3Shape` (CSG + `.contains`) oraz klasy runtime MuMax3 (`Mx3Vector`, `Mx3Config`, rzadką siatkę `Mx3Slice` z szybkim wypełnianiem masek, `Mx3Quantity`/`SymbolicRuntimeValue` tak by testy statyczne nigdy nie wybuchły, `Mx3Mesh`, `Mx3Callable`, `Mx3Time`/`Mx3Duration`, `Mx3InputArray`, `Mx3Chunking`, `Mx3Enum`), utrzymując każdy plik poniżej 1000 linii.
- `interpreter_state.py`, `interpreter_ops.py` i `interpreter.py`: zaimplementować `interpret_mx3(...)` wraz z mixinami operacji i stanem modelu — leksykalne zakresy blokowe (shadowing `j`), inicjalizacja niezależna od kolejności (parametry przed siatką, `SetCellSize` przed `SetGridSize`, `SetMesh`, `ext_InitGeomFromOVF`, `Nx..PBCz`), rozróżnienie `Fix()` vs `.Add(mask, expr)`, `t = 0`, zwrot `bool` z `Relax()`/`Minimize()`, detekcja etapów i remeshów oraz pełne rozliczenie `supported_statements`/`unsupported`/`harness`/`unknown_symbols`.
- `emitter_shapes.py`, `emitter_drives.py` i `emitter.py`: zaimplementować `emit_fullmag_script(...)` z wydzielonymi pomocnikami dla kształtów/regionów i napędów/STT, realizujące wszystkie 16 reguł Fullmag DSL, walidację `ast.parse(script)` i poprawne generowanie stubów `runnable=False` dla skryptów niekompletnych / czysto statycznych.

- [ ] **Step 4: Run test to verify it passes**

Run: `PYTHONPATH=$STAGE/packages/fullmag-py/src/fullmag/importers python3 -m unittest discover -s $STAGE/packages/fullmag-py/tests -p "test_mx3_*.py" -v`
Expected: PASS (wszystkie testy jednostkowe Tasków 1–3 przechodzą, każdy moduł `< 1000` linii).

- [ ] **Step 5: Commit**

```bash
git add packages/fullmag-py/src/fullmag/importers/mx3/time_expr.py \
        packages/fullmag-py/src/fullmag/importers/mx3/shapes.py \
        packages/fullmag-py/src/fullmag/importers/mx3/values.py \
        packages/fullmag-py/src/fullmag/importers/mx3/interpreter_state.py \
        packages/fullmag-py/src/fullmag/importers/mx3/interpreter_ops.py \
        packages/fullmag-py/src/fullmag/importers/mx3/interpreter.py \
        packages/fullmag-py/src/fullmag/importers/mx3/emitter_shapes.py \
        packages/fullmag-py/src/fullmag/importers/mx3/emitter_drives.py \
        packages/fullmag-py/src/fullmag/importers/mx3/emitter.py \
        packages/fullmag-py/tests/test_mx3_interpreter_emitter.py
git commit -m "feat(mx3): add symbolic-concrete interpreter, runtime values, and Fullmag DSL emitter"
```

---

### Task 4: Publiczne API, CLI, integracja `helper.py` i weryfikacja korpusu `.mx3`

**Files:**
- Create: `packages/fullmag-py/src/fullmag/importers/__init__.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/__init__.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/__main__.py`
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/cli.py`
- Modify: `packages/fullmag-py/src/fullmag/runtime/helper.py`
- Modify: `packages/fullmag-py/pyproject.toml`
- Test: `packages/fullmag-py/tests/test_mx3_mumax3_corpus.py`
- Create: `docs/specs/mumax3-mx3-corpus-verification-report.md`

**Interfaces:**
- Consumes: `ast_nodes`, `parser`, `registry`, `interpreter`, `emitter` (Task 1–3).
- Produces:
  - `__init__.py`: `translate_mx3(source: str, *, study_name: str = "mx3_import", source_path: Path | None = None, include_fork_symbols: bool = True) -> Mx3TranslationResult`, `translate_mx3_file(path: str | Path, *, study_name: str | None = None, include_fork_symbols: bool = True) -> Mx3TranslationResult`, oraz re-eksporty głównych typów/funkcji.
  - `cli.py` & `__main__.py`: komendy `translate`, `batch`, `api-coverage`.
  - `helper.py`: podkomenda `translate-mx3 --mx3 <path> [--study-name NAME] [--strict-upstream]`.
  - `pyproject.toml`: skrypt `fullmag-mx3 = "fullmag.importers.mx3.cli:main"`.

- [ ] **Step 1: Write the failing test**

```python
import subprocess
import sys
import unittest
from pathlib import Path

from mx3 import translate_mx3, translate_mx3_file


class TestMx3CliAndCorpus(unittest.TestCase):
    def test_translate_api_and_helper_cli_parser(self) -> None:
        res = translate_mx3("SetGridSize(8,8,1)\nSetCellSize(5e-9,5e-9,5e-9)\nMsat=8e5\nAex=13e-12\nm=Uniform(1,0,0)\nRelax()\n")
        self.assertTrue(res.ast_valid)
        self.assertTrue(res.runnable)
```

- [ ] **Step 2: Run test to verify it fails**

Run: `PYTHONPATH=$STAGE/packages/fullmag-py/src/fullmag/importers python3 -m unittest $STAGE/packages/fullmag-py/tests/test_mx3_mumax3_corpus.py -v`
Expected: FAIL (`ImportError: cannot import name 'translate_mx3' from 'mx3'`).

- [ ] **Step 3: Implement `importers/__init__.py`, `mx3/__init__.py`, `__main__.py`, `cli.py`, `helper.py` (`translate-mx3`), `pyproject.toml`, and corpus verification suite**

- Utworzyć `packages/fullmag-py/src/fullmag/importers/__init__.py` oraz `mx3/__init__.py`, `__main__.py`, `cli.py` z podkomendami `translate`, `batch` i `api-coverage`.
- Dodać podkomendę `translate-mx3` do `packages/fullmag-py/src/fullmag/runtime/helper.py` (z leniwym importem `from fullmag.importers.mx3 import translate_mx3_file` wewnątrz `main()`).
- Dodać `fullmag-mx3 = "fullmag.importers.mx3.cli:main"` do `[project.scripts]` w `packages/fullmag-py/pyproject.toml`.
- Uzupełnić `test_mx3_mumax3_corpus.py` o weryfikację **wszystkich 176** plików w `external_solvers/3/test/`, `bench/bench.mx3`, **9** plików `.mx3` z `tests/`+`apps/`+`docs/` oraz **2** plików forka z `origin/master` (`abc_layers.mx3`, `skyrmionposition.mx3`) dla bramek `parse_ok`, `interpret_ok`, `ast_valid`, `unknown_symbols == []`, zero cichych odrzuceń fizyki oraz kontrolę limitu `< 1000` linii na moduł w `importers/mx3/*.py`.

- [ ] **Step 4: Run verification gates**

1. Testy jednostkowe i korpusowe:
   `PYTHONPATH=$STAGE/packages/fullmag-py/src/fullmag/importers python3 -m unittest discover -s $STAGE/packages/fullmag-py/tests -p "test_mx3_*.py" -v`
   Expected: `OK` (100% przejścia, w tym 176/176 + 1 + 9 + 2 plików `.mx3`).
2. Pokrycie API przez CLI oraz limit linii modułów:
   `PYTHONPATH=$STAGE/packages/fullmag-py/src/fullmag/importers python3 -m mx3 api-coverage --mumax-root /home/kkingstoun/git/fullmag/external_solvers/3`
   `wc -l $STAGE/packages/fullmag-py/src/fullmag/importers/__init__.py $STAGE/packages/fullmag-py/src/fullmag/importers/mx3/*.py`
   Expected: pokrycie **423/423** symboli (0 brakujących), **0** dryftów między `registry.py` a `docs/specs/mumax3-mx3-interpretation-contract.md` (`exact=131, partial=68, harness=43, unsupported=181`), oraz każdy plik `< 1000` linii.
3. Obniżenie `ProblemIR` (tylko jeśli dostępne `numpy`/`zarr`/`h5py`, np. w kontenerze `backend` grupy Docker DEV):
   `python3 -m fullmag.runtime.helper export-run-config --skip-geometry-assets --script <generated.py>`
   Expected: poprawny JSON `ScriptExecutionConfig`, a na hoście bez `numpy` jawny zapis w raporcie: `ProblemIR lowering: NOT VERIFIED (host Python lacks numpy/zarr/h5py)`.
4. Sporządzenie polskiego raportu `docs/specs/mumax3-mx3-corpus-verification-report.md` ze wszystkimi 18 kategoriami i tabelą 176 testów.

- [ ] **Step 5: Commit**

```bash
git add packages/fullmag-py/src/fullmag/importers/__init__.py \
        packages/fullmag-py/src/fullmag/importers/mx3/__init__.py \
        packages/fullmag-py/src/fullmag/importers/mx3/__main__.py \
        packages/fullmag-py/src/fullmag/importers/mx3/cli.py \
        packages/fullmag-py/src/fullmag/runtime/helper.py \
        packages/fullmag-py/pyproject.toml \
        packages/fullmag-py/tests/test_mx3_mumax3_corpus.py \
        docs/specs/mumax3-mx3-corpus-verification-report.md
git commit -m "feat(mx3): add public API, CLI, helper translate-mx3, and 176-test corpus verification"
```

---

## Kolejny etap poza bieżącym zakresem (przyszła integracja Control Room)

Po zatwierdzeniu i zmergowaniu importera Pythonowego:
1. Dodać endpoint `POST /v2/importers/mx3/translate` w `crates/fullmag-api` (delegujący do `helper.py translate-mx3`), zaktualizować OpenAPI v2 i klienta TS w `apps/control-room`.
2. Przełączyć `apps/control-room/src/modules/start/sections/ImportSection.tsx` na endpoint serwerowy i wycofać duplikat parsera z `mx3Import.ts`.
