# Projekt architektury importera MuMax3 (`.mx3`) do kanonicznego Python DSL Fullmag

- **Data:** 2026-11-29
- **Status dokumentu:** specyfikacja projektowa (w trakcie realizacji w gałęzi/worktree `mx3-importer`)
- **Kontrakt bazowy:** [Kontrakt interpretacji MuMax3 (`.mx3`) w Fullmag](../../specs/mumax3-mx3-interpretation-contract.md)
- **Plan wdrożenia:** [Plan implementacji importera `.mx3`](../plans/2026-11-29-mx3-importer-plan.md)
- **Powiązane kontrakty:** `docs/specs/fullmag-application-architecture-v2.md`, `docs/specs/resource-first-control-room-api-v2.md`, `docs/specs/mask-function-v1.md`, `docs/specs/problem-ir-v0.md`

---

## 1. Uczciwa klasyfikacja statusu wdrożenia

Zgodnie z doktryną uczciwości dokumentacyjnej Fullmag (`.agents/instructions/contracts.md`, sekcja 21), dokument wyraźnie rozdziela trzy poziomy dojrzałości komponentów:

| Warstwa | Status | Zakres i dowód |
|---|---|---|
| Silnik parsowania, interpretacji i emisji w `packages/fullmag-py/src/fullmag/importers/mx3/` oraz CLI `fullmag-mx3` / `helper.py translate-mx3` | **Docelowy zakres bieżącej implementacji** (w `worktrees/mx3-importer`) | Czysty Python 3.10+ (`stdlib` only), bez zależności zewnętrznych, weryfikowalny bezpośrednio na hoście oraz na pełnym korpusie testowym `external_solvers/3`. |
| Endpoint Control Room API v2 `POST /v2/importers/mx3/translate` oraz delegacja z `apps/control-room/src/modules/start/model/mx3Import.ts` | **Planowana / przyszła integracja** (`NOT IMPLEMENTED` w `crates/fullmag-api` i `apps/control-room`) | Niniejszy dokument definiuje docelowy kontrakt HTTP/OpenAPI i ścieżkę wycofania obecnego translatora TS; kod Rust API i frontend TS pozostają w tej iteracji niezmienione. |
| Obniżanie wygenerowanego kodu do `ProblemIR` (`python3 -m fullmag.runtime.helper export-run-config`) | **Wymaga środowiska kontenerowego (`backend`)** (`NOT VERIFIED` na gołym hoście bez `numpy`/`zarr`/`h5py`) | Import modułu `fullmag` na hoście bez zależności kończy się `ModuleNotFoundError: No module named 'numpy'` (`fullmag/model/vector_mask.py`); pełna weryfikacja obniżenia do `ProblemIR` wymaga uruchomienia w kontenerze Docker DEV. |

---

## 2. Intencja, cele i nie-cele

### 2.1 Intencja

Obecny importer `.mx3` w `apps/control-room/src/modules/start/model/mx3Import.ts` działa w przeglądarce w trybie liniowym (regex + prosty ewaluator wyrażeń arytmetycznych) i obsługuje zaledwie **17** podstawowych konstrukcji (`SetGridSize`, `SetCellSize`, `SetPBC`, 4 płaskie prymitywy w `SetGeom`, kilka jednorodnych parametrów materiału, statyczne `B_ext`, 3 tekstury `m`, `Relax`, `Run`, `AutoSave(m, ...)` i `TableAutosave`). Ponadto emituje przestarzałe argumenty `dt="auto", max_error=1e-5` w `study.stages.add_relax(...)` oraz nie zeruje domyślnego `alpha = 0.0` (zostawiając `0.01` z Fullmaga).

Celem projektu jest dostarczenie **kanonicznego, deterministycznego, weryfikowalnego na poziomie AST/interpretera translatora `.mx3` -> `fullmag` Python DSL**, opartego na rzeczywistej gramatyce podzbioru języka Go z `external_solvers/3/script/` oraz kompletnym rejestrze **423 symboli** (**334** `upstream_3_12` + **89** `fork_origin_master`) i **27 typów skryptowych** z `external_solvers/3/engine/` i `data/`.

### 2.2 Cele (Goals)

