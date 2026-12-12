# Kontrakt interpretacji MuMax3 (`.mx3`) w Fullmag

- **Status:** kanoniczna specyfikacja semantyki interpretacji `.mx3` oraz mapowania na `packages/fullmag-py`
- **Data:** 2026-11-29
- **Źródła prawdy (zweryfikowane statycznie):**
  - `external_solvers/3/` (`HEAD` @ `54efa124` = upstream `mumax/3` v3.12; `origin/master` @ `899177ce` = fork `MateuszZelent/3` `v3.12.31-20261107`)
  - `packages/fullmag-py/src/fullmag/` (`world.py`, `units.py`, `shapes.py`, `fields.py`, `antennas.py`, `init/`, `model/`, `runtime/`)
  - `crates/fullmag-runner/src/table_autosave.rs`
- **Powiązane dokumenty:**
  - [Projekt architektury importera `.mx3`](../superpowers/specs/2026-11-29-mx3-importer-design.md)
  - [Plan implementacji importera `.mx3`](../superpowers/plans/2026-11-29-mx3-importer-plan.md)
  - `docs/specs/fullmag-application-architecture-v2.md`, `docs/specs/mask-function-v1.md`, `docs/specs/problem-ir-v0.md`

> [!IMPORTANT]
> **Status weryfikacji obniżenia `ProblemIR`:** wszystkie reguły Python DSL w niniejszym kontrakcie zostały zweryfikowane bezpośrednio wobec źródeł `packages/fullmag-py` i `crates/fullmag-runner`. Natomiast samo uruchomienie `python3 -m fullmag.runtime.helper export-run-config --skip-geometry-assets` wymaga środowiska Pythona z bibliotekami `numpy`, `zarr` i `h5py` (kontener Docker `backend`); na hoście pozbawionym tych paczek obniżanie do `ProblemIR` ma status **NOT VERIFIED**.

---

## 1. Dokładne reguły leksykalne i gramatyczne podzbioru Go (`external_solvers/3/script/`)

Język skryptowy MuMax3 nie jest ogólnym interpreterem Go — w `script/compile.go:50-89` tekst skryptu zostaje owinięty w literał funkcji:

```go
"func(){\n" + src + "\n}"
```

a następnie sparsowany przez standardowy parser Go `go/parser.ParseExpr` i skompilowany za pomocą białej listy węzłów AST (`script/stmt.go`, `script/expr.go`). Z tej konstrukcji wynikają wszystkie reguły i niuanse poniżej.

### 1.1 Tokenizacja, komentarze i Go ASI

1. **Komentarze:** identyczne z Go — komentarze jednoliniowe `// ...` oraz niezagnieżdżone komentarze blokowe `/* ... */`.
2. **Automatyczne wstawianie średników (Go ASI):** parser Go wstawia wirtualny token `;` na końcu linii (lub przed EOF), gdy ostatnim nie-komentarzowym tokenem w linii jest:
   - `IDENT`, `INT`, `FLOAT`, `STRING`,
   - `++`, `--`,
   - `)`, `]`, `}`.
   **Konsekwencja dla wyrażeń wielolinijkowych:** złamanie linii *przed* operatorem binarnym lub nawiasem zamykającym powoduje zakończenie instrukcji i błąd składniowy; wyrażenie wielolinijkowe musi łamać linię **po** operatorze binarnym (`+`, `-`, `*`, `/`, `&&`, `||`), przecinku `,` albo otwarciu `(`, `[`, `{`.
3. **Puste instrukcje:** jawne średniki `;` oraz podwójne średniki `;;` tworzą `EmptyStmt` (akceptowane w dowolnym miejscu na poziomie bloku, przetestowane m.in. w `external_solvers/3/test/for.mx3`).

### 1.2 Literały