1. **Zero cichej utraty fizyki:** każda instrukcja i każdy parametr zmieniający model fizyczny muszą zostać albo wiernie przetłumaczone zgodnie z 16 regułami konwersji Fullmag DSL, albo jawnie zaraportowane w `unsupported` (z numerem linii, tekstem źródłowym, symbolem i przyczyną) oraz w komentarzu nagłówkowym wygenerowanego skryptu `.py`.
2. **Pełna obsługa języka skryptowego MuMax3:** leksykalny zasięg zmiennych (`:=` vs `=`, `+=`, `-=`, `++`, `--`), shadowing (np. `for j := 0` nad globalnym `J`), niewrażliwość identyfikatorów i metod na wielkość liter przy zachowaniu czułości słów kluczowych (`for`, `if`, `else`) i dyrektywy `source("...")`, arytmetyka `float64`, `safe_int` vs `int()` z forka, a także rozróżnienie semantyki `Fix()` (domknięcie przez wartość) i żywego przechwytywania w `.Add(mask, expr)`.
3. **Pełna sprawozdawczość 423 symboli i rozdział `harness` vs fizyka:** rozpoznawanie wszystkich 423 symboli z `upstream_3_12` i `fork_origin_master` bez fałszywie nieznanych symboli (`unknown_symbols == []`), przy równoczesnym oddzieleniu asercji/logowania testowego (`Expect`, `ExpectV`, `ExpectB`, `Print`, `Sprint`, `Sprintf`, `Fprintln`, `Now`, `Since`, `Flush` -> status `harness`) od brakujących modeli fizycznych (`unsupported`).
4. **Czystość zależności (`stdlib` Pythona 3.10+):** cały pakiet `fullmag.importers.mx3` używa wyłącznie biblioteki standardowej Pythona i importów względnych, dzięki czemu działa zarówno wewnątrz pełnego środowiska `fullmag` (z `numpy`/`zarr`/`h5py`), jak i w lekkim trybie standalone / pre-flight CLI (`PYTHONPATH=.../importers python3 -m mx3`).
5. **Jedno źródło prawdy:** wspólna ścieżka dla CLI (`fullmag-mx3`), mostka Rust (`python -m fullmag.runtime.helper translate-mx3`) i przyszłego API Control Room (`POST /v2/importers/mx3/translate`).

### 2.3 Nie-cele (Non-goals)

1. **Brak uruchamiania binarnego `mumax3` lub kodu CUDA:** importer jest czystym translatorem statyczno-symbolicznym w Pythonie; nie kompiluje ani nie uruchamia silnika Go/CUDA.
2. **Brak wykonywania arbitralnego kodu na hoście:** dyrektywa `RunShell(...)` nigdy nie uruchamia powłoki systemowej; instrukcja `Fprintln` nigdy nie zapisuje plików na hoście podczas translacji.
3. **Brak automatycznego obniżania nieekwiwalentnych modeli heurystycznych:** rozszerzenia bez odpowiednika w `ProblemIR` (np. Voronoi `ext_makegrains`, dynamiczne okno przesuwne `Shift()`, magnetostrykcja `B1`/`B2`/`exx..ezz`, własne pola `AddFieldTerm`) są jawnie klasyfikowane jako `unsupported`, zamiast aproksymowania innym modelem fizycznym bez wiedzy użytkownika.
4. **Brak pełnego wykonywania pętli zależnych od wyników GPU w czasie rzeczywistym:** instrukcje typu `RunWhile(m.Average()[0] > 0)` czy rozgałęzienia warunkowe zależne od wielkości obliczonych przez solver (`E_total`, `B_demag.Average()`) nie mogą zostać rozstrzygnięte statycznie bez uruchomienia symulacji — muszą trafić do `unsupported` z czytelnym komunikatem.

---

## 3. Rozważone opcje architektoniczne

| Kryterium | Opcja A: Pakiet `stdlib` w `packages/fullmag-py` *(wybrana)* | Opcja B: Rozbudowa `apps/control-room/.../mx3Import.ts` *(odrzucona)* | Opcja C: Nowy crate `crates/fullmag-mx3` w Rust *(odrzucona)* |
|---|---|---|---|
| **Zgodność z hierarchią źródeł Fullmag** | Bezpośrednio obok kanonicznego Python DSL i `helper.py` | Tworzy równoległy generator Pythona w TS poza `packages/fullmag-py` | Wymaga duplikacji szablonów Python DSL i logiki `MaskFunction` w Rust |
| **Współdzielenie CLI + `helper.py` + API v2** | Natychmiastowe (`fullmag-mx3`, `helper.py translate-mx3`, przyszłe API przez `helper.py`) | Brak dostępu dla CLI `fullmag` i skryptów wsadowych bez Node.js | Dobre dla API/CLI, słabsze dla bezpośredniego użycia w ekosystemie `fullmag-py` |
| **Obsługa `source()`, nagłówków OVF i CSV** | Bezpieczna obsługa w Pythonie w granicach katalogu roboczego | Brak dostępu do systemu plików z przeglądarki bez dodatkowych endpointów | Możliwa, ale dubluje parsery OVF/CSV z `fullmag.init.state_io` |
| **Koszt utrzymania i testowania na korpusie 176+12 testów** | Natywne testy `unittest` bez `numpy`, czas wykonania ułamek sekundy | Wymaga uruchamiania Vitest/Node i utrzymywania parsera Go w TS | Złożony cykl kompilacji Cargo przy zmianach konwencji DSL |

**Decyzja:** Wybrano **Opcję A** — samowystarczalny pakiet `packages/fullmag-py/src/fullmag/importers/mx3/` oparty wyłącznie na bibliotece standardowej Pythona 3.10+. Taka konstrukcja eliminuje dryf między emiterem a publicznym Python DSL (`packages/fullmag-py`), pozwala na natychmiastową integrację z `python -m fullmag.runtime.helper translate-mx3` oraz zapewnia prosty, cienki mostek dla przyszłego endpointu Control Room API v2.

---

## 4. Architektura warstwowa pakietu `fullmag.importers.mx3`

### 4.1 Przepływ danych

```mermaid
flowchart TD
  SRC["Plik lub tekst .mx3 (+ opcjonalne source())"] --> LEX["lexer.py: Tokeny + Go ASI"]
  LEX --> PAR["parser.py: AST (Program / Stmt / Expr) + bezpieczne source()"]
  PAR --> INT["interpreter.py + interpreter_{state,ops}.py: Wykonanie leksykalne + TimeExpr + Mx3ModelState"]
  REG["registry.py: 423 symbole + 27 typow"] --> INT
  STD["stdlib.py: funkcje Go math / Bessel / RNG / safe_int / fork_int"] --> INT
  VAL["values.py + time_expr.py + shapes.py: TimeExpr / Mx3Shape / Mx3Config / Mx3Slice / Mx3Quantity"] <--> INT
  INT --> EMI["emitter.py + emitter_{shapes,drives}.py: 16 regul Fullmag DSL + ast.parse() -> Mx3TranslationResult"]
  EMI --> CLI["cli.py / __main__.py: translate | batch | api-coverage"]
  EMI --> HLP["runtime/helper.py translate-mx3 -> JSON"]
  HLP -. "przyszla integracja" .-> API["POST /v2/importers/mx3/translate (crates/fullmag-api)"]
  API -. "delegacja z UI" .-> UI["apps/control-room/src/modules/start/"]
```

### 4.2 Podział odpowiedzialności modułów i inwentarz plików

Wszystkie pliki w `packages/fullmag-py/src/fullmag/importers/mx3/` używają **wyłącznie importów względnych** (`from .ast_nodes import ...`), dzięki czemu pakiet działa zarówno jako `fullmag.importers.mx3` (gdy obecne są zależności `fullmag`), jak i jako moduł najwyższego poziomu `mx3` (`PYTHONPATH=.../src/fullmag/importers python3 -m mx3`) bez wywoływania `fullmag/__init__.py` (który importuje `numpy`). Pakiet nadrzędny `packages/fullmag-py/src/fullmag/importers/__init__.py` zapewnia prawidłowe wykrycie paczki przez `setuptools.packages.find`. Rozmiar każdego pojedynczego pliku źródłowego pozostaje ograniczony i nie przekracza 1000 linii (`.agents/instructions/contracts.md`, sekcja 22).

| Plik (względem `packages/fullmag-py/src/fullmag/`) | Linie | Rola i granica odpowiedzialności |
|---|---:|---|
| `importers/__init__.py` | 1 | Znacznik pakietu dla `setuptools.packages.find` (bez importów zewnętrznych). |
| `importers/mx3/__init__.py` | 68 | Publiczne API (`translate_mx3`, `translate_mx3_file`, re-eksporty parsera, interpretera, emitera i rejestru). |
| `importers/mx3/__main__.py` | 8 | Punkt wejścia `python -m mx3`. |
| `importers/mx3/ast_nodes.py` | 257 | Niezmienne klasy AST (`Stmt`, `Expr`) i wyjątki `Mx3SyntaxError`, `Mx3InterpretError`. |
| `importers/mx3/lexer.py` | 286 | Tokenizator zgodny z Go ASI, komentarzami `//`/`/* */` i literałami `lit.go`. |
| `importers/mx3/parser.py` | 546 | Parser rekurencyjnego zstępowania podzbioru Go i bezpieczne włączanie `source("...")`. |
| `importers/mx3/registry.py` | 910 | Rejestr **423** symboli (**334** `upstream_3_12` + **89** `fork_origin_master`; `exact=131`, `partial=68`, `harness=43`, `unsupported=181`) oraz **27** typów skryptowych. |
| `importers/mx3/stdlib.py` | 849 | Implementacja stdlib MuMax3 w pure-Python (`safe_int`, `fork_int`, Bessel, RNG, `sprint`/`sprintf`, `symbolic_lift`). |
| `importers/mx3/time_expr.py` | 520 | Hierarchia symbolicznego AST czasu `TimeExpr` (`depends_on_t`, `fix`, `to_python_expr`), wydzielona z `values.py`. |
| `importers/mx3/shapes.py` | 270 | Konstruktywne kształty `Mx3Shape` (CSG, transformacje, `.contains()`), wydzielone z `values.py`. |
| `importers/mx3/values.py` | 688 | Pozostałe typy wykonawcze (`Mx3Vector`, `Mx3Config`, rzadki `Mx3Slice`, `Mx3Quantity`, `Mx3Mesh`, `Mx3Callable`, `Mx3InputArray`) + re-eksporty z `.time_expr` i `.shapes`. |
| `importers/mx3/interpreter_state.py` | 467 | Dataclasses stanu i tablic symboli (`Mx3ModelState`, etapy, regiony, diagnostyka), wydzielone z `interpreter.py`. |
| `importers/mx3/interpreter_ops.py` | 939 | Mixin `_InterpreterOpsMixin` dyspozycji funkcji wbudowanych/metod oraz bezpieczne czytniki nagłówków OVF/CSV, wydzielony z `interpreter.py`. |
| `importers/mx3/interpreter.py` | 896 | Główna pętla wykonania `_Interpreter`, `interpret_mx3` (zakresy leksykalne, `Fix()` vs `.Add()`, remeshe) + re-eksporty z `.interpreter_state`. |
| `importers/mx3/emitter_shapes.py` | 646 | Generatory kształtów CSG, tekstur, `ObjectRegion` (`material_transition(kind="sharp")`) i sprzężeń, wydzielone z `emitter.py`. |
| `importers/mx3/emitter_drives.py` | 597 | Generatory napędów polowych (`RegionalFieldDrive`, `MaskAntenna`, `SincPulse`, `PiecewiseLinear`), ABC i STT, wydzielone z `emitter.py`. |
| `importers/mx3/emitter.py` | 660 | Główny generator `emit_fullmag_script`, `Mx3TranslationResult` (16 reguł Fullmag DSL + walidacja `ast.parse`) + re-eksporty pomocników. |
| `importers/mx3/cli.py` | 284 | CLI `translate`, `batch`, `api-coverage` (`fullmag-mx3`). |
| `runtime/helper.py` | 774 | Podkomenda `translate-mx3` z leniwym importem `translate_mx3_file` wewnątrz `main()`. |