| Typ literału | Reguła w `script/lit.go` | Pułapka / Uwaga |
|---|---|---|
| `INT` (`token.INT`) | `strconv.Atoi(n.Value)` -> `int` | Wyłącznie zapis **dziesiętny**! Skaner Go akceptuje zapis szesnastkowy/ósemkowy jako `token.INT`, ale `strconv.Atoi` kończy się paniką `"internal error"`. |
| `FLOAT` (`token.FLOAT`) | `strconv.ParseFloat(n.Value, 64)` -> `float64` | Obsługuje notację naukową i skróconą (`.1`, `0.`, `1e-9`, `800e3`). |
| `STRING` (`token.STRING`) | `"..."` oraz `` `...` `` | **Pułapka (`script/lit.go:20`):** wartości łańcuchowe wycina się przez `n.Value[1 : len(n.Value)-1]` **bez wywołania `strconv.Unquote`**. Sekwencje takie jak `\n` czy `\t` pozostają dosłownymi znakami `\` i `n`. |
| `CHAR` / `IMAG` | `'a'`, `1i` | **Odrzucane** błędem kompilacji `not allowed`. |
| `true`, `false`, `pi`, `inf` | Rejestrowane w `World` (`script/stdlib.go:14-15,73-74`) | Nie są słowami kluczowymi parsera Go -> są **niewrażliwe na wielkość liter** (`True`, `FALSE`, `PI`, `Inf`). |

### 1.3 Zasady czułości na wielkość liter (case-sensitivity)

- **Identyfikatory `World` (`script/world.go:100,111`):** **niewrażliwe na wielkość liter** (`strings.ToLower`). Dotyczy to wszystkich symboli silnika, stałych `true`/`false`/`pi`/`inf`, funkcji stdlib oraz zmiennych użytkownika zadeklarowanych przez `:=` (np. `SetGridSize`, `setgridsize`, `setGridSize`, `Setgridsize` oznaczają ten sam symbol).
- **Selektory metod (`script/selector.go:11,27-35`):** **niewrażliwe na wielkość liter**; dopasowywane spośród wyeksportowanych metod Go (`unicode.IsUpper`) z **wykluczeniem** metod zakończonych przyrostkiem `GoExclusiveMethodSuffix = "Go"` (np. `SetRegionFuncGo`, `AddGo`). Metody oznaczone w komentarzu jako `apigen-hidden` w `doc/apigen.go` nadal są wywoływalne w skryptach.
- **Słowa kluczowe Go (`for`, `if`, `else`):** **czułe na wielkość liter** (muszą być pisane małymi literami).
- **Dyrektywa kompilatora `source("...")` (`script/call.go:22`, `script/source.go`):** **czuła na wielkość liter** (`fname == "source"` sprawdzane przed wyszukaniem w `World`; `Source(...)` nie działa). Przyjmuje **wyłącznie jeden literał łańcuchowy** (nie przyjmuje zmiennych ani wyrażeń), wczytuje wskazany plik w czasie kompilacji i wstawia go bezpośrednio do bieżącego zakresu.
- **Argumenty łańcuchowe funkcji silnika:** czułe na wielkość liter tam, gdzie parser Go nie dokonuje konwersji (np. `"round"`/`"flat"`/`"infinite"` w `Line`, `"linear"`/`"nearest"`/`"step"` w `FunctionFromDatafile`, `"+x"`/`"-x"` w `ext_GeomEdge`, `"jpg"`/`"png"`/`"gif"` w `SnapshotFormat`).

### 1.4 Operatory, wyrażenia i konstrukcje zakazane

- **Operatory arytmetyczne binarne (`+`, `-`, `*`, `/`):** w `script/binaryexpr.go` **obie strony konwertowane są do `float64` i wynik ma zawsze typ `float64`** (nawet `1 + 1` daje `float64(2.0)`, a `1 / 2 == 0.5`). Brak konkatenacji stringów przez `+` (do tego służą `sprint`/`sprintf`).
- **Operatory porównania (`<`, `>`, `<=`, `>=`, `==`, `!=`):** konwertują argumenty do `float64` -> `bool` w `upstream_3_12`. Fork `origin/master` (`script/binaryexpr.go:74-99`) rozszerza `==` i `!=` o porównywanie par `string`.
- **Operatory logiczne (`&&`, `||`):** krótkie spięcie (short-circuiting) na typie `bool`.
- **Operatory unarne (`script/unaryexpr.go`):** wyłącznie `-` (`float64`) i `!` (`bool`). **Unarny `+` (np. `+1.0`) jest odrzucany.**
- **Indeksowanie (`x[i]`, `script/index.go`):** działa wyłącznie jako rvalue na tablicach/slice'ach Go (np. `v := vector(1,2,3); v[0]` lub `Crop(...).Average()[0]`); indeks `i` konwertowany przez `safe_int`. Brak przypisań indeksowanych `v[0] = 1`.
- **Wywołania i selektory (`script/call.go`, `script/expr.go`):**
  - `*ast.SelectorExpr` jest legalny **wyłącznie** jako wywołanie metody `obj.Method(...)`. Samodzielny odczyt pola `x.Field` lub pobranie metody `f := obj.Method` kończą się błędem kompilacji.
  - Wywoływany obiekt w `CallExpr` może być jedynie `Ident` albo `SelectorExpr` — **wywołania łańcuchowe `f()(x)` są zabronione** (stąd `allregions := ext_AllRegionShapes(); s := allregions(1)` w dwóch krokach, zob. `ext_AllRegionShapes.mx3`).
  - **Wywołania wariadyczne (`Print`, `Fprintln`, `TablePrint`, `Sprint`, `Sprintf`):** `compileCallExpr` (`script/call.go:35-46`) pomija zarówno sprawdzanie liczby argumentów, jak i `typeConv` na wszystkich argumentach.
- **Konstrukcje zabronione:** `*=`, `/=`, `%=`, `%` (użyj `mod`/`remainder`), `^`/`**` (użyj `pow`), operatory bitowe `&`, `|`, `^`, `&^`, `<<`, `>>`, adresowanie `&x`, dereferencja `*x`, definicje funkcji `func`, domknięcia anonimowe, `var`/`const`/`type`, `return`, `break`, `continue`, `goto`, `switch`, `for ... range`, wielokrotne przypisania `a, b := 1, 2`, literały złożone i wycinki `a[i:j]`.

### 1.5 Instrukcje, przypisania, zakres leksykalny i shadowing

- **Dozwolone instrukcje (`script/stmt.go`):** `EmptyStmt`, `AssignStmt`, `IncDecStmt`, `ExprStmt`, `IfStmt`, `ForStmt`, `BlockStmt`.
- **Przypisania (`script/assignstmt.go`):** wyłącznie `=`, `:=`, `+=`, `-=` z pojedynczym identyfikatorem po lewej stronie.
  - `:=` tworzy nowy `reflectLvalue` w bieżącym zakresie leksykalnym; zabrania redefinicji w tym samym zakresie, natomiast **pozwala przysłaniać (shadowing) zmienne z zakresów zewnętrznych i `World`**. W 9 plikach korpusu testowego pętla `for j := 0; ...` przysłania globalny parametr `J` (gęstość prądu); po wyjściu z pętli `J` pozostaje nietknięty.
  - Fork `origin/master` dodaje hook `AllowScriptDefineShadow()` pozwalający `:=` przysłaniać zmienne zgodności AmuMax (`Nx`, `Ny`, `Nz`, `dx`, `dy`, `dz`, `Tx`, `Ty`, `Tz`, `PBCx`, `PBCy`, `PBCz`), oraz mechanizm `AddMetadata` rejestrujący przypisania najwyższego poziomu w Zarr.
  - `+=` i `-=` konwertują obie strony do `float64`, wykonują działanie i rzutują wynik z powrotem na `inputType(lhs)`.
- **Inkrementacja/dekrementacja (`x++`, `x--`, `script/incdecstmt.go`):** działa wyłącznie jako instrukcja (nie wyrażenie), na typach `int` i `float64`; panikuje wewnątrz domknięć (`Fix()`).
- **Instrukcje warunkowe (`script/if.go`) i pętle (`script/for.go`):**
  - `if cond { ... } [else if ... | else { ... }]` — otwiera zakres leksykalny; **uwaga (`script/if.go:24-36`):** ewentualna instrukcja inicjująca `if x := 1; x > 0` jest cicho ignorowana przez kompilator MuMax3!
  - `for [init]; [cond]; [post] { ... }` — obsługuje klasyczną pętlę 3-klauzulową, pętlę typu `while` (`for i < 10 { ... }`) oraz pętlę nieskończoną `for { ... }`; zakres obejmuje `init`, `cond`, `post` i ciało pętli.

### 1.6 System typów, konwersje niejawne i ewaluacja odroczona (`t`, `Fix()`, `.Add`)

1. **`safe_int` vs `int()` (`script/typeconv.go`, `script/stdlib.go`):** niejawna konwersja `float64 -> int` w MuMax3 wywołuje `safe_int(x)`, które **panikuje w czasie wykonania**, jeśli `float64(int(x)) != x` (brak cichego obcinania). Fork `origin/master` dodaje jawną funkcję wbudowaną `int(x)` przyciągającą liczby oddalone o co najwyżej 4 kroki `math.Nextafter` (ULP) od liczby całkowitej, a w pozostałych przypadkach obcinającą w stronę zera (oraz `round(x)`).
2. **`ScalarIf` vs błąd `VectorIf` (`script/typeconv.go:42`):** `*ScalarValue` (np. `E_total`, `dt`, `maxTorque`) niejawnie konwertuje się do `float64` przez `.Get()`. Natomiast gałąź `VectorIf` ma w upstreamie błąd sprawdzający `outT == float64_t` zamiast `vector_t`, dlatego `*VectorValue` (`ext_bubblepos`, `ext_corepos`) wymaga jawnego `.Get()` albo `.Average()`.
3. **`InputType()` LValue:** lewe strony przypisania mogą przyjmować inny typ niż ten, do którego ewaluują (np. `m` ma `Type=*magnetization`, ale `InputType=Config`; `Msat` przyjmuje `script.ScalarFunction`; `B_ext` przyjmuje `script.VectorFunction`).
4. **Zmienna czasowa `t` i mechanizm `Fix()`:**
   - `t` jest jedyną zmienną rejestrowaną przez `DeclTVar` (`engine/run.go:38`). Podczas wywołania `Fix()` zmienna `t` pozostaje żywym odwołaniem do czasu symulacji (`TVar.Fix()` zwraca `t`), natomiast wszystkie inne zmienne (`reflectLvalue`, `reflectROnly`) zostają zamrożone do stałej `NewConst` z ich wartością z chwili wywołania `Fix()`.
   - **`B_ext = vector(...)`, `Msat = ...`, `.SetRegion(r, expr)`:** jeśli `engine.IsConst(expr)` (brak `t` w AST), wyrażenie obliczane jest raz do tabeli LUT; jeśli zawiera `t`, silnik wywołuje **`f.Fix()`** (semantyka domknięcia przez wartość sprawdzana w `closure.mx3`: późniejsze `i = 400` nie zmienia `Msat = i*1e3 + 0*t`!).
   - **`B_ext.Add(mask, expr)` / `ScalarExcitation.Add(mask, expr)` (`engine/excitation.go:81-96`):** jeśli `expr` zależy od `t`, MuMax3 **NIE wywołuje `f.Fix()`** — zmienne skryptowe poza `t` pozostają żywymi referencjami w Go. Podobnie `RunWhile(cond)` i `TableAddVar(expr, ...)` nie wywołują `Fix()`.
   - **Reset `t = 0`:** dopuszczalny w MuMax3 (np. `bubbleshiftpos.mx3`, `functionfromfile.mx3`); emiter Fullmag musi uwzględnić przesunięcie osi czasu między etapami lub zasygnalizować zmianę punktu odniesienia `time_origin`.

---

## 2. 16 zweryfikowanych reguł konwersji i pułapek Fullmag DSL vs MuMax3

Każda implementacja emitera (`emitter.py`) i ręczna migracja skryptów musi bezwzględnie stosować poniższe 16 reguł zweryfikowanych w `packages/fullmag-py/src/fullmag/` i `crates/fullmag-runner/`:

| # | Pułapka / Różnica | Semantyka MuMax3 | Wymagana konwersja w Fullmag Python DSL |
|---:|---|---|---|
| **1** | **Jednostka współczynnika żyromagnetycznego (`gamma`)** | `GammaLL = 1.7595e11` w `rad/(s·T)` | Fullmag `DEFAULT_GAMMA = 2.211e5` jest w **`m/(A·s)`** ($\gamma_{\text{Fullmag}} = \mu_0 \gamma_{\text{LL}}$). Zawsze przeliczać: `study.solver(..., gamma=GammaLL * 4e-7 * math.pi)`. |
| **2** | **Średnice zamiast promieni/półosi w prymitywach** | `Circle(d)`, `Cylinder(d, h)`, `Ellipse(dx, dy)`, `Ellipsoid(dx, dy, dz)` biorą **średnice / pełne osie** | Fullmag `Cylinder(radius, height)`, `Sphere(radius)`, `Ellipsoid(rx, ry, rz)`, `Ellipse(rx, ry, height)` biorą **promienie / półosie** — **zawsze dzielić przez `2.0`**. Wszystkie prymitywy są wyśrodkowane w `(0, 0, 0)` w metrach (SI). |
| **3** | **Jednostki kątów obrotu (`RotX/Y/Z`)** | `shape.RotX/Y/Z(theta)`, `Config.RotZ(theta)` biorą **radiany** | `shape.rotate(axis=..., angle_deg=math.degrees(theta))` bierze **stopnie**! (`PresetTexture.rotate_x/y/z` bierze radiany, a `.rotate_x_deg/y_deg/z_deg` — stopnie). |
| **4** | **Kolejność argumentów `TwoDomain`** | `TwoDomain(mx1, my1, mz1, mxwall, mywall, mzwall, mx2, my2, mz2)` ma **ścianę w środku** | `fm.texture.two_domain(left, right, wall, normal_axis="x", ...)` ma **prawą domenę jako 2. argument, a ścianę jako 3.** — zamienić kolejność `wall` i `right`! |
| **5** | **Skyrmiony bez jawnego promienia i szerokości** | `BlochSkyrmion(charge, pol)` i `NeelSkyrmion(charge, pol)` używają wewnętrznej skali `w = 8*dx` | `fm.texture.bloch_skyrmion(radius, wall_width, chirality=..., core_polarity=..., plane="xy")` i `neel_skyrmion(...)` **wymagają** dodatnich `radius` i `wall_width`. Uwaga na znak: `mz = -core_polarity * cos(theta)` z $\theta(0)=\pi, \theta(\infty)=0 \Rightarrow m_z(0) = +\text{core\_polarity}$. |
| **6** | **Domyślne tłumienie `alpha` i domyślne `m`** | Domyślne `alpha = 0.0` (brak tłumienia); brak `m` inicjuje `RandomMag()` (seed 0) | Fullmag `MagnetHandle.alpha` ma domyślną wartość **`0.01`** (`world.py`)! Gdy `.mx3` pomija `alpha`, **obowiązkowo emitować `body.alpha = 0.0`**. Gdy `.mx3` pomija `m`, emitować jawne `body.m = fm.texture.random(seed=0)`. |
| **7** | **Automatyczne wygładzanie granicy `ObjectRegion`** | `DefRegion` tworzy ostrą granicę komórkową | Przypisanie `reg.material.Ms = ...` lub `reg.material.Aex = ...` w Fullmag (`model/structure.py:496, 716-719`) **automatycznie dodaje 3-komórkowe przejście** (`mesh_relative`). Dla zgodności z MuMax3 zawsze wywoływać **`reg.material_transition(kind="sharp")`**. |
| **8** | **Biała lista kształtów w `ObjectRegion`** | `DefRegion(id, shape)` przyjmuje dowolny predykat `Shape` | `_region_shape_to_ir` (`model/structure.py:771-821`) akceptuje **wyłącznie**: `Box`, `Cylinder`, `Sphere` (lub sferyczny `Ellipsoid`), `Translate`, `Union`, `Difference`, `Intersection`. `Ellipse`, niesferyczny `Ellipsoid`, `Cone`, `Torus`, `PolygonPrism`, `Xor`, `Transform`, `SlicePlane`, `Array3D` są odrzucane — stąd `XRange`/`YRange`/`ZRange`/`Layer`/`Layers`/`Cell` realizować przez `Box` + `Translate`. |
| **9** | **`study.b_ext(...)` wyłącznie statyczne i jednorodne** | `B_ext` może być funkcją `(x, y, z, t)` lub mieć warstwy `B_ext.Add(mask, f)` | `study.b_ext(...)` przyjmuje tylko stały wektor kartezjański `(bx, by, bz)` lub sferyczny `(B, theta=deg, phi=deg)` w Teslach. Pola zmienne w czasie/przestrzeni wymagają **`MaskAntenna`** (`study.add_simpleantenna.arbitrary_mask(...)` + `fm.mask`/`fm.time`/`fm.space_time`/`study.new_vector_mask()`) lub **`RegionalFieldDrive`**, a zmiany między etapami — `study.stages.add_field_drive` / `update_field_drive` / `remove_field_drive`. Uwaga na `sinc`: w MuMax3 `sinc(x) = sin(x)/x`, a w `fm.SincPulse` argument jest znormalizowany (`sin(pi*2*cutoff_hz*(t-t0)) / (...)`), więc `sinc(2*pi*fcut*(t-t0))` == `SincPulse(cutoff_hz=fcut, t0=t0)`. |
| **10** | **Ścisłe wymagania `study.stages.add_relax(...)`** | `Relax()` bez argumentów (lub z `RelaxTorqueThreshold`) | Usunięty parametr `tol=` rzuca `ValueError` (użyć `tolT=` [T] lub `tolA=` [A/m]). Przestarzałe `dt="auto"` i `max_error=` powodują `DeprecationWarning` — dla domyślnego `algorithm="llg_overdamped"` podać jawny `dt=<float>` albo komplet adaptacyjny (`max_err=min(MaxErr, 1e-7)` przy `RelaxTorqueThreshold <= 0`, `dt_min=1e-15`, `dt_max=min(MaxDt, 0.5*dt_stab_rk23, 1e-11)` dla stabilności wymiany RK23). |
| **11** | **Zakresy `ThermalNoise`** | `Temp = 0` wyłącza szum; `ThermSeed(0)` resetuje ziarno | `study.thermal_noise(temperature, seed=None)` wymaga **`temperature > 0`** oraz **`seed > 0` albo `None`**. Nie emitować `thermal_noise(0)`, a `ThermSeed(0)` mapować na `seed=None`. |
| **12** | **Ograniczenia `ZhangLiSTT` i `SlonczewskiSTT`** | `Pol` może wynosić `0`; `J` może zależeć od `t` | Oba moduły wymagają **`0 < degree <= 1`** (`degree=0` rzuca `ValueError`). `SlonczewskiSTT` wymaga `lambda_asymmetry >= 1.0`. Tylko kanoniczny cienkowarstwowy `SlonczewskiSTT` wspiera `time_expression`; `ZhangLiSTT` nie ma parametru `time_expression` (wymaga `operator_version="zl_mumax3_central_v1", lande_g=2.0` w trybie kanonicznym). |
| **13** | **Kolejność i ograniczenie `tableadd(...)`** | `TableAdd` i `TableAutoSave` w dowolnej kolejności; dowolny `Quantity` | Po pierwsze: `study.tableautosave(...)` **MUSI** być wywołane przed `study.tableadd(...)`. Po drugie (`crates/fullmag-runner/src/table_autosave.rs:414-447`): `tableadd` obsługuje w runtime **wyłącznie `object.m` oraz `object.m.{x,y,z}`**! Skalary globalne (`e_ex`, `e_demag`, `e_ext`, `e_drive`, `e_ani`, `e_dmi`, `e_rotated_dmi`, `e_total`, `max_dm_dt`, `max_h_eff`, `max_h_demag`, `max_torque`, `max_torque_T`) muszą trafić do `quantities=[...]` w `study.tableautosave(...)`. |
| **14** | **Nazwy pól w `study.save(...)` (`H_*`, nie `B_*`)** | `B_eff`, `B_demag`, `B_exch`, `B_ext`, `B_anis`, `Edens_*` | `_KNOWN_FIELDS` (`model/outputs.py`) używa **`H_eff`, `H_demag`, `H_ex`, `H_ext`, `H_ani`, `H_dmi`, `H_dmi_bulk`, `H_ani_cubic`, `H_oe`, `H_therm`, `B_drive`, `eden_*`** (jednostki A/m dla `H_*`). Ponadto w `world.py` drugie `StudyBuilder.save()` nadpisuje pierwsze (rejestruje okresowy zapis pola) — do jednorazowego zapisu stanu używać `study.stages.add_save_state(...)`. |
| **15** | **Translacja stożka `Cone(diam, height)`** | Podstawa w `z = 0`, wierzchołek w `z = height` (`engine/shape.go`) | Fullmag `fm.Cone(radius_bottom, radius_top, height)` jest wyśrodkowany w `z ∈ [-height/2, +height/2]` — należy dodać `.translate((0.0, 0.0, height / 2.0))` (a przy `height < 0` zamienić promienie podstawy i wierzchołka). |
| **16** | **Wzajemne wykluczenie `Dind`/`Dbulk` oraz `Aex == 0`** | `Dind` i `Dbulk` wzajemnie się wykluczają (`engine/exchange.go:64-66`); `Aex = 0` wyłącza wymianę | Emiter weryfikuje wykluczenie `Dind` i `Dbulk` oraz tłumaczy `Aex == 0` na **`study.disable_exchange()`** (ponieważ `body.Aex` wymaga wartości `> 0`). Ponadto brak `stages.add_run_while(...)` (tryb capture zwija `study.run_while`). |

### 2.1 Zmiany magnetyzacji i tłumienia między etapami

Po zakończeniu etapu jawne `m = Uniform(...)` lub `m.Set(Uniform(...))` ustawia
magnetyzację całego obiektu przed kolejnym etapem fizycznym. Emiter powtarza
`body.m = fm.texture.uniform(...)` także przy identycznym kierunku. Wtedy
`magnetization_assignments` w IR kolejnego etapu zawiera reset. Sama zmiana
`alpha` zachowuje magnetyzację. Dla jednorodnego tłumienia emiter porównuje
skończoną, nieujemną wartość `alpha` z ostatnio wyemitowaną i zapisuje
`body.alpha` również przy powrocie do wartości początkowej.

W `external_solvers/3/test/anisenergy.mx3` oba etapy trwają po 1 ns. Pierwszy
ma `alpha = 1`, a drugi zaczyna od ponownego ustawienia `Uniform(1, 0, 0.1)`
i ma `alpha = 0`. Sprawdzenie tego protokołu w IR nie weryfikuje zachowania energii.

Reset wymaga niezerowego kierunku o skończonych składowych, bez transformacji,
nakładek ani tekstur regionalnych. Importer zgłasza w diagnostyce zmiany
częściowe (`m.SetRegion`, `m.SetInShape`) oraz próbę zapisu `Save(m)`
lub `SaveAs(m, ...)` między resetem a kolejnym etapem fizycznym.
Takiego zapisu nie emituje, ponieważ obejmowałby stan sprzed resetu.

---

## 3. Wszystkie 27 typów skryptowych i metody eksportowane

W MuMax3 (`script/selector.go`) wywołanie `obj.Method(...)` rozpoznaje **każdą** metodę wyeksportowaną w Go (wielka pierwsza litera), niewrażliwie na wielkość liter, z wyjątkiem metod o nazwie zakończonej na `"Go"`. Poniższa tabela obejmuje komplet **27** typów (`24` upstream `v3.12` + `3` dodane w forku `MateuszZelent/3`), wraz z metodami ukrytymi w generatorze HTML (`apigen-hidden`) oraz metodami wykluczonymi (`*Go`).

| # | Typ Go (pakiet) | Pochodzenie | Rola w skrypcie `.mx3` | Metody dostępne w skrypcie (z dokładnością do wielkości liter) | Metody wykluczone (`*Go`) / uwagi |
|---:|---|---|---|---|---|
| 1 | `Shape` (`engine`) | `upstream_3_12` | Predykat przestrzenny `func(x,y,z float64) bool` dla `SetGeom`, `DefRegion`, `Masked`, `m.SetInShape` | `.Add(b)`, `.Intersect(b)`, `.Inverse()`, `.Repeat(px,py,pz)`, `.RotX(rad)`, `.RotY(rad)`, `.RotZ(rad)`, `.Scale(sx,sy,sz)`, `.Sub(b)`, `.Transl(dx,dy,dz)`, `.Xor(b)` | Brak metod `*Go`. Kąty w radianach. |
| 2 | `Config` (`engine`) | `upstream_3_12` | Generator tekstury `m(x,y,z) -> Vector` | `.Add(weight, other)`, `.RotZ(rad)`, `.Scale(sx,sy,sz)`, `.Transl(dx,dy,dz)` | Brak metod `*Go`. |
| 3 | `Vector` (`data`) | `upstream_3_12` | Wektor 3-składowy `[3]float64` (indeksowalny `v[0..2]`) | `.Add(b)`, `.Cross(b)`, `.Div(a)`, `.Dot(b)`, `.Len()`, `.MAdd(s, b)`, `.Mul(a)`, `.Sub(b)`, `.X()`, `.Y()`, `.Z()` | Brak przypisania `v[0] = ...`. |
| 4 | `Slice` (`data`) | `upstream_3_12` | Tablica 4D `float32` CPU/GPU (`NewSlice`, maski, `LoadFile`, `HostCopy`) | `.CPUAccess()`, `.Comp(i)`, `.DevPtr(c)`, `.Disable()`, `.Free()`, `.GPUAccess()`, `.Get(c,x,y,z)`, `.Host()`, `.HostCopy()`, `.Index(x,y,z)`, `.IsNil()`, `.Len()`, `.MemType()`, `.Scalars()`, `.Set(c,x,y,z,v)`, `.SetScalar(x,y,z,v)`, `.SetVector(x,y,z,v)`, `.Size()`, `.Tensors()`, `.Vectors()`, `apigen-hidden`: `.NComp()`, `.String()` | `.Size()` zwraca `[3]int`. |
| 5 | `Mesh` (`data`) | `upstream_3_12` | Deskryptor siatki FDM (`.Mesh()`) | `.CellSize()`, `.NCell()`, `.PBC()`, `.PBC_code()`, `.SetPBC(nx,ny,nz)`, `.Size()`, `.WorldSize()`, `apigen-hidden`: `.String()` | Brak metod `*Go`. |
| 6 | `Quantity` (`engine`) | `upstream_3_12` | Wspólny interfejs wielkości wyjściowych i operatorów pól | `.EvalTo(dst)`, `apigen-hidden`: `.NComp()` | Przyjmowany przez `Save*`, `AutoSave*`, `Snapshot*`, `TableAdd`, `Crop*`, `Add`/`Mul`/itp. |
| 7 | `magnetization` (`engine`) | `upstream_3_12` | Typ zmiennej `m` (`InputType=Config`) | `.Average()`, `.Buffer()`, `.Comp(c)`, `.EvalTo(dst)`, `.GetCell(x,y,z)`, `.LoadFile(f)`, `.Quantity()`, `.Region(r)`, `.Set(c)`, `.SetArray(s)`, `.SetCell(x,y,z,v)`, `.SetInShape(s,c)`, `.SetRegion(r,c)`, `apigen-hidden`: `.Eval()`, `.InputType()`, `.Mesh()`, `.NComp()`, `.Name()`, `.SetValue(v)`, `.Slice()`, `.String()`, `.Type()`, `.Unit()` | `.SetRegion(r, c)` pozwala zróżnicować teksturę w regionie. |
| 8 | `RegionwiseScalar` (`engine`) | `upstream_3_12` | Parametry skalarne per region (`Msat`, `Aex`, `alpha`, `Ku1`, `Dind` itd.) | `.Average()`, `.EvalTo(dst)`, `.GetRegion(r)`, `.IsUniform()`, `.MSlice()`, `.Region(r) -> *sOneReg`, `.Set(v)`, `.SetRegion(r, f)`, `apigen-hidden`: `.Eval()`, `.InputType()`, `.Mesh()`, `.NComp()`, `.Name()`, `.SetValue(v)`, `.Slice()`, `.Type()`, `.Unit()` | **Wykluczone `*Go`:** `.SetRegionFuncGo`, `.SetRegionValueGo`. `.SetRegion` wywołuje `f.Fix()`. |
| 9 | `RegionwiseVector` (`engine`) | `upstream_3_12` | Parametry wektorowe per region (`anisU`, `anisC1`, `anisC2`) | `.Average()`, `.Comp(c)`, `.EvalTo(dst)`, `.GetRegion(r)`, `.IsUniform()`, `.MSlice()`, `.Region(r) -> *vOneReg`, `.SetRegion(r, f)`, `.SetRegionFn(r, fn)`, `apigen-hidden`: `.Eval()`, `.InputType()`, `.Mesh()`, `.NComp()`, `.Name()`, `.SetValue(v)`, `.Slice()`, `.Type()`, `.Unit()` | `.SetRegion` wywołuje `f.Fix()`. |
| 10 | `Excitation` (`engine`) | `upstream_3_12` | Wektorowe wymuszenia (`B_ext`, `J`, `FixedLayer`, fork `J_oersted`) | `.Add(mask, f)`, `.AddTo(dst)`, `.Average()`, `.Comp(c)`, `.EvalTo(dst)`, `.IsUniform()`, `.MSlice()`, `.Region(r) -> *vOneReg`, `.RemoveExtraTerms()`, `.Set(v)`, `.SetRegion(r, f)`, `.SetRegionFn(r, fn)`, **fork `origin/master`:** `.Revision() -> uint64`, `apigen-hidden`: `.Eval()`, `.InputType()`, `.Mesh()`, `.NComp()`, `.Name()`, `.SetValue(v)`, `.Slice()`, `.Type()`, `.Unit()` | **Wykluczone `*Go`:** `.AddGo`. Krytyczne: `.Add` **nie** wywołuje `f.Fix()`! |
| 11 | `ScalarExcitation` (`engine`) | `upstream_3_12` | Skalarne wymuszenia (`exx..eyz`, fork `I_oersted`, `SpongeAlpha`) | `.Add(mask, f)`, `.AddTo(dst)`, `.Average()`, `.Comp(c)`, `.EvalTo(dst)`, `.IsUniform()`, `.MSlice()`, `.Region(r) -> *vOneReg`, `.RemoveExtraTerms()`, `.Set(v)`, `.SetRegion(r, f)`, `.SetRegionFn(r, fn)`, `apigen-hidden`: `.Eval()`, `.InputType()`, `.Mesh()`, `.NComp()`, `.Name()`, `.SetValue(v)`, `.Slice()`, `.Type()`, `.Unit()` | **Wykluczone `*Go`:** `.AddGo`. Uwaga na defekt upstream: `.Region(r)` zwraca `*vOneReg`. |
| 12 | `ScalarField` (`engine`) | `upstream_3_12` | Skalarne pola wyjściowe (`Edens_*`, `MFM`, `spinAngle`, `ext_phi`...) | `.Average()`, `.EvalTo(dst)`, `.Region(r)`, `apigen-hidden`: `.NComp()`, `.Name()`, `.Unit()` | Zwracany także przez `.Comp(c)`. |
| 13 | `VectorField` (`engine`) | `upstream_3_12` | Wektorowe pola wyjściowe (`B_eff`, `B_demag`, `B_exch`, `B_anis`, `F_mel`, `torque`...) | `.Average()`, `.Comp(c)`, `.EvalTo(dst)`, `.HostCopy()`, `.Region(r)`, `apigen-hidden`: `.Mesh()`, `.NComp()`, `.Name()`, `.Unit()` | Brak metod `*Go`. |
| 14 | `ScalarValue` (`engine`) | `upstream_3_12` | Globalne wielkości skalarne (`E_*`, `dt`, `maxTorque`, `ext_topologicalcharge`...) | `.Average()`, `.EvalTo(dst)`, `.Get()`, `apigen-hidden`: `.NComp()`, `.Name()`, `.Unit()` | Implementuje `script.ScalarIf` (niejawnie konwertuje się do `float64`). |
| 15 | `VectorValue` (`engine`) | `upstream_3_12` | Globalne wielkości wektorowe (`ext_bubblepos`, `ext_corepos`, fork `ext_skyrmionpos`) | `.Average()`, `.EvalTo(dst)`, `.Get()`, `apigen-hidden`: `.NComp()`, `.Name()`, `.Unit()` | **Błąd upstream `typeconv.go:42`:** wymaga jawnego `.Get()`/`.Average()`. |
| 16 | `Regions` (`engine`) | `upstream_3_12` | Typ `regions` (indeks regionu w komórce) | `.Average()`, `.EvalTo(dst)`, `.GetCell(x,y,z)`, `.Gpu()`, `.HostArray()`, `.HostList()`, `.LoadFile(f)`, `.SetCell(x,y,z,r)`, `apigen-hidden`: `.Mesh()`, `.NComp()`, `.Name()`, `.Slice()`, `.Unit()` | `.SetCell` może modyfikować pojedyncze komórki. |
| 17 | `geom` (`engine`) | `upstream_3_12` | Typ `geom` (współczynnik wypełnienia komórki `0..1`) | `.Average()`, `.EvalTo(dst)`, `.GetCell(x,y,z)`, `.Gpu()`, `apigen-hidden`: `.Mesh()`, `.NComp()`, `.Name()`, `.Slice()`, `.Unit()` | Tylko do odczytu (`DeclROnly`). |
| 18 | `cropped` (`engine`) | `upstream_3_12` | Wynik `Crop`, `CropX/Y/Z`, `CropLayer`, `CropRegion` | `.Average() -> []float64`, `.EvalTo(dst)`, `apigen-hidden`: `.Mesh()`, `.NComp()`, `.Name()`, `.Slice()`, `.Unit()` | `.Average()` zwraca indeksowalny slice `[]float64`. |
| 19 | `sOneReg` (`engine`) | `upstream_3_12` | Wynik `RegionwiseScalar.Region(r)` | `.Average() -> float64`, `.EvalTo(dst)`, `apigen-hidden`: `.Mesh()`, `.NComp()`, `.Name()`, `.Slice()`, `.Unit()` | Brak metod `*Go`. |
| 20 | `vOneReg` (`engine`) | `upstream_3_12` | Wynik `magnetization/RegionwiseVector/Excitation.Region(r)` | `.Average() -> Vector`, `.EvalTo(dst)`, `apigen-hidden`: `.Mesh()`, `.NComp()`, `.Name()`, `.Slice()`, `.Unit()` | Brak metod `*Go`. |
| 21 | `thermField` (`engine`) | `upstream_3_12` | Typ `B_therm` (pole termiczne) | `.AddTo(dst)`, `.EvalTo(dst)`, `apigen-hidden`: `.Mesh()`, `.NComp()`, `.Name()`, `.Slice()`, `.Unit()` | Tylko do odczytu. |
| 22 | `mAddition` (`engine`) | `upstream_3_12` | Wynik `Madd(a, b, fac1, fac2)` | `.EvalTo(dst)`, `apigen-hidden`: `.NComp()` | Składnik wyrażeń `Quantity`. |
| 23 | `InputArray` (`engine`) | `fork_origin_master` | Wynik `readArrayFromFile` / `readArrayFromString` | `.Get(index int) float64`, `.Len() int` | Dodatek forka `MateuszZelent/3`. |
| 24 | `Chunking` (`engine`) | `fork_origin_master` | Wynik `Chunk(x, y, z, components)` | *(brak metod eksportowanych)* | Przekazywany do `SaveAsChunk`/`AutoSaveAsChunk`. |
| 25 | `StorageFormatType` (`engine`) | `fork_origin_master` | Typ wyliczeniowy `OVF` / `ZARR` / `HDF5` | *(brak metod eksportowanych)* | Wartość docelowa `StorageFormat`. |
| 26 | `Time` (`time`) | `upstream_3_12` | Wynik `now()` (biblioteka standardowa Go) | `.Sub(u time.Time) time.Duration`, `.String()`, `.Unix()`, `.UnixNano()` (oraz inne metody eksportowane bez `*Go`) | Wykorzystywany w benchmarkach i `wallclocktime.mx3`. |
| 27 | `Duration` (`time`) | `upstream_3_12` | Wynik `since(t)` lub `Time.Sub(u)` | `.Seconds()`, `.Milliseconds()`, `.Microseconds()`, `.Nanoseconds()`, `.Minutes()`, `.Hours()`, `.String()` | Np. `Since(t0).Seconds()`. |

---

## 4. Katalog wszystkich 423 symboli MuMax3 (`334` upstream + `89` fork)

Wszystkie 423 symbole pochodzą bezpośrednio z analizy AST `external_solvers/3/{script,engine}/*.go` (`HEAD` @ `54efa124` oraz `origin/master` @ `899177ce`).

### Legenda statusów mapowania

| Status w kontrakcie | Klucz w `registry.py` | Znaczenie |
|---|---|---|
| `EXACT` | `exact` | Pełny odpowiednik semantyczny w `fullmag` Python DSL lub dokładna ewaluacja stałych/matematyki w czasie interpretacji (po zastosowaniu reguł konwersji z sekcji 2). |
| `PARTIAL` | `partial` | Mapowany przy jawnych założeniach, ograniczeniach podzbioru (np. biała lista kształtów `ObjectRegion`, zgodność AmuMax `Nx..PBCz`, wzajemne wykluczenie `Dind`/`Dbulk`) lub syntezie parametrów (np. `BlochSkyrmion` z jawnym `radius`/`wall_width`). |
| `HARNESS` | `harness` | Narzędzie testowo-diagnostyczne, inspekcja w czasie interpretacji (`eval_only`) oraz stałe/selektory formatu wyjścia (`Expect*`, `Print`, `Fprintln`, `sprint*`, `now`/`since`, `Flush`, `geom`, `regions`, `OutputFormat`/`StorageFormat`, `step`/`dt`, `FIXEDLAYER_*`). Rejestrowane bez sygnalizowania utraty fizyki. |
| `UNSUPPORTED_IN_FULLMAG` | `unsupported` | Brak odpowiednika w `fullmag` DSL / `ProblemIR` lub w bieżącym emiterze `.mx3` (np. Voronoi, okno przesuwne `Shift`, `RunShell`, pola własne `AddFieldTerm`, `RunWhile`). Trafia zawsze do `unsupported`. |

### Zestawienie liczbowe kategorii (`334 + 89 = 423`)

| # | Kategoria | `upstream_3_12` | `fork_origin_master` | Razem | `EXACT` | `PARTIAL` | `HARNESS` | `UNSUPPORTED` |
|---:|---|---:|---:|---:|---:|---:|---:|---:|
| 4.1 | `mesh_grid_pbc_geometry_shapes_regions` | 36 | 25 | **61** | 26 | 16 | 6 | 13 |
| 4.2 | `material_parameters` | 36 | 2 | **38** | 12 | 17 | 2 | 7 |
| 4.3 | `magnetization_initial_textures_loadfile` | 16 | 3 | **19** | 12 | 3 | 0 | 4 |
| 4.4 | `fields_excitations_masks_time_dependence` | 14 | 10 | **24** | 5 | 3 | 2 | 14 |
| 4.5 | `energy_fields_torques_custom_terms` | 37 | 1 | **38** | 0 | 20 | 0 | 18 |
| 4.6 | `solvers_integrators_stages` | 23 | 3 | **26** | 10 | 3 | 5 | 8 |
| 4.7 | `outputs_tables_snapshots_postprocessing` | 52 | 29 | **81** | 1 | 4 | 16 | 60 |
| 4.8 | `extensions_ext` | 48 | 13 | **61** | 1 | 2 | 2 | 56 |
| 4.9 | `math_stdlib_constants` | 65 | 2 | **67** | 63 | 0 | 4 | 0 |
| 4.10 | `testing_utility` | 7 | 1 | **8** | 1 | 0 | 6 | 1 |
| | **Suma całkowita** | **334** | **89** | **423** | **131** | **68** | **43** | **181** |

---

### 4.1 Siatka, PBC, geometria, kształty i regiony (`mesh_grid_pbc_geometry_shapes_regions`: 36 upstream + 25 fork = 61)

| Symbol | Pochodzenie | Kind | Sygnatura / Jednostka / Domyślna | Status | Odpowiednik Fullmag Python DSL (lub klasyfikacja luki) | Uwagi / Pułapki |
|---|---|---|---|---|---|---|
| `Cell` | `upstream_3_12` | `function` | `(ix int, iy int, iz int) Shape` | `EXACT` | `fm.Box((dx, dy, dz)).translate(Index2Coord(ix, iy, iz))` | Obsługiwane także wewnątrz `ObjectRegion`. Wymaga ustalonego `SetCellSize`/`SetGridSize`. |
| `CellIndices` | `upstream_3_12` | `function` | `() *data.Slice` | `HARNESS` | Ewaluowane w czasie interpretacji jako `Mx3Slice` 3-komponentowy `(ix, iy, iz)` | Przydatne do budowy masek w pętlach; nie ma odpowiednika wyjściowego w runtime Fullmag. |
| `Circle` | `upstream_3_12` | `function` | `(diam float64) Shape` | `EXACT` | `fm.Cylinder(radius=diam / 2.0, height=Lz)` | **Pułapka #2:** średnica -> promień; 2D rozciągnięte na pełną wysokość `Lz` siatki. |
| `Cone` | `upstream_3_12` | `function` | `(diam float64, height float64) Shape` | `PARTIAL` | `fm.Cone(radius_bottom=diam / 2.0, radius_top=0.0, height=abs(height)).translate((0.0, 0.0, height / 2.0))` | **Pułapka #15:** podstawa w `z=0`; **pułapka #8:** niedozwolone jako kształt `ObjectRegion`. |
| `Cuboid` | `upstream_3_12` | `function` | `(sidex float64, sidey float64, sidez float64) Shape` | `EXACT` | `fm.Box(size=(sidex, sidey, sidez))` | Wyśrodkowany w `(0, 0, 0)` w metrach. |
| `Cylinder` | `upstream_3_12` | `function` | `(diam float64, height float64) Shape` | `EXACT` | `fm.Cylinder(radius=diam / 2.0, height=height)` | **Pułapka #2:** `diam / 2.0`. Dozwolony w `ObjectRegion`. |
| `DefRegion` | `upstream_3_12` | `function` | `(id int, s Shape)` | `PARTIAL` | `reg = body.add_region(f"region_{id}", shape); reg.material_transition(kind="sharp")` | **Pułapki #7 i #8:** wymagane `material_transition(kind="sharp")`; kształt ograniczony do `Box`, `Cylinder`, `Sphere`, `Translate`, `Union`, `Difference`, `Intersection`. |
| `DefRegionCell` | `upstream_3_12` | `function` | `(id int, x int, y int, z int)` | `PARTIAL` | Unia `fm.Box((dx, dy, dz)).translate(coord)` w `body.add_region(...)` | Wykonalne dla małych zbiorów komórek; dla tysięcy komórek raportować limit wydajności. |
| `EdgeSmooth` | `upstream_3_12` | `variable` | `int`, def=`0` | `PARTIAL` | `study.boundary_correction("none" if v == 0 else "volume" if v <= 2 else "full")` | Przybliżone mapowanie `edgeSmooth^3` próbek na model `T0`/`T1` Fullmaga. |
| `Ellipse` | `upstream_3_12` | `function` | `(diamx float64, diamy float64) Shape` | `EXACT` | `fm.Ellipse(rx=diamx / 2.0, ry=diamy / 2.0, height=Lz)` | **Pułapki #2 i #8:** półosie `/ 2.0`; kształt niedozwolony w `ObjectRegion`. |
| `Ellipsoid` | `upstream_3_12` | `function` | `(diamx float64, diamy float64, diamz float64) Shape` | `EXACT` | `fm.Sphere(r)` gdy `dx==dy==dz`, inaczej `fm.Ellipsoid(rx=dx/2, ry=dy/2, rz=dz/2)` | Niesferyczna `Ellipsoid` niedozwolona w `ObjectRegion` (**pułapka #8**). |
| `geom` | `upstream_3_12` | `readonly` | `*geom`, def=`nil (1.0)` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Zapis lub odczyt z runtime `geom` nie istnieje jako osobne pole w `_KNOWN_FIELDS`. |
| `GrainRoughness` | `upstream_3_12` | `function` | `(grainsize float64, zmin float64, zmax float64, seed int) Shape` | `UNSUPPORTED_IN_FULLMAG` | Brak generatora losowej chropowatości ziarnistej Voronoi w `fm.shapes` | Trafia do `unsupported`. |
| `ImageShape` | `upstream_3_12` | `function` | `(fname string) Shape` | `UNSUPPORTED_IN_FULLMAG` | Brak ładowania kształtu z bitmapy PNG w `fullmag` | Trafia do `unsupported`. |
| `Index2Coord` | `upstream_3_12` | `function` | `(ix int, iy int, iz int) data.Vector` | `EXACT` | Wyznaczane w interpreterze i w pętlach `vector_mask.index2coord(i, j, k)` | Uwzględnia wyśrodkowanie `cx*(ix - 0.5*(Nx-1))` oraz bieżące `SetGridSize`/`SetCellSize`. |
| `Layer` | `upstream_3_12` | `function` | `(index int) Shape` | `EXACT` | `fm.Box((Lx, Ly, dz)).translate((0.0, 0.0, -Lz/2 + (index + 0.5)*dz))` | Zamiana na `Box + Translate` działa także w `ObjectRegion`! |
| `Layers` | `upstream_3_12` | `function` | `(a int, b int) Shape` | `EXACT` | `fm.Box((Lx, Ly, (b-a)*dz)).translate((0.0, 0.0, -Lz/2 + 0.5*(a+b)*dz))` | Przedział półotwarty `[a, b)` w indeksach `z`. |
| `Line` | `upstream_3_12` | `function` | `(x1, y1, z1, x2, y2, z2, diam, linecap string) Shape` | `UNSUPPORTED_IN_FULLMAG` | Brak wsparcia dla kształtu segmentu `Line` w emiterze `.mx3` (trafia do `unsupported`) | Obsługa kapsuł 3D i parametru `linecap` pominięta w bieżącym emiterze. |
| `Line2D` | `upstream_3_12` | `function` | `(x1, y1, x2, y2, diam, linecap string) Shape` | `UNSUPPORTED_IN_FULLMAG` | Brak wsparcia dla kształtu segmentu `Line2D` w emiterze `.mx3` (trafia do `unsupported`) | Ekstruzja 2D segmentu `Line2D` trafia do `unsupported`. |
| `NREGION` | `upstream_3_12` | `readonly` | `int`, def=`256` | `EXACT` | Stała `256` w interpreterze (np. w pętlach `for r := 0; r < NREGION; r++`) | Fullmag nie nakłada limitu 256 na `ObjectRegion`, ale stała skryptowa `256` zachowana w ewaluacji. |
| `Rect` | `upstream_3_12` | `function` | `(sidex float64, sidey float64) Shape` | `EXACT` | `fm.Box(size=(sidex, sidey, Lz))` | Ekstrudowany na pełną wysokość `Lz` siatki. |
| `RedefRegion` | `upstream_3_12` | `function` | `(startId int, endId int)` | `UNSUPPORTED_IN_FULLMAG` | Dynamiczne przemapowanie komórek `RedefRegion` nie jest tłumaczone na Fullmag DSL | Trafia do `unsupported` w interpreterze/emiterze. |
| `regions` | `upstream_3_12` | `readonly` | `*Regions`, def=`0` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Odczyty/zapisy `.LoadFile`/`.SetCell` raportowane w `unsupported`. |
| `SetCellSize` | `upstream_3_12` | `function` | `(cx float64, cy float64, cz float64)` | `EXACT` | `study.cell(cx, cy, cz)` + aktualizacja `study.universe(mode="manual", size=(Nx*cx, Ny*cy, Nz*cz))` | Kolejność z `SetGridSize` dowolna; powtórne wywołanie oznacza remesh. |
| `SetGeom` | `upstream_3_12` | `function` | `(s Shape)` | `EXACT` | `body = study.geometry(shape, name="body")` | Brak `SetGeom` w `.mx3` -> pełne pudełko `fm.Box(size=universe)`. |
| `SetGridSize` | `upstream_3_12` | `function` | `(Nx int, Ny int, Nz int)` | `EXACT` | `study.engine("fdm"); study.universe(mode="manual", size=(Nx*cx, Ny*cy, Nz*cz))` | Wymaga też rozmiaru komórki do uzyskania wymiarów SI. |
| `SetMesh` | `upstream_3_12` | `function` | `(Nx, Ny, Nz, cx, cy, cz, pbcx, pbcy, pbcz)` | `EXACT` | `study.universe(mode="manual", size=...)`, `study.cell(cx, cy, cz)`, `study.pbc(...)` | Atomowe ustawienie siatki, komórki i PBC; powtórne wywołanie oznacza remesh. |
| `SetPBC` | `upstream_3_12` | `function` | `(nx int, ny int, nz int)` | `EXACT` | `study.pbc(x=nx>0, y=ny>0, z=nz>0, demag="truncated_images", images=(nx, ny, nz))` | Dla `(0, 0, 0)` pomija się `study.pbc(...)` (otwarte BC). |
| `Square` | `upstream_3_12` | `function` | `(side float64) Shape` | `EXACT` | `fm.Box(size=(side, side, Lz))` | Równoważne `Rect(side, side)`. |
| `Superball` | `upstream_3_12` | `function` | `(diameter float64, p float64) Shape` | `UNSUPPORTED_IN_FULLMAG` | Brak prymitywu superellipsoidy $x^{2p}+y^{2p}+z^{2p} \le r^{2p}$ w `fm.shapes` | Trafia do `unsupported` (z wyjątkiem trywialnego `p == 1` = `Sphere`). |
| `Triangle` | `upstream_3_12` | `function` | `(x0, y0, x1, y1, x2, y2 float64) Shape` | `EXACT` | `fm.PolygonPrism(((x0, y0), (x1, y1), (x2, y2)), thickness=Lz)` | **Pułapka #8:** `PolygonPrism` nie jest dozwolony jako kształt `ObjectRegion`. |
| `Universe` | `upstream_3_12` | `function` | `() Shape` | `EXACT` | `fm.Box(size=(Lx, Ly, Lz))` | Pełne pudełko obliczeniowe `universe`. |
| `VoxelShape` | `upstream_3_12` | `function` | `(voxels *data.Slice, a, b, c float64) Shape` | `UNSUPPORTED_IN_FULLMAG` | Brak prymitywu geometrii wokselowej ze `Slice` w `fm.shapes` | Trafia do `unsupported`. |
| `XRange` | `upstream_3_12` | `function` | `(a float64, b float64) Shape` | `EXACT` | `fm.Box((x2-x1, Ly, Lz)).translate(((x1+x2)/2, 0.0, 0.0))` (przycięte do `[-Lx/2, +Lx/2]`) | Postać `Box + Translate` działa w `SetGeom` oraz w `ObjectRegion`. |
| `YRange` | `upstream_3_12` | `function` | `(a float64, b float64) Shape` | `EXACT` | `fm.Box((Lx, y2-y1, Lz)).translate((0.0, (y1+y2)/2, 0.0))` (przycięte do `[-Ly/2, +Ly/2]`) | Postać `Box + Translate` działa w `SetGeom` oraz w `ObjectRegion`. |
| `ZRange` | `upstream_3_12` | `function` | `(a float64, b float64) Shape` | `EXACT` | `fm.Box((Lx, Ly, z2-z1)).translate((0.0, 0.0, (z1+z2)/2))` (przycięte do `[-Lz/2, +Lz/2]`) | Postać `Box + Translate` działa w `SetGeom` oraz w `ObjectRegion`. |
| `ArchWaveguide` | `fork_origin_master` | `function` | `(length, width, height, archHeight, z0 float64) Shape` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` trafia do `unsupported` (mimo istnienia klasy `fm.ArchWaveguide` w `fullmag.model.geometry`) | Przyszłe rozszerzenie emitera może zmapować na `fm.ArchWaveguide`. |
| `Diamond` | `fork_origin_master` | `function` | `(sideX float64, sideY float64) Shape` | `EXACT` | `fm.PolygonPrism(((sideX/2,0),(0,sideY/2),(-sideX/2,0),(0,-sideY/2)), thickness=Lz)` | `PolygonPrism` nie jest dozwolony w `ObjectRegion`. |
| `dx` | `fork_origin_master` | `lvalue` | `*meshCompatFloat <- float64`, `m` | `PARTIAL` | Składowa X `study.cell(dx, dy, dz)` (z obsługą `AllowScriptDefineShadow` dla `dx := ...`) | Dowolne 2 z `(Nx, dx, Tx)` wyznaczają trzecie. |
| `dy` | `fork_origin_master` | `lvalue` | `*meshCompatFloat <- float64`, `m` | `PARTIAL` | Składowa Y `study.cell(dx, dy, dz)` | Jak wyżej. |
| `dz` | `fork_origin_master` | `lvalue` | `*meshCompatFloat <- float64`, `m` | `PARTIAL` | Składowa Z `study.cell(dx, dy, dz)` | Jak wyżej. |
| `EqTriangle` | `fork_origin_master` | `function` | `(side float64) Shape` | `EXACT` | `fm.PolygonPrism(...)` (trójkąt równoboczny wyśrodkowany w `(0, 0)`) | `PolygonPrism` nie jest dozwolony w `ObjectRegion`. |
| `Hexagon` | `fork_origin_master` | `function` | `(side float64) Shape` | `EXACT` | `fm.PolygonPrism(...)` (sześciokąt foremny o boku `side`) | `PolygonPrism` nie jest dozwolony w `ObjectRegion`. |
| `Nx` | `fork_origin_master` | `lvalue` | `*meshCompatInt <- int` | `PARTIAL` | Liczba komórek X (`study.universe` = `(Nx*dx, ...)`), shadowable przez `:=` | Zgodność AmuMax. |
| `Ny` | `fork_origin_master` | `lvalue` | `*meshCompatInt <- int` | `PARTIAL` | Liczba komórek Y, shadowable przez `:=` | Zgodność AmuMax. |
| `Nz` | `fork_origin_master` | `lvalue` | `*meshCompatInt <- int` | `PARTIAL` | Liczba komórek Z, shadowable przez `:=` | Zgodność AmuMax. |
| `PBCx` | `fork_origin_master` | `lvalue` | `*meshCompatInt <- int` | `PARTIAL` | Liczba obrazów PBC X w `study.pbc(...)`, shadowable przez `:=` | Zgodność AmuMax. |
| `PBCy` | `fork_origin_master` | `lvalue` | `*meshCompatInt <- int` | `PARTIAL` | Liczba obrazów PBC Y w `study.pbc(...)`, shadowable przez `:=` | Zgodność AmuMax. |
| `PBCz` | `fork_origin_master` | `lvalue` | `*meshCompatInt <- int` | `PARTIAL` | Liczba obrazów PBC Z w `study.pbc(...)`, shadowable przez `:=` | Zgodność AmuMax. |
| `RegionFromCoordinate` | `fork_origin_master` | `function` | `(x int, y int, z int) int` | `HARNESS` | Ewaluowane w interpreterze dla zdefiniowanych regionów analitycznych | Brak bezpośredniego zapytania komórkowego w Fullmag DSL. |
| `RTriangle` | `fork_origin_master` | `function` | `(side float64, diam float64) Shape` | `UNSUPPORTED_IN_FULLMAG` | Brak wsparcia dla `RTriangle` w bieżącym emiterze `.mx3` (trafia do `unsupported`) | Zaokrąglony trójkąt z forka `MateuszZelent/3`. |
| `SetTotalSize` | `fork_origin_master` | `function` | `(tx float64, ty float64, tz float64)` | `EXACT` | `study.universe(mode="manual", size=(tx, ty, tz))` + przeliczenie `cell = (tx/Nx, ty/Ny, tz/Nz)` | Zachowuje bieżącą liczbę komórek `(Nx, Ny, Nz)`. |
| `ShapeFromRegion` | `fork_origin_master` | `function` | `(id int) Shape` | `HARNESS` | Odtworzenie zarejestrowanego `Mx3Shape` regionu `id` w interpreterze | Działa dla regionów opartych o `DefRegion`. |
| `SinWaveguide` | `fork_origin_master` | `function` | `(length, width, height, period, amplitude float64) Shape` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` trafia do `unsupported` (mimo istnienia klasy `fm.SinWaveguide` w `fullmag.model.geometry`) | Przyszłe rozszerzenie emitera może zmapować na `fm.SinWaveguide`. |
| `SinWaveguide2` | `fork_origin_master` | `function` | `(length, width, height, period, amplitude, phase, z0 float64) Shape` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` trafia do `unsupported` (mimo istnienia `fm.SinWaveguide` z `phase`/`z0`) | Przyszłe rozszerzenie emitera może zmapować na `fm.SinWaveguide`. |
| `SmoothMesh` | `fork_origin_master` | `function` | `(smoothX bool, smoothY bool, smoothZ bool)` | `HARNESS` | Zaokrąglenie `Nx`/`Ny`/`Nz` w dół do liczby 7-gładkiej w interpreterze przy zachowaniu `Tx/Ty/Tz` | Przeliczane przed emisją `study.cell(...)`. |
| `Squircle` | `fork_origin_master` | `function` | `(sideX, sideY, sideZ, a float64) Shape` | `UNSUPPORTED_IN_FULLMAG` | Brak prymitywu zaokrąglonego prostokąta o parametrze `a` w `fm.shapes` | Trafia do `unsupported`. |
| `Tx` | `fork_origin_master` | `lvalue` | `*meshCompatFloat <- float64`, `m` | `PARTIAL` | Rozmiar fizyczny osi X (`study.universe` / `dx = Tx/Nx`), shadowable przez `:=` | Zgodność AmuMax. |
| `Ty` | `fork_origin_master` | `lvalue` | `*meshCompatFloat <- float64`, `m` | `PARTIAL` | Rozmiar fizyczny osi Y, shadowable przez `:=` | Zgodność AmuMax. |
| `Tz` | `fork_origin_master` | `lvalue` | `*meshCompatFloat <- float64`, `m` | `PARTIAL` | Rozmiar fizyczny osi Z, shadowable przez `:=` | Zgodność AmuMax. |
| `Wave` | `fork_origin_master` | `function` | `(period, minWidth, maxWidth float64) Shape` | `UNSUPPORTED_IN_FULLMAG` | Brak nieskończonego falowodu cosinusoidalnego o zmiennej szerokości w `fm.shapes` | Trafia do `unsupported`. |

---

### 4.2 Parametry materiałowe i fizyczne (`material_parameters`: 36 upstream + 2 fork = 38)

| Symbol | Pochodzenie | Kind | Sygnatura / Jednostka / Domyślna | Status | Odpowiednik Fullmag Python DSL (lub klasyfikacja luki) | Uwagi / Pułapki |
|---|---|---|---|---|---|---|
| `Aex` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `J/m` | `EXACT` | `body.Aex = val` (lub `study.disable_exchange()` dla `0.0`); `reg.material.Aex = val` + `reg.material_transition(kind="sharp")` | **Pułapka #7 i #16:** `body.Aex` wymaga `> 0`; region z `Aex` wymusza `material_transition(kind="sharp")`. |
| `alpha` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `1` (def=`0.0`) | `EXACT` | `body.alpha = val`; `reg.material.alpha = val` | **Pułapka #6:** przy braku `alpha` w `.mx3` emiter MUSI wpisać `body.alpha = 0.0` (Fullmag ma `0.01`). |
| `anisC1` | `upstream_3_12` | `vector_param` | `*RegionwiseVector`, `1` | `PARTIAL` | `body.anisC1 = (x, y, z)` | **Uwaga:** nazwa w Fullmag to `anisC1` (nie `c1`); **brak obsługi per-region** na `ObjectRegion`! |
| `anisC2` | `upstream_3_12` | `vector_param` | `*RegionwiseVector`, `1` | `PARTIAL` | `body.anisC2 = (x, y, z)` | Nie może być równoległy do `anisC1`; **brak obsługi per-region** na `ObjectRegion`! |
| `anisU` | `upstream_3_12` | `vector_param` | `*RegionwiseVector`, `1` | `EXACT` | `body.anisU = (x, y, z)`; `reg.material.AnisotropyAxis = (x, y, z)` | Wektor kierunkowy normalizowany wewnętrznie w Fullmag. |
| `B1` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `J/m3` | `UNSUPPORTED_IN_FULLMAG` | Brak mapowania stałej magnetostrykcji `B1` z zadanego tensora `exx..ezz` przez prosty atrybut na `MagnetHandle` | Wymagałoby osobnego `ElasticBody` + `MagnetostrictionLaw`; trafia do `unsupported`. |
| `B2` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `J/m3` | `UNSUPPORTED_IN_FULLMAG` | Jak wyżej (`B2`) | Trafia do `unsupported`. |
| `Dbulk` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `J/m2` | `PARTIAL` | `body.Dbulk = val`; `reg.material.Dbulk = val` | **Pułapka #16:** wzajemnie wyklucza się z `Dind != 0`. |
| `DemagAccuracy` | `upstream_3_12` | `variable` | `float64`, def=`6.0` | `UNSUPPORTED_IN_FULLMAG` | Brak pokrętła dokładności jądra demag a la `DemagAccuracy` w `study.demag(...)` | Trafia do `unsupported` (z opcją ostrzeżenia informacyjnego). |
| `Dind` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `J/m2` | `PARTIAL` | `body.Dind = val`; `reg.material.Dind = val` | **Pułapka #16:** wzajemnie wyklucza się z `Dbulk != 0`. |
| `DisableSlonczewskiTorque` | `upstream_3_12` | `variable` | `bool`, def=`false` | `PARTIAL` | Pomija emisję `SlonczewskiSTT` lub wyłącza przez `study.stages.set_spin_torque_enabled(False)` | W Fullmag wyłącznik etapowy działa globalnie na `spin_torque`. |
| `DisableZhangLiTorque` | `upstream_3_12` | `variable` | `bool`, def=`false` | `PARTIAL` | Pomija emisję `ZhangLiSTT` lub wyłącza przez `study.stages.set_spin_torque_enabled(False)` | Jak wyżej. |
| `DoPrecess` | `upstream_3_12` | `variable` | `bool`, def=`true` | `PARTIAL` | Dla `DoPrecess = false` pomiędzy etapami: w Fullmag wyłącznie tryb relaksacji `add_relax(algorithm="llg_overdamped")` | Brak osobnego przełącznika `do_precess=False` w `add_run(...)`. |
| `EnableDemag` | `upstream_3_12` | `variable` | `bool`, def=`true` | `EXACT` | `study.demag()` lub `study.demag(enabled=False)` | Musi być spójne w ramach badania (brak włączania/wyłączania w środku jednego obiektu między etapami). |
| `EpsilonPrime` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `1` | `PARTIAL` | `fm.SlonczewskiSTT(..., epsilon_prime=val)` | Wymaga aktywnego `J`, `Pol`, `FixedLayer`. |
| `FIXEDLAYER_BOTTOM` | `upstream_3_12` | `readonly` | `FixedLayerPosition`, def=`2` | `HARNESS` | `fm.SlonczewskiSTT(..., fixed_layer_position="bottom")` | Dostępne wyłącznie w trybie legacy v0 `SlonczewskiSTT` (kanoniczny v2 zabrania `fixed_layer_position`). |
| `FIXEDLAYER_TOP` | `upstream_3_12` | `readonly` | `FixedLayerPosition`, def=`1` | `HARNESS` | `fm.SlonczewskiSTT(..., fixed_layer_position="top")` | Jak wyżej. |
| `FixedLayerPosition` | `upstream_3_12` | `lvalue` | `*flposition`, def=`FIXEDLAYER_TOP` | `PARTIAL` | `fixed_layer_position="top" \| "bottom"` | W trybie kanonicznym v2 zastępowane przez `stack_normal` + `free_layer_thickness_m` / `interface_id`. |
| `FreeLayerThickness` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `m`, def=`0` | `PARTIAL` | `fm.SlonczewskiSTT(..., free_layer_thickness_m=val if val > 0 else dz)` | Gdy `0` w `.mx3`, MuMax3 wyznacza grubość z siatki (`Lz`). |
| `frozenspins` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `1`, def=`0` | `EXACT` | `reg.freeze_spins(id=...)` lub `fm.FrozenSpins(id=..., selector=...)` przekazane w `constraints=[...]` | Działa dla `frozenspins = 1` oraz `frozenspins.SetRegion(r, 1)`. |
| `GammaLL` | `upstream_3_12` | `variable` | `float64`, `rad/(T*s)`, def=`1.7595e11` | `EXACT` | `study.solver(..., gamma=GammaLL * 4e-7 * math.pi)` | **Pułapka #1:** obowiązkowe mnożenie przez $\mu_0 = 4\pi \cdot 10^{-7}$. |
| `Kc1` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `J/m3` | `EXACT` | `body.Kc1 = val`; `reg.material.Kc1 = val` | Zgodna definicja energii sześciennej w obu silnikach. |
| `Kc2` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `J/m3` | `EXACT` | `body.Kc2 = val`; `reg.material.Kc2 = val` | Zgodna definicja. |
| `Kc3` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `J/m3` | `EXACT` | `body.Kc3 = val`; `reg.material.Kc3 = val` | Zgodna definicja. |
| `Ku1` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `J/m3` | `EXACT` | `body.Ku1 = val`; `reg.material.Ku1 = val` | $e = K_{u1} \sin^2\theta$ (zgodne co do stałej addytywnej); zmienne w czasie `Ku1(t)` są `UNSUPPORTED_IN_FULLMAG`. |
| `Ku2` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `J/m3` | `EXACT` | `body.Ku2 = val`; `reg.material.Ku2 = val` | $e = K_{u2} \sin^4\theta$. |
| `Lambda` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `1`, def=`1.0` | `PARTIAL` | `fm.SlonczewskiSTT(..., lambda_asymmetry=val)` | Wymaga `lambda_asymmetry >= 1.0`. |
| `MFMDipole` | `upstream_3_12` | `lvalue` | `*inputValue`, `m`, def=`1e-3` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanej symulacji MFM w `fullmag` | Trafia do `unsupported`. |
| `MFMLift` | `upstream_3_12` | `lvalue` | `*inputValue`, `m`, def=`50e-9` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanej symulacji MFM w `fullmag` | Trafia do `unsupported`. |
| `Msat` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `A/m` | `EXACT` | `body.Ms = val`; `reg.material.Ms = val` + `reg.material_transition(kind="sharp")` | **Pułapka #7:** niejawnie `body.Ms > 0`; region z `Msat=0` (np. próżnia) wymaga uwagi przy geometrii lub wycięcia `Difference`. |
| `NoDemagSpins` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `1` | `UNSUPPORTED_IN_FULLMAG` | Brak wyłączania udziału w demagnetyzacji per region w `fullmag` | Trafia do `unsupported` (z wyjątkiem trywialnego `0`). |
| `OpenBC` | `upstream_3_12` | `variable` | `bool`, def=`false` | `UNSUPPORTED_IN_FULLMAG` | `OpenBC=true` nie jest obsługiwane (w Fullmag wymiana/DMI używa wyłącznie warunków Neumanna = `OpenBC=false`) | Odmienne od `SetPBC(0,0,0)`: dotyczy operatora wymiany/DMI na brzegu! Zgłaszać jako `unsupported` + blocker przy `OpenBC=true`. |
| `Pol` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `1`, def=`1.0` | `PARTIAL` | `fm.ZhangLiSTT(..., degree=Pol)` / `fm.SlonczewskiSTT(..., degree=Pol)` | **Pułapka #12:** Fullmag wymaga `0 < degree <= 1` (`Pol == 0` odrzucane!). |
| `Temp` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `K`, def=`0` | `PARTIAL` | `study.thermal_noise(Temp, seed=...)` dla `Temp > 0`; brak wywołania dla `Temp == 0` | **Pułapka #11:** brak zróżnicowania temperatury per region (`Temp.SetRegion`). |
| `ThermSeed` | `upstream_3_12` | `function` | `(seed int)` | `PARTIAL` | `seed=seed if seed > 0 else None` w `study.thermal_noise(...)` | **Pułapka #11:** `seed == 0` niedozwolone w `ThermalNoise` -> użyć `None`. |
| `xi` | `upstream_3_12` | `scalar_param` | `*RegionwiseScalar`, `1` | `PARTIAL` | `fm.ZhangLiSTT(..., xi=xi)` (lub `beta=xi`) | Nie podawać jednocześnie `beta != 0` i `xi`. |
| `EnableOersted` | `fork_origin_master` | `variable` | `bool`, def=`false` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` trafia do `unsupported` (w Fullmag użyć jawnie `fm.OerstedCylinder` lub `fm.OerstedField`) | Brak automatycznego mapowania globalnego przełącznika Oersteda z forka. | W Fullmag pole Oersteda wymaga jawnej geometrii walca lub rozwiązania transportu prądu. |
| `SpongeAlpha` | `fork_origin_master` | `scalar_excitation` | `*ScalarExcitation`, `1` | `PARTIAL` | `body.alpha.absorbing_boundary(...)` | Bezpośrednie `.Add(mask, f)` na `SpongeAlpha` nie ma pełnego odpowiednika bez profilu granicznego. |

---

### 4.3 Namagnesowanie, tekstury początkowe i `LoadFile` (`magnetization_initial_textures_loadfile`: 16 upstream + 3 fork = 19)

| Symbol | Pochodzenie | Kind | Sygnatura / Jednostka / Domyślna | Status | Odpowiednik Fullmag Python DSL (lub klasyfikacja luki) | Uwagi / Pułapki |
|---|---|---|---|---|---|---|
| `Antivortex` | `upstream_3_12` | `function` | `(circ int, pol int) Config` | `EXACT` | `fm.texture.antivortex(circulation=circ, core_polarity=pol, core_radius=2*dx)` | Skala rdzenia w MuMax3 `diam2 = 2*dx^2`. |
| `BlochSkyrmion` | `upstream_3_12` | `function` | `(charge int, pol int) Config` | `PARTIAL` | `fm.texture.bloch_skyrmion(radius=R, wall_width=8*dx, chirality=charge, core_polarity=pol)` | **Pułapka #5:** Fullmag wymaga jawnych `radius > 0` i `wall_width > 0`; emiter syntetyzuje wartości i ostrzega. |
| `Conical` | `upstream_3_12` | `function` | `(q, coneDirection Vector, coneAngle float64) Config` | `EXACT` | `fm.texture.conical(wavevector=q, cone_axis=coneDirection, cone_angle_rad=coneAngle)` | Kąt stożka w radianach w obu API. |
| `CurrentMag` | `upstream_3_12` | `function` | `() Config` | `UNSUPPORTED_IN_FULLMAG` | Brak zrzutu `CurrentMag()` w bieżącym emiterze `.mx3` (trafia do `unsupported`) | Dynamiczne kopiowanie aktualnego stanu `m` między etapami nie jest obsługiwane. |
| `Helical` | `upstream_3_12` | `function` | `(q data.Vector) Config` | `EXACT` | `fm.texture.helical(wavevector=q)` (lub `conical(q, q, math.pi/2)`) | Zgodne z `Helical(q) = Conical(q, q, pi/2)` z `engine/config.go:191`. |
| `HopfionCompactSupport` | `upstream_3_12` | `function` | `(major_radius float64, minor_radius float64) Config` | `EXACT` | `fm.texture.hopfion_compact_support(major_radius, minor_radius)` | Bezpośredni odpowiednik. |
| `LoadFile` | `upstream_3_12` | `function` | `(fname string) *data.Slice` | `PARTIAL` | `body.m.loadfile(fname)` (dla `m.LoadFile`) lub `fm.load_magnetization(fname)` | Dla `m.LoadFile` `EXACT` (OVF 1.0/2.0, Zarr, H5, NPZ/NPY); dla dowolnych masek `B_ext.Add(LoadFile(...))` wymaga zewnętrznego pliku na dysku. |
| `m` | `upstream_3_12` | `lvalue` | `*magnetization <- Config`, def=`RandomMag()` | `EXACT` | `body.m = ...`, `reg.texture = ...`, `body.m.loadfile(...)` | **Pułapka #6:** przy braku `m` w `.mx3` emitować `body.m = fm.texture.random(seed=0)`. |
| `m_full` | `upstream_3_12` | `vector_field` | `VectorField`, `A/m` | `UNSUPPORTED_IN_FULLMAG` | Brak pola wyjściowego `m_full = Ms * m` w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `NeelSkyrmion` | `upstream_3_12` | `function` | `(charge int, pol int) Config` | `PARTIAL` | `fm.texture.neel_skyrmion(radius=R, wall_width=8*dx, chirality=charge, core_polarity=pol)` | **Pułapka #5:** wymaga syntezy `radius` i `wall_width`. |
| `RandomMag` | `upstream_3_12` | `function` | `() Config` | `EXACT` | `fm.texture.random(seed=0)` | Fullmag wymaga jawnego `seed >= 0` (`seed=0` odpowiada MuMax3). |
| `RandomMagSeed` | `upstream_3_12` | `function` | `(seed int) Config` | `EXACT` | `fm.texture.random(seed=seed)` | Wymaga `seed >= 0`. |
| `TwoDomain` | `upstream_3_12` | `function` | `(mx1,my1,mz1, mxw,myw,mzw, mx2,my2,mz2) Config` | `EXACT` | `fm.texture.two_domain((mx1,my1,mz1), (mx2,my2,mz2), (mxw,myw,mzw), normal_axis="x")` | **Pułapka #4:** bezwzględnie zamienić kolejność `right` i `wall`! |
| `Uniform` | `upstream_3_12` | `function` | `(mx float64, my float64, mz float64) Config` | `EXACT` | `fm.texture.uniform(mx, my, mz)` | Wektor musi być niezerowy. |
| `Vortex` | `upstream_3_12` | `function` | `(circ int, pol int) Config` | `EXACT` | `fm.texture.vortex(circulation=circ, core_polarity=pol, core_radius=2*dx)` | Skala rdzenia `core_radius` w MuMax3 wynosi $\sqrt{2}\Delta x$ (domyślnie w Fullmag `1e-9` m). |
| `VortexWall` | `upstream_3_12` | `function` | `(mleft, mright float64, circ, pol int) Config` | `EXACT` | `fm.texture.vortex_wall(wall_half_width=Ly/2, left_mx=mleft, right_mx=mright, circulation=circ, core_polarity=pol, core_radius=2*dx)` | Wymaga podania `wall_half_width` i `core_radius`. |
| `CopyMRange` | `fork_origin_master` | `function` | `(dx,dy,dz, sx,sy,sz, w,h,d int, wrap bool)` | `UNSUPPORTED_IN_FULLMAG` | Brak kopiowania bloków komórek `m` w trakcie symulacji w `fullmag` | Trafia do `unsupported`. |
| `LoadOvfFile` | `fork_origin_master` | `function` | `(filename string) *data.Slice` | `EXACT` | `body.m.loadfile(filename, format="ovf")` | Alias zgodności OVF z `LoadFile`. |
| `Radial` | `fork_origin_master` | `function` | `(charge int, pol int) Config` | `UNSUPPORTED_IN_FULLMAG` | Brak presetu `fm.texture.radial(...)` w `fullmag.init.textures` | Może być emulowane tylko przez `neel_skyrmion` dla $q=+1$ z jawnym ostrzeżeniem, ogólnie `unsupported`. |

---

### 4.4 Pola zewnętrzne, wymuszenia, maski i zależności czasowe (`fields_excitations_masks_time_dependence`: 14 upstream + 10 fork = 24)

| Symbol | Pochodzenie | Kind | Sygnatura / Jednostka / Domyślna | Status | Odpowiednik Fullmag Python DSL (lub klasyfikacja luki) | Uwagi / Pułapki |
|---|---|---|---|---|---|---|
| `B_ext` | `upstream_3_12` | `excitation` | `*Excitation <- VectorFunction`, `T` | `EXACT` | Statyczne jednorodne -> `study.b_ext(...)`; zmienne w czasie/przestrzeni lub `.Add` -> `MaskAntenna` / `RegionalFieldDrive` + `add_field_drive` / `update_field_drive` | **Pułapka #9:** `study.b_ext` jest wyłącznie statyczne i jednorodne; `.SetRegion` lub zmiana między etapami wymaga napędów polowych. |
| `exx` | `upstream_3_12` | `scalar_excitation` | `*ScalarExcitation`, `1` | `UNSUPPORTED_IN_FULLMAG` | Brak zadanego pola odkształcenia `exx` na `MagnetHandle` | Trafia do `unsupported`. |
| `exy` | `upstream_3_12` | `scalar_excitation` | `*ScalarExcitation`, `1` | `UNSUPPORTED_IN_FULLMAG` | Brak zadanego pola odkształcenia `exy` | Trafia do `unsupported`. |
| `exz` | `upstream_3_12` | `scalar_excitation` | `*ScalarExcitation`, `1` | `UNSUPPORTED_IN_FULLMAG` | Brak zadanego pola odkształcenia `exz` | Trafia do `unsupported`. |
| `eyy` | `upstream_3_12` | `scalar_excitation` | `*ScalarExcitation`, `1` | `UNSUPPORTED_IN_FULLMAG` | Brak zadanego pola odkształcenia `eyy` | Trafia do `unsupported`. |
| `eyz` | `upstream_3_12` | `scalar_excitation` | `*ScalarExcitation`, `1` | `UNSUPPORTED_IN_FULLMAG` | Brak zadanego pola odkształcenia `eyz` | Trafia do `unsupported`. |
| `ezz` | `upstream_3_12` | `scalar_excitation` | `*ScalarExcitation`, `1` | `UNSUPPORTED_IN_FULLMAG` | Brak zadanego pola odkształcenia `ezz` | Trafia do `unsupported`. |
| `FixedLayer` | `upstream_3_12` | `excitation` | `*Excitation <- VectorFunction`, `1` | `PARTIAL` | `fm.SlonczewskiSTT(..., spin_polarization=(px, py, pz))` | Fullmag przyjmuje jednorodny kierunek `spin_polarization` (brak zmiennej w czasie/przestrzeni warstwy stałej). |
| `FunctionFromDatafile` | `upstream_3_12` | `function` | `(fname string, xCol, yCol int, method string) func(float64) float64` | `PARTIAL` | Dla `PiecewiseLinear` (`RegionalFieldDrive`) przy interpolacji liniowej albo w interpreterze dla argumentów skalarnych | W ogólnym użyciu z `t` jako funkcja na `Msat`/`B_ext` wymaga pliku CSV w katalogu źródłowym i dyskretyzacji do `PiecewiseLinear`. |
| `J` | `upstream_3_12` | `excitation` | `*Excitation <- VectorFunction`, `A/m2` | `PARTIAL` | `fm.ZhangLiSTT(current_density=...)` lub `fm.SlonczewskiSTT(current_density=...)` | **Pułapka #12:** `ZhangLiSTT` nie wspiera `time_expression` ani niezerowego `J(x,y,z)`. |
| `NewScalarMask` | `upstream_3_12` | `function` | `(Nx int, Ny int, Nz int) *data.Slice` | `HARNESS` | Tablica pomocnicza `Mx3Slice(ncomp=1)` w interpreterze (dla masek skalarnych przy użyciu w pętlach) | Brak osobnego `study.new_scalar_mask()`; służy jako pośrednik w skryptach. |
| `NewSlice` | `upstream_3_12` | `function` | `(ncomp, Nx, Ny, Nz int) *data.Slice` | `HARNESS` | Gdy `ncomp == 3` i użyte w `B_ext.Add(...)` -> `study.new_vector_mask()`; inaczej bufor interpretera | `NewSlice(3, Nx, Ny, Nz)` w `b_ext_add.mx3` mapuje się bezpośrednio na `VectorMask`. |
| `NewVectorMask` | `upstream_3_12` | `function` | `(Nx int, Ny int, Nz int) *data.Slice` | `EXACT` | `study.new_vector_mask(size=(Nx, Ny, Nz), cell=(dx, dy, dz))` | Z dokładnymi odpowiednikami `.index2coord(i, j, k)` i `.set_vector(i, j, k, (bx, by, bz))`. |
| `Vector` | `upstream_3_12` | `function` | `(x, y, z float64) data.Vector` | `EXACT` | Krotka `(x, y, z)` (albo symboliczny `Mx3Vector` gdy argumenty zależą od `t`) | Indeksowanie `v[0..2]` oraz metody `.X()`, `.Add()` itd. |
| `cpwVectorMask` | `fork_origin_master` | `function` | `(current, width, height, distance, xOffset, zOffset float64) *data.Slice` | `UNSUPPORTED_IN_FULLMAG` | Brak wsparcia dla maski CPW forka w bieżącym emiterze `.mx3` (trafia do `unsupported`) | Możliwa ręczna migracja na `fm.antennas` / `CPWAntennaLayout`. |
| `cpwVectorMaskGPU` | `fork_origin_master` | `function` | `(current, width, height, distance, xOffset, zOffset float64) *data.Slice` | `UNSUPPORTED_IN_FULLMAG` | Brak wsparcia dla maski GPU CPW forka w bieżącym emiterze `.mx3` (trafia do `unsupported`) | Wariant GPU funkcji `cpwVectorMask`. |
| `FeedbackLoop` | `fork_origin_master` | `function` | `(inputMask, outputMask *data.Slice, gain float64)` | `UNSUPPORTED_IN_FULLMAG` | Brak sprzężenia zwrotnego w pętli zamkniętej w runtime `fullmag` | Trafia do `unsupported`. |
| `fieldFromWireVectorMask` | `fork_origin_master` | `function` | `(current, width, height, xCenter, zCenter float64) *data.Slice` | `UNSUPPORTED_IN_FULLMAG` | Brak wsparcia dla maski drutu forka w bieżącym emiterze `.mx3` (trafia do `unsupported`) | Możliwa ręczna definicja przez `study.new_vector_mask()`. |
| `I_oersted` | `fork_origin_master` | `scalar_excitation` | `*ScalarExcitation`, `1` | `UNSUPPORTED_IN_FULLMAG` | Brak wsparcia dla mnożnika prądu Oersteda forka w bieżącym emiterze `.mx3` (trafia do `unsupported`) | W Fullmag użyć `time_dependence` na `fm.OerstedCylinder`. |
| `J_oersted` | `fork_origin_master` | `excitation` | `*Excitation`, `A/m2` | `UNSUPPORTED_IN_FULLMAG` | Brak wsparcia dla `J_oersted` forka w bieżącym emiterze `.mx3` (trafia do `unsupported`) | W Fullmag użyć jawnie `fm.OerstedCylinder` / `fm.OerstedField`. |
| `magModulatedByMask` | `fork_origin_master` | `function` | `(mask *data.Slice) float64` | `UNSUPPORTED_IN_FULLMAG` | Brak funkcji projekcji na maskę w czasie wykonania | Trafia do `unsupported`. |
| `magModulatedByMaskGPU` | `fork_origin_master` | `function` | `(mask *data.Slice) float64` | `UNSUPPORTED_IN_FULLMAG` | Brak wariantu GPU projekcji | Trafia do `unsupported`. |
| `readArrayFromFile` | `fork_origin_master` | `function` | `(filename string) InputArray` | `EXACT` | Odczyt tablicy CSV w interpreterze (wyłącznie w katalogu źródłowym) | Umożliwia rozwijanie pętli po wartościach z pliku podczas translacji. |
| `readArrayFromString` | `fork_origin_master` | `function` | `(input string) InputArray` | `EXACT` | Parsowanie listy floatów w interpreterze (`Mx3InputArray`) | W pełni ewaluowane podczas interpretacji. |

---

### 4.5 Pola efektywne, momenty, energie i wyrazy własne (`energy_fields_torques_custom_terms`: 37 upstream + 1 fork = 38)

| Symbol | Pochodzenie | Kind | Sygnatura / Jednostka / Domyślna | Status | Odpowiednik Fullmag Python DSL (lub klasyfikacja luki) | Uwagi / Pułapki |
|---|---|---|---|---|---|---|
| `AddEdensTerm` | `upstream_3_12` | `function` | `(e Quantity)` | `UNSUPPORTED_IN_FULLMAG` | Brak rejestrowania arbitralnych operatorów gęstości energii w runtime `fullmag` | Trafia do `unsupported`. |
| `AddFieldTerm` | `upstream_3_12` | `function` | `(b Quantity)` | `UNSUPPORTED_IN_FULLMAG` | Brak rejestrowania arbitralnych operatorów pola efektywnego w `study` | Trafia do `unsupported`. |
| `B_anis` | `upstream_3_12` | `vector_field` | `VectorField`, `T` | `PARTIAL` | `study.save("H_ani", ...)` | **Pułapka #14:** nazwa `H_ani` [A/m]; statyczne `.Average()`/`.Get()` w `.mx3` nieosiągalne podczas translacji. |
| `B_custom` | `upstream_3_12` | `vector_field` | `VectorField`, `T` | `UNSUPPORTED_IN_FULLMAG` | Brak pola własnego `B_custom` | Trafia do `unsupported`. |
| `B_demag` | `upstream_3_12` | `vector_field` | `VectorField`, `T` | `PARTIAL` | `study.save("H_demag", ...)` | **Pułapka #14:** `H_demag` [A/m]. |
| `B_eff` | `upstream_3_12` | `vector_field` | `VectorField`, `T` | `PARTIAL` | `study.save("H_eff", ...)` | **Pułapka #14:** `H_eff` [A/m]. |
| `B_exch` | `upstream_3_12` | `vector_field` | `VectorField`, `T` | `PARTIAL` | `study.save("H_ex", ...)` | **Pułapka #14:** `H_ex` [A/m] (uwaga na brak `c` w nazwie!). |
| `B_mel` | `upstream_3_12` | `vector_field` | `VectorField`, `T` | `UNSUPPORTED_IN_FULLMAG` | Pole magnetosprężyste `B_mel` nie jest mapowane w bieżącym emiterze `.mx3` (trafia do `unsupported`) | Brak automatycznego obniżania do `ElasticBody` + `MagnetostrictionLaw`. |
| `B_therm` | `upstream_3_12` | `readonly` | `*thermField`, `T` | `PARTIAL` | `study.save("H_therm", ...)` | Nazwa `H_therm` [A/m]. |
| `DindCoupling` | `upstream_3_12` | `scalar_field` | `ScalarField`, `arb.` | `UNSUPPORTED_IN_FULLMAG` | Brak diagnostycznego pola sprzężenia DMI w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `E_anis` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `J` | `PARTIAL` | `quantities=["e_ani"]` w `study.tableautosave(...)` | **Pułapka #13:** nigdy do `study.tableadd(...)`! Jednorazowy `.Get()` bez solvera nieosiągalny. |
| `E_custom` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `J` | `UNSUPPORTED_IN_FULLMAG` | Brak energii własnej | Trafia do `unsupported`. |
| `E_demag` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `J` | `PARTIAL` | `quantities=["e_demag"]` w `study.tableautosave(...)` | **Pułapka #13.** |
| `E_exch` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `J` | `PARTIAL` | `quantities=["e_ex"]` (oraz `"e_dmi"` przy DMI) w `study.tableautosave(...)` | W MuMax3 `E_exch` zawiera DMI; w Fullmag `e_ex` i `e_dmi` są rozdzielone! |
| `E_mel` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `J` | `UNSUPPORTED_IN_FULLMAG` | Brak `e_mel` w `table_autosave.rs` | Trafia do `unsupported`. |
| `E_therm` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `J` | `UNSUPPORTED_IN_FULLMAG` | Brak `e_therm` w `table_autosave.rs` | Trafia do `unsupported`. |
| `E_total` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `J` | `PARTIAL` | `quantities=["e_total"]` w `study.tableautosave(...)` | **Pułapka #13.** |
| `E_Zeeman` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `J` | `PARTIAL` | `quantities=["e_ext"]` (lub `"e_drive"`) w `study.tableautosave(...)` | **Pułapka #13.** |
| `Edens_anis` | `upstream_3_12` | `scalar_field` | `ScalarField`, `J/m3` | `PARTIAL` | `study.save("eden_ani", ...)` | W `_KNOWN_FIELDS`. |
| `Edens_custom` | `upstream_3_12` | `scalar_field` | `ScalarField`, `J/m3` | `UNSUPPORTED_IN_FULLMAG` | Brak w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `Edens_demag` | `upstream_3_12` | `scalar_field` | `ScalarField`, `J/m3` | `PARTIAL` | `study.save("eden_demag", ...)` | W `_KNOWN_FIELDS`. |
| `Edens_exch` | `upstream_3_12` | `scalar_field` | `ScalarField`, `J/m3` | `PARTIAL` | `study.save("eden_ex", ...)` (osobno `"eden_dmi"`) | Uwaga na rozdział wymiany i DMI. |
| `Edens_mel` | `upstream_3_12` | `scalar_field` | `ScalarField`, `J/m3` | `UNSUPPORTED_IN_FULLMAG` | Brak `eden_mel` w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `Edens_therm` | `upstream_3_12` | `scalar_field` | `ScalarField`, `J/m3` | `UNSUPPORTED_IN_FULLMAG` | Brak `eden_therm` w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `Edens_total` | `upstream_3_12` | `scalar_field` | `ScalarField`, `J/m3` | `PARTIAL` | `study.save("eden_total", ...)` | W `_KNOWN_FIELDS`. |
| `Edens_Zeeman` | `upstream_3_12` | `scalar_field` | `ScalarField`, `J/m3` | `PARTIAL` | `study.save("eden_ext", ...)` (lub `"eden_drive"`) | W `_KNOWN_FIELDS`. |
| `ExchCoupling` | `upstream_3_12` | `scalar_field` | `ScalarField`, `arb.` | `UNSUPPORTED_IN_FULLMAG` | Brak pola diagnostycznego w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `F_mel` | `upstream_3_12` | `vector_field` | `VectorField`, `N/m3` | `UNSUPPORTED_IN_FULLMAG` | Brak pola siły magnetosprężystej `F_mel` w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `LLtorque` | `upstream_3_12` | `vector_field` | `VectorField`, `T` | `PARTIAL` | `study.save("dm_dt", ...)` | Uwaga na jednostkę (`dm_dt` w `1/s` vs `LLtorque` w `T`). |
| `MaxAngle` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `rad` | `UNSUPPORTED_IN_FULLMAG` | Brak `max_angle` w `table_autosave.rs` (nie mylić z nastawą kroku `AdaptiveTimestep.max_spin_rotation`) | Trafia do `unsupported`. |
| `maxTorque` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `T` | `PARTIAL` | `quantities=["max_torque_T"]` w `study.tableautosave(...)` | `max_torque_T` [T] lub `max_torque` [A/m]. |
| `MFM` | `upstream_3_12` | `scalar_field` | `ScalarField`, `arb.` | `UNSUPPORTED_IN_FULLMAG` | Brak pola MFM w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `RemoveCustomEnergies` | `upstream_3_12` | `function` | `()` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z nieobsługiwanym `AddEdensTerm` | Trafia do `unsupported`. |
| `RemoveCustomFields` | `upstream_3_12` | `function` | `()` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z nieobsługiwanym `AddFieldTerm` | Trafia do `unsupported`. |
| `spinAngle` | `upstream_3_12` | `scalar_field` | `ScalarField`, `rad` | `UNSUPPORTED_IN_FULLMAG` | Brak `spinAngle` w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `STTorque` | `upstream_3_12` | `vector_field` | `VectorField`, `T` | `PARTIAL` | `study.save("torque_stt", ...)` | W `_KNOWN_FIELDS`. |
| `torque` | `upstream_3_12` | `vector_field` | `VectorField`, `T` | `PARTIAL` | `study.save("dm_dt", ...)` | Zapis pełnej pochodnej czasowej `dm/dt`. |
| `B_oersted` | `fork_origin_master` | `vector_field` | `VectorField`, `T` | `PARTIAL` | `study.save("H_oe", ...)` | **Pułapka #14:** nazwa `H_oe` [A/m]. |

---

### 4.6 Solvery, integratory i etapy symulacji (`solvers_integrators_stages`: 23 upstream + 3 fork = 26)

| Symbol | Pochodzenie | Kind | Sygnatura / Jednostka / Domyślna | Status | Odpowiednik Fullmag Python DSL (lub klasyfikacja luki) | Uwagi / Pułapki |
|---|---|---|---|---|---|---|
| `ClearPostSteps` | `upstream_3_12` | `function` | `()` | `UNSUPPORTED_IN_FULLMAG` | Brak tablicy callbacków post-step w `fullmag` | Trafia do `unsupported`. |
| `dt` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `s` | `HARNESS` | `quantities=["dt"]` w `study.tableautosave(...)` | Jednorazowy odczyt `dt.Get()` w trakcie skryptu nieosiągalny. |
| `FixDt` | `upstream_3_12` | `variable` | `float64`, `s`, def=`0.0` | `EXACT` | `study.solver(..., fix_dt=FixDt)` gdy `FixDt > 0`; `None` gdy `0.0` | Wzajemnie wyklucza się z opcjami adaptacyjnymi w `study.solver`. |
| `Headroom` | `upstream_3_12` | `variable` | `float64`, def=`0.8` | `PARTIAL` | Mapowany na `fm.AdaptiveTimestep(safety=Headroom)` dla integratorów adaptacyjnych (`0 < Headroom <= 1`) | Dla stałego kroku (`FixDt > 0`) lub wartości poza `(0, 1]` trafia do `unsupported`. |
| `LastErr` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `1` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `MaxDt` | `upstream_3_12` | `variable` | `float64`, `s`, def=`0.0` | `EXACT` | `study.solver(..., dt_max=MaxDt)` lub `add_relax(..., dt_max=...)` | W Fullmag wymagane również `max_err` przy ustawianiu `dt_max`. |
| `MaxErr` | `upstream_3_12` | `variable` | `float64`, def=`1e-5` | `EXACT` | `study.solver(..., max_err=MaxErr)` | Przekazywane do solvera adaptacyjnego (`rk23`/`rk45`). |
| `MinDt` | `upstream_3_12` | `variable` | `float64`, `s`, def=`0.0` | `EXACT` | `study.solver(..., dt_min=MinDt)` | Domyślnie `1e-15` s w Fullmag, gdy podano `max_err`. |
| `Minimize` | `upstream_3_12` | `function` | `() bool` | `EXACT` | `study.stages.add_minimize(method="bb", tolT=MinimizerStop, max_steps=...)` | Zwraca `bool` w interpreterze (dla `ExpectB(..., Minimize(), true)`). Nie przyjmuje `dt` ani `solver`. |
| `MinimizerSamples` | `upstream_3_12` | `variable` | `int`, def=`10` | `UNSUPPORTED_IN_FULLMAG` | Okno próbek `MinimizerSamples` nie jest eksponowane w `add_minimize(...)` i trafia do `unsupported` | Parametr specyficzny dla minimizera MuMax3. |
| `MinimizerStop` | `upstream_3_12` | `variable` | `float64`, def=`1e-6` | `EXACT` | `tolT=MinimizerStop` w `study.stages.add_minimize(...)` | Kryterium zbieżności w Teslach / dM. |
| `MinimizeWallClockTime` | `upstream_3_12` | `variable` | `float64`, `s`, def=`-1.0` | `UNSUPPORTED_IN_FULLMAG` | Brak limitu wall-clock na etapie `add_minimize` | Odnotowywane w `unsupported` gdy `> 0`. |
| `NEval` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `1` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `PeakErr` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `1` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `Relax` | `upstream_3_12` | `function` | `() bool` | `EXACT` | `study.stages.add_relax(algorithm="llg_overdamped", tolT=..., max_steps=100000, relax_alpha=1.0, max_err=min(MaxErr, 1e-7) if RelaxTorqueThreshold<=0 else MaxErr, dt_min=1e-15, dt_max=min(MaxDt, 0.5*dt_stab_rk23, 1e-11))` | **Pułapka #10:** zakaz `dt="auto"`, `max_error=`, `tol=`. Zwraca `bool` w interpreterze. |
| `RelaxTorqueThreshold` | `upstream_3_12` | `variable` | `float64`, `T`, def=`-1.0` | `EXACT` | `tolT=RelaxTorqueThreshold` gdy `> 0`, inaczej `tolT=1e-6` | Uwaga na różnicę zatrzymania: przy `-1` MuMax3 zatrzymuje się przy wzroście średniego momentu. |
| `RelaxWallClockTime` | `upstream_3_12` | `variable` | `float64`, `s`, def=`-1.0` | `UNSUPPORTED_IN_FULLMAG` | Limit czasu ściennego `RelaxWallClockTime` nie ma odpowiednika w `add_relax(...)` i trafia do `unsupported` | Fullmag ma wyłącznie fizyczny `max_relaxation_time_s`. |
| `Run` | `upstream_3_12` | `function` | `(seconds float64)` | `EXACT` | `study.stages.add_run(seconds)` | Wymaga `seconds > 0`. |
| `RunWhile` | `upstream_3_12` | `function` | `(condition func() bool)` | `UNSUPPORTED_IN_FULLMAG` | Brak `stages.add_run_while`; `study.run_while` zapada się w trybie capture (`export-run-config`) | **Pułapka #16:** jawnie trafia do `unsupported`. |
| `SetSolver` | `upstream_3_12` | `function` | `(typ int)` | `PARTIAL` | `2 -> "heun"`, `3 -> "rk23"`, `4 -> "rk4"`, `5 -> "rk45"` (`EXACT`); `1` (Euler), `6` (RK56), `-1` (BwEuler) **brak w Fullmag** -> ostrzeżenie + `"rk45"` lub `unsupported` | Wszystkie 13 wywołań w korpusie używa kodów liczbowych. |
| `step` | `upstream_3_12` | `variable` | `int`, def=`0` | `HARNESS` | `quantities=["step"]` w `study.tableautosave(...)` | Mutacja `step = 0` lub odczyt w trakcie skryptu bez solvera nieosiągalne. |
| `Steps` | `upstream_3_12` | `function` | `(n int)` | `PARTIAL` | `study.stages.add_run(n * fix_dt)` wyłącznie gdy `FixDt > 0`; inaczej `UNSUPPORTED_IN_FULLMAG` | Fullmag nie ma etapu o zadanej liczbie kroków przy kroku adaptacyjnym. |
| `t` | `upstream_3_12` | `tvar` | `float64`, `s`, def=`0.0` | `EXACT` | Zmienna czasu w `fm.time` / `fm.space_time` / `TimeExpression` oraz kolumna `"t"` w `tableautosave` | Jedyne `DeclTVar`; nie zamraża się w `Fix()`. |
| `MinimizeMaxSteps` | `fork_origin_master` | `variable` | `int`, def=`1_000_000` | `PARTIAL` | `study.stages.add_minimize(..., max_steps=MinimizeMaxSteps)` | Bezpośredni odpowiednik. |
| `MinimizeMaxTimeSeconds` | `fork_origin_master` | `variable` | `float64`, `s`, def=`604800` | `UNSUPPORTED_IN_FULLMAG` | Brak limitu wall-clock w `add_minimize` | Trafia do `unsupported` gdy zmienione na potrzeby limitu. |
| `RunWithoutPrecession` | `fork_origin_master` | `function` | `(seconds float64)` | `UNSUPPORTED_IN_FULLMAG` | Brak flagi `do_precess=False` na `study.stages.add_run(seconds)` | Najbliższym przybliżeniem jest `add_relax(max_relaxation_time_s=seconds)`, raportować w `unsupported`. |

---

### 4.7 Wyjścia, tabele, zrzuty, przesuwanie okna i postprocessing (`outputs_tables_snapshots_postprocessing`: 52 upstream + 29 fork = 81)

| Symbol | Pochodzenie | Kind | Sygnatura / Jednostka / Domyślna | Status | Odpowiednik Fullmag Python DSL (lub klasyfikacja luki) | Uwagi / Pułapki |
|---|---|---|---|---|---|---|
| `Add` | `upstream_3_12` | `function` | `(a Quantity, b Quantity) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak kompozytorów algebry `Quantity` w `fullmag` | Trafia do `unsupported`. |
| `AutoSave` | `upstream_3_12` | `function` | `(q Quantity, period float64)` | `PARTIAL` | `study.save(mapped_qty, every=period)` dla `m`, `H_*`, `eden_*`; pozostałe `Quantity` w `unsupported` | **Pułapka #14:** nazwy pól `H_*`. `period <= 0` wyłącza zapis. |
| `AutoSnapshot` | `upstream_3_12` | `function` | `(q Quantity, period float64)` | `PARTIAL` | `study.snapshot(mapped_qty, every=period)` | Obsługuje `m`, `mx/my/mz`, `<field>_x/y/z`. |
| `Const` | `upstream_3_12` | `function` | `(v float64) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak stałego `Quantity` dla `AddFieldTerm` | Trafia do `unsupported`. |
| `ConstVector` | `upstream_3_12` | `function` | `(x, y, z float64) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak stałego wektorowego `Quantity` | Trafia do `unsupported`. |
| `Crop` | `upstream_3_12` | `function` | `(parent, x1, x2, y1, y2, z1, z2) *cropped` | `UNSUPPORTED_IN_FULLMAG` | Brak przycinania wyjść w `Save`/`TableAdd` (alternatywa ręczna: `study.monitors`) | Trafia do `unsupported`. |
| `CropLayer` | `upstream_3_12` | `function` | `(parent Quantity, layer int) *cropped` | `UNSUPPORTED_IN_FULLMAG` | Brak przycinania wyjść | Trafia do `unsupported`. |
| `CropRegion` | `upstream_3_12` | `function` | `(parent Quantity, region int) *cropped` | `UNSUPPORTED_IN_FULLMAG` | Brak przycinania do regionu | Trafia do `unsupported`. |
| `CropX` | `upstream_3_12` | `function` | `(parent Quantity, x1, x2 int) *cropped` | `UNSUPPORTED_IN_FULLMAG` | Brak przycinania po osi X | Trafia do `unsupported`. |
| `CropY` | `upstream_3_12` | `function` | `(parent Quantity, y1, y2 int) *cropped` | `UNSUPPORTED_IN_FULLMAG` | Brak przycinania po osi Y | Trafia do `unsupported`. |
| `CropZ` | `upstream_3_12` | `function` | `(parent Quantity, z1, z2 int) *cropped` | `UNSUPPORTED_IN_FULLMAG` | Brak przycinania po osi Z | Trafia do `unsupported`. |
| `Cross` | `upstream_3_12` | `function` | `(a Quantity, b Quantity) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak algebry `Quantity` | Trafia do `unsupported`. |
| `CustomQuantity` | `upstream_3_12` | `function` | `(inSlice *data.Slice) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak wstrzykiwania własnych `Quantity` ze `Slice` | Trafia do `unsupported`. |
| `Div` | `upstream_3_12` | `function` | `(a Quantity, b Quantity) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak algebry `Quantity` | Trafia do `unsupported`. |
| `Dot` | `upstream_3_12` | `function` | `(a Quantity, b Quantity) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak algebry `Quantity` | Trafia do `unsupported`. |
| `DUMP` | `upstream_3_12` | `readonly` | `OutputFormat`, def=`5` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `EdgeCarryShift` | `upstream_3_12` | `variable` | `bool`, def=`false` | `UNSUPPORTED_IN_FULLMAG` | Brak przesuwnego okna `Shift()` w `fullmag` | Trafia do `unsupported`. |
| `FilenameFormat` | `upstream_3_12` | `lvalue` | `*fformat <- string`, def=`"%s%06d"` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `Flush` | `upstream_3_12` | `function` | `()` | `HARNESS` | Zapis I/O w Fullmag opróżniany jest deterministycznie na końcu etapu | Bez wpływu na fizykę (`harness`). |
| `Madd` | `upstream_3_12` | `function` | `(a, b Quantity, fac1, fac2 float64) *mAddition` | `UNSUPPORTED_IN_FULLMAG` | Brak algebry `Quantity` | Trafia do `unsupported`. |
| `Masked` | `upstream_3_12` | `function` | `(q Quantity, shape Shape) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak maskowania `Quantity` kształtem | Trafia do `unsupported`. |
| `Mul` | `upstream_3_12` | `function` | `(a Quantity, b Quantity) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak algebry `Quantity` | Trafia do `unsupported`. |
| `MulMV` | `upstream_3_12` | `function` | `(Ax, Ay, Az, b Quantity) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak operatora macierzowo-wektorowego na `Quantity` | Trafia do `unsupported`. |
| `Normalized` | `upstream_3_12` | `function` | `(q Quantity) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak algebry `Quantity` | Trafia do `unsupported`. |
| `OutputFormat` | `upstream_3_12` | `lvalue` | `*oformat`, def=`OVF2_BINARY` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `OVF1_BINARY` | `upstream_3_12` | `readonly` | `OutputFormat`, def=`2` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `OVF1_TEXT` | `upstream_3_12` | `readonly` | `OutputFormat`, def=`1` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `OVF2_BINARY` | `upstream_3_12` | `readonly` | `OutputFormat`, def=`4` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `OVF2_TEXT` | `upstream_3_12` | `readonly` | `OutputFormat`, def=`3` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `RunningAverage` | `upstream_3_12` | `function` | `(q Quantity) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego operatora średniej kroczącej `Quantity` | Trafia do `unsupported`. |
| `Save` | `upstream_3_12` | `function` | `(q Quantity)` | `PARTIAL` | `study.stages.add_save_state(artifact_name=...)` dla `m`; pozostałe `Quantity` -> `UNSUPPORTED_IN_FULLMAG` | **Pułapka #14:** nie używać `study.save` do jednorazowego zapisu stanu! |
| `SaveAs` | `upstream_3_12` | `function` | `(q Quantity, fname string)` | `UNSUPPORTED_IN_FULLMAG` | Jednorazowy zapis nazwanego pola `SaveAs` nie ma odpowiednika w `study.stages` (trafia do `unsupported`) | Do checkpointów stanu `m` użyć ręcznie `study.stages.add_save_state(...)`. |
| `Shift` | `upstream_3_12` | `function` | `(dx int)` | `UNSUPPORTED_IN_FULLMAG` | Brak przesuwnego okna symulacyjnego w Fullmag | Trafia do `unsupported`. |
| `Shifted` | `upstream_3_12` | `function` | `(q Quantity, dx, dy, dz int) Quantity` | `UNSUPPORTED_IN_FULLMAG` | Brak operatora przesunięcia `Quantity` | Trafia do `unsupported`. |
| `ShiftGeom` | `upstream_3_12` | `variable` | `bool`, def=`true` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `Shift()` | Trafia do `unsupported`. |
| `ShiftM` | `upstream_3_12` | `variable` | `bool`, def=`true` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `Shift()` | Trafia do `unsupported`. |
| `ShiftMagD` | `upstream_3_12` | `variable` | `data.Vector`, def=`{0,0,0}` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `Shift()` | Trafia do `unsupported`. |
| `ShiftMagL` | `upstream_3_12` | `variable` | `data.Vector`, def=`{0,0,0}` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `Shift()` | Trafia do `unsupported`. |
| `ShiftMagR` | `upstream_3_12` | `variable` | `data.Vector`, def=`{0,0,0}` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `Shift()` | Trafia do `unsupported`. |
| `ShiftMagU` | `upstream_3_12` | `variable` | `data.Vector`, def=`{0,0,0}` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `Shift()` | Trafia do `unsupported`. |
| `ShiftRegions` | `upstream_3_12` | `variable` | `bool`, def=`true` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `Shift()` | Trafia do `unsupported`. |
| `Snapshot` | `upstream_3_12` | `function` | `(q Quantity)` | `UNSUPPORTED_IN_FULLMAG` | Brak jednorazowego renderowania obrazu PNG/JPG w `fullmag` | Trafia do `unsupported`. |
| `SnapshotAs` | `upstream_3_12` | `function` | `(q Quantity, fname string)` | `UNSUPPORTED_IN_FULLMAG` | Jak wyżej | Trafia do `unsupported`. |
| `SnapshotFormat` | `upstream_3_12` | `variable` | `string`, def=`"jpg"` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `Sum` | `upstream_3_12` | `function` | `(q Quantity) float64` | `UNSUPPORTED_IN_FULLMAG` | Brak sumy przestrzennej `Quantity` w skryptach `fullmag` | Trafia do `unsupported`. |
| `SumVector` | `upstream_3_12` | `function` | `(q Quantity) data.Vector` | `UNSUPPORTED_IN_FULLMAG` | Jak wyżej | Trafia do `unsupported`. |
| `TableAdd` | `upstream_3_12` | `function` | `(col Quantity)` | `PARTIAL` | Skalary globalne (`E_*`, `maxTorque`) -> `quantities=[...]` w `study.tableautosave(...)`; `m` -> `study.tableadd(body.m)` (po `tableautosave`); reszta -> `unsupported` | **Pułapka #13:** `table_autosave.rs` dopuszcza w `tableadd` wyłącznie `object.m[.x/y/z]`! |
| `TableAddVar` | `upstream_3_12` | `function` | `(x ScalarFunction, name, unit string)` | `UNSUPPORTED_IN_FULLMAG` | Brak ewaluacji dowolnych wyrażeń skalarnych jako kolumn w `table_autosave.rs` | Trafia do `unsupported`. |
| `TableAutoSave` | `upstream_3_12` | `function` | `(period float64)` | `EXACT` | `study.tableautosave(period, quantities=[...])` | **Pułapka #13:** emitować PRZED `study.tableadd(...)`. |
| `TablePrint` | `upstream_3_12` | `function` | `(msg ...interface{})` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `TableSave` | `upstream_3_12` | `function` | `()` | `UNSUPPORTED_IN_FULLMAG` | Brak jednorazowego zapisu wiersza tabeli poza `tableautosave` | Trafia do `unsupported`. |
| `TotalShift` | `upstream_3_12` | `variable` | `float64`, `m`, def=`0.0` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `Shift()` | Trafia do `unsupported`. |
| `AutoSaveAs` | `fork_origin_master` | `function` | `(quantity, name, period)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` nazwany zapis forka trafia do `unsupported` | Do zapisu okresowego użyć standardowego `study.save(qty, every=...)`. |
| `AutoSaveAsChunk` | `fork_origin_master` | `function` | `(quantity, name, period, requested)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` chunkowany zapis forka trafia do `unsupported` | Chunkowanie Zarr zarządza runtime Fullmag. |
| `AutoSaveOvf` | `fork_origin_master` | `function` | `(q Quantity, period float64)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` okresowy zapis OVF forka trafia do `unsupported` | Fullmag zapisuje przebiegi w Zarr/HDF5. |
| `Chunk` | `fork_origin_master` | `function` | `(x, y, z, components int) Chunking` | `UNSUPPORTED_IN_FULLMAG` | Brak ręcznej konfiguracji chunków Zarr w `StudyBuilder` | Trafia do `unsupported`. |
| `CoreLayer` | `fork_origin_master` | `variable` | `int`, def=`-1` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `CoreTrack()` | Trafia do `unsupported`. |
| `CoreTrack` | `fork_origin_master` | `function` | `()` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego śledzenia rdzenia wiru w tabeli `fullmag-runner` (dostępne jako postprocessing `fullmag.analysis.vortex`) | Trafia do `unsupported`. |
| `FftSave` | `fork_origin_master` | `function` | `()` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` eksport CSV NUDFT forka trafia do `unsupported` | Analiza częstotliwościowa w Fullmag używa `study.stages.fft_response(...)`. |
| `FftSavePerCell` | `fork_origin_master` | `function` | `()` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` placeholder forka trafia do `unsupported` | Placeholder również w forku `MateuszZelent/3`. |
| `FftTrack` | `fork_origin_master` | `function` | `(q, minFreqGHz, maxFreqGHz, dFreqGHz)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` śledzenie NUDFT forka trafia do `unsupported` | W Fullmag służy do tego ręczne `study.stages.fft_response(...)`. |
| `HDF5` | `fork_origin_master` | `readonly` | `StorageFormatType`, def=`2` | `HARNESS` | `"hdf5"` w `study.storage(data_format="hdf5")` | Obsługiwane natywnie przez `StudyBuilder.storage`. |
| `OVF` | `fork_origin_master` | `readonly` | `StorageFormatType`, def=`0` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `PreviewXDataPoints` | `fork_origin_master` | `variable` | `int`, def=`100` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `PreviewYDataPoints` | `fork_origin_master` | `variable` | `int`, def=`100` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `SaveAsChunk` | `fork_origin_master` | `function` | `(quantity, name, requested)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` chunkowany zapis forka trafia do `unsupported` | Trafia do `unsupported`. |
| `SaveOvf` | `fork_origin_master` | `function` | `(q Quantity)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` jednorazowy zapis OVF forka trafia do `unsupported` | Trafia do `unsupported`. |
| `SaveOvfAs` | `fork_origin_master` | `function` | `(q, fname string)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` nazwany jednorazowy zapis OVF forka trafia do `unsupported` | Trafia do `unsupported`. |
| `SkyrmionBackground` | `fork_origin_master` | `variable` | `float64`, def=`-1.0` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera skyrmionów w `fullmag-runner` | Trafia do `unsupported`. |
| `SkyrmionLayer` | `fork_origin_master` | `variable` | `int`, def=`-1` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera skyrmionów | Trafia do `unsupported`. |
| `SkyrmionMaxDisplacement` | `fork_origin_master` | `variable` | `float64`, `m`, def=`0.0` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera skyrmionów | Trafia do `unsupported`. |
| `SkyrmionPolarity` | `fork_origin_master` | `variable` | `int`, def=`1` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera skyrmionów | Trafia do `unsupported`. |
| `SkyrmionReset` | `fork_origin_master` | `function` | `()` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera skyrmionów | Trafia do `unsupported`. |
| `SkyrmionSearchRadius` | `fork_origin_master` | `variable` | `float64`, `m`, def=`0.0` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera skyrmionów | Trafia do `unsupported`. |
| `SkyrmionSeedX` | `fork_origin_master` | `variable` | `float64`, `m`, def=`0.0` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera skyrmionów | Trafia do `unsupported`. |
| `SkyrmionSeedY` | `fork_origin_master` | `variable` | `float64`, `m`, def=`0.0` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera skyrmionów | Trafia do `unsupported`. |
| `SkyrmionThreshold` | `fork_origin_master` | `variable` | `float64`, def=`0.1` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera skyrmionów | Trafia do `unsupported`. |
| `SkyrmionTrack` | `fork_origin_master` | `function` | `(polarity int)` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera skyrmionów | Trafia do `unsupported`. |
| `StorageFormat` | `fork_origin_master` | `lvalue` | `*storageFormatValue`, def=`ZARR` | `HARNESS` | `study.storage(data_format="zarr" \| "hdf5")` (dla `ZARR`/`HDF5`); `OVF` -> `UNSUPPORTED_IN_FULLMAG` | Przypisanie `ZARR` lub `HDF5` przekłada się wprost na `study.storage`. |
| `TableAddAs` | `fork_origin_master` | `function` | `(col Quantity, name string)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` aliased kolumna tabeli forka trafia do `unsupported` | Patrz ograniczenie `table_autosave.rs` w pułapce #13. |
| `ZARR` | `fork_origin_master` | `readonly` | `StorageFormatType`, def=`1` | `HARNESS` | `"zarr"` w `study.storage(data_format="zarr")` | Domyślny format Fullmaga. |

---

### 4.8 Rozszerzenia (`extensions_ext`: 48 upstream + 13 fork = 61)

| Symbol | Pochodzenie | Kind | Sygnatura / Jednostka / Domyślna | Status | Odpowiednik Fullmag Python DSL (lub klasyfikacja luki) | Uwagi / Pułapki |
|---|---|---|---|---|---|---|
| `ext_AllRegionShapes` | `upstream_3_12` | `function` | `() func(int) Shape` | `HARNESS` | Zwraca `Mx3Callable` z mapy zdefiniowanych regionów w interpreterze (uwaga: wywołanie w osobnym wierszu niż przypisanie!) | Nie może wywoływać `ext_AllRegionShapes()(i)` bezpośrednio w MuMax3. |
| `ext_BackGroundTilt` | `upstream_3_12` | `variable` | `float64`, def=`0.25` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera bąbelków | Trafia do `unsupported`. |
| `ext_bubbledist` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `m` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera bąbelków | Trafia do `unsupported`. |
| `ext_BubbleMz` | `upstream_3_12` | `variable` | `float64`, def=`1.0` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera bąbelków | Trafia do `unsupported`. |
| `ext_bubblepos` | `upstream_3_12` | `vector_value` | `*VectorValue`, `m` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera bąbelków | Trafia do `unsupported`. |
| `ext_bubblespeed` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `m/s` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego trackera bąbelków | Trafia do `unsupported`. |
| `ext_centerBubble` | `upstream_3_12` | `function` | `()` | `UNSUPPORTED_IN_FULLMAG` | Brak okna przesuwnego śledzącego bąbelek | Trafia do `unsupported`. |
| `ext_centerWall` | `upstream_3_12` | `function` | `(magComp int)` | `UNSUPPORTED_IN_FULLMAG` | Brak okna przesuwnego śledzącego ścianę domenową | Trafia do `unsupported`. |
| `ext_centerWallInLayer` | `upstream_3_12` | `function` | `(layer, magComp int)` | `UNSUPPORTED_IN_FULLMAG` | Jak wyżej | Trafia do `unsupported`. |
| `ext_centerWallInRegion` | `upstream_3_12` | `function` | `(region, magComp int)` | `UNSUPPORTED_IN_FULLMAG` | Jak wyżej | Trafia do `unsupported`. |
| `ext_corepos` | `upstream_3_12` | `vector_value` | `*VectorValue`, `m` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanej wielkości runtime (dostępne w postprocessingu `fullmag.analysis.vortex`) | Trafia do `unsupported`. |
| `ext_dwpos` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `m` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `ext_centerWall` | Trafia do `unsupported`. |
| `ext_dwspeed` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `m/s` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `ext_centerWall` | Trafia do `unsupported`. |
| `ext_dwtilt` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `rad` | `UNSUPPORTED_IN_FULLMAG` | Brak wielkości `ext_dwtilt` w `fullmag-runner` | Trafia do `unsupported`. |
| `ext_dwxpos` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `m` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `ext_centerWall` | Trafia do `unsupported`. |
| `ext_emergentmagneticfield_fivepointstencil` | `upstream_3_12` | `vector_field` | `VectorField`, `1/m2` | `UNSUPPORTED_IN_FULLMAG` | Brak pola emergentnego w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `ext_emergentmagneticfield_solidangle` | `upstream_3_12` | `vector_field` | `VectorField`, `1/m2` | `UNSUPPORTED_IN_FULLMAG` | Brak pola emergentnego w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `ext_emergentmagneticfield_twopointstencil` | `upstream_3_12` | `vector_field` | `VectorField`, `1/m2` | `UNSUPPORTED_IN_FULLMAG` | Brak pola emergentnego w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `ext_enableCenterBubbleX` | `upstream_3_12` | `variable` | `bool`, def=`true` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `ext_centerBubble` | Trafia do `unsupported`. |
| `ext_enableCenterBubbleY` | `upstream_3_12` | `variable` | `bool`, def=`true` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `ext_centerBubble` | Trafia do `unsupported`. |
| `ext_EnableUnsafe` | `upstream_3_12` | `function` | `()` | `HARNESS` | Narzędzie diagnostyczne / format wyjścia / stała pomocnicza (`eval_only` lub `noop` w interpreterze) | Trafia do `unsupported`. |
| `ext_GeomEdge` | `upstream_3_12` | `function` | `(axis string) Shape` | `UNSUPPORTED_IN_FULLMAG` | Dynamiczny selektor krawędzi `ext_GeomEdge` nie jest tłumaczony na Fullmag DSL (trafia do `unsupported`) | W Fullmag użyć jawnych selektorów `fm.select.*` / `fm.Box`. |
| `ext_grainboundaries` | `upstream_3_12` | `function` | `(startregion, numgrains, offset int, boundarythickness float64, zeroflag int)` | `UNSUPPORTED_IN_FULLMAG` | Brak teselacji granic ziaren Voronoi w `fullmag` | Trafia do `unsupported`. |
| `ext_grainboundary_edgeX` | `upstream_3_12` | `variable` | `bool`, def=`true` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `ext_grainboundaries` | Trafia do `unsupported`. |
| `ext_grainboundary_edgeY` | `upstream_3_12` | `variable` | `bool`, def=`true` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `ext_grainboundaries` | Trafia do `unsupported`. |
| `ext_grainboundary_edgeZ` | `upstream_3_12` | `variable` | `bool`, def=`false` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `ext_grainboundaries` | Trafia do `unsupported`. |
| `ext_grainCutShape` | `upstream_3_12` | `variable` | `bool`, def=`false` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `ext_make3dgrains` | Trafia do `unsupported`. |
| `ext_hopfindex_fivepointstencil` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `1` | `UNSUPPORTED_IN_FULLMAG` | Brak wbudowanego wskaźnika Hopfa w `fullmag-runner` | Trafia do `unsupported`. |
| `ext_hopfindex_solidangle` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `1` | `UNSUPPORTED_IN_FULLMAG` | Jak wyżej | Trafia do `unsupported`. |
| `ext_hopfindex_solidanglefourier` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `1` | `UNSUPPORTED_IN_FULLMAG` | Jak wyżej | Trafia do `unsupported`. |
| `ext_hopfindex_twopointstencil` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `1` | `UNSUPPORTED_IN_FULLMAG` | Jak wyżej | Trafia do `unsupported`. |
| `ext_hopfindexdensity_fivepointstencil` | `upstream_3_12` | `scalar_field` | `ScalarField`, `1/m3` | `UNSUPPORTED_IN_FULLMAG` | Brak w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `ext_hopfindexdensity_solidangle` | `upstream_3_12` | `scalar_field` | `ScalarField`, `1/m3` | `UNSUPPORTED_IN_FULLMAG` | Brak w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `ext_hopfindexdensity_twopointstencil` | `upstream_3_12` | `scalar_field` | `ScalarField`, `1/m3` | `UNSUPPORTED_IN_FULLMAG` | Brak w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `ext_InitGeomFromOVF` | `upstream_3_12` | `function` | `(fname string)` | `PARTIAL` | Odczyt `(Nx, Ny, Nz)` i `(cx, cy, cz)` z nagłówka OVF dla `study.universe`/`study.cell`; maska wypełnienia geometrii OVF -> ostrzeżenie / `unsupported` | Umożliwia poprawne określenie siatki dla `initgeomfromovf.mx3`, gdy OVF istnieje lokalnie. |
| `ext_InterDind` | `upstream_3_12` | `function` | `(region1, region2 int, value float64)` | `UNSUPPORTED_IN_FULLMAG` | Brak jawnego nadpisywania międzyregionalnego DMI w `study.couplings` | Trafia do `unsupported`. |
| `ext_InterExchange` | `upstream_3_12` | `function` | `(region1, region2 int, value float64)` | `PARTIAL` | `study.couplings.exchange(reg1, reg2, mode="explicit", inter_exchange=value)` | Gdy regiony odpowiadają obiektom/regionom Fullmag. |
| `ext_make3dgrains` | `upstream_3_12` | `function` | `(grainsize float64, startRegion, numRegions int, inputShape Shape, seed int)` | `UNSUPPORTED_IN_FULLMAG` | Brak generatora 3D ziaren Voronoi w `fullmag` | Trafia do `unsupported`. |
| `ext_makegrains` | `upstream_3_12` | `function` | `(grainsize float64, numRegions, seed int)` | `UNSUPPORTED_IN_FULLMAG` | Brak generatora 2D ziaren Voronoi w `fullmag` | Trafia do `unsupported`. |
| `ext_phi` | `upstream_3_12` | `scalar_field` | `ScalarField`, `rad` | `UNSUPPORTED_IN_FULLMAG` | Brak pola kąta azymutalnego `ext_phi` w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `ext_rmSurfaceCharge` | `upstream_3_12` | `function` | `(region int, mxLeft, mxRight float64)` | `UNSUPPORTED_IN_FULLMAG` | Brak kompensacji ładunków brzegowych typu `ext_rmSurfaceCharge` w `fullmag` | Trafia do `unsupported`. |
| `ext_ScaleDind` | `upstream_3_12` | `function` | `(region1, region2 int, scale float64)` | `UNSUPPORTED_IN_FULLMAG` | Brak skalowania międzyregionalnego DMI w `study.couplings` | Trafia do `unsupported`. |
| `ext_ScaleExchange` | `upstream_3_12` | `function` | `(region1, region2 int, scale float64)` | `EXACT` | `study.couplings.exchange(reg1, reg2, mode="harmonic_mean", scale=scale)` (albo `mode="disabled"` dla `scale == 0`) | Bezpośredni odpowiednik dla par regionów (`ObjectRegion`). |
| `ext_theta` | `upstream_3_12` | `scalar_field` | `ScalarField`, `rad` | `UNSUPPORTED_IN_FULLMAG` | Brak pola kąta biegunowego `ext_theta` w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `ext_topologicalcharge` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `1` | `UNSUPPORTED_IN_FULLMAG` | Brak wielkości `ext_topologicalcharge` w `table_autosave.rs` | Trafia do `unsupported`. |
| `ext_topologicalchargedensity` | `upstream_3_12` | `scalar_field` | `ScalarField`, `1/m2` | `UNSUPPORTED_IN_FULLMAG` | Brak w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `ext_topologicalchargedensitylattice` | `upstream_3_12` | `scalar_field` | `ScalarField`, `1/m2` | `UNSUPPORTED_IN_FULLMAG` | Brak w `_KNOWN_FIELDS` | Trafia do `unsupported`. |
| `ext_topologicalchargelattice` | `upstream_3_12` | `scalar_value` | `*ScalarValue`, `1` | `UNSUPPORTED_IN_FULLMAG` | Brak w `table_autosave.rs` | Trafia do `unsupported`. |
| `ext_AutoAbsorbingBoundary` | `fork_origin_master` | `function` | `(maxFreqGHz, direction, maxAlpha, nWavelengths)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` automatyczny ABC forka trafia do `unsupported` | W Fullmag użyć jawnie `body.alpha.absorbing_boundary(...)`. |
| `ext_AutoAbsorbingBoundaryAdvanced` | `fork_origin_master` | `function` | `(fMinGHz, fMaxGHz, direction, mode, maxAlpha, targetRLdB, targetEdgeAmpdB, thetaDeg, ku1Jm3, dmiJm2)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` zaawansowany automatyczny ABC forka trafia do `unsupported` | W Fullmag użyć jawnie `body.alpha.absorbing_boundary(...)`. |
| `ext_AutoAbsorbingBoundaryAdvancedFromRegion0` | `fork_origin_master` | `function` | `(fMinGHz, fMaxGHz, direction, mode, maxAlpha, targetRLdB, targetEdgeAmpdB, thetaDeg)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` wariant ABC z regionu 0 forka trafia do `unsupported` | W Fullmag użyć jawnie `body.alpha.absorbing_boundary(...)`. |
| `ext_AutoAbsorbingBoundaryAdvancedFromRegion0WithHeff` | `fork_origin_master` | `function` | `(..., thetaDeg, heffApm)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` wariant ABC z `Heff` forka trafia do `unsupported` | W Fullmag użyć jawnie `body.alpha.absorbing_boundary(...)`. |
| `ext_AutoAbsorbingBoundaryAdvancedWithHeff` | `fork_origin_master` | `function` | `(..., thetaDeg, heffApm, ku1Jm3, dmiJm2)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` wariant ABC z `Heff` forka trafia do `unsupported` | W Fullmag użyć jawnie `body.alpha.absorbing_boundary(...)`. |
| `ext_BubbleLayer` | `fork_origin_master` | `variable` | `int`, def=`-1` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `ext_bubblepos` | Trafia do `unsupported`. |
| `ext_ClearAbsorbingBoundary` | `fork_origin_master` | `function` | `()` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` reset ABC forka trafia do `unsupported` | W Fullmag konfiguracja warstwy pochłaniającej jest deklaratywna. |
| `ext_corevalid` | `fork_origin_master` | `scalar_value` | `*ScalarValue`, `1` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `ext_corepos` | Trafia do `unsupported`. |
| `ext_SetAbsorbingBoundary` | `fork_origin_master` | `function` | `(width, maxAlpha, direction, profile, param)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` ręczny ABC forka trafia do `unsupported` (mimo istnienia `body.alpha.absorbing_boundary`) | Przyszłe rozszerzenie emitera może zmapować na `body.alpha.absorbing_boundary(...)`. |
| `ext_SetAbsorbingBoundaryAdvanced` | `fork_origin_master` | `function` | `(totalWidth, rampWidth, maxAlpha, direction, profile, param)` | `UNSUPPORTED_IN_FULLMAG` | W bieżącym emiterze `.mx3` zaawansowany ABC forka trafia do `unsupported` (mimo istnienia `body.alpha.absorbing_boundary`) | Przyszłe rozszerzenie emitera może zmapować na `body.alpha.absorbing_boundary(...)`. |
| `ext_skyrmionpol` | `fork_origin_master` | `scalar_value` | `*ScalarValue`, `1` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `SkyrmionTrack` | Trafia do `unsupported`. |
| `ext_skyrmionpos` | `fork_origin_master` | `vector_value` | `*VectorValue`, `m` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `SkyrmionTrack` | Trafia do `unsupported`. |
| `ext_skyrmionvalid` | `fork_origin_master` | `scalar_value` | `*ScalarValue`, `1` | `UNSUPPORTED_IN_FULLMAG` | Powiązane z `SkyrmionTrack` | Trafia do `unsupported`. |

---

### 4.9 Matematyka, generator RNG, czas i stałe (`math_stdlib_constants`: 65 upstream + 2 fork = 67)

| Symbol | Pochodzenie | Kind | Sygnatura / Jednostka / Domyślna | Status | Odpowiednik Fullmag Python DSL (lub klasyfikacja luki) | Uwagi / Pułapki |
|---|---|---|---|---|---|---|
| `abs` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `abs(x)` w interpreterze oraz `abs(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `acos` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.acos(x)` / `acos(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `acosh` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.acosh(x)` w interpreterze (`EXACT` dla stałych; brak w `field_expr.v1` dla `t` -> rozwinąć `log(x+sqrt(x*x-1))` lub `unsupported`) | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `asin` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.asin(x)` / `asin(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `asinh` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.asinh(x)` w interpreterze (`EXACT` dla stałych; brak opkodu w `fm.time`) | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `atan` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.atan(x)` / `atan(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `atan2` | `upstream_3_12` | `function` | `(y, x float64) float64` | `EXACT` | `math.atan2(y, x)` / `atan2(y, x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `atanh` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.atanh(x)` w interpreterze (`EXACT` dla stałych; brak opkodu w `fm.time`) | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `cbrt` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.copysign(abs(x)**(1/3), x)` w interpreterze; brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `ceil` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `float(math.ceil(x))` w interpreterze; brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `cos` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.cos(x)` / `cos(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `cosh` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.cosh(x)` / `cosh(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `erf` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.erf(x)` w interpreterze; brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `erfc` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.erfc(x)` w interpreterze; brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `exp` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.exp(x)` / `exp(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `exp2` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `2.0 ** x` w interpreterze; w `fm.time` jako `exp(x * log(2))` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `expm1` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.expm1(x)` w interpreterze; w `fm.time` jako `exp(x) - 1.0` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `false` | `upstream_3_12` | `const` | `bool`, def=`false` | `EXACT` | `False` | Niewrażliwe na wielkość liter w MuMax3 (`FALSE`, `False`). |
| `floor` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `float(math.floor(x))` w interpreterze; brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `gamma` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.gamma(x)` w interpreterze; brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `heaviside` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `1.0 if x > 0 else (0.0 if x < 0 else 0.5)` w interpreterze; w `fm.fields.function` (`EXACT`), **brak w `fm.mask`/`fm.time`!** | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `hypot` | `upstream_3_12` | `function` | `(p, q float64) float64` | `EXACT` | `math.hypot(p, q)` w interpreterze; w `fm.time` jako `sqrt(p*p + q*q)` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `ilogb` | `upstream_3_12` | `function` | `(x float64) int` | `EXACT` | `math.frexp` / wykładnik dwójkowy w interpreterze -> `int` | Zwraca `int`. |
| `inf` | `upstream_3_12` | `const` | `float64`, def=`+Inf` | `EXACT` | `math.inf` (używane głównie w `XRange(-inf, inf)`!) | W `XRange`/`YRange`/`ZRange` przycinane do granic `universe`. |
| `isInf` | `upstream_3_12` | `function` | `(f float64, sign int) bool` | `EXACT` | Sprawdzenie `math.isinf(f)` oraz znaku w interpreterze | Zgodne z `math.IsInf` Go. |
| `isNaN` | `upstream_3_12` | `function` | `(f float64) bool` | `EXACT` | `math.isnan(f)` w interpreterze | Zgodne z `math.IsNaN` Go. |
| `j0` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | Czysto-pythonowa funkcja Bessela $J_0(x)$ w `stdlib.py` (dla stałych); brak opkodu w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `j1` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | Czysto-pythonowa funkcja Bessela $J_1(x)$ w `stdlib.py`; brak opkodu w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `jn` | `upstream_3_12` | `function` | `(n int, x float64) float64` | `EXACT` | Czysto-pythonowa funkcja Bessela $J_n(x)$ (rekurencja Millera w dół dla stabilności); brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `ldexp` | `upstream_3_12` | `function` | `(frac float64, exp int) float64` | `EXACT` | `math.ldexp(frac, exp)` w interpreterze | Pełna zgodność z Go. |
| `log` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.log(x)` / `log(x)` w `fm.mask`/`fm.time` | Logarytm naturalny $\ln(x)$. |
| `log10` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.log10(x)` w interpreterze; w `fm.time` jako `log(x) / log(10.0)` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `log1p` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.log1p(x)` w interpreterze; w `fm.time` jako `log(1.0 + x)` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `log2` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.log2(x)` w interpreterze; w `fm.time` jako `log(x) / log(2.0)` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `logb` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | Ekstrakcja wykładnika zmiennoprzecinkowego w `stdlib.py` | Zgodne z `math.Logb`. |
| `max` | `upstream_3_12` | `function` | `(x, y float64) float64` | `EXACT` | `max(x, y)` w interpreterze i w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `min` | `upstream_3_12` | `function` | `(x, y float64) float64` | `EXACT` | `min(x, y)` w interpreterze i w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `mod` | `upstream_3_12` | `function` | `(x, y float64) float64` | `EXACT` | `math.fmod(x, y)` w interpreterze; brak opkodu w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `Mu0` | `upstream_3_12` | `const` | `float64`, `T*m/A`, `4*pi*1e-7` | `EXACT` | `4e-7 * math.pi` | Uwaga: `fullmag` nie eksportuje `fm.mu0` jako skrótu — emitować `4e-7 * math.pi`. |
| `norm` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `(1.0 / math.sqrt(2.0 * math.pi)) * math.exp(-0.5 * x * x)` w interpreterze; w `fm.time` rozwinięte algebraicznie | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `now` | `upstream_3_12` | `function` | `() time.Time` | `HARNESS` | `Mx3Time` oparte na `time.monotonic()` / `time.time()` | Służy do pomiarów czasu w testach i benchmarkach. |
| `pi` | `upstream_3_12` | `const` | `float64`, `math.Pi` | `EXACT` | `math.pi` (lub `pi` w `fm.mask`/`fm.time`) | Niewrażliwe na wielkość liter w MuMax3. |
| `pow` | `upstream_3_12` | `function` | `(x, y float64) float64` | `EXACT` | `math.pow(x, y)` w interpreterze; w `fm.mask`/`fm.time` jako `(x) ** (y)` | Operator `**` jest wspierany w AST `field_expr.v1`. |
| `pow10` | `upstream_3_12` | `function` | `(n int) float64` | `EXACT` | `10.0 ** n` w interpreterze | Zgodne z `math.Pow10` Go. |
| `rand` | `upstream_3_12` | `function` | `() float64` | `EXACT` | `rng.random()` w `rng_state` interpretera | Ziarno ustawiane przez `randSeed`. |
| `randExp` | `upstream_3_12` | `function` | `() float64` | `EXACT` | `rng.expovariate(1.0)` w `rng_state` interpretera | Średnia = `1.0`. |
| `randInt` | `upstream_3_12` | `function` | `(upper int) int` | `EXACT` | `rng.randrange(0, upper)` (gdy `upper > 0`) w `rng_state` interpretera | Zgodne z `rng.Int() % upper`. |
| `randNorm` | `upstream_3_12` | `function` | `() float64` | `EXACT` | `rng.gauss(0.0, 1.0)` w `rng_state` interpretera | Rozkład normalny $N(0, 1)$. |
| `randSeed` | `upstream_3_12` | `function` | `(seed int)` | `EXACT` | `rng.seed(seed)` w `rng_state` interpretera | Zależne od uruchomienia skryptu. |
| `remainder` | `upstream_3_12` | `function` | `(x, y float64) float64` | `EXACT` | `math.remainder(x, y)` w interpreterze; brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `Sign` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `1.0 if x > 0 else (-1.0 if x < 0 else 0.0)` w interpreterze; brak opkodu w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `sin` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.sin(x)` / `sin(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `sinc` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `1.0 if x == 0 else math.sin(x) / x` w interpreterze; dla `sinc(2*pi*f*(t-t0))` w `B_ext` -> **`fm.SincPulse(cutoff_hz=f, t0=t0)`** | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `since` | `upstream_3_12` | `function` | `(t time.Time) time.Duration` | `HARNESS` | `Mx3Duration` z różnicy czasów | Służy do benchmarków (`Since(t0).Seconds()`). |
| `sinh` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.sinh(x)` / `sinh(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `sprint` | `upstream_3_12` | `function` | `(a ...interface{}) string` | `HARNESS` | Formatowanie ciągów w stylu Go `fmt.Sprint` w `stdlib.py` | Używane w opisach `Expect` / nazwach plików. |
| `sprintf` | `upstream_3_12` | `function` | `(format string, a ...interface{}) string` | `HARNESS` | Formatowanie C-style `%06d`, `%.3f`, `%g`, `%s`, `%v` w `stdlib.py` | Często w dynamicznych etykietach `SaveAs`/`Expect`. |
| `sqrt` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.sqrt(x)` / `sqrt(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `tan` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.tan(x)` / `tan(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `tanh` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `math.tanh(x)` / `tanh(x)` w `fm.mask`/`fm.time` | Obsługiwane w `field_expr.v1`. |
| `true` | `upstream_3_12` | `const` | `bool`, def=`true` | `EXACT` | `True` | Niewrażliwe na wielkość liter w MuMax3. |
| `trunc` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | `float(math.trunc(x))` w interpreterze; brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `y0` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | Czysto-pythonowa funkcja Bessela drugiego rodzaju $Y_0(x)$ w `stdlib.py`; brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `y1` | `upstream_3_12` | `function` | `(x float64) float64` | `EXACT` | Czysto-pythonowa funkcja Bessela $Y_1(x)$ w `stdlib.py`; brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `yn` | `upstream_3_12` | `function` | `(n int, x float64) float64` | `EXACT` | Czysto-pythonowa funkcja Bessela $Y_n(x)$ (rekurencja w górę); brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |
| `int` | `fork_origin_master` | `function` | `(x float64) int` | `EXACT` | `fork_int(x)` w `stdlib.py`: przyciąganie 4-ULP (`math.nextafter`), następnie `math.trunc(x)` | Odrzuca `NaN`/`Inf` i przepełnienie. |
| `round` | `fork_origin_master` | `function` | `(x float64) float64` | `EXACT` | Zaokrąglenie `half away from zero` zgodne z `math.Round` Go w `stdlib.py`; brak w `fm.time` | Ewaluowane dokładnie w `stdlib.py` w czasie interpretacji; w wyrażeniach zależnych od `t` obowiązuje limit 16 funkcji `fm.time` (`field_expr.v1`). |

---

### 4.10 Testy, logowanie, narzędzia i dyrektywy kompilatora (`testing_utility`: 7 upstream + 1 fork = 8)

| Symbol | Pochodzenie | Kind | Sygnatura / Jednostka / Domyślna | Status | Odpowiednik Fullmag Python DSL (lub klasyfikacja luki) | Uwagi / Pułapki |
|---|---|---|---|---|---|---|
| `Exit` | `upstream_3_12` | `function` | `()` | `HARNESS` | Zatrzymuje dalszą interpretację skryptu w interpreterze (z ostrzeżeniem, że `Exit()` ucięło dalsze linie) | W korpusie 176 testów występuje 0 razy. |
| `Expect` | `upstream_3_12` | `function` | `(msg string, have, want, maxError float64)` | `HARNESS` | Zapisywane w `harness` (nie wpływa na fizykę) | Wywołanie `have` może wyzwolić ewaluację `ScalarValue`. |
| `ExpectB` | `upstream_3_12` | `function` | `(msg string, have, want bool)` | `HARNESS` | Zapisywane w `harness` (w tym dla `ExpectB("...", Relax(), true)`) | Interpreter wykonuje argument `have`, więc `Relax()` / `Minimize()` w środku zostaje zarejestrowane jako etap! |
| `ExpectV` | `upstream_3_12` | `function` | `(msg string, have, want Vector, maxErr float64)` | `HARNESS` | Zapisywane w `harness` | Najczęstsza asercja wektorowa w testach MuMax3 (57/176 plików). |
| `Fprintln` | `upstream_3_12` | `function` | `(filename string, msg ...interface{})` | `HARNESS` | Rejestrowane w `harness` bez zapisu na dysk w czasie translacji | Bezpieczne piaskowanie — brak modyfikacji systemu plików. |
| `Print` | `upstream_3_12` | `function` | `(msg ...interface{})` | `HARNESS` | Zapisywane w `harness` / buforze diagnostycznym | Pominięta konwersja typów jak w `call.go:35-46`. |
| `source` | `upstream_3_12` | `compiler_directive` | `(filename string)` | `EXACT` | Włączanie w czasie parsowania przy `resolve_source_directives=True` w granicach katalogu źródłowego (`is_relative_to`) | **Czułe na wielkość liter!** (`Source(...)` nie działa). W API bez dostępu do dysku trafia jako nierozwiązany `SourceDirective` do `unsupported`. |
| `RunShell` | `fork_origin_master` | `function` | `(command string)` | `UNSUPPORTED_IN_FULLMAG` | **Zablokowane ze względów bezpieczeństwa** — brak wykonania powłoki na hoście | Nigdy nie uruchamia `subprocess`/`os.system`; zawsze raportowane w `unsupported`. |

---

## 5. Przykłady pełnej translacji end-to-end

Poniżej zestawiono cztery reprezentatywne przykłady ilustrujące pełną ścieżkę przekształcenia `.mx3 -> Fullmag Python DSL` wraz z egzekwowaniem reguł z sekcji 2 i 4.

### Przykład 1: Standard Problem 4 (`external_solvers/3/test/standardproblem4.mx3`)

**Wejście `.mx3` (skrócone do kluczowych linii):**
```go
setgridsize(128, 32, 1)
setcellsize(500e-9/128, 125e-9/32, 3e-9)
Msat  = 1600e3
Aex   = 13e-12
E_total.get()
Msat  = 800e3
alpha = 0.02
m     = uniform(1, .1, 0)
relax()
save(m)
TOL := 1e-5
expectv("m", m.average(), vector(0.9669684, 0.1252732, 0), TOL)
tableautosave(10e-12)
autosave(m, 100e-12)
autosnapshot(m, 50e-12)
B_ext = vector(-24.6E-3, 4.3E-3, 0)
run(1e-9)
expectv("m", m.average(), vector(-0.9846124, 0.1260409, 0.0432712), TOL)
```

**Kluczowe reguły zastosowane w translacji:**
- `E_total.get()` (linia 13 przed etapem) -> trafia do `unsupported` jako statyczne zapytanie o energię przed rozwiązaniem.
- Nadpisanie `Msat = 800e3` przed pierwszym `relax()` aktualizuje wartość stanu bazowego do `800e3`.
- `expectv(...)` -> trafia do `harness` (zero utraty fizyki).
- `relax()` -> `add_relax(...)` bez przestarzałego `dt="auto"`, po czym `save(m)` -> `add_save_state(...)`.
- Zmiana `B_ext` przed `run(1e-9)` realizowana jawnym napędem (`RegionalFieldDrive` + `add_field_drive`, aby odzwierciedlić kolejność etapów po relaksacji bez pola!).

**Wyjście Fullmag Python DSL:**
```python
# NOT TRANSLATED -- 1 statement:
#   line 13: E_total.get()
#     reason: static scalar query E_total.get() before simulation cannot be evaluated during translation
import fullmag as fm

study = fm.study("standardproblem4")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")

study.universe(mode="manual", size=(5e-07, 1.25e-07, 3e-09), center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.cell(3.90625e-09, 3.90625e-09, 3e-09)

body = study.geometry(fm.Box(size=(5e-07, 1.25e-07, 3e-09), name="body"), name="body")
body.Ms = 800000.0
body.Aex = 1.3e-11
body.alpha = 0.02
body.m = fm.texture.uniform(1.0, 0.1, 0.0)

study.exchange()
study.demag()
study.solver(integrator="rk45", max_err=1e-5, dt_initial=1e-15, dt_max=1e-11)

b_ext_stage1 = fm.RegionalFieldDrive(
    id="b_ext_stage_1",
    name="b_ext_stage_1",
    target=fm.FieldTarget.global_domain(),
    amplitude_B_T=0.02497298540423231,
    direction=(-0.9850644460602488, 0.17218607796514357, 0.0),
    spatial_profile=fm.UniformFieldProfile(),
    waveform=fm.Constant(),
)

study.stages.add_relax(
    algorithm="llg_overdamped",
    tolT=1e-6,
    max_steps=100000,
    relax_alpha=1.0,
    max_err=1e-7,
    dt_min=1e-15,
    dt_max=8.38119350402246e-13,
)
study.stages.add_save_state(artifact_name="m_stage_1")
study.tableautosave(1e-11, quantities=["time", "step", "mx", "my", "mz", "E_total"])
study.save("m", every=1e-10)
study.snapshot("m", every=5e-11)
study.stages.add_field_drive(b_ext_stage1)
study.stages.add_run(1e-09)
```

---

### Przykład 2: Regiony, zmienne DMI i skyrmion (`DefRegion`, `Dind`, `BlochSkyrmion`, `TableAdd`)

**Wejście `.mx3`:**
```go
N := 64
setgridsize(N, N, 1)
c := 1.15e-9 / 2
d := 1.15e-9
setcellsize(c, c, d)

defregion(1, xrange(-inf, 0))
defregion(2, yrange(-inf, 0))

Aex   = 20e-12
Ku1   = 5.9e5
Msat  = 6e5
AnisU = vector(0, 0, 1)
Dind.setRegion(1, 2e-3)
Dind.setRegion(2, -3e-3)

m = blochskyrmion(1, -1)
tableAdd(E_total)
tableAutosave(1e-12)
run(10e-12)
```

**Kluczowe reguły zastosowane w translacji:**
- `xrange(-inf, 0)` / `yrange(-inf, 0)` zostają przycięte do granic `universe` i zamienione na `fm.Box(...).translate(...)` (dozwolone w `ObjectRegion`, **pułapka #8**).
- Ponieważ ustawiono parametry na regionie, emitowane jest **`reg.material_transition(kind="sharp")`** (**pułapka #7**).
- `alpha` nie ustawiono -> jawnie emitowane **`body.alpha = 0.0`** (**pułapka #6**).
- `blochskyrmion(1, -1)` otrzymuje jawne, zsyntetyzowane `radius` i `wall_width = 8 * c` (**pułapka #5**).
- `tableAdd(E_total)` było przed `tableAutosave(1e-12)` i dotyczyło skalara globalnego -> przeniesione jako `"e_total"` do `quantities=[...]` w `study.tableautosave(...)` (**pułapka #13**).

**Wyjście Fullmag Python DSL:**
```python
import fullmag as fm

study = fm.study("dmi_regions_skyrmion")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")

study.universe(mode="manual", size=(3.68e-08, 3.68e-08, 1.15e-09), center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.cell(5.75e-10, 5.75e-10, 1.15e-09)

body = study.geometry(fm.Box(size=(3.68e-08, 3.68e-08, 1.15e-09), name="body"), name="body")
body.Ms = 600000.0
body.Aex = 2e-11
body.alpha = 0.0  # alpha omitted in .mx3; MuMax3 default is 0.0
body.Ku1 = 590000.0
body.anisU = (0.0, 0.0, 1.0)
# BlochSkyrmion(1, -1): synthesized radius and wall_width=8*dx required by Fullmag
body.m = fm.texture.bloch_skyrmion(radius=9.2e-09, wall_width=4.6e-09, chirality=1, core_polarity=-1)

reg_1 = body.add_region("region_1", fm.Box(size=(1.84e-08, 3.68e-08, 1.15e-09)).translate((-9.2e-09, 0.0, 0.0)))
reg_1.material.Dind = 0.002
reg_1.material_transition(kind="sharp")

reg_2 = body.add_region("region_2", fm.Box(size=(3.68e-08, 1.84e-08, 1.15e-09)).translate((0.0, -9.2e-09, 0.0)))
reg_2.material.Dind = -0.003
reg_2.material_transition(kind="sharp")

study.exchange()
study.demag()
study.solver(integrator="rk45", max_err=1e-5, dt_initial=1e-15, dt_max=1e-11)

study.tableautosave(1e-12, quantities=["time", "step", "mx", "my", "mz", "e_total"])
study.stages.add_run(1e-11)
```

---

### Przykład 3: Napęd przestrzenno-czasowy (`B_ext.Add(mask, expr)` z pętlą `for j` i `timedep3Region`)

**Wejście `.mx3`:**
```go
Nx := 32
Ny := 32
setgridsize(Nx, Ny, 1)
c := 4e-9
setcellsize(c, c, c)
Msat = 860e3
Aex  = 13e-12
alpha = 0.2
m = uniform(1, 1, 0)

mask := newVectorMask(Nx, Ny, 1)
for i := 0; i < Nx; i++ {
    for j := 0; j < Ny; j++ {
        r := index2coord(i, j, 0)
        mask.setVector(i, j, 0, vector(0.0, 0.0, 1e-3*cos(2*pi*r[0]/(32*c))))
    }
}
f := 1e9
B_ext.add(mask, sin(2*pi*f*t))
run(0.2e-9)
```

**Kluczowe reguły zastosowane w translacji:**
- Wewnątrz `for j := 0` zmienna lokalna `j` bezpiecznie przysłania globalne `J` (shadowing leksykalny).
- `NewVectorMask` + `Index2Coord` + `SetVector` tworzą `study.new_vector_mask(...)` wypełnioną w czasie translacji (lub odtworzoną pętlą w wygenerowanym skrypcie), a `B_ext.add(mask, sin(2*pi*f*t))` wiąże ją z `fm.time(...)` na `MaskAntenna` (`study.add_simpleantenna.arbitrary_mask(...)`) — pamiętając, że w MuMax3 `.Add` nie zamraża zmiennych spoza `t` przed pierwszym wywołaniem etapu!

**Wyjście Fullmag Python DSL (schemat kanoniczny):**
```python
import math
import fullmag as fm

study = fm.study("b_ext_add_time")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")

study.universe(mode="manual", size=(1.28e-07, 1.28e-07, 4e-09), center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.cell(4e-09, 4e-09, 4e-09)

body = study.geometry(fm.Box(size=(1.28e-07, 1.28e-07, 4e-09), name="body"), name="body")
body.Ms = 860000.0
body.Aex = 1.3e-11
body.alpha = 0.2
body.m = fm.texture.uniform(1.0, 1.0, 0.0)

def _b_ext_time_1(t, p_f=1000000000.0):
    return math.sin(2.0 * math.pi * p_f * t)

mask_1 = study.new_vector_mask(size=(32, 32, 1), cell=(4e-09, 4e-09, 4e-09))
for ix in range(32):
    x = mask_1.index2coord(ix, 0, 0)[0]
    bz = 0.001 * math.cos(2.0 * math.pi * x / 1.28e-07)
    for iy in range(32):
        mask_1.set_vector(ix, iy, 0, (0.0, 0.0, bz))

ant_1 = study.add_simpleantenna.arbitrary_mask("global", name="b_ext_add_1")
ant_1.add(mask_1, fm.time(_b_ext_time_1, p_f=1000000000.0), name="term_1")
study.field_drives.add(ant_1)

study.exchange()
study.demag()
study.solver(integrator="rk45", max_err=1e-5, dt_initial=1e-15, dt_max=1e-11)
study.stages.add_run(2e-10)
```

---

### Przykład 4: Pętla wieloetapowa z polami, STT i raportowaniem luk (`spin_torque_sweep.mx3` + `closure.mx3`)

**Wejście `.mx3` (`apps/control-room/src/modules/start/model/__fixtures__/mx3/spin_torque_sweep.mx3`):**
```go
SetGridSize(32, 32, 4)
SetCellSize(3.125e-9, 3.125e-9, 2.5e-9)

DefRegion(1, Circle(60e-9))
Msat = 800e3
Aex = 13e-12
alpha = 0.1
Xi = 0.05
Pol = 1
J = vector(1e12, 0, 0)
Temp = 300
m = Vortex(1, 1)

ext_makegrains(40e-9, 256, 0)
Relax()
for i := 0; i < 3; i++ {
    B_ext = vector(i*1e-3, 0, 0)
    Run(1e-9)
}
Run(2e-9)
```

**Kluczowe reguły zastosowane w translacji:**
- `ext_makegrains(40e-9, 256, 0)` nie ma odpowiednika w Fullmag -> **jawnie trafia do `unsupported`** i nagłówka `# NOT TRANSLATED`.
- `DefRegion(1, Circle(60e-9))` -> `Cylinder(radius=30e-9, height=10e-9)` (**pułapka #2 i #8**).
- `Xi`, `Pol`, `J` -> `fm.ZhangLiSTT(current_density=(1e12, 0.0, 0.0), degree=1.0, xi=0.05, id="stt_zhang_li", target=fm.RegionRef("body"), lande_g=2.0, operator_version="zl_mumax3_central_v1")` (**pułapka #12**).
- `Temp = 300` -> `study.thermal_noise(300.0, seed=None)` (**pułapka #11**).
- Pętla `for i := 0; i < 3; i++` rozwija się deterministycznie na 3 kolejne etapy z aktualizacją pola (`add_field_drive` / `update_field_drive`) oraz końcowy `add_run(2e-9)`.

**Wyjście Fullmag Python DSL:**
```python
# NOT TRANSLATED -- 1 statement:
#   line 16: ext_makegrains(40e-9, 256, 0)
#     reason: ext_makegrains has no Voronoi grain tessellation equivalent in Fullmag
import fullmag as fm

study = fm.study("spin_torque_sweep")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")

study.universe(mode="manual", size=(1e-07, 1e-07, 1e-08), center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.cell(3.125e-09, 3.125e-09, 2.5e-09)

body = study.geometry(fm.Box(size=(1e-07, 1e-07, 1e-08), name="body"), name="body")
body.Ms = 800000.0
body.Aex = 1.3e-11
body.alpha = 0.1
body.m = fm.texture.vortex(circulation=1, core_polarity=1, core_radius=6.25e-09)

reg_1 = body.add_region("region_1", fm.Cylinder(radius=3e-08, height=1e-08))

study.exchange()
study.demag()
study.thermal_noise(300.0, seed=None)
study.spin_torque(
    fm.ZhangLiSTT(
        current_density=(1e12, 0.0, 0.0),
        degree=1.0,
        xi=0.05,
        id="stt_zhang_li",
        target=fm.RegionRef("body"),
        lande_g=2.0,
        operator_version="zl_mumax3_central_v1",
    )
)
study.solver(integrator="rk45", max_err=1e-5, dt_initial=1e-15, dt_max=1e-11)

study.stages.add_relax(
    algorithm="llg_overdamped",
    tolT=1e-6,
    max_steps=100000,
    relax_alpha=1.0,
    max_err=1e-7,
    dt_min=1e-15,
    dt_max=8.38119350402246e-13,
)

# Loop iteration 0: B_ext = (0.0, 0.0, 0.0)
study.stages.add_run(1e-09)

# Loop iteration 1: B_ext = (0.001, 0.0, 0.0)
b_ext_iter_1 = fm.RegionalFieldDrive(
    id="b_ext_sweep",
    name="b_ext_sweep",
    target=fm.FieldTarget.global_domain(),
    amplitude_B_T=0.001,
    direction=(1.0, 0.0, 0.0),
    spatial_profile=fm.UniformFieldProfile(),
    waveform=fm.Constant(),
)
study.stages.add_field_drive(b_ext_iter_1)
study.stages.add_run(1e-09)

# Loop iteration 2: B_ext = (0.002, 0.0, 0.0)
b_ext_iter_2 = fm.RegionalFieldDrive(
    id="b_ext_sweep_2",
    name="b_ext_sweep_2",
    target=fm.FieldTarget.global_domain(),
    amplitude_B_T=0.002,
    direction=(1.0, 0.0, 0.0),
    spatial_profile=fm.UniformFieldProfile(),
    waveform=fm.Constant(),
)
study.stages.remove_field_drive("b_ext_sweep")
study.stages.add_field_drive(b_ext_iter_2)
study.stages.add_run(1e-09)

study.stages.add_run(2e-09)
```