Łącznie podpakiet `importers/mx3/` liczy **8891** linii w **17** plikach `.py` (plus **1** linia `importers/__init__.py` = **8892** linii), a każdy moduł mieści się bezpiecznie poniżej limitu 1000 linii.

1. **`ast_nodes.py`**
   - Definiuje niezmienne dataclasses AST z pozycją źródłową (`line: int = 0`, `col: int = 0`):
     - instrukcje (`Stmt`): `Program`, `BlockStmt`, `EmptyStmt`, `AssignStmt` (`=`, `:=`, `+=`, `-=`), `IncDecStmt` (`++`, `--`), `ExprStmt`, `IfStmt`, `ForStmt`, `SourceDirective`;
     - wyrażenia (`Expr`): `Ident`, `IntLit`, `FloatLit`, `StringLit`, `UnaryOp`, `BinaryOp`, `CallExpr`, `MethodCallExpr`, `IndexExpr`.
   - Definiuje wyjątki domenowe: `Mx3SyntaxError(line, col, message)` i `Mx3InterpretError(line, message)`.

2. **`lexer.py`**
   - `Token(kind, text, line, col)` oraz `tokenize(source: str) -> list[Token]`.
   - Wierna implementacja leksykalna języka Go z `go/scanner`:
     - komentarze `// ...` do końca linii oraz blokowe `/* ... */` (niezagnieżdżone);
     - **Go ASI (Automatic Semicolon Insertion)**: automatyczne wstawianie wirtualnego tokenu `;` przy końcu linii lub EOF po tokenach `IDENT`, `INT`, `FLOAT`, `STRING`, `++`, `--`, `)`, `]`, `}`;
     - literały łańcuchowe `"..."` (z rozpoznawaniem `\"` przy skanowaniu, lecz bez rozwijania sekwencji ucieczki w wartości, zgodnie z `script/lit.go:20`) oraz surowe `` `...` ``;
     - literały liczbowe całkowite (dziesiętne, bez cichego przyjmowania hex/octal zgodnie z `strconv.Atoi` w `script/lit.go`) i zmiennoprzecinkowe (`.1`, `0.`, `1e-3`, `1.5E+2`);
     - czułe na wielkość liter słowa kluczowe `for`, `if`, `else` (`kind="KEYWORD"`), podczas gdy `true`, `false`, `pi`, `inf` pozostają zwykłymi identyfikatorami `IDENT` (rozstrzyganymi niewrażliwie na wielkość liter w `World`).

3. **`parser.py`**
   - `parse_mx3(source, *, source_path=None, resolve_source_directives=True, _seen_files=frozenset()) -> Program`.
   - Obsługuje pełny podzbiór gramatyki Go używany w MuMax3: `for init; cond; post { ... }`, `for cond { ... }`, `for { ... }`, `if cond { ... } [else if ... | else { ... }]`, bloki `{ ... }`, puste instrukcje `;;`, operatory o właściwym priorytecie i łączności, indeksowanie `x[i]` oraz wywołania metod `a.B().C()[0]`.
   - Wymusza ograniczenia z `external_solvers/3/script/`: odrzuca unarne `+`, wywołania łańcuchowe typu `f()(x)`, wolnostojące selektory `x.Field` bez `()`, przypisania wielokrotne, `var`/`func`/`return`/`break`/`continue`/`range`/`switch`, oraz operatory `*=`, `/=`, `%=`, `%`, `^`, `**`, bitowe `&`/`|`/`<<`/`>>`.
   - Obsługuje czułą na wielkość liter dyrektywę `source("...")` (wyłącznie pojedynczy literał łańcuchowy) z bezpieczną konteneryzacją ścieżki (szczegóły w sekcji 6).

4. **`registry.py`**
   - Przechowuje kanoniczny słownik `API_REGISTRY: dict[str, SymbolSpec]` obejmujący **wszystkie 423 symbole** (**334** `upstream_3_12` + **89** `fork_origin_master` w 10 kategoriach) oraz `METHOD_REGISTRY: dict[str, list[MethodSpec]]` dla **27 typów** eksponowanych skryptom.
   - Rozróżnia `source` (klucz czuły na wielkość liter) od 422 symboli `World` (kluczowanych przez `name.lower()`).
   - Udostępnia `lookup_symbol(name, *, include_fork=True)`, `list_symbols(*, origin=None, category=None, status=None)`, `lookup_method(type_name, method_name)` oraz klasyfikację mapowania (`exact`, `partial`, `harness`, `unsupported`).

5. **`stdlib.py`**
   - Realizuje wszystkie 65 funkcji i stałych stdlib upstream oraz 2 funkcje forka (`int`, `round`) bez zewnętrznych bibliotek:
     - `safe_int(x)` (wymusza brak części ułamkowej i odrzuca `bool`/`str`) oraz `fork_int(x)` (przyciąganie w zakresie 4 ULP przez `math.nextafter`, następnie obcięcie w stronę zera);
     - czyste implementacje numeryczne w Pythonie funkcji Bessela `j0`, `j1`, `jn`, `y0`, `y1`, `yn`, funkcji `norm` (gęstość standardowego rozkładu normalnego $N(0,1)$: $\frac{1}{\sqrt{2\pi}} e^{-x^2/2}$), `heaviside`, `sinc` (nieznormalizowany $\sin(x)/x$ z `sinc(0) == 1.0`), `sign`, `pow10`, `mod` (`math.fmod`), `remainder` (`math.remainder`), `logb`, `ilogb`, `ldexp`, `erf`, `erfc`, `gamma`, `cbrt`, `trunc`, `isInf`, `isNaN`;
     - generator liczb pseudolosowych `randSeed`, `rand`, `randExp`, `randNorm`, `randInt` (izolowany per uruchomienie w `rng_state`);
     - formatowanie `sprint` i `sprintf` (obsługa specyfikatorów stylu C/Go `%06d`, `%.3f`, `%g`, `%s`, `%v`);
     - `now` i `since` zwracające `Mx3Time` / `Mx3Duration`.
   - `call_stdlib(..., symbolic_lift=...)`: automatycznie podnosi operacje matematyczne do wyrażenia symbolicznego `TimeExpr` lub `SymbolicRuntimeValue`, gdy którykolwiek argument ma `is_symbolic == True`.

6. **`time_expr.py`, `shapes.py` oraz `values.py`**
   - `time_expr.py`: reprezentacja wyrażeń zależnych od czasu `TimeExpr` (`ConstExpr`, `TimeVarExpr`, `VarRefExpr`, `UnaryTimeExpr`, `BinaryTimeExpr`, `CallTimeExpr`) z metodami `.depends_on_t()`, `.fix(resolve_var)` (zamrażającą wszystkie zmienne poza `t`) i `.to_python_expr(t_name="t")` (generującą wyrażenie zgodne z ograniczonym podzbiorem AST `fm.time` / `fm.mask` / `fm.space_time`).
   - `shapes.py`: konstruktywna reprezentacja kształtów `Mx3Shape` (prymitywy, CSG, transformacje, `.contains(x, y, z)`).
   - `values.py`: pozostałe typy wykonawcze MuMax3 (`Mx3Vector`, `Mx3Config`, `Mx3Slice`, `Mx3Quantity` / `SymbolicRuntimeValue`, `Mx3Mesh`, `Mx3Callable`, `Mx3Time`, `Mx3Duration`, `Mx3InputArray`, `Mx3Chunking`, `Mx3Enum`) oraz re-eksporty `TimeExpr` i `Mx3Shape` dla zgodności importów.
   - Ochrona wydajnościowa dla `Mx3Slice`: rzadki słownik `(comp, ix, iy, iz) -> float` z szybkim śledzeniem wzorców analitycznych / limitem pełnej iteracji w dużych siatkach (np. `128x32x1` lub większych).

7. **`interpreter_state.py`, `interpreter_ops.py` oraz `interpreter.py`**
   - `interpreter_state.py`: struktury danych stanu modelu (`Mx3ModelState`, opisy etapów, regionów, napędów i raportowania).
   - `interpreter_ops.py`: `_InterpreterOpsMixin` implementujący dyspozycję funkcji wbudowanych i metod (w tym bezpieczne wczytywanie nagłówków OVF i tablic CSV).
   - `interpreter.py`: `interpret_mx3(program, *, source_path=None, include_fork_symbols=True, max_loop_iterations=100_000, max_statements=500_000) -> Mx3ModelState` oraz re-eksporty publicznych typów stanu. Implementuje stos zakresów leksykalnych (shadowing `for j := 0` nad `J`), inicjalizację niezależną od kolejności (parametry przed siatką, `SetCellSize` przed `SetGridSize`, `SetMesh`, `ext_InitGeomFromOVF`, `Nx..PBCz`, `SetTotalSize`, `SmoothMesh`), rozróżnienie `Fix()` vs `.Add(mask, expr)` i reset `t = 0`, zwracanie `bool` dla `Relax()`/`Minimize()`, śledzenie etapów i remeshów oraz pełne rozliczenie `supported_statements`, `unsupported`, `harness`, `symbols_used`, `unknown_symbols` i `warnings`.

8. **`emitter_shapes.py`, `emitter_drives.py` oraz `emitter.py`**
   - `emitter_shapes.py`: serializacja drzew `Mx3Shape` do `fm.Box`/`Cylinder`/`Ellipsoid`/`Cone`/`PolygonPrism`/CSG, tekstur `fm.texture.*`, regionów `ObjectRegion` (`reg.material_transition(kind="sharp")`) oraz sprzężeń `study.couplings.exchange(...)`.
   - `emitter_drives.py`: serializacja napędów `B_ext` (`RegionalFieldDrive`, `MaskAntenna`, `SincPulse`, `PiecewiseLinear`, `fm.mask`/`fm.time`), wymian etapowych (`add_field_drive` / `remove_field_drive`) i modułów `ZhangLiSTT`/`SlonczewskiSTT`.
   - `emitter.py`: `emit_fullmag_script(state: Mx3ModelState, *, study_name: str = "mx3_import") -> Mx3TranslationResult`. Wymusza **wszystkie 16 zweryfikowanych reguł Fullmag DSL** oraz zawsze weryfikuje wygenerowany skrypt przez `ast.parse(script)` (`ast_valid == True`), budując poprawne składniowo skrypty przygotowawcze z `raise SystemExit("...")` dla plików niekompletnych lub statycznych (`runnable == False`).

9. **`cli.py` oraz `__main__.py`**
   - Punkt wejścia `python -m mx3` oraz skrypt `fullmag-mx3` zdefiniowany w `packages/fullmag-py/pyproject.toml` (`[project.scripts]`).
   - Podkomendy:
     - `translate <file.mx3> [--output <out.py>] [--json] [--study-name NAME] [--strict-upstream]`
     - `batch <dir_or_files...> [--glob "*.mx3"] [--json] [--verify-ast]`
     - `api-coverage [--mumax-root PATH] [--json]`

10. **`packages/fullmag-py/src/fullmag/runtime/helper.py` (`translate-mx3`)**
    - Dodaje podkomendę `translate-mx3 --mx3 <path> [--study-name NAME] [--strict-upstream]` w `build_parser()` i `main()`.
    - Używa **leniwego importu** `from fullmag.importers.mx3 import translate_mx3_file` wewnątrz obsługi komendy `translate-mx3`, aby pozostałe komendy `helper.py` nie ładowały modułu bez potrzeby oraz aby kod `importers.mx3` zachował pełną izolację zależności. Zwraca jednoliniowy JSON `Mx3TranslationResult.to_dict()` na `stdout`.

---

## 5. Przyszły kontrakt Control Room API v2 i wycofanie `mx3Import.ts`

> **Status tej sekcji:** **PLANOWANY / PRZYSZŁY** — w bieżącym zadaniu nie modyfikuje się `crates/fullmag-api` ani `apps/control-room`. Kontrakt poniżej wiąże przyszłą integrację z architekturą v2 (`docs/specs/resource-first-control-room-api-v2.md`).

### 5.1 Projekt endpointu `POST /v2/importers/mx3/translate`

W docelowej architekturze przeglądarka Control Room nie utrzymuje drugiego parsera `.mx3`. Zamiast tego wysyła tekst pliku `.mx3` do cienkiego endpointu tłumaczącego w `crates/fullmag-api`, który deleguje pracę do `python3 -m fullmag.runtime.helper translate-mx3` na pliku tymczasowym (z tą samą kontrolą limitu bajtów co `SCRIPT_IMPORT_MAX_BYTES = 1 MiB` w `crates/fullmag-api/src/schemas/projects.rs`):

- **Metoda i ścieżka:** `POST /v2/importers/mx3/translate`
- **Zgoda na wykonanie Pythona (`consent`):** **NIE jest wymagana**, ponieważ endpoint parsuje wyłącznie tekst `.mx3` w czystym podzbiorze `stdlib` Pythona i **nie wykonuje wygenerowanego Pythona** ani nie tworzy sesji/projektu. (Dopiero późniejsze `POST /v2/persistence/projects/from-script` lub `POST /v2/sessions/previews/from-script` z `origin: "mx3:<file>"` wymaga `consent.executed_by_user: true`).
- **Żądanie (`Mx3TranslateRequest`):**
  ```json
  {
    "file_name": "standardproblem4.mx3",
    "text": "...",
    "study_name": "standardproblem4",
    "strict_upstream": false
  }
  ```
  - Limit rozmiaru `text`: `1 MiB` (`1048576` bajtów UTF-8; przekroczenie zwraca `413 Payload Too Large`).
  - Brak ścieżki dyskowej: w trybie HTTP ewentualne dyrektywy `source("...")` nie mogą sięgać do dysku serwera i zostają jawnie zwrócone w `unsupported` jako nierozwiązany `SourceDirective`.
- **Odpowiedź (`200 OK`, `Mx3TranslateResource`):**
  ```json
  {
    "schema": "fullmag.mx3-translation.v1",
    "file_name": "standardproblem4.mx3",
    "script": "import fullmag as fm\n...",
    "ast_valid": true,
    "runnable": true,
    "blockers": [],
    "supported": ["L7: setgridsize(128, 32, 1)", "..."],
    "unsupported": [
      {
        "line": 13,
        "text": "E_total.get()",
        "symbol": "E_total",
        "reason": "...",
        "status": "unsupported"
      }
    ],
    "harness": ["L23: expectv(\"m\", m.average(), ...)", "..."],
    "symbols_used": ["setgridsize", "setcellsize", "..."],
    "unknown_symbols": [],
    "warnings": [],
    "coverage_summary": {
      "total_statements": 14,
      "supported_count": 11,
      "harness_count": 2,
      "unsupported_count": 1
    }
  }
  ```
- **Kody błędów HTTP:**
  - `400 Bad Request` — pusty `text`, nieprawidłowy UTF-8 lub niedozwolony `file_name` (np. znaki sterujące).
  - `413 Payload Too Large` — `text` przekracza `1 MiB`.
  - `422 Unprocessable Entity` — błąd leksykalny/składniowy `Mx3SyntaxError` lub krytyczny błąd interpretera `Mx3InterpretError` (zwraca `line`, `col`, `message` w kopercie błędu API v2).
  - `503 Service Unavailable` — niedostępny interpreter Pythona / `helper.py` po stronie hosta.

### 5.2 Ścieżka wycofania i delegacji `apps/control-room/src/modules/start/model/mx3Import.ts`

1. **Stan obecny (Faza 0):** `ImportSection.tsx` wywołuje synchronicznie `translateMx3(...)` z `mx3Import.ts`, a `Mx3ImportReport.tsx` renderuje `supported`, `unsupported`, `runnable` i `blockers`, po czym umożliwia zapis lub wysłanie wyniku do `POST /v2/persistence/projects/from-script` (`origin: "mx3:<file>"`).
2. **Faza 1 (migracja API i OpenAPI):**
   - Dodanie trasy `POST /v2/importers/mx3/translate` w `crates/fullmag-api` + regeneracja `openapi.json` i typowanego klienta TypeScript w `apps/control-room/src/kernel/api/` (zgodnie ze skillem `resource-first-api-check`).
   - Dodanie metody `translateMx3ViaApi(...)` w adapterze API modułu `start` (zero bezpośredniego `fetch()` w komponentach React!).
3. **Faza 2 (przełączenie i degradacja fallbacku):**
   - `ImportSection.tsx` w pierwszej kolejności wywołuje backendowe `POST /v2/importers/mx3/translate`, zachowując identyczny widok raportu w `Mx3ImportReport.tsx` (rozszerzony opcjonalnie o osobne podsumowanie asercji `harness` i ostrzeżeń `warnings`).
   - Lokalny `mx3Import.ts` zostaje oznaczony jako `@deprecated` i pełni rolę awaryjnego trybu offline (wyłącznie gdy serwer API jest niedostępny), po wcześniejszym naprawieniu w nim przestarzałego `dt="auto", max_error=1e-5` w `RELAX_ARGUMENTS` oraz jawnego `alpha = 0.0`.
4. **Faza 3 (wycofanie duplikatu):**
   - Po pełnym uzależnieniu Control Room od lokalnego serwera API/desktop hosta, parser w `mx3Import.ts` zostaje usunięty, pozostawiając wyłącznie typy raportu zsynchronizowane z OpenAPI v2.

---

## 6. Bezpieczeństwo i granice piaskowania (Sandboxing)

Importer przetwarza niezaufane skrypty `.mx3` pochodzące od użytkowników lub z zewnętrznych repozytoriów. Obowiązują następujące twarde granice:

1. **Ochrona przed pętlami nieskończonymi i DoS pamięciowym:**
   - Domyślne limity w `interpret_mx3` / `parse_mx3`: `max_loop_iterations = 100_000` (na pętlę), `max_statements = 5_000_000` (pokrywa wielokrotne trójwymiarowe pętle siatki korpusu MuMax3, np. ~4,56 mln instrukcji w `1024×16×16`), oraz współdzielony budżet parsera i dyrektywy `source(...)` (`max_source_bytes = 4 MiB`, `max_includes = 64`, `max_include_depth = 16`, `max_nesting_depth = 64`). Przekroczenie rzuca kontrolowany wyjątek `Mx3InterpretError` lub `Mx3SyntaxError`, bez zawieszania procesu ani `RecursionError`.
   - Rzadka reprezentacja `Mx3Slice` (dopuszczająca nadpisanie istniejących kluczy po osiągnięciu limitu oraz rejestrująca przepełnienie `_sparse_overflow`) chroni przed eksplozją pamięci i cichą utratą danych.
2. **Całkowity zakaz wykonywania poleceń systemowych (`RunShell`):**
   - Symbol `RunShell(command string)` (dodatek forka `MateuszZelent/3`, wymagający flagi `-insecure` w MuMax3) jest zarejestrowany w `API_REGISTRY` ze statusem `unsupported`.
   - Interpreter nigdy nie używa `os.system`, `subprocess` ani `eval`/`exec`; napotkanie `RunShell(...)` zawsze trafia do `unsupported` z powodem bezpieczeństwa i nigdy nie wykonuje polecenia.
3. **Bezpieczne zawieranie ścieżek w `source("...")`:**
   - Dyrektywa `source(...)` akceptuje wyłącznie pojedynczy literał łańcuchowy (zgodnie z `script/call.go:22`).
   - Gdy `source_path is None` (np. wywołanie z tekstu przez API), dyrektywa nie dotyka systemu plików i emituje `SourceDirective` raportowany w `unsupported`.
   - Gdy `source_path` jest znane:
     - ścieżka docelowa musi być względna i regularnym plikiem mieszczącym się w budżecie `max_source_bytes`, rozwiązywanym względem katalogu głównego skryptu za pomocą `Path.resolve()`;
     - weryfikowane jest `resolved_target.is_relative_to(allowed_root)` (gdzie `allowed_root` to katalog nadrzędny głównego pliku `.mx3`), co **twardo blokuje ścieżki absolutne, próby `../` (path traversal) oraz ucieczki przez symlinki** poza katalog wejściowy;
     - zbiór aktywnych przodków `_seen_files: frozenset[Path]` wykrywa cykle włączania (`A -> B -> A`), a współdzielony budżet blokuje nadmierne rozwinięcia diamentowe (`max_includes`), rzucając `Mx3SyntaxError`.
4. **Bezpieczny odczyt plików danych (`ext_InitGeomFromOVF`, `FunctionFromDatafile`, `readArrayFromFile`, `m.LoadFile`, `LoadFile`, `LoadOvfFile`):**
   - Wspólny resolver zasobów akceptuje wyłącznie zwykłe pliki regularne bez ścieżek absolutnych, prefiksów dysków, `..` oraz ucieczek przez symlinki poza `source_path.parent`, z twardym limitem `16 MiB`; naruszenia bezpieczeństwa lub nieosiągalne zasoby w `m.LoadFile` blokują wykonanie (`blockers` + `unsupported`), a poprawne ścieżki względne utrwalają kanoniczną ścieżkę zasobu przy eksporcie; w trybie czysto tekstowym brak `source_path` skutkuje bezpieczną diagnostyką (`partial`), nigdy odczytem arbitralnych plików z systemu.
5. **Izolacja zapisu:**
   - Funkcje wyjściowe (`Save`, `SaveAs`, `Fprintln`, `Snapshot`) nigdy nie tworzą ani nie nadpisują plików podczas translacji.

---

## 7. Gwarancje raportowania błędów i nieobsługiwanej fizyki

1. **Czterostopniowa klasyfikacja symboli i instrukcji:**
   - `exact` (`EXACT` w specyfikacji): pełny odpowiednik semantyczny i jednostkowy w Fullmag DSL (po zastosowaniu wymaganych konwersji jednostek/konwencji).
   - `partial` (`PARTIAL`): tłumaczony z jawnymi ograniczeniami lub parametrami syntetyzowanymi (np. `BlochSkyrmion` bez jawnego promienia w `.mx3`, `ObjectRegion` przy ograniczonej liście kształtów, `Steps(N)` przy znanym `FixDt`, `ZhangLiSTT` bez `Pol == 0`), zawsze z wpisem w `warnings` lub komentarzem w kodzie.
   - `harness` (`HARNESS`): instrukcje testowe i logujące (`Expect`, `ExpectV`, `ExpectB`, `Print`, `Sprint`, `Sprintf`, `Fprintln`, `Now`, `Since`, `Flush`) — rejestrowane w osobnej liście `harness`, bez zaśmiecania `unsupported` informacją o rzekomo utraconej fizyce.
   - `unsupported` (`UNSUPPORTED_IN_FULLMAG`): fizyka, postprocessing lub polecenia bez odpowiednika w Fullmag DSL/runtime — **zawsze** trafiają do `unsupported` oraz komentarza w nagłówku wygenerowanego skryptu `.py`.
2. **Brak nieznanych symboli korpusowych:** wszystkie **423** symbole (`334` + `89`) znajdują się w `API_REGISTRY`, dzięki czemu `unknown_symbols` jest puste dla każdego poprawnego skryptu MuMax3 i natychmiast wykrywa literówki lub niestandardowe rozszerzenia spoza inwentarza.
3. **Gwarancja poprawności składniowej Pythona (`ast_valid == True`):** `emit_fullmag_script` uruchamia `ast.parse(script)` na każdym wyjściu, również wtedy gdy `runnable == False` (np. brak `Msat`, brak `Run`/`Relax`/`Minimize` w testach czysto statycznych, nierozwiązane bloki warunkowe).
4. **Brak fałszywego zielonego światła dla uruchomienia (`runnable` i `blockers`):** jeśli brakuje obowiązkowych elementów uruchomienia w Fullmag (`SetGridSize`/`SetCellSize`, `Msat`, `Aex` gdy wymiana włączona, co najmniej jednego etapu `Relax`/`Minimize`/`Run`/`Steps`), flaga `runnable` przyjmuje wartość `False`, lista `blockers` podaje dokładny powód, a skrypt kończy się bezpiecznym `raise SystemExit(...)` po poprawnym bloku diagnostycznym.
