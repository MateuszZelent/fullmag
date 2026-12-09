<!-- modal-consistent-static-exchange-r2-20261208 -->
(modal-consistent-static-exchange-r2)=
## Consistent Static Exchange (R-2) Wiring and MTJ Lumped-Mass Guard

For non-MTJ shared-domain FEM modal solves with exchange enabled (`plan.enable_exchange == true` and
`!mtj_interfaces_require_modal_extension(plan)`), `build_native_shared_domain_modal_problem` in
`crates/fullmag-runner/src/fem/eigen_shared_domain.rs` now sets
`MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE` (`1 << 4`, matching
`FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE` in `fullmag-fem-sys`).

### Discrete operator formulation (SI units)

Let $K^{\mathrm{ex}}_{ij} = \int_{\Omega_m} 2 A_{\mathrm{ex}}(\mathbf{r}) \nabla N_i \cdot \nabla N_j\,\mathrm{d}V$
($[\mathrm{J}]$) denote the $P_1$ exchange stiffness matrix, $R_{\mathrm{ex},i} = \sum_j K^{\mathrm{ex}}_{ij}\mathbf{m}_{0,j}$
($[\mathrm{J}]$) the nodal exchange residual, and $V_i = \int_{\Omega_m} N_i\,\mathrm{d}V$ ($[\mathrm{m}^3]$)
the lumped nodal volume (summed over periodic equivalence classes $c$ on periodic meshes). The exact
second variation of the discrete $P_1$ exchange energy $E_{\mathrm{ex}} = \tfrac{1}{2}\sum_{i,j} K^{\mathrm{ex}}_{ij} (\mathbf{m}_i\cdot\mathbf{m}_j)$
on $(S^2)^N$ adds the exact diagonal restoring term

```{math}
:label: eq-modal-r2-consistent-static-exchange
\Delta A_{qq,ii}^{\mathrm{ex,stat}} = -(\mathbf{m}_{0,i}\cdot R_{\mathrm{ex},i})\,\mathbf{I}_2,
```

while subtracting the corresponding lumped static exchange field
$\mathbf{H}_{\mathrm{ex},i}^0 = -R_{\mathrm{ex},c(i)} / (\mu_0 M_{s,i} V_{c(i)})$ ($[\mathrm{A/m}]$)
from the static effective field entering the consistent $N_i N_j$ static field integral
$\int_{\Omega_m} \mu_0 M_s (\mathbf{m}_0\cdot\mathbf{H}_{\mathrm{non\text{-}ex}}^0) N_i N_j (\mathbf{e}_{i,\alpha}\cdot\mathbf{e}_{j,\beta})\,\mathrm{d}V$.
For uniform textures $R_{\mathrm{ex},i} = \mathbf{0}$ identically (no-op); for curved nonuniform textures
(e.g., antidot rims, vortices, domain walls), discrete exchange Goldstone invariance is preserved to
machine precision.

### MTJ lumped-mass / DG0 double-counting guard

In `backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp`
(`assemble_native_magnetic_a_qq`), `consistent_static_exchange` is explicitly gated on
`!use_lumped_mass && dg0_ms == nullptr` (and the consistent-mass branch initializes
`field_integral_h_eff0` from `mtj_extension->volume_only_h_eff0_xyz` when present). Because lumped-mass
MTJ assembly already evaluates $\mu_0 M_s V_i (\mathbf{m}_{0,i}\cdot \mathbf{H}_{\mathrm{eff},i}^0)$
lumped at each node, suppressing `consistent_static_exchange` under `FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS`
prevents double-counting static exchange.

### Verification summary (2026-12-08)

- **Rust unit suite (`fullmag-runner`):** `408/408` `fem::eigen` tests pass, including
  `shared_domain_modal_payload_wires_consistent_static_exchange_flag` (exchange-on, exchange-off, and MTJ guard).
- **C++ contract test (`fem_poisson_airbox_shared_domain_contract`, CUDA `sm_89` + MFEM + SLEPc):**
  all assertions pass, including `audit_r2_consistent_static_exchange_goldstone_zero_mode` and the new
  lumped-mass MTJ no-double-counting check (`<= 1e-12` relative difference).
- **A/B Py antidot FMR benchmark (`k0_poisson_airbox_cpu_schur_slepc`, `f64`, 28 modes):**
  - `h_edge = 30 nm` (`1L`): M1 edge doublet shifts `5.4136 / 5.4361 → 5.3314 / 5.3597 GHz` (`-82.2 / -76.4 MHz`, `-1.5%`) toward FEM-TD (`3.871 GHz`), bulk M3 shifts `< 5 MHz` (`<= 3.10e-13` max residual, `8.9–9.0e-16` on M1).
  - `h_edge = 10 nm` (`1L`): M1 edge doublet shifts `4.7060 / 4.7382 → 4.6628 / 4.6945 GHz` (`-43.2 / -43.7 MHz`, `-0.92%`) toward FEM-TD (`4.257 GHz`), bulk M3 shifts `< 4 MHz`, all 28 modes `6.39e-16–3.36e-15` coupled residual.
- **Scope boundary:** Applies to FEM shared-domain `k = 0` and Floquet modal assembly (CPU SLEPc/MUMPS and GPU cuDSS share `assemble_native_magnetic_a_qq`). FDM solvers are unaffected.

<!-- scene-pbc-roundtrip-contract-20261005 -->
(scene-pbc-roundtrip-contract)=
## Zachowanie jawnej periodyczności podczas eksportu dokumentu sceny

Regresja po integracji mastera wykazała utratę `study.pbc(x=True, y=True)`
w trasie Python → builder → SceneDocument → Python, mimo zachowania
`EigenStudy` i jego `FloquetBC`. Nota poprzedza naprawę transportu danych.
Nie zmienia istniejących równań, znaku fazy, operatorów ani reguł legalności
backendu z noty [0710](0710-periodic-and-floquet-boundary-conditions.md).

Jawne PBC modelu oraz dynamiczne `FloquetBC` pozostają odrębnymi wejściami.
Eksport nie może odtwarzać osi PBC przez zgadywanie z wektora k, nazwy modelu
lub dynamicznych par Floqueta. Publiczny `study.pbc(...)` i istniejące
`ProblemIR.pbc` zachowują dotychczasową semantykę. Naprawa dodaje opcjonalne
pole `pbc` do buildera i `SceneStudyState`, używając istniejącego typu
`FdmPeriodicityIR` zamiast alternatywnej polityki.

| Pole transportu | Typ / domyślnie | SI | Walidacja i mapowanie |
| --- | --- | --- | --- |
| `builder.pbc`, `scene.study.pbc` | istniejący obiekt PBC lub `null`; brak oznacza brak polityki | 1 | Python `FdmPbc.to_ir()` → typed Rust `FdmPeriodicityIR` → `ProblemIR.pbc`; jawny `null` w override usuwa politykę |
| `pbc.axes` | trzy wartości `open`/`periodic` | 1 | zachowanie kolejności x/y/z; render jako jawne booleans `study.pbc(x=..., y=..., z=...)` |
| `pbc.demag` | `open`, `truncated_images`, `periodic_airbox_k0` | 1 | wartość zachowana; nie przełącza niejawnie realizacji lub urządzenia |
| `pbc.image_counts` | opcjonalne trzy nieujemne liczby całkowite | 1 | istniejąca semantyka `truncated_images`; renderer zachowuje jawne `images` |

Brak pola w starym dokumencie i `null` dekodują się do `None`. Nie ustawiamy
periodyczności domyślnie w otwartym modelu. Nieprawidłowe wartości muszą być
odrzucone przed eksportem zamiast zmienione na otwarte osie. Adaptery Rust
przekazują to samo pole w obie strony i do overrides. Python zachowuje je
w bezpośredniej trasie SceneDocument → ProblemIR dla prawidłowego modelu.
Pusty dokument sceny może przechowywać PBC jako stan authoringu, lecz nadal
nie tworzy wykonywalnego Problem/ProblemIR bez magnesów; istniejąca odmowa
pozostaje w mocy. Nie dodajemy sztucznej geometrii ani pustego modelu fizycznego.

FDM CPU/GPU nadal używają swoich istniejących reguł local/demag periodicity.
FEM CPU/GPU nadal wymagają właściwych operatorów i certyfikatów periodycznej
siatki; obecność pola authoring nie stanowi nowej capability ani kwalifikacji.
Requested intent pozostaje jawny, a resolved execution nie jest wyznaczane
przez adapter dokumentu. Nie ma zmiany schematu wyników ani fallbacku.

Kryteria odbioru: ponowne wczytanie obu eksportów zachowuje PBC, signed k,
FloquetBC, równoległość i output storage; osobne kontrole obejmują wartości
domyślne, null, images oraz odrzucenie błędnych danych. Native serde/adapters
i integracja API wymagają produkcyjnego buildu i dowodów runtime. Regresje
Rust przygotowuje się bez kompilacji testów jednostkowych.

| ID | Źródło i symbol | Odpowiedzialność | Dowód |
| --- | --- | --- | --- |
| source-scene-pbc-state | `crates/fullmag-authoring/src/scene.rs` + `SceneStudyState` | Typed optional PBC in authored study | source; runtime pending |
| source-scene-pbc-adapter | `crates/fullmag-authoring/src/adapters.rs` + `scene_document_to_script_builder` | Preserve PBC in the canonical Rust round-trip | source; native regression pending |
| source-scene-pbc-python | `packages/fullmag-py/src/fullmag/runtime/scene_document.py` + `build_scene_document_from_builder` | Preserve explicit PBC through Python scene adapters | interpreted regression |
| source-scene-pbc-script | `packages/fullmag-py/src/fullmag/runtime/script_builder.py` + `render_scene_document_as_script` | Recreate editable public script without losing PBC | interpreted round-trip regression |

<!-- de-air-matrix231-observed-field-resolution-20261004 -->
(de-air-matrix231-observed-field-resolution)=
## Rzeczywista macierz siatki powietrza i rozdzielczość porównania pól

Na pakiecie FEM CPU/double #231 ze źródła
`4b34ec7b91dadb18ac87d7f8b98b3a2cf5c8f574` wykonano sześć prób
$k_y=+10,+25\,\mathrm{rad/\mu m}$ × air growth 1,3/1,15/1,075.
Pełne wejścia, pomiary, referencje i ograniczenia zawiera
[raport macierzy runtime #231](../raports/2026-10-04-de-air-matrix-runtime231.md).
To kontynuacja kontraktów `de-air-refinement-levels`,
`modal-equilibrium-field-replay-domain` i `modal-static-demag-replay-preimage`;
nie zmienia równań, operatorów ani tolerancji solvera.

Porównanie izoluje zmianę harmonogramu powietrza w rozdzielczości istniejącego
kontraktu odtwarzania stanu. Kanoniczne współrzędne i connectivity filmu są
zgodne, a maksymalna różnica surowych współrzędnych wynosi
$3{,}31\cdot10^{-24}\,\mathrm m$. Wszystkie siatki mają 396 węzłów
magnetycznych, 1476 tetraedrów filmu i cztery płaszczyzny przez grubość.
Cała siatka zmienia się z 6138/30012 do 10098/49692 węzłów/tetraedrów.
Maksymalna różnica składowej $m_0$ wynosi $4{,}79\cdot10^{-20}$.

Pomocniczy audyt v1 używał ad hoc progu
$\max(1\,\mathrm{A/m},|H|)\cdot10^{-12}$ i odrzucił porównanie
prawie zerowego pola statycznego demagu. Zachowano jego nieudany wynik i hash.
Audyt v2 używa istniejącego bezwzględnego progu replay
$10^{-8}\,\mathrm{A/m}$ z `build_shared_domain_linearization_state`
na odpowiadających sobie węzłach magnetycznych. Zmierzone maksima wynoszą
$3{,}62\cdot10^{-11}\,\mathrm{A/m}$ dla $H_{demag,0}$ oraz
$2{,}04\cdot10^{-9}\,\mathrm{A/m}$ dla $H_{eff,0}$.
To zgodność przy rozdzielczości kontraktu replay, bez twierdzenia o dokładnej
równości pól, zgodności do roundoff albo ograniczeniu błędu częstotliwości.
Każdy run zachowuje niezależne sprawdzenie podpisów własnego stanu i siatki.

Residual pełnej postaci słabej zaakceptowanych modów mieści się między
$1{,}54\cdot10^{-11}$ i $2{,}48\cdot10^{-11}$ przy niezmienionym progu
$10^{-8}$. W najgęstszej z tych siatek odchylenie od otwartej referencji
grubościowej 1D/basis32 wynosi −0,0742% dla +10 oraz −0,3711% dla +25.
Kwadrat nakładania modów w spójnej masie P1 przekracza 0,9999996;
nie zastępuje to identyfikacji kompletnej gałęzi. Nie zmieniono tolerancji,
aby uzyskać akceptację solvera. Okna wszystkich sześciu prób pozostają
`not_certified`; zbieżność filmu, paddingu, pełnego widma i parytet GPU
pozostają OPEN. Przypadek jest jednorodnym filmem DE, nie geometrią COMSOL A1.

<!-- nearest-floquet-telemetry-consumer-20261004 -->
(nearest-floquet-telemetry-consumer)=
## Konsument pojedynczego świadectwa shifted KSP dla nearest

Nota poprzedza rozszerzenie interpretowanego konsumenta `de_shifted_ksp_trial.py` i diagnostycznego drivera DE/BV. Producent opisany w `nearest-floquet-telemetry-producer` już zapisuje istniejące pomiary; ich konsument ma odrzucać brakujące lub sprzeczne dane. Samo przyjęcie przez konsumenta nie dowodzi poprawności modów, zbieżności przestrzennej, pełnego widma ani zgodności COMSOL.

Nowa ścieżka dotyczy tylko jawnego trialu GMRES/FGMRES dla jednego niezerowego wektora i native adaptera `floquet_airbox_cpu_schur_slepc`. Świadectwo pochodzi z `sample_solver_diagnostics` o jednoznacznym indeksie. Globalny ostatni wynik, pomiar dla innego wektora, dane podokien oraz wyjątek `window_exhausted` nie mogą zastąpić tego świadectwa. Window zachowuje istniejący domyślny interfejs i odrębną ocenę podokien; obie ścieżki używają tej samej kontroli rzeczywistego residualu bez kopiowania kryterium lub tworzenia fikcyjnego podokna.

Konsument wymaga dodatnich kodów zakończenia EPS/KSP, rzeczywistej konfiguracji przed EPSSolve i po ostatnim solve (PC_RIGHT / NORM_UNPRECONDITIONED), dostępnych próbek, zgodnych liczników solve/measured/sample oraz zerowych liczników violation/unavailable/measurement failure. Sprawdza istniejące maksimum tolerance ratio i kryterium ostatniego solve'a względem RHS oraz zadanego rtol/atol. Nie zastępuje tego residualem rekurencyjnym. Konfiguracja requested/global/sample musi być zgodna, a wymiary EPS muszą pochodzić z dostępnego query. Brak telemetry w starszym runtime oznacza odrzucenie, nie dopisanie danych.

| Sterowanie lub pole | Typ / jednostka SI | Znaczenie i walidacja |
| --- | --- | --- |
| `spectral_target` | string, domyślnie `frequency_window`; $1$ | `nearest` wymaga dokładnie jednego niezerowego sample; inne wartości odrzucane |
| `target_frequency_hz` | finite positive number, dla nearest wymagane; $\mathrm{Hz}$ | zgodne z native target_frequency_hz; bool i brak odrzucane |
| `gmres_restart` | opcjonalny dodatni int; $1$ | rzeczywisty restart sample/global zgodny z jawnie żądanym; CLI używa istniejącej listy stringów |
| `eps_nev/ncv/mpd` | dodatnie int; $1$ | wymagane available query, ncv nie mniejsze od nev i mpd nie większe od ncv |
| `sample_index`, `k_vector_rad_m` | int i trzy finite numbers; $1$ i $\mathrm{m^{-1}}$ | binding konkretnego indeksu, znaku i osi DE/BV, bez global fallbacku |

Native status musi być `ok` i `solve_complete=true`, ale `spectrum_completeness=selected_only` oraz `window_complete=false` pozostają obowiązkowe. Nie nadajemy certyfikatu pełnego widma. Odrębne istniejące bramki CSV/spectrum, projected magnetic/potential/seam residualu, mesh, equilibrium i linearization pozostają aktywne. K0 nearest z jawnym trialem typu KSP pozostaje poza tym rozszerzeniem Floquet; dotychczasowy K0 window consumer zachowuje swoją trasę.

Publiczny stage-first Python DSL, ProblemIR, schematy ABI, fizyka i domyślne tolerancje nie zmieniają się. To internal FEM CPU trial admission i postsolve validation. FEM GPU: NOT VERIFIED; FDM CPU/GPU nie dotyczy tego producenta. Kryterium walidacji: interpretowane positive i negative fixtures dla wszystkich bindingów, typed/availability/failure/criterion przypadków, zachowanie dotychczasowych window testów i integracja drivera. Wykonanie native nowego producenta/konsumenta i kontrolowane nearest GMRES/FGMRES A/B pozostają NOT VERIFIED do nowego managed runtime oraz rzeczywistych artefaktów.

Zmiana drivera unieważnia przypięte hashe przygotowanego kontrolera air1,075. Przed kolejnym solve zachowujemy historyczne preparation/owner, oznaczamy poprzedni niewysłany plan jako superseded i przygotowujemy nową wersję z nowymi hashami/dry-run. Nie zmieniamy modelu air1,075, żadnego istniejącego wyniku ani receiptów; nowe obliczenia nadal wymagają admission storage.


<!-- nearest-floquet-telemetry-producer-20261004 -->
(nearest-floquet-telemetry-producer)=
## Diagnostyka rzeczywistego residualu pojedynczego solve'a Floqueta

Producent FEM CPU zapisuje rzeczywisty residual shifted KSP i kryterium względem normy RHS w podoknach `frequency_window` oraz samodzielnym `nearest`. Migawka opisana niżej zachowuje dodatkowo postęp monitora przy unwindzie twardego błędu. Dane te nie zmieniają równania Schura, normy, tolerancji, liczby modów ani kryterium akceptacji.

Prywatny formatter `floquet_shifted_ksp_diagnostics_json_fields` w `production_cpu_modal_eigen.cpp` serializuje wyłącznie pola `SLEPcTinyGyrotropicModalEigenResult`. Użycie wymaga rzeczywistego `solver_adapter=floquet_airbox_cpu_schur_slepc`. `production_window_diagnostics_json` i `solve_sparse_production_modal_payload` współdzielą ten formatter; single-k publikuje dane zarówno po sukcesie, jak po błędzie. Monitor odczytuje ostatni kod KSP wyłącznie wewnątrz callbacku działającego podczas solve. Formatter i ścieżka błędu po powrocie z EPSSolve nie odpytują PETSc. Brak obserwacji pozostaje jawny poprzez availability oraz `null`; nie odtwarzamy metryk z tolerancji żądania ani residualu rekurencyjnego.

| Obserwacja | Semantyka | SI / dostępność |
| --- | --- | --- |
| `shifted_ksp_configuration_before_eps` | rzeczywiste odczytane PC side i norm type przed EPSSolve, oddzielne od ostatniego solve'a | enumy $1$; obiekt albo `null` |
| `ksp_true_residual_criterion` | istniejące liczniki solve/measured/violation/unavailable i maksimum stosunku normy rzeczywistego residualu do wymaganej tolerancji | liczniki i ratio $1$; niefinitywne maksimum jako `null` |
| `ksp_last_true_residual_*`, `ksp_last_rhs_norm` | ostatnia rzeczywiście zmierzona norma residualu/RHS oraz względny residual z tego solve'a | normy mają jednostkę znormalizowanego algebraicznego RHS; względny residual $1$; availability zachowana |
| `ksp_final_residual` | norma skonfigurowana przez PETSc, nie zamiennik ponownie obliczonej normy rzeczywistej | jednostka zależy od skonfigurowanej normy; semantics zachowana |
| `ksp_monitor_progress` | zapisana w callbacku liczba obserwacji, ostatnia iteracja, rekurencyjna norma z monitora i ostatni zaobserwowany kod reason; `last_observed_reason_is_final=false` | phase `during_eps_solve`, source `petsc_ksp_monitor`; zero pozostaje znane, unavailable jako `null`/false |
| `ksp_*reason`, `eps_converged_reason` | odczytane kody zakończenia, nie domniemanie na podstawie statusu całego żądania | $1$; niedostępny kod jako `null` |
| `eps_dimensions_available`, `eps_nev/ncv/mpd` | odczytane wymiary EPS, nie wartości odtworzone z żądania | $1$; niedostępne jako `null` |

Normy i istniejące kryterium true-residual opisuje kanoniczny rozdział solvera poniżej; ta nota dodaje wyłącznie realizację publikacji. Publiczny stage-first Python DSL, ProblemIR, planner, ABI i domyślne ustawienia nie zmieniają się. Zapis `nearest` nadal oznacza `selected_only`, a `window_complete=false`: nie tworzymy podokna, certyfikatu pokrycia ani dowodu kompletności widma. Generic/K0 nearest nie otrzymuje telemetry Floqueta. FEM GPU pozostaje NOT VERIFIED dla tego rozszerzenia CPU; FDM CPU/GPU nie dotyczy tego producenta.

Zmieniona regresja produkcyjna przygotowuje kontrolowany `EPSSolve` failure fixture i sprawdza, że snapshot przetrwa obok niedostępnych końcowych query; kontrakt production sprawdza schemat oraz brak migawki w generic/K0. Interpretowany consumer terminalnego `RunError` zachowuje monitor i odrzuca sprzeczne availability albo final-query pola. Źródła i consumer zostały sprawdzone, lecz testów C++ nie kompilowano ani nie uruchamiano zgodnie z zakazem użytkownika. Native typecheck, managed build/runtime nowej migawki i fizyczna kwalifikacja pozostają NOT VERIFIED. Wcześniejszy producer/consumer nearest sprawdzono na pakiecie #231; nie dowodzi to wykonania dodanego później monitora. Nie wolno kwalifikować solvera na podstawie samej publikacji diagnostyki.


<!-- floquet-shifted-ksp-failure-progress-20261004 -->
(floquet-shifted-ksp-failure-progress)=
### Migawka postępu shifted KSP przy błędzie EPSSolve

Monitor PETSc shifted KSP podczas EPSSolve zapisuje do zwykłej pamięci liczbę
wywołań, ostatni numer iteracji, rekurencyjną normę residualu zgłoszoną przez
monitor oraz ostatni zaobserwowany kod KSP. Obiekt rozdziela phase
during_eps_solve, source petsc_ksp_monitor i ogólną dostępność od dostępności
każdego pola. Brak obserwacji daje null i availability=false; zmierzona wartość
zero pozostaje liczbą zero przy availability=true. Licznik wywołań jest znany
także jako zero, gdy monitor niczego nie zgłosił.

Rekurencyjny residual z monitora nie zastępuje residualu rzeczywistego i nie
certyfikuje solve. Kod 0 w last_observed_reason oznacza obserwowany stan
KSP_CONVERGED_ITERATING, a last_observed_reason_is_final pozostaje false.
Autorytatywne pomiary true residualu i ich liczniki nadal pochodzą z istniejącego
KSPPostSolve; końcowy KSP reason oraz skonfigurowana norma residualu są
publikowane wyłącznie z dotychczasowych zapytań po udanym EPSSolve. Po twardym
błędzie EPSSolve serializer otrzymuje wyłącznie skopiowane wartości snapshotu i
nie odpytuje EPS/ST/KSP ani operatorów podczas unwindu.

Migawka nie zmienia operatorów, GMRES/FGMRES, tolerancji, restartu, limitów
iteracji, preconditionera ani kryteriów akceptacji. Kontrola produkcyjnej
regresji, managed build i runtime pozostają do wykonania; do tego czasu dowód
runtime tej ścieżki jest NOT VERIFIED.
<!-- de-air-refinement-levels-20261004 -->
(de-air-refinement-levels)=
## Dalsze poziomy kontrolowanego zagęszczania powietrza DE

Nota poprzedza rozszerzenie wejścia diagnostycznego. Dwie zakończone próby air growth1,15 przy +10/+25 potwierdziły wkład siatki powietrza, ale nie jej zbieżność: [raport obu prób](../raports/2026-10-04-de-air-grading-two-points.md). Następny krok wymaga co najmniej dalszego poziomu przy niezmienionym filmie. Dla tej kontrolowanej sekwencji dopuszczamy cztery dokładne wartości stringów, bez swobodnego parametru i bez zmian domyślnego growth1,3:

```{math}
:label: eq-de-air-refinement-levels
r_n=1+0.3\,2^{-n},\qquad n\in\{0,1,2,3\}.
```

| Symbol | Znaczenie | SI |
| --- | --- | --- |
| $r_n$ | zadany współczynnik wzrostu warstw powietrza na poziomie kontrolnej sekwencji | $1$ |
| $n$ | indeks poziomu diagnostycznego, nie stopień wielomianu FEM | $1$ |

| Poziom | Dokładny string CLI/environment | Float w istniejącym DSL | Stan dowodu |
| ---: | --- | ---: | --- |
| 0 | `"1.3"` | 1.3 | historyczny baseline15; zbieżność OPEN |
| 1 | `"1.15"` | 1.15 | +10/+25 zaakceptowane, rzeczywista izolacja filmu/stanów PASS |
| 2 | `"1.075"` | 1.075 | źródła przygotowywane; wykonanie i izolacja NOT VERIFIED |
| 3 | `"1.0375"` | 1.0375 | źródła przygotowywane; wykonanie i izolacja NOT VERIFIED |

Równanie definiuje dyskretną sekwencję wyborów, nie produkcyjną regułę automatycznego refinementu ani ocenę błędu. Planer zachowuje poprzednią rekurencję {eq}`eq-de-air-grading-controlled-sequence`, seed5nm i cap100nm w L2/3. Mniejszy wzrost może zwiększyć liczbę warstw, pamięć i czas; nie gwarantuje gniazdowania siatek ani zbieżności częstotliwości. Nie wolno ekstrapolować rzędu dokładności z samego indeksu poziomu.

`FULLMAG_DE_SMOKE_AIR_GROWTH_RATE` i opcjonalny `--air-growth-rate` są bezwymiarowymi stringami z powyższej listy; domyślnie environment1,3, CLI brak override. Wartości niefinitywne, bool, liczby zamiast stringów i niezatwierdzone zapisy (np.1.0750) są odrzucane. Ograniczenia pozostają: single-k Damon–Eshbach, standalone input z pełnego `--model-ref`, bez grouped/parallel/BV. Przed przyjęciem wyniku cztery ścieżki requested/declaration/effective mesh growth muszą zgadzać się; nie zamieniamy tego na odczyt legacy grading.

Publiczny Python/IR, requested device i równania fizyczne nie zmieniają się: `StudyUniverseHandle.mesh` → `StudyUniverseConfig.to_dict` → `meta.runtime_metadata.study_universe.airbox_growth_rate` → `_study_universe_airbox_options` → `AirboxOptions.grading_ratio`. Istniejący przykład stage-first `examples/fem_de_smoke_numeric.py` zachowuje film, materiał, demag, Floquet, padding i tolerancje. Sterowanie diagnostyczne mapuje `AIR_GROWTH_RATE`, `_validate_air_growth_rate_request` i `validate_air_growth_rate_metadata` w source-map; dalsze poziomy wymagają nowego wersjonowanego inputu, nie nadpisania historycznej kapsuły.

FEM CPU: poziomy2/3 source przygotowywane i runtime NOT VERIFIED; przejdą niezależne postsolve i actual body/equilibrium/profile isolation. FEM GPU: brak dowodu tych prób, NOT VERIFIED. FDM CPU/GPU: nie dotyczy layered FEM airboxu; ich demag ma odrębną realizację. Nie wprowadzamy fallbacku, capability ani publicznej migracji.

Kryterium dalszej oceny: na +10/+25 porównać kolejne rzeczywiste częstotliwości, pełny residual i zmianę względem poprzedniego poziomu; skontrolować geometrię filmu, stan, air z-schedule i profile, zachowując raw artefakty oraz tożsamości runtime/model. Lepsza zgodność z open-air1D nie wystarcza do uznania zbieżności. Padding, body/thickness, mode-count, Γ full window, native serial/adaptive parity/zasoby, GUI, A1/COMSOL i integracja pozostają osobnymi otwartymi bramkami. Żadne obliczenie nie może omijać admission storage.

Poniższa starsza nota opisuje pierwszy etap1,3→1,15; aktualny zakres kontrolki rozszerza wyłącznie powyższa dyskretna lista.

<!-- de-air-grading-controlled-input-20261004 -->
(de-air-grading-controlled-input)=
## Kontrolowany eksperyment siatki powietrza DE — 4 października 2026

Ta nota poprzedza dodanie jawnego przełącznika **wejścia diagnostycznego**, bez zmiany równań LLG/Poissona, operatorów, publicznego DSL, schematu ProblemIR ani domyślnego buildu. Przykład `examples/fem_de_smoke_numeric.py` zachowuje domyślny wzrost 1,3. Nowa próba ma zmienić go na 1,15 przy +10 rad/µm. Model fizyczny i interpretacja Schura pozostają opisane w rozdziałach poniżej; odwołujemy się do ich równań zamiast tworzyć drugi właścicielski opis demagu.

### Parametr i realizacja

Istniejące publiczne `study.universe.mesh(maximum_element_growth_rate=...)` wyraża bezwymiarowy współczynnik wzrostu; `StudyUniverseHandle.mesh` i `_validate_mesh_control_values` odrzucają wartości niefinitywne i ≤1. Kontrola diagnostycznego fixture'u ogranicza wybór do stringów `"1.3"` i `"1.15"`, domyślnie `"1.3"`. CLI `--air-growth-rate` ma domyślnie brak override; jawne użycie wymaga nieparalelnego DE-SMOKE oraz wersjonowanego `--model-ref`. Nie jest to nowy parametr produkcyjnego solvera ani planner capability.

| Parametr | Typ / domyślnie | SI | Walidacja i znaczenie | Python → IR → realizacja |
| --- | --- | --- | --- | --- |
| `FULLMAG_DE_SMOKE_AIR_GROWTH_RATE` | string, `"1.3"` | $1$ | tylko `"1.3"`/`"1.15"`; błędne wejście odrzucane przed obliczeniem | fixture → istniejące `study.universe.mesh(maximum_element_growth_rate=...)` |
| `--air-growth-rate` | opcjonalny string, brak | $1$ | ten sam zakres; bez niejawnego override dla historycznego buildu/inputu lub grouped sweep | Compose environment → fixture; requested w run-request, resolved z bound mesh metadata |
| `study.universe.mesh(maximum_element_growth_rate=...)` | opcjonalny float, `None` | $1$ | finite >1; istniejący publiczny DSL, bez zmiany domeny | `StudyUniverseHandle.mesh` → `StudyUniverseConfig.to_dict()` → `meta.runtime_metadata.study_universe.airbox_growth_rate` → `_study_universe_airbox_options` → `AirboxOptions.grading_ratio` |

W trasie layered Box rzeczywisty planer `_box_airbox_layer_levels` zachowuje płaszczyzny filmu i buduje na zewnątrz sekwencję:

```{math}
:label: eq-de-air-grading-controlled-sequence
h_0=h_{\mathrm{inner}},\qquad
h_{j+1}=\min(r h_j,h_{\mathrm{outer}}).
```

| Symbol | Znaczenie | SI |
| --- | --- | --- |
| $h_0$ | pierwszy krok od interfejsu | $\mathrm{m}$ |
| $h_j$ | planowany krok warstwy powietrza o indeksie $j$ | $\mathrm{m}$ |
| $h_{\mathrm{inner}}$ | zadany rozmiar początkowy, tu 5 nm | $\mathrm{m}$ |
| $h_{\mathrm{outer}}$ | ograniczenie kroku, tu 100 nm | $\mathrm{m}$ |
| $r$ | współczynnik wzrostu, 1,3 lub 1,15 | $1$ |
| $j$ | indeks zewnętrznej warstwy, nie indeks materiału | $1$ |

Ostatni segment jest przycinany do fizycznej granicy airboxu. Równanie opisuje sekwencję z planera, a nie gwarancję rozmiaru każdej krawędzi tetra ani błędu modalnego. Publiczny punkt wejścia DSL pozostaje `fm.study(...)`; kompletny stage-first model znajduje się w istniejącym przykładzie DE-SMOKE. To zmiana istniejącego parametru wejścia, bez nowego konstruktora, eksportu ani migracji IR.

### Weryfikacja i granice

FEM CPU: eksperyment źródłowy jest przygotowywany; wykonanie i izolacja **NOT VERIFIED** do odczytu końcowych artefaktów. FEM GPU: ta kontrola CPU nie kwalifikuje GPU. FDM CPU/GPU: nie dotyczy layered FEM Poisson airboxu; ich demag ma odrębny właścicielski opis. Nie dodajemy fallbacku ani capability. Runtime/Python pochodzą z attested build228, natomiast samodzielny skrypt z pełnego SHA wejścia; obie tożsamości mają oddzielne hashe i pozostają w receiptach.

Warunki porównania: +10 rad/µm, film 40×40×10 nm, Ms800000 A/m, Aex1,3e−11 J/m, B0,1 T, M₀=x, k=y, PBC x/y, finite Dirichlet air padding2µm, L2/3; EPS/KSP1e−9, FGMRES restart8 i pełny residual1e−8. Zmieniamy wyłącznie $r$. Przed akceptacją sprawdzamy bound metadata dla rzeczywistego growth oraz zgodność źródeł, siatki, stanu, pełnego projected weak-form residualu, periodic seams i true KSP residual.

Po solve trzeba porównać rzeczywistą magnetyczną geometrię/connectivity (nie whole-mesh hash), 4 płaszczyzny filmu, magnetic equilibrium i profile, oraz zmierzyć zmianę air schedule. Jeżeli film lub stan również zmieni się, wynik nie izoluje powietrza. Nawet zaakceptowany residual nie oznacza zbieżności przestrzennej; zmniejszenie różnicy częstotliwości wspiera jedynie hipotezę zależności od air mesh dla tej próby. Pełna zbieżność airboxu, siatki, liczby modów, Γ pełnego okna, adaptive parity, GUI i A1 pozostają odroczone.

Mapa źródeł: `world.py:StudyUniverseHandle.mesh`, `world.py:StudyUniverseConfig.to_dict`, `asset_pipeline.py:_study_universe_airbox_options`, `_gmsh_swept.py:_box_airbox_layer_levels`; diagnostyczne wejście i driver są mapowane osobno w source-map. Raport źródłowy i hipotezy: [kontrola rozbieżności DE](../raports/2026-10-04-de-nonzero-discrepancy-source-scan.md). Te źródła dowodzą realizacji kontrolki; nie zastępują bramek fizycznych opisanych poniżej.

# FEM Poisson-Airbox Modal Eigenproblem

- Status: FEM CPU and FEM GPU `source_visible / unvalidated`; public physical
  bias-field sweep, native MFEM assembly and two-pass window certificates are
  implemented at source level, but no current-snapshot managed CPU/GPU
  qualification is available
- Owners: Fullmag FEM frequency-domain backend
- Last updated: 2026-11-24
- Related physics notes:
  - `0700-frequency-domain-linearized-llg.md`
  - `0800-fem-static-pbc-demag.md`
  - `0828-fem-frequency-domain-floquet-demag.md`
  - `0831-fem-dynamic-pencil-modal-response-and-krylov.md`
  - `0520-fem-robin-airbox-demag-bootstrap-reference.md`
- Related implementation plan:
  - `docs/plans/active/fd_sovler_masterplan/20_dynamic_solver_audit_revalidation_and_remediation.md`
- Related equilibrium-acceptance design:
  - `docs/superpowers/specs/2026-08-12-user-owned-relaxation-acceptance-for-eigensolve-design.md`

(problem-statement)=
## 1. Physical domain and problem statement

This note defines the first physically valid FEM modal eigensolve with dynamic
Poisson-airbox demagnetization. It is a `k=0`, alpha-zero, shared-domain
candidate around an accepted static equilibrium. The magnetic perturbation is
complex and tangent to the equilibrium; the scalar-potential perturbation lives
on the full magnetic-plus-airbox domain.

The topology-shaped PA-E1/PA-E4b payload is an algebraic test oracle only. It
is not a FEM Poisson-airbox model and must not be labeled production physics.

### Backend and device qualification boundary

| Solver | Device | Current state | Boundary |
|---|---|---|---|
| FEM | CPU | `source_visible / unvalidated` | The public sweep, request/shared-payload ABI v19, frozen legacy result ABI v18, native P1 assembly, Schur solver and two-pass window certificate exist in source. A managed antidot run reached native shared-domain assembly after one accepted relaxation, but did not produce a spectrum; physical K0-3 convergence and production evidence remain absent. |
| FEM | GPU | `source_visible / unvalidated` | The PETSc/SLEPc CUDA adapter and two-pass window certificate exist in source. Executed device residency, matrix-free convergence, parity, sanitizer, scaling and production evidence are open. |
| FDM | CPU | not applicable | FDM demagnetization has a separate canonical physics owner. |
| FDM | GPU | not applicable | FDM demagnetization has a separate canonical physics owner. |

## 2. Physical model

(governing-equations)=
### 2.1 Governing equations

Fullmag uses the $+\mathrm{i}\omega t$ convention and a tangent perturbation
$\delta\mathbf m=Tq$:

```{math}
:label: eq-poisson-airbox-modal-ansatz
\mathbf m(\mathbf r,t)=\mathbf m_0(\mathbf r)
 + \operatorname{Re}\!\left[\delta\mathbf m(\mathbf r)
   \exp(\mathrm{i}\omega t)\right],
\qquad
\delta\mathbf m=Tq,
\qquad
\mathbf m_0\cdot\delta\mathbf m=0,
\qquad
\delta\mathbf H_{\mathrm{demag}}=-\nabla\delta\phi .
```

With $\delta\mathbf M=M_s\delta\mathbf m$ in the magnetic region and zero in
the airbox, the scalar-potential problem on the shared domain
$D=\Omega_m\cup\Omega_{\mathrm{air}}$ is

In canonical ASCII notation, `D = Omega_m union Omega_air.` and
`delta_H_demag = -grad(delta_phi).`

```{math}
:label: eq-poisson-airbox-strong-form
\nabla\cdot\nabla\delta\phi
 = \nabla\cdot\delta\mathbf M
\quad\text{in }D,
\qquad
\delta\mathbf M=
\begin{cases}
M_s\delta\mathbf m,&\mathbf r\in\Omega_m,\\
0,&\mathbf r\in\Omega_{\mathrm{air}}.
\end{cases}
```

For a Robin approximation on the open exterior boundary
$\Gamma_{\mathrm{open}}$, the implemented weak form is

```{math}
:label: eq-poisson-airbox-weak-form
\int_{D}\nabla\psi\cdot\nabla\delta\phi\,\mathrm{d}V
 + \beta\int_{\Gamma_{\mathrm{open}}}\psi\,\delta\phi\,\mathrm{d}S
 = \int_{\Omega_m} M_s\,\delta\mathbf m\cdot\nabla\psi\,\mathrm{d}V .
```

The Robin term is excluded from periodic cuts. Dirichlet eliminates the
corresponding potential DOFs. Pure Neumann has a constant nullspace and alone
uses a mean-zero gauge. Fully periodic three-dimensional k=0 demagnetization
is unsupported until a macroscopic-field convention is defined.

```{math}
:label: eq-poisson-airbox-modal-block
\begin{aligned}
A_{qq}q+A_{q\phi}\phi &= \lambda B_{qq}q,\\
A_{\phi q}q+P\phi &= 0,\\
L_{\mathrm{eff}}q &= \lambda B_{qq}q,\qquad
L_{\mathrm{eff}}=A_{qq}-A_{q\phi}P^{-1}A_{\phi q},\\
\lambda&=\mathrm{i}\omega .
\end{aligned}
```

```{math}
:label: eq-poisson-airbox-coupling-signs
C_{\phi q}q
=\int_{\Omega_m}M_s(Tq)\cdot\nabla\psi\,\mathrm{d}V,
\qquad
A_{\phi q}=-C_{\phi q},
\qquad
A_{q\phi}=-\mu_0A_{\phi q}^{\mathsf T}
=\mu_0C_{\phi q}^{\mathsf T}.
```

For a pure-Neumann scalar block, the second row is augmented by $c\eta$ and
$c^{\mathsf T}\phi=0$. Robin and Dirichlet have no `eta` row.

The acceptance residuals are computed from the original, unscaled descriptor:

```{math}
:label: eq-poisson-airbox-full-residuals
\begin{aligned}
r_q&=A_{qq}q+A_{q\phi}\phi-\lambda B_{qq}q,\\
r_\phi&=A_{\phi q}q+P\phi+c\eta,\\
r_g&=c^{\mathsf T}\phi,\\
\epsilon_q&=\frac{\lVert r_q\rVert_2}
 {\lVert A_{qq}q\rVert_2+\lVert A_{q\phi}\phi\rVert_2
 +|\lambda|\lVert B_{qq}q\rVert_2+\delta_q},\\
\epsilon_\phi&=\frac{\lVert r_\phi\rVert_2}
 {\lVert A_{\phi q}q\rVert_2+\lVert P\phi\rVert_2
 +\lVert c\eta\rVert_2+\delta_\phi},\\
\epsilon_g&=\frac{|c^{\mathsf T}\phi|}
 {\lVert c\rVert_2\lVert\phi\rVert_2+\delta_g}.
\end{aligned}
```

The positive floors are block-specific representation constants:
$\delta_q$, $\delta_\phi$ and $\delta_g$ have the same units as their
respective denominators. They are not one dimensionless physical constant.

The managed real-scalar PETSc/SLEPc contract targets the imaginary-axis
eigenvalue through the named real-frequency rotation:

```{math}
:label: eq-poisson-airbox-rotated-pencil
\mathcal R(L)y=\omega\,\mathcal R(\mathrm{i}B_\alpha)y,
\qquad
\tau=\omega_{\mathrm{target}},
\qquad
\lambda=\mathrm{i}\omega .
```

The thin-film Kittel relation is an independent postsolve oracle, never an
assembly, equilibrium, target or acceptance input:

```{math}
:label: eq-poisson-airbox-kittel-oracle
\omega_{\mathrm{Kittel}}^2
=\gamma_0^2H_b\!\left(H_b+M_{\mathrm{eff}}\right),
\qquad
f_{\mathrm{Kittel}}=\frac{\omega_{\mathrm{Kittel}}}{2\pi}.
```

The relaxation stage, not eigensolve, owns physical equilibrium acceptance.
Its user-enabled torque-or-energy predicate, tie-breaker, and non-convergence
terminal reasons are defined only by {ref}`relaxation-stop-semantics`; this
note consumes the immutable completed-stage certificate and does not redefine
relaxation:

```{math}
:label: eq-poisson-airbox-relative-torque-diagnostic
\rho_\tau=
\frac{\max_{\Omega_m}|\mathbf m_0\times\mathbf H_{\mathrm{eff},0}|}
{\max\!\left(\max_{\Omega_m}|\mathbf H_{\mathrm{eff},0}|,
1\,\mathrm{A\,m^{-1}}\right)}.
```

The recorded criterion may therefore be torque or energy. The relative torque
$\rho_\tau$ is retained for diagnosis only; it has no default acceptance
threshold and cannot reverse a completed relaxation stage. An imported state
must carry an equivalent immutable acceptance certificate.

For a torque-certified handoff, the native magnetic-block consistency check
uses the same user-authored absolute threshold as the completed relaxation:

```{math}
:label: eq-poisson-airbox-accepted-torque-threshold
\tau_{\max}
=\max_{\Omega_m}|\mathbf m_0\times\mathbf H_{\mathrm{eff},0}|
\le \tau_{\mathrm{user}} .
```

There is no second hidden relative threshold. The native importer verifies the
certificate kind, SI unit, measured value and threshold before using
$\tau_{\mathrm{user}}$. An energy-certified handoff has no authored torque
threshold, so the native magnetic-block representation check retains its
strict numerical parallel-field guard instead of inventing one.

(symbols-and-si-units)=
### 2.2 Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---|
| $\mathbf r$ | spatial position | $\mathrm{m}$ |
| $t$ | time | $\mathrm{s}$ |
| $\mathbf m$, $\mathbf m_0$, $\delta\mathbf m$ | normalized magnetization, accepted equilibrium and tangent perturbation | $1$ |
| $T$ | tangent-frame map from modal coefficients to $\delta\mathbf m$ | $1$ |
| $q$ | tangent-plane modal coefficients | $1$ |
| $\delta\mathbf M$ | dynamic magnetization | $\mathrm{A\,m^{-1}}$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\delta\mathbf H_{\mathrm{demag}}$ | dynamic demagnetizing field | $\mathrm{A\,m^{-1}}$ |
| $\delta\phi$, $\phi$ | dynamic scalar magnetic potential and its coefficient vector | $\mathrm{A}$ |
| $\psi$ | scalar-potential test function | $1$ |
| $D$, $\Omega_m$, $\Omega_{\mathrm{air}}$ | shared, magnetic and airbox domains | $\mathrm{m^3}$ |
| $\Gamma_{\mathrm{open}}$ | open exterior boundary | $\mathrm{m^2}$ |
| $\mathrm{d}V$, $\mathrm{d}S$ | volume and surface measures | $\mathrm{m^3}$, $\mathrm{m^2}$ |
| $\nabla$ | spatial gradient | $\mathrm{m^{-1}}$ |
| $\operatorname{Re}$, $\exp$, $\mathrm{i}$, $(\cdot)^\ast$ | real-part map, exponential, imaginary unit and complex conjugation; the operators/constants are dimensionless and preserve or combine operand units as written | $1$ |
| $\lVert\cdot\rVert_2$, $|\cdot|$ | Euclidean norm and absolute value; each result inherits the operand unit | $1$ |
| $(\cdot)^{\mathsf T}$, $\cdot$ | transpose and Euclidean contraction; the operators are dimensionless | $1$ |
| $\int$, $\cup$, $\nabla\cdot$ | integration, set union and divergence operators; dimensional changes come from the measure or derivative shown in the equation | $1$ |
| $\pi$ | circle constant | $1$ |
| $\min$, $\max$, $\lfloor\cdot\rfloor$, $\lceil\cdot\rceil$ | selection and integer-rounding operators used by the deterministic window schedule | $1$ |
| $\beta$ | Robin coefficient | $\mathrm{m^{-1}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{T\,m\,A^{-1}}$ |
| $\mathcal K$, $\mathcal K_{j\ell}$ | augmented Hermitian matrix and numerical coefficients after SI substitution | $1$ |
| $\rho$ | equivalent Poisson row multiplier | $\mathrm{T\,s\,m^{-2}\,A^{-1}}$ |
| $D$, $D_{jj}$ | two-sided numerical diagonal scaling and one diagonal entry | $1$ |
| $y$ | scaled numerical solution coordinates | $1$ |
| $j$, $\ell$ | row and column indices in the augmented matrix | $1$ |
| $P$ | scalar Poisson stiffness block | $\mathrm{m}$ |
| $C_{\phi q}$, $A_{\phi q}$ | magnetic-to-potential coupling blocks | $\mathrm{A\,m}$ |
| $A_{q\phi}$ | potential-to-magnetic coupling block | $\mathrm{m^3\,A^{-1}\,s^{-1}}$ |
| $A_{qq}$ | magnetic restoring block | $\mathrm{m^3\,s^{-1}}$ |
| $B_{qq}$, $B_\alpha$ | tangent mass and damped gyrotropic mass blocks | $\mathrm{m^3}$ |
| $L_{\mathrm{eff}}$, $L$ | Schur-reduced and full magnetic operators | $\mathrm{m^3\,s^{-1}}$ |
| $\lambda$ | modal eigenvalue | $\mathrm{s^{-1}}$ |
| $\omega$, $\omega_{\mathrm{target}}$, $\tau$ | angular frequency, requested angular target and rotated-pencil target | $\mathrm{rad\,s^{-1}}$ |
| $\mathcal R(\cdot)$, $y$ | real-split operator and real-split state | $1$ |
| $c$, $\eta$ | mean-zero gauge vector and Lagrange multiplier | $\mathrm{m^3}$, $\mathrm{A\,m^{-2}}$ |
| $r_q$, $r_\phi$, $r_g$ | magnetic, scalar and gauge residuals | $\mathrm{m^3\,s^{-1}}$, $\mathrm{A\,m}$, $\mathrm{A\,m^3}$ |
| $\epsilon_q$, $\epsilon_\phi$, $\epsilon_g$ | normalized magnetic, scalar and gauge residuals | $1$ |
| $\delta_q$, $\delta_\phi$, $\delta_g$ | positive magnetic, scalar and gauge denominator floors | $\mathrm{m^3\,s^{-1}}$, $\mathrm{A\,m}$, $\mathrm{A\,m^3}$ |
| $H_b$, $M_{\mathrm{eff}}$ | physical bias-field magnitude and effective magnetization used only by the Kittel oracle | $\mathrm{A\,m^{-1}}$ |
| $\gamma_0$ | $\mu_0|\gamma|$ gyromagnetic factor in the A/m convention | $\mathrm{rad\,s^{-1}\,(A\,m^{-1})^{-1}}$ |
| $f_{\mathrm{Kittel}}$ | Kittel oracle frequency | $\mathrm{Hz}$ |
| $\Delta f$, $f_{\min}$, $f_{\max}$, $f_a$, $f_b$ | window width, bounds and candidate frequencies | $\mathrm{Hz}$ |
| $U$, $V$, $u_i$, $v_j$ | orthonormal cluster bases and vectors | $1$ |
| $i$, $j$, $r$ | cluster-basis indices and paired cluster rank | $1$ |
| $u_i^\ast v_j$, $s(U,V)$ | Hermitian overlap and normalized invariant-subspace overlap | $1$ |
| $\mathbf H_{\mathrm{eff},0}$ | effective field evaluated at the accepted equilibrium | $\mathrm{A\,m^{-1}}$ |
| $\rho_\tau$ | relative torque diagnostic, never an eigensolve acceptance threshold | $1$ |
| $\tau_{\max}$ | maximum accepted absolute equilibrium torque-field residual | $\mathrm{A\,m^{-1}}$ |
| $\tau_{\mathrm{user}}$ | user-authored relaxation torque threshold carried by the immutable acceptance certificate | $\mathrm{A\,m^{-1}}$ |
| $\mathcal O$, $o$ | complete set of covered magnetic objects and one object identity | $1$ |
| $c$ | global Cartesian modal component in $\{x,y,z\}$ | $1$ |
| $N_i$, $V_e$ | P1 basis function and tet4 element volume | $1$, $\mathrm{m^3}$ |
| $\mathbf d^o_c$ | complex P1 coefficient vector of $\delta m_c$ restricted to object $o$ | $1$ |
| $M_o$, $M_e$ | object consistent mass matrix and local P1/tet4 consistent mass matrix | $\mathrm{m^3}$ |
| $E[o,c]$, $E_{\mathrm{total}}$ | component quadratic mass measure and summed modal measure | $\mathrm{m^3}$ |
| $p[o,c]$, $p_{\mathrm{object}}[o]$, $p_{\mathrm{global}}[c]$ | object-component, object-total and global-component participation fractions | $1$ |
| $\varepsilon_{\mathrm{sum}}$, $\varepsilon_{\mathrm{mach}}$ | participation-sum tolerance and float64 machine epsilon | $1$ |
| $M_{\mathrm{device}}$ | total VRAM on the active CUDA device | $\mathrm{B}$ |
| $M_{\mathrm{free}}$ | free VRAM on the active CUDA device at cuDSS admission | $\mathrm{B}$ |
| $M_{\mathrm{reserve}}$ | fixed VRAM reserve retained above the estimated cuDSS peak | $\mathrm{B}$ |
| $M_{\mathrm{budget}}$ | free device memory remaining for the cuDSS peak estimate after reserve | $\mathrm{B}$ |
| $\widehat M_{\mathrm{peak}}$ | cuDSS post-analysis peak device-memory estimate, returned in bytes | $\mathrm{B}$ |

(assumptions-and-validity)=
### 2.3 Assumptions and validity limits

- $\mathbf m_0$ must originate in an accepted relaxation handoff or certified
  equilibrium artifact with matching mesh, material, static physics and static
  boundary signatures. Acceptance is owned by the user's completed relaxation
  stop contract; eigensolve does not impose an additional relative-torque
  limit. The source-level v3 handoff now binds certified fields and the three
  source-equilibrium signatures; fresh managed execution is still required
  before this becomes a production qualification claim.
- A completed relaxation is accepted only according to the canonical contract
  in {ref}`relaxation-stop-semantics`. `max_steps`, time limits, cancellation,
  numerical stagnation, and backend failure do not establish equilibrium.
- Relative torque remains a diagnostic observable and cannot override a
  completed, converged relaxation stage.
- The source-level native magnetic producer supports P1 `tet4` and `prism6`
  magnetic elements, one homogeneous scalar $A_{\mathrm{ex}}$, accepted
  tangent frames, positive $M_s$, a static restoring field whose nodal
  transverse residual satisfies the carried torque certificate (or the strict
  numerical guard for a non-torque certificate), and dynamic-demag provenance
  bound to the operator-input digest. Anisotropy and DMI return `unavailable`.
- The requested modal scope is exact $k=0$, $\alpha=0$, double precision,
  x/y-periodic and open-z, with `spin_wave_bc="periodic"` and
  `magnetostatic_bc="periodic_airbox_k0"`.
- Nonzero-k dynamic demag requires complex Bloch `grad_k/div_k` assembly and is
  not approximated by the k=0 operator.
- The exact shifted-preconditioner/materialized baseline is bounded to a
  real-split descriptor dimension of at most 1024 and is an oracle for
  validation, not the production-size definition.
- Canonical scope vocabulary is literal: **materialized descriptor dimension
  <= 1024 is validation_only**; the production operator kind is
  `matrix_free_schur_selected_spectrum`; **production qualification requires a
  measured operator_dimension > 1024**.

### 2.4 Exact qualification scopes

These IDs freeze the intended qualification envelopes; they are not
`validated_scope` values until the corresponding managed gates pass.

| Scope ID | Exact envelope | Current evidence |
|---|---|---|
| `modal_cpu_k0_periodic_airbox_real_shared_domain.production` | FEM CPU; P1 `tet4|prism6` shared magnetic/airbox mesh; one homogeneous scalar $A_{\mathrm{ex}}$; exchange, certificate-consistent static restoring field and dynamic Poisson-airbox demag; x/y periodic, open z; Robin outer boundary with no gauge or pure Neumann with mean-zero gauge; exact Gamma; $\alpha=0$; double; `full_2x2`; real-frequency rotated target; three-to-five-sample physical `BiasFieldSweep`; production `matrix_free_schur_selected_spectrum` with a measured operator dimension greater than 1024 | Future catalog binding only; `source_visible / unvalidated`; `validated_scope=null`, `executable_scope=null` |
| `modal_gpu_k0_periodic_airbox_scalable.production` | Same physics, geometry, BC/gauge, precision, target and sweep as CPU; PETSc/SLEPc CUDA `matrix_free_schur_selected_spectrum`, persistent device solver state, no permitted CPU fallback, and a measured operator dimension greater than 1024 | Future catalog binding only; `source_visible / unvalidated`; `validated_scope=null`, `executable_scope=null` |

The materialized CPU and GPU descriptors at dimensions up to and including
1024 remain validation-only evidence. They may exercise algebra, signs,
window certification and parity, but they cannot satisfy either production
binding and cannot promote readiness or capability state.

## 3. Solver family and numerical interpretation

(discrete-realization)=

### 3.1 FEM

`P`, `C_{\phi q}`, potential feedback, `B_{qq}` and `A_{qq}` are assembled
against one accepted MFEM mesh/space and tangent-frame source. The selected
spectrum solve is Schur reduced, with the original descriptor reconstructed
for certification.

Request and shared-payload ABI v19 deliberately do not carry a preassembled
`A_qq`; the legacy by-value frequency-domain result remains frozen at ABI v18.
`assemble_native_magnetic_a_qq` owns the magnetic block on the native MFEM
mesh. It assembles the P1 exchange weak form for `tet4|prism6` and the
certificate-consistent restoring-field block. For torque acceptance, the
maximum permitted nodal transverse residual is exactly the carried
`max_torque_apm` threshold; it is not a fixed eigensolve tolerance. Anisotropy
and DMI fail closed as
`unavailable`. A DEMAG presence bit is accepted only with a provider signature
equal to the operator-input digest; the dynamic response remains in
`A_{q\phi}P^{-1}A_{\phi q}` rather than becoming a duplicate local `A_qq`
term. `assemble_poisson_airbox_shared_domain_payload` imports this descriptor
and `assemble_poisson_airbox_shared_domain` owns the complete shared-domain
block assembly.

Dla rzeczywistych modów P1 przy $k=0$ oba bloki mieszane używają tego samego
interpolowanego pola stycznego z węzłów. Sprzężenie zwrotne potencjału jest
transpozycją źródła Poissona z czynnikiem $-\mu_0$. Zależność
$A_{q\phi}=-\mu_0 A_{\phi q}^{\mathsf T}$ obowiązuje też dla niejednorodnej
równowagi. Ponowny rzut bazy w punktach kwadratury zmienia dyskretne pole
testowe, gdy magnetyzacja zmienia się wewnątrz elementu.
Test natywny sprawdza wzajemność bloków dla niejednorodnego stanu P1
z warunkiem brzegowym Robina.

Geometry part markers remain authoritative in `MeshIR` and the periodic mesh
certificate. At the native operator boundary, the runner derives a separate
role map with `1=magnetic` and `0=airbox`. This allows one physical magnetic
object to contain multiple conformal geometry parts (for example body marker 1
and hole-transition marker 2) without collapsing their identities in the
certificate or asking the native operator to interpret geometry-specific IDs.

Consequently, the demagnetizing contribution to the energy Hessian is
positive semidefinite. For an in-plane, x/y-periodic thin film, the uniform
out-of-plane tangent component receives the `+Ms` restoring stiffness while
the uniform in-plane component does not. Reversing the `A_qphi` sign produces
`H0-Ms`, a real unstable eigenvalue, and must fail the reciprocal-coupling and
K0-3 Kittel gates.

The accepted full residual is
`max(epsilon_q, epsilon_phi, epsilon_g)` from
{eq}`eq-poisson-airbox-full-residuals` and is not
replaced by a smaller backend-reported residual.

#### Udział komponentów pola modalnego

Identyfikator definicji obserwable to
`volume_weighted_complex_l2_fraction.v1`. Definicja dotyczy wyłącznie
opublikowanego, znormalizowanego pola $\delta\mathbf m$ w globalnej bazie
kartezjańskiej. Nie jest to energia magnetyczna: $E[o,c]$ jest dodatnią
kwadratową miarą masową pola modalnego, której jednostką jest $\mathrm{m^3}$.

Niech $\mathcal O$ będzie zbiorem obiektów magnetycznych z pełnym,
kanonicznym membership w source mesh, $c\in\{x,y,z\}$, a
$\mathbf d^o_c$ wektorem zespolonych współczynników składowej
$\delta m_c$ na ograniczeniu do obiektu $o$. Dla P1/tet4 macierz
$M_o$ jest złożeniem **consistent element mass**, a nie średnią węzłową:

```{math}
:label: eq-poisson-airbox-component-consistent-mass
(M_o)_{ij}=\int_{\Omega_o}N_i(\mathbf r)N_j(\mathbf r)\,\mathrm{d}V,
\qquad
M_e=\frac{V_e}{20}
\begin{bmatrix}
2&1&1&1\\
1&2&1&1\\
1&1&2&1\\
1&1&1&2
\end{bmatrix}.
```

```{math}
:label: eq-poisson-airbox-component-participation
\begin{aligned}
E[o,c]&=(\mathbf d^o_c)^{\mathrm H}M_o\mathbf d^o_c,\\
E_{\mathrm{total}}&=\sum_{o\in\mathcal O}\sum_{c\in\{x,y,z\}}E[o,c],\\
p[o,c]&=\frac{E[o,c]}{E_{\mathrm{total}}},\\
p_{\mathrm{object}}[o]&=\sum_c p[o,c],\qquad
p_{\mathrm{global}}[c]=\sum_o p[o,c].
\end{aligned}
```

W kanonicznej notacji ASCII:
`E[o,c] = (d_c^o)^H M_o d_c^o`,
`E_total = sum_{o in O} sum_{c in {x,y,z}} E[o,c]` oraz
`p[o,c] = E[o,c] / E_total`.

Hermitowska forma oznacza, że część rzeczywista i urojona są liczone razem,
$E[o,c]\ge0$, a mnożenie całego moda przez niezerowy skalar zespolony nie
zmienia $p$. Obiektowy `totalFraction` jest
$p_{\mathrm{object}}[o]$; w globalnym scope `total=1` i kolumny
`x/y/z` są $p_{\mathrm{global}}[c]$, wyłącznie gdy membership pokrywa
całą domenę magnetyczną. W object scope `total` oznacza
$p_{\mathrm{object}}[o]$, a `x/y/z` oznaczają $p[o,x]$,
$p[o,y]$, $p[o,z]$. Zatem suma `x/y/z` musi równać się `total`,
a suma `totalFraction` wszystkich obiektów musi równać się globalnemu
`total`. Dla float64 artefakt odrzuca wynik, gdy odpowiednia różnica
przekracza
$\varepsilon_{\mathrm{sum}}=128\,\varepsilon_{\mathrm{mach}}
\max(1,3|\mathcal O|)$.

$\delta\mathbf M=M_s\delta\mathbf m$ ma jednostkę
$\mathrm{A\,m^{-1}}$ i nie jest tym samym obserwable. UI wyświetla symbol i
jednostkę z metadata pola: dla tej definicji są to $\delta m_c$ oraz $1$.
Nie wolno podmieniać go na $\delta M_c$ ani mnożyć przez $M_s$ po stronie UI.
Miara oparta na $\delta\mathbf M$ wymaga osobnego definition ID, osobnej formy
kwadratowej i osobnej kwalifikacji.

Obserwable jest fail-closed. Aktualny artefakt go jeszcze nie publikuje, więc
każdy brak zwraca `component_participation_unavailable` wraz z jednym z
następujących szczegółów: `mode_field_missing`,
`consistent_mass_basis_unsupported`, `object_membership_missing`,
`object_coverage_incomplete`, `component_basis_unsupported`,
`component_total_nonfinite` albo `component_total_zero`. Baza inna niż
P1/tet4, niepełne membership lub zerowa/nieskończona norma nie są
normalizowane do syntetycznego zera.

FDM nie publikuje obecnie artefaktu eigensolve z tym obserwable. Gdy taki
backend rzeczywiście go opublikuje, jego odrębna realizacja musi użyć
$E[o,c]=\sum_{k\in o}V_k|\delta m_{k,c}|^2$ z objętościami komórek $V_k$;
nie może deklarować parytetu FEM ani używać nieważonej średniej węzłowej.

Postprocessing może wykonać CPU po eksporcie zespolonego pola z solvera GPU.
Nie jest to fallback solve: provenance rozdziela `solver_device=gpu` od
`observable_lane=postprocess_cpu`, a także zapisuje field ID/revision,
source-mesh identity, quantity, basis, metodę `consistent_mass_p1_tet4` i
definition ID. Bez tych wejść wynik pozostaje unavailable.

The managed runtime is the real-scalar `libpetsc-real-dev` plus
`libslepc-real-dev` lane. It represents the complex target
`sigma=i omega_target` only with the ADR-017 real-split
`real_frequency_rotated` pencil in {eq}`eq-poisson-airbox-rotated-pencil`.

`EPSSetTarget(tau)` is legal only on that named rotated pencil. A real scalar
target `omega_target` on the original `lambda=i omega` pencil is invalid and
must reject rather than approximate the imaginary-axis target.

For `target="frequency_window"`, the CPU Schur realization uses the
deterministic certificate `shift_nev_refinement_subspace_v1`. The base pass
retains the 16 midpoint shifts. The refinement pass uses 32 half-step-shifted
partitions plus one guard shift on each side of the requested interval:

```{math}
:label: eq-poisson-airbox-window-refinement-schedule
\Delta f=\frac{f_{\max}-f_{\min}}{32}, \qquad
\left[f_{\min}-\min\!\left(\frac{f_{\min}}{2},\frac{\Delta f}{2}\right),\,
      f_{\max}+\frac{\Delta f}{2}\right].
```

This rule applies to a strictly positive $f_{\min}$ in CPU and GPU. If the
computed lower guard rounds onto the boundary, the solver uses the preceding
representable frequency and requires it to be positive. Both margins must be
strictly positive. The bounds in the report are the shifts passed to the
solver. The refinement
nearest-frequency requests twice the requested mode count, subject to the same
descriptor-dimension guard; its resolved `nev` must be greater than the base
`nev`.

Every nearest-frequency subsolve must return `ok`, and every accepted candidate
must already pass the full original, unscaled descriptor residual described
above. Accepted frequencies are clustered with tolerance
$\max(1\,\mathrm{Hz},10^{-8}\max(|f_a|,|f_b|))$. Within each cluster,
the magnetic $q$ components are reorthogonalized to determine rank. Given
orthonormal bases $U=\{u_i\}_{i=1}^{r}$ and
$V=\{v_j\}_{j=1}^{r}$ for equal-rank base and refinement clusters, the
reported invariant-subspace overlap uses the Hermitian inner product
$u_i^{\ast}v_j$:

```{math}
:label: eq-poisson-airbox-window-subspace-overlap
s(U,V)=\left(\frac{1}{r}\sum_{i=1}^{r}\sum_{j=1}^{r}
\left|u_i^{\ast}v_j\right|^2\right)^{1/2}.
```

The window is certified only when both schedules complete without failure or
cancellation, the requested mode count is covered without splitting a
degenerate cluster, paired clusters have stable frequencies and ranks,
$\min s(U,V)\ge 1-10^{-6}$, both edge margins are positive, and neither schedule
nor cluster JSON is truncated. A disagreement returns `solve_error`, keeps
`window_complete=false`, publishes
`frequency_window_refinement_disagreement`, and records a non-certified
certificate. When the requested count would split a residual-certified
cluster, that offending cluster frequency and rank remain visible in the
certificate even though `accepted_mode_count` is zero. Cancellation remains
`interrupted` with `cancel_requested`.

Każde podokno publikuje również diagnostykę etapów odrzucania kandydatów.
`candidate_mode_count` ma jawnie określony typ
`raw_ritz_in_window`: jest to liczba skończonych, dodatnich wartości Ritz
wewnątrz żądanego przedziału przed sprawdzeniem residualu. Osobne liczniki
`action_residual_evaluated_count`, `reconstructed_mode_count` i
`full_residual_accepted_count` pokazują, na którym etapie kandydat odpadł.
Runtime publikuje również liczniki przyczyn odrzucenia:
`action_residual_evaluation_failed_count`,
`q_vector_extraction_failed_count`,
`full_vector_reconstruction_failed_count`,
`full_vector_nonfinite_count`,
`full_residual_evaluation_failed_count` oraz
`full_residual_rejected_count`. Są to liczniki diagnostyczne, agregowane także
przez całe okno; nie zmieniają bramki akceptacji, którą pozostaje pełny
oryginalny, nieprzeskalowany residual deskryptora względem tolerancji podanej
przez użytkownika.
`accepted_mode_count` oznacza wyłącznie mody zachowane po wszystkich filtrach i
deduplikacji. Stary artefakt bez `candidate_mode_count_kind` pozostaje
czytelny, lecz nowy runtime musi publikować oba pola zgodnie z tym kontraktem.

Podsumowanie walidacji K0 Kittela czerpie `execution_lane` i identyfikator
solvera z diagnostyki native, gdy ścieżka orkiestratora zachowała historyczny
model referencyjny, ale faktycznie wykonała produkcyjny adapter CPU/GPU. Dzięki
temu raport nie może oznaczyć produkcyjnego GPU jako `reference` ani rozjechać
`solver_algorithm` względem `frequency_domain/manifest.v1.json`.

<!-- common-modal-krylov-tuning -->
### 3.1.1 Strojenie EPS i shift-invert na ścieżce zawierającej Γ

Punkt Γ zachowuje okresowy operator K0 z pełnym dynamicznym demagiem; nie
wolno sztucznie zastępować go małym niezerowym k. Strojenie kryłowowskie
kontroluje koszt i zbieżność podproblemów, ale nie zmienia operatora,
certyfikatu równowagi, normalizacji, doboru 16+34 shiftów ani końcowej bramki
oryginalnego residualu. Wewnętrzna tolerancja EPS/KSP nie jest tą bramką.

FEM CPU udostępnia następujące jawne, diagnostyczne parametry runtime dla
obu adapterów: okresowego Schura K0 i niezerowego Floqueta. Nie dodają pól
Python ani ProblemIR; pochodzą z kontrolowanej konfiguracji uruchomienia.

| Zmienna runtime | Typ / SI | Domyślna wartość przy braku override | Walidacja i znaczenie |
| --- | --- | --- | --- |
| `FULLMAG_MODAL_EPS_PREFILTER_ABS` | dodatni float / $1$ | dotychczasowy wzór właściwego adaptera; K0: budżet 1e-3 residual tolerance z clamp 1e-12–1e-8 | dokładny token od `1e-6` do `1e-13`; wewnętrzne kryterium EPS |
| `FULLMAG_MODAL_SHIFTED_KSP_RTOL` | dodatni float / $1$ | dotychczasowy wzór właściwego adaptera; K0: clamp 1e-13–1e-10 z 1e-3 tolerancji EPS | dokładny token od `1e-6` do `1e-13`; relative stopping kryterium ST KSP |
| `FULLMAG_MODAL_SHIFTED_KSP_TYPE` | enum / $1$ | `gmres` | wyłącznie `gmres` lub `fgmres`; algorytm ST shift-invert |
| `FULLMAG_MODAL_GMRES_RESTART` | dodatni int / $1$ | dotychczasowy restart adaptera; K0: min(split DOF,256) | 8,10,12,16,30; liczba kierunków, dodatkowo ograniczona wymiarem operatora K0 |

Niepoprawne, puste lub sprzeczne wartości kończą się validation error.
Historyczne `FULLMAG_FLOQUET_*` pozostają aliasami tylko w adapterze Floqueta;
gdy alias i wspólny parametr są zadane jednocześnie, wymagają tych samych
tokenów. Sam historyczny alias nie zmienia zachowania samodzielnego K0.
Managed pilot zapisuje wspólne parametry i zgodne aliasy, aby zachować
odtwarzalność dla starych kapsuł; stary build nie otrzymuje przez to
nieistniejącej obsługi strojenia Γ. Receipt wiąże wersję binarium i requested
tuning, a diagnostyka native opisuje rzeczywiście skonfigurowane EPS/KSP.

Jawny dodatni `max_linear_iterations` jest górnym limitem KSP, nie dolnym
progiem 1000; pominięty limit zachowuje dotychczasowy default. Oba jawne limity iteracji
muszą mieścić się w używanym typie `PetscInt`, przed konfiguracją native. Dotyczy ST i
pomocniczego KSP korekcji Ritz w K0. Wspólne override typu/restartu/rtol
dotyczą ST; korekcja Ritz zachowuje swój dotychczasowy algorytm i wzór
tolerancji. Pełny, nieprzeskalowany residual deskryptora nadal musi spełnić
`residual_tolerance` z ProblemIR, także przy luźniejszym prefilterze.

Zakres: FEM CPU. FEM GPU oraz FDM CPU/GPU mają oddzielne realizacje i nie
uzyskują obsługi tych opcji ani kwalifikacji na podstawie tej poprawki.
Publiczny Python→ProblemIR, wybór backendu i requested/resolved intent
pozostają takie same. Dane strojenia są diagnostyką wykonania, nie częścią
podpisu operatora fizycznego ani zamiennikiem source/build identity.

Mapowanie źródeł: `backends/fem/cpu/frequency_domain/modal_krylov_tuning.hpp`
+ `resolve_modal_krylov_tuning`, Schur K0 w
`poisson_airbox_schur_matshell.cpp` + `solve_poisson_airbox_modal_eigen_cpu_schur`,
Floquet w `modal/floquet_modal_solver.cpp` + `solve_floquet_modal_sparse_spectrum`,
oraz `scripts/run_de_100nm_pilot.py` + `compose_command`. Testy przygotowane
w `backends/fem/tests/frequency_domain/poisson_airbox_schur_matshell_test.cpp`;
interpretowane regresje managed drivera sprawdzają requested konfigurację.
Kompilacja testów native jest zabroniona. Source checks i fixture nie
dowodzą jeszcze query rzeczywistych opcji PETSc, czasu, zbieżności Γ,
serial/adaptive parity ani kwalifikacji naukowej: wymagany nowy managed
runtime-v2 oraz ten sam model, siatka, airbox i progi akceptacji.

Podstawy implementacji: [PETSc KSPSetTolerances](https://petsc.org/release/manualpages/KSP/KSPSetTolerances/)
określa `maxits` jako maksimum iteracji;
[PETSc KSPFGMRES](https://petsc.org/release/manualpages/KSP/KSPFGMRES/)
opisuje elastyczny GMRES i jego restart. Nie wyprowadzamy z dokumentacji
biblioteki dowodu poprawności fizycznej modelu Fullmag.

<!-- k0-inner-residual-progress -->
### 3.1.2 Telemetria KSP i postęp podokien K0

Norma `rnorm` dostarczana przez PETSc do testu zbieżności KSP jest normą
wewnętrznego problemu liniowego, zależną od jego skalowania i ustawionej
normy/preconditioningu. Nie jest pełnym, względnym residualem deskryptora
LLG. Nie należy porównywać jej w UI z `residual_tolerance` modu ani używać
jako dowodu akceptacji częstotliwości.

Callback JSON `fem_frequency_domain_progress.v1` zachowuje historyczne pola,
ale dla jawnego źródła `residual_source=ksp_norm` publikuje
`current_residual_relative_l2=null` i `outer_iteration=null`. Osobno podaje
`linear_iteration`, `linear_residual_norm`, rolę `linear_solver_role`
(`poisson` albo `shift_invert`) oraz odczytany `linear_ksp_type`, gdy query
jest dostępne. Wartości niefinity i nieznane są null lub pomijane; nie stają
się zerowym residualem. Brak pola w historycznej telemetrii nie stanowi
certyfikatu nowej semantyki ani pełnego residualu.

Indeks podokna (`current_subwindow/total_subwindows`) jest osobnym wymiarem
postępu. Konsument nie zapisuje go jako liczby iteracji EPS; wyświetla go
jako podokno. Iteracje KSP i ich normę podpisuje osobno, wraz z rolą solvera.
Operatory, stop KSP, cancellation, harmonogram shiftów i pełna bramka
residualu modu pozostają bez zmiany. Są to dane diagnostyczne FEM CPU K0;
FDM i GPU nie uzyskują przez tę poprawkę kwalifikacji.

Mapowanie wykonania: `poisson_airbox_schur_matshell.cpp` +
`production_modal_ksp_convergence_test`, `poisson_airbox_modal_eigen.hpp` +
`poisson_airbox_modal_emit_progress`, `eigen_progress.rs` +
`native_modal_progress_event`, runner `lib.rs` + `fem_eigen_progress_update`
oraz CLI `orchestrator.rs` + `append_fem_eigen_step_progress`.
Źródłowe regresje producer/consumer są przygotowywane bez kompilacji
C++/Rust zgodnie z zakazem. Managed query, publikacja API/UI i rzeczywisty
log wymagają nowego runtime-v2: NOT VERIFIED.

<!-- gamma-hard-error-contract -->
### 3.1.3 Twardy błąd EPS: kwarantanna grafu K0

Niezerowy PetscErrorCode z EPSSolve jest odrębny od ujemnego
EPSConvergedReason zwróconego po poprawnym powrocie funkcji. W drugim
przypadku można odczytać wykonane iteracje i konwergentne Ritz vectors jako
diagnostykę, lecz nie zaakceptować niekompletnego okna. W pierwszym
przypadku nie wolno zakładać, że wewnętrzne borrowed views SLEPc zostały
oddane: przykładowa ścieżka Krylov–Schur odczytuje DSGetMat, wykonuje
Arnoldi przez PetscCall i dopiero potem DSRestoreMat. DSReset niszczy
przechowywane macierze. To uzasadnienie konserwatywnej polityki Fullmag,
nie obietnica biblioteki, że każdy błąd uszkadza graf.

FEM CPU K0 zachowuje po twardym błędzie heap-owned kontekst Schura i cały
zależny EPS/ST/KSP/Mat/Vec graph do odzyskania przez system operacyjny.
Właściciel kontekstu musi pozostać pod stabilnym adresem; samo pominięcie
EPSDestroy nie wystarcza przy stack-local callback context. Powrót nie
wywołuje getterów ani PETSc teardown tego grafu, rozbraja hostowe callbacks,
oznacza go invalidated i przerywa lokalne próby/growth oraz pozostałe
podokna. Trwała kwarantanna procesu nie dopuszcza kolejnego produkcyjnego
K0 solve w tym procesie; operator otrzymuje błąd wymagający nowego procesu.
Nie zabija to UI ani nie udaje sukcesu. Retencja jest wyjątkiem po błędzie,
nie cache ani polityką normalnego cleanup. Normalna ścieżka i ujemny
convergence reason bez PetscErrorCode zachowują dotychczasowy teardown.

Diagnostyka zachowuje pierwotny liczbowy kod EPSSolve, etap i brak
after-query; cancellation nadal ma status interrupted. Zachowane liczniki
hosta nie są wymyśloną liczbą iteracji EPS. Nie publikuje się accepted modes,
complete window ani certificate w tej gałęzi. Operatory, strojenie,
normalizacja, demag i końcowy residual acceptance pozostają takie same.
Publiczny Python→IR, SI i requested/resolved intent nie zmieniają się.
Zakres FEM CPU K0; pozostałe lane nie są przez to kwalifikowane.
Osobny izolowany failure regression i późniejszy managed runtime-v2 muszą
potwierdzić brak getterów/teardown/reuse oraz kontrolowane zakończenie.
Failure fixture nie został jeszcze wykonany; kompilacja testów C++ jest
obecnie zabroniona. Przegląd źródeł nie zamyka tej bramki. NOT VERIFIED runtime.

Podstawy źródłowe: [Krylov–Schur SLEPc](https://slepc.upv.es/release/src/eps/impls/krylov/krylovschur/krylovschur.c.html)
oraz [DSReset/DSDestroy](https://slepc.upv.es/release/src/sys/classes/ds/interface/dsbasic.c.html).
Źródła upstream są uzasadnieniem mechanizmu; dowód zachowania konkretnego
builda Fullmag wymaga jego własnego source/runtime identity.

<!-- gamma-common-query-trial -->
### 3.1.4 Kontrolowany trial samodzielnego Γ

Managed driver dopuszcza jawny typ gmres/fgmres w native frequency_window
DE-SMOKE również dla samodzielnego Γ. Zachowuje pierwotny model i pełny
operator K0. Konsument konfiguracji Γ wymaga rzeczywistego native adaptera
K0 Schur CPU, wektora zerowego, przypisania sample_index oraz query EPS/ST
w każdym wykonanym podoknie. Phase musi być queried_after_eps; snapshot
configured_before_eps, missing/null lub historyczny build bez obsługi nie
dowodzą wykonania requested konfiguracji.

Typ ST, requested rtol oraz jawne EPS prefilter/restart są porównywane z
query; restart uwzględnia ograniczenie liczbą split DOF. Budżety są
dodatnie, z dopuszczalnym null jedynie dla nierozwiązanego EPS max.
Niefinity/bool/ujemne dane, duplicate/missing pary (pass,subwindow_index) i niezerowy wektor
w recordzie Γ kończą się błędem. Liczby planowanych podokien pochodzą z
base_schedule i refinement_schedule natywnego window_certificate; konsument
nie narzuca własnej liczby okien. Tożsamość native adaptera odczytuje się z
solver_adapter, a nie z prezentacyjnego solver_model całej ścieżki. Global
fallback jest dopuszczony wyłącznie dla samodzielnego punktu Γ. W mieszanym
sweepie globalny adapter i query mogą należeć do pierwszego niezerowego
Floquet; Γ jest wtedy sprawdzane wyłącznie na indexed sample i jego oknach.
Brak after-query po hard EPS error nie staje się konfiguracją domyślną.

Wrapper K0 publikuje jawny wektor z operator_request albo zadeklarowanego
floquet_k_vector takze w swoim bezposrednim return; nie dopisuje zer dla
niezadeklarowanego wektora. Zapis dotyczy diagnostics i result, bez zmiany
rownan, ABI ani publicznej semantyki k.

Existing nonzero-k Floquet true-residual criterion pozostaje osobną,
nieosłabioną bramką. Mieszany sweep musi przejść oba konsumenty, standalone
Γ tylko własną kontrolę query. Receipt konfiguracji nie mierzy końcowego
true residual i nie kwalifikuje fizyki: istniejący row/spectrum/window/
demag preflight, certified equilibrium i naukowa zbieżność pozostają
obowiązkowe. Status naukowy NOT VERIFIED do managed wykonania.

### 3.2 GPU

A GPU result can become production-capable only when the assembled blocks,
vectors, Krylov basis and preconditioner remain resident on the device through
the full selected-spectrum iteration. Source contains a PETSc/SLEPc CUDA
adapter with `seqaijcusparse` matrices, `seqcuda` vectors, a device Schur
operator and fail-closed no-CPU-fallback policy. This snapshot has no completed
matching request-v19/result-v18 managed GPU execution, so these are source
claims only.
For `target="frequency_window"`, the source-level GPU adapter uses the same
16-midpoint base schedule and 32-half-step plus two-guard refinement schedule
as the CPU lane. A shifted solve retains all independent, residual-certified
modes it found inside the requested interval for global cluster selection.
An empty guard probe retains one certified exterior mode as evidence of a
successful solve. The window solver applies the requested mode count after
constructing the clusters. It compares q-space cluster ranks and
invariant-subspace overlap, requires positive edge-coverage margins, and
fails closed on a failed
subwindow, cancellation, truncation, or refinement disagreement. This
source-level certificate does not by itself prove runtime execution or GPU
residency.
The source-level materialized path is bounded through 1024 descriptor
dimensions and is validation-only. Larger problems select the explicit
matrix-free shell, but
convergence, persistent EPS/ST/KSP/BV ownership, allocation/transfer telemetry,
scaling and sanitizer evidence remain open. One-shot `A*x` or dense
inverse-iteration contracts are not a device-resident modal solver.

### 3.3 FDM CPU and GPU

FDM CPU/GPU are not realizations of this FEM Poisson-airbox note. Their
demagnetization kernels and FFT/Newell boundary semantics are documented by the
FDM interaction owner; no FDM capability is inferred from the FEM results.

### 3.4 FDM and hybrid

This note does not alter FDM demagnetization or introduce hybrid semantics.

(python-api)=
## 4. Python API

The public API is stage-first and physics-first. This authoring example
declares the shared domain, x/y periodicity with open z, an explicit relax
stage, the physical three-sample bias sweep, `full_2x2`, exact Gamma and an
independent postsolve Kittel oracle. Single-field `relax -> eigenmodes` has a
typed certified handoff. The multi-field execution lifecycle remains
fail-closed until the public sweep contract explicitly owns or references the
user-authored relaxation control for every sample; the runner must not restore
a hidden default tolerance. It requests CPU; changing the requested device to
`"cuda"` preserves the same physical intent but does not turn the unvalidated
GPU lane into a qualified one.

```python
# %%
import math

import fullmag as fm

mu0 = 4.0e-7 * math.pi
bias_samples_a_per_m = [
    (20.0e-3 / mu0, 0.0, 0.0),
    (50.0e-3 / mu0, 0.0, 0.0),
    (100.0e-3 / mu0, 0.0, 0.0),
]

# %%
study = fm.study("k0_periodic_airbox_bias_sweep")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

# %%
study.universe(mode="manual", size=(1200e-9, 600e-9, 550e-9))
film = study.geometry(
    fm.Box(size=(500e-9, 125e-9, 3e-9), name="film"),
    name="film",
)
film.Ms = 8.0e5
film.Aex = 1.3e-11
film.alpha = 0.0
film.m = fm.texture.uniform(1.0, 0.0, 0.0)

study.exchange()
study.demag(model="airbox", variant="robin")
study.pbc(x=True, y=True, demag="periodic_airbox_k0")
study.save("spectrum")

# %%
study.stages.add_relax(
    stage_id="equilibrium",
    algorithm="projected_gradient_bb",
    tolT=1.0e-6,
    max_steps=50_000,
)

# %%
study.stages.add_eigenmodes(
    count=4,
    target="frequency_window",
    frequency_min=1.0e6,
    frequency_max=5.0e9,
    operator="full_2x2",
    include_demag=True,
    equilibrium_source="relax",
    normalization="unit_l2",
    damping_policy="ignore",
    k_vector=(0.0, 0.0, 0.0),
    bc="periodic",
    magnetostatic_bc="periodic_airbox_k0",
    bias_field_sweep=fm.BiasFieldSweep(
        samples_a_per_m=bias_samples_a_per_m,
        equilibrium_policy="continuation",
        continuation_seed="previous_accepted_equilibrium",
    ),
)

# %%
result = study.run()
```

The code block parses with the current public constructors. The canonical
`Eigenmodes.to_ir()` lowering and CPU/CUDA script round-trip are covered by
`test_eigenmodes_bias_field_sweep_serializes_declared_si_samples` and
`test_study_stage_builder_bias_field_sweep_roundtrips_cpu_and_gpu_intent`.
The executable example deliberately does not install
`K0KittelFieldSweepValidation`: the current runner rejects that metadata when
`BiasFieldSweep` is present with
`bias_field_sweep_kittel_postsolve_oracle_unavailable`. A future per-sample
postsolve adapter may compare the completed spectra with
{eq}`eq-poisson-airbox-kittel-oracle`, but it may not feed the physical request.
The final `study.run()` then still requires a matching managed runtime and is
not claimed GREEN by this documentation update.

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `study.device(spec, precision=...)` | `str`, `str` | required, optional | $1$ | this scope requires explicit `cpu` or `cuda` and `double` | requested execution intent | FEM CPU/GPU source contract; no hidden fallback | `backend_policy` and runtime metadata |
| `study.mode("strict")` | `str` | required by this scope | $1$ | sweep rejects non-strict execution | fail-closed capability policy | FEM CPU/GPU source contract | `validation_profile.execution_mode` |
| `study.pbc(x, y, z, demag)` | `bool, bool, bool, str` | `False, False, False, "open"` | $1$ | sweep requires x/y `True`, z `False` and `periodic_airbox_k0` | problem periodicity and static demag policy | FEM CPU/GPU source contract | `pbc.axes`, `pbc.demag` |
| `relax.tolA` | `float or None` | public relaxation default when omitted | $\mathrm{A\,m^{-1}}$ | finite and positive; mutually exclusive with tolT | authored torque stop threshold | FEM CPU/GPU relaxation contract | `StudyIR::Relaxation.stop.torque_tolerance_apm` |
| `relax.tolT` | `float or None` | public relaxation default when omitted | $\mathrm{T}$ | finite and positive; mutually exclusive with tolA | authored torque stop threshold normalized through mu0 | FEM CPU/GPU relaxation contract | `StudyIR::Relaxation.stop.torque_tolerance_apm` |
| `relax.energy_tolerance` | `float or None` | `None` | $\mathrm{J}$ | finite and non-negative | authored energy stop threshold that can independently certify relaxation | FEM CPU/GPU relaxation contract | `StudyIR::Relaxation.stop.energy_tolerance_j` |
| relaxation completion | stage result | generated | metric-dependent | `completed`, `converged`, finite metric and `metric_value <= threshold`; max steps/time/cancel/error reject | sole physical acceptance input for following eigensolve | FEM CPU/GPU shared runtime contract | `StageCompletionIR`, immutable handoff provenance |
| `eigenmodes.count` | `int` | `10` | $1$ | `count > 0` | selected mode count | FEM CPU/GPU source contract | `study.count` |
| `eigenmodes.target` | `str` | `"lowest"` | $1$ | `lowest`, `nearest`, or `frequency_window` | spectral selection strategy | FEM CPU/GPU source contract | `study.target` |
| `eigenmodes.target_frequency` | `float or None` | `None` | $\mathrm{Hz}$ | finite and positive for `nearest` | nearest target frequency | FEM CPU/GPU source contract | `study.target.frequency_hz` |
| `eigenmodes.frequency_min` / `eigenmodes.frequency_max` | `float or None` | `None` | $\mathrm{Hz}$ | finite, positive and strictly ordered for `frequency_window` | requested interval | FEM CPU/GPU source contract | `study.target.frequency_min_hz` / `study.target.frequency_max_hz` |
| `eigenmodes.operator` | `str` | `"linearized_llg"` | $1$ | `linearized_llg` or `full_2x2`; C1 scope requires `full_2x2` | linearized dynamics operator | FEM CPU/GPU source contract | `study.operator.kind` |
| `eigenmodes.include_demag` | `bool` | `True` | $1$ | sweep requires `True` and a demag energy term | dynamic demagnetizing feedback | FEM CPU/GPU source contract | `study.operator.include_demag` |
| `eigenmodes.equilibrium_source` | `str` | `"relax"` | $1$ | `relax`, `provided` or `artifact` | source of accepted equilibrium | FEM CPU/GPU source contract | `study.equilibrium` |
| `eigenmodes.equilibrium_artifact` | `str or None` | `None` | $1$ | required for `artifact` | accepted equilibrium path | FEM CPU/GPU source contract | `study.equilibrium.path` |
| `eigenmodes.normalization` | `str` | `"unit_l2"` | $1$ | `unit_l2` or `unit_max_amplitude` | mode normalization | FEM CPU/GPU source contract | `study.normalization` |
| `eigenmodes.damping_policy` | `str` | `"ignore"` | $1$ | C1 sweep requires `ignore` and material $\alpha=0$ | damping treatment | FEM CPU/GPU source contract | `study.damping_policy` |
| `eigenmodes.k_vector` / `eigenmodes.k_sampling` | 3-vector / object | `None` | $\mathrm{m^{-1}}$ | use one representation only; sweep requires one exact Gamma sample | wave-vector request | FEM CPU/GPU source contract at K0 | `study.k_sampling` |
| `eigenmodes.bc` | `str or dict` | `"free"` | $1$ | `periodic_airbox_k0` requires periodic spin-wave BC | exchange/spin-wave boundary policy | FEM CPU/GPU source contract | `study.spin_wave_bc` |
| `eigenmodes.magnetostatic_bc` | `str` | `"open"` | $1$ | sweep requires `periodic_airbox_k0` | scalar-potential boundary policy | FEM CPU/GPU source contract | `study.magnetostatic_bc` |
| `BiasFieldSweep.samples_a_per_m` | sequence of 3-vectors | required | $\mathrm{A\,m^{-1}}$ | non-empty; every component finite | authored physical bias field per sample | FEM CPU/GPU source contract | `study.bias_field_sweep.samples_a_per_m` |
| `BiasFieldSweep.equilibrium_policy` | `str` | `"relax_each"` | $1$ | `relax_each` or `continuation` | equilibrium policy per physical sample | FEM CPU/GPU source contract | `study.bias_field_sweep.equilibrium_policy` |
| `BiasFieldSweep.continuation_seed` | `str` | `"initial_state"` | $1$ | `previous_accepted_equilibrium` or `initial_state`; `relax_each` rejects previous seed | continuation seed provenance | FEM CPU/GPU source contract | `study.bias_field_sweep.continuation_seed` |
| generated sweep ordering | `str` | `"declared"` | $1$ | any other value rejects in `ProblemIR` | preserves authored sample order | FEM CPU/GPU source contract | `study.bias_field_sweep.ordering` |

(problem-ir)=
## 5. ProblemIR, planning, and provenance

The Python fields lower to one canonical `StudyIR::Eigenmodes` object. The
following JSON is the exact current `fm.Eigenmodes(...).to_ir()` result for the
modal stage in the example:

```json
{
  "kind": "eigenmodes",
  "dynamics": {
    "kind": "llg",
    "gyromagnetic_ratio": 221100.0,
    "integrator": "auto",
    "fixed_timestep": null
  },
  "operator": {"kind": "full_2x2", "include_demag": true},
  "count": 4,
  "target": {
    "kind": "frequency_window",
    "frequency_min_hz": 1000000.0,
    "frequency_max_hz": 5000000000.0
  },
  "equilibrium": {"kind": "relaxed_initial_state"},
  "k_sampling": {
    "kind": "single",
    "k_vector": [0.0, 0.0, 0.0]
  },
  "normalization": "unit_l2",
  "damping_policy": "ignore",
  "spin_wave_bc": "periodic",
  "magnetostatic_bc": "periodic_airbox_k0",
  "sampling": {
    "outputs": [{
      "kind": "eigen_spectrum",
      "quantity": "eigenfrequency",
      "scope": "per_sample"
    }]
  },
  "bias_field_sweep": {
    "samples_a_per_m": [
      [15915.494309189535, 0.0, 0.0],
      [39788.735772973836, 0.0, 0.0],
      [79577.47154594767, 0.0, 0.0]
    ],
    "equilibrium_policy": "continuation",
    "ordering": "declared",
    "continuation_seed": "previous_accepted_equilibrium"
  }
}
```

The enclosing `ProblemIR` additionally carries x/y periodic and open-z
`pbc.axes`, `pbc.demag="periodic_airbox_k0"`, strict execution, double
precision, material $\alpha=0$, and the exchange/demag energy terms. Canonical
validation rejects any sweep that loses those fields.

### 5.1 Python-to-IR and planner mapping

Normalization retains exact Gamma, `include_demag=true`, all physical
`samples_a_per_m`, equilibrium policy, continuation seed and declared ordering.
Planning adds resolved execution and provenance without rewriting that physical
request:

```text
requested: engine=fem, device=cpu|cuda, precision=double, mode=strict,
           operator=full_2x2, k=(0,0,0), include_demag=true,
           bias_field_sweep.samples_a_per_m=[...]
resolved:  solver_adapter=k0_poisson_airbox_cpu_schur_slepc
           or k0_poisson_airbox_gpu_petsc_slepc,
           algebraic_form=schur_reduced_descriptor,
           spectral_transform=shift_invert,
           spectral_scalar_mode=real_split,
           assembly_kind=mfem_weak_form_shared_domain
```

`BiasFieldSweepIR` is the physics-owned request. The planner creates one
sample plan per declared field and preserves requested and resolved execution
for each sample. The former runner-local `execute_bias_field_sweep` lifecycle
is not a valid production executor after removal of hidden relaxation: it has
no user-owned stop contract from which to create a per-sample accepted handoff.
Production execution therefore remains fail-closed pending an approved
stage-materialization contract that expands every sample to an explicit
`relax -> AcceptedFemRelaxStageHandoff.v3 -> eigenmodes` sequence (with an
optional certificate-preserving device change).
`validate_bias_field_sweep_oracle_contract` prevents analytical Kittel metadata
from becoming a field, equilibrium, target or solve-acceptance input.

### 5.2 Native and artifact provenance

The schema migration is append-only and fail-closed. The legacy
`AcceptedFemRelaxStageHandoff.v2`, `LinearizationState.v6` and
`equilibrium_artifact.v7` contracts are frozen. The production handoff uses:

```text
CertifiedFemEquilibriumFields.v1
AcceptedFemRelaxStageHandoff.v3
LinearizationState.v7
equilibrium_artifact.v8
```

Handoff v3 binds the full v2 completion/equilibrium identity, the exact
certified field-bundle digest, `equilibrium_material_signature`,
`equilibrium_static_physics_signature` and
`equilibrium_boundary_signature`. `modal_operator_signature` and
`modal_dynamic_boundary_signature` are target-eigensolve identities and remain
separate. This split prevents modal-only fields such as `operator.kind` and
`spin_wave_bc` from being misused as proof of the preceding relaxation.

`CertifiedFemEquilibriumFields.v1` carries final `H_ex`, `H_demag`, `H_ext`,
`H_eff` and `phi`. Its content digest proves exact transport, but shape,
finiteness and hash checks alone do not prove source material/physics/BC
identity or the component relation for `H_eff`; v3 validation must establish
those facts before native assembly. Because v8 publicly adds the source-field
digest and split source/modal signatures, this is a real payload change and
cannot be written under `equilibrium_artifact.v7`.

The native modal payload carries:

```text
frequency_domain_request_payload_abi_version = 19
frequency_domain_legacy_result_abi_version = 18
assembly_kind = mfem_weak_form_shared_domain | synthetic_algebraic_oracle
outer_boundary_kind = poisson_robin | poisson_dirichlet | pure_neumann
gauge_policy = none | mean_zero_augmented
gauge_reason = coercive_outer_boundary | pure_neumann_nullspace
spectral_scalar_mode = complex | real_split
sigma_real_per_s, sigma_imag_rad_per_s
```

The boundary, gauge, and reason form one validated tuple. `poisson_robin` and
`poisson_dirichlet` require `gauge_policy=none` and
`gauge_reason=coercive_outer_boundary`; `pure_neumann` requires
`gauge_policy=mean_zero_augmented`, normalized quadrature-assembled mean
weights, and `gauge_reason=pure_neumann_nullspace`. Synthetic PA-E1/PA-E4b
payloads remain algebra-only and cannot establish a production claim.

`eigen/field_sweep.v1.json` uses the writer-owned axis name
`scan_axis.coordinate="bias_field_a_per_m"` and sample value
`bias_field_a_per_m`, both in `A/m`. The display conversion is named `mu0_H`
and uses tesla. `external_field_a_per_m` is a spectrum/runtime diagnostic from
which the writer reads the physical sample; it is not the field-sweep axis
name.

`k0_kittel_validation` remains postsolve metadata only. It may compare the
solved physical samples with {eq}`eq-poisson-airbox-kittel-oracle`, but must not
change the authored field, assembled blocks, equilibrium, target, lane, status
or signatures.

### 5.2.1 Klasyfikacja produktu dla skanu pola przy `k=0`

Wielopunktowy `BiasFieldSweep` przy stałym wektorze Blocha
`k=(0,0,0)` pozostaje modalnym skanem pola, a nie skanem dyspersji. Każda
próbka musi mieć własny zaakceptowany stan równowagi i własny wynik modalny,
natomiast `path_s` opisuje wyłącznie kolejność/współrzędną skanu pola. Nie
wolno używać liczby próbek ani obecności `path_s` jako sygnału dyspersji.

Klasyfikacja źródłowa jest fail-closed względem fizycznego wektora:

| Warunek próbek | `calculation_mode` | `k_sampling` | Publikowane podprodukty |
|---|---|---|---|
| wszystkie `k_vector == (0,0,0)` | `free_modes` | `single` | `spectrum`, `mode_fields` oraz zadeklarowany `field_sweep` |
| co najmniej jedna niezerowa składowa `k_vector` | `dispersion_modal` | `path` | `spectrum`, `branches`, `dispersion`, `mode_fields` zgodnie z manifestem |

Reguła jest zaimplementowana wspólnie w
`crates/fullmag-runner/src/eigen/artifacts/common.rs`
(`modal_manifest_execution`, `eigen_calculation_mode`) i
`crates/fullmag-runner/src/fem/eigen_path_manifest.rs`
(`build_eigen_path_frequency_domain_manifest`, `eigen_path_calculation_mode`).
Dzięki temu pozostałe po poprzednim runie
`branches.v2.json` lub `dispersion.csv` nie są publikowane w manifeście
bieżącego skanu `k=0` i nie mogą zasilić drzewa `Results`.

Analityczne reference solvery (`kalinikos_slab_n0` oraz
`synthetic_demag_factor`) mogą dostarczyć widmo i metadane walidacji, ale nie
mają prawa tworzyć mode fields bez topology-bound payloadu. Runner publikuje
ich mode bundle tylko po jawnym `EigenMode` i poprawnej `mesh_id`/fingerprint;
przy samym `EigenSpectrum` lub `DispersionCurve` nie wykonuje ukrytej próby
zapisu mode fields. Jawne żądanie bez tożsamości siatki jest odrzucane
fail-closed. Ta reguła chroni przed wizualizacją placeholdera jako pola
fizycznego i pozostawia produkcyjne mode fields wyłącznie ścieżce FEM z
certyfikowanym źródłem siatki.

### 5.3 Current ABI and managed-runtime status

The current recovery worktree is based on HEAD
`2e7ce7579ca5879901a297f23d8bffbe475d9b8d` plus dirty source changes. The
request and shared payload use append-only ABI v19 while the legacy by-value
result stays frozen at ABI v18. A managed bundle matched source snapshot
`0ff044a0cb15314d18bc481b76064abcb20b32476ec4f48bd909d2a567650c07` and
executed the periodic-antidot CPU workflow through accepted relaxation and
native shared-domain assembly. Subsequent source changes that bind the native
field consistency check to the acceptance certificate have not yet been
exported: the durable ext4 runtime store lacked staging headroom. No spectrum
or mode-field artifact was produced. This is partial debugging evidence, not
CPU or GPU execution qualification, so both lanes remain
`source_visible / unvalidated`.

The recovery source emits `AcceptedFemRelaxStageHandoff.v3` while retaining the
frozen v2 record and hash for backward compatibility. It binds
`CertifiedFemEquilibriumFields.v1`, completion and acceptance-certificate
digests, and source material/static-physics/static-boundary signatures; the
negative source-to-target signature tests are present. The managed validator
now accepts both the frozen v2 fixture contract and the current v3 handoff,
including the certified-field digest and split source signatures. It still
checks the published `equilibrium_artifact.v7` and `LinearizationState.v6`
names emitted by the current runner; fresh managed runtime evidence is still
missing, so an accepted handoff can reach assembly but cannot by itself qualify
a production spectrum or mode set.

The full-GPU execution attestation is only partially implemented. The accepted
version split reserves request/shared payload v19, keeps the legacy by-value
result at v18 and assigns the caller-sized attestation envelope v20. Source now
contains the v20 symbol, complete-prefix sidecar, idempotent ownership boundary,
append-only layout query v5 and a fail-closed Rust consumer. It intentionally
publishes `MEASUREMENT_UNAVAILABLE`: HYPRE device policy, measured object graph,
transfer counters and production attestation population remain absent. GPU
diagnostics therefore must not synthesize a device-resident or
production-qualified claim.

Control Room already has typed spectrum/mode metadata resources, a binary FMVP
mode-field path, five complex display views and a topology-bound viewport
overlay at source level. The Results resolver now projects only a ready
`result_manifest` product and explicitly published subproducts; responsive
Explorer rows and a stale-`Dispersion` regression smoke are also covered.
Execution/residency qualification remains unknown, and no real CPU/GPU
browser/WebGL smoke has selected and animated published modes. These are K0-G9
blockers, not presentation-only follow-up.

(round-trip-and-failure-semantics)=
## 6. Round-trip and failure semantics

Script export reproduces the stage-first Python fields and their canonical
`ProblemIR` destinations. The exported request must preserve requested intent;
the runtime report separately records resolved execution, solver adapter,
device ownership, transfer audit, and artifact provenance. This separation is
required for reproducibility and for comparing CPU and GPU runs.

Validation errors are fail-closed. The planner rejects missing accepted
equilibrium fields, a missing shared-airbox periodic certificate, an invalid
boundary/gauge tuple, a nonzero k-vector in the K0 lane, a real target applied
to the unrotated imaginary-axis pencil, or a request for an unavailable
device-resident realization. Unsupported combinations are reported with the
requested fields and the resolved capability reason; they do not silently
select CPU, synthetic algebra, or a different demagnetization boundary.

Any artifact with `assembly_kind=synthetic_algebraic_oracle` must carry
`production_periodic_airbox_claim=false`. Production-labelled periodic-airbox
verification requires `assembly_kind=mfem_weak_form_shared_domain` and matching
managed assembly and physics evidence.

(implementation-mapping)=
## 7. Implementation and evidence mapping

| Contract | Stable source owner | Test/evidence boundary |
|---|---|---|
| Public physical sweep | `packages/fullmag-py/src/fullmag/model/eigen.py` + `BiasFieldSweep` | Python constructor and round-trip tests; no solve qualification |
| Canonical sweep IR and legality | `crates/fullmag-ir/src/study.rs` + `BiasFieldSweepIR`; `crates/fullmag-ir/src/lib.rs` + `ProblemIR::validate` | IR rejection tests for exact Gamma, double, strict, demag and x/y-periodic/open-z |
| Per-sample execution and Kittel separation | `crates/fullmag-runner/src/fem/eigen_execution.rs` + `execute_bias_field_sweep`; `crates/fullmag-runner/src/fem/eigen_sweep.rs` + `validate_bias_field_sweep_oracle_contract` | Oracle isolation is source tested; current runner-local lifecycle is explicitly non-production because it cannot create certified per-sample equilibria |
| Request-v19/result-v18 native magnetic block | `backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp` + `assemble_native_magnetic_a_qq` | Native MFEM source tests for P1 `tet4|prism6` exchange, certificate-bound field tolerance, unsupported anisotropy/DMI and demag identity |
| Shared-domain import and assembly | `backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp` + `assemble_poisson_airbox_shared_domain` (implementation in the matching `.cpp`) | Native shared-domain source tests; no current-snapshot runtime promotion |
| CPU Schur and two-pass window | `backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.cpp` + `solve_poisson_airbox_modal_eigen_cpu_schur` | Focused synthetic certificate tests; source evidence only |
| GPU PETSc/SLEPc, persistent state and Schur application | `backends/fem/gpu/frequency_domain/modal_petsc_slepc.cpp` + `solve_poisson_airbox_modal_eigen_gpu_petsc_slepc`, `create_gpu_solver_state` and `apply_schur` | Focused synthetic GPU adapter tests; no fresh device execution or production scaling proof |
| Caller-sized GPU attestation result v20 | `native/include/fullmag_fem.h`, `backends/fem/src/api.cpp`, `crates/fullmag-fem-sys/src/lib.rs` and `crates/fullmag-runner/src/native_fem/frequency_domain.rs` | Symbols, V1 sidecar, layout v5, destroy and fail-closed consumer are source-visible; managed ABI parity and measured attestation remain unvalidated |
| Native diagnostics and eigen-v2 artifact writer | `crates/fullmag-runner/src/fem/eigen_native_window.rs` + `native_solver_diagnostics_json`; `crates/fullmag-runner/src/fem/eigen_output.rs` + `write_eigen_v2_bundle` | Source serialization contracts; no managed-runtime or scientific qualification implied |
| Diagnostics and mode-field API resources | `crates/fullmag-api/src/router_v2/handlers/analysis/frequency_domain.rs` + `get_frequency_domain_eigen_diagnostics_v2` and `get_frequency_domain_eigen_mode_field_meta` | API source contracts; native browser evidence remains open |
| Results Inspector mode-field resource | `apps/control-room/src/modules/inspector/inspectors/results/frequency-domain/FrequencyDomainResourceSpecs.tsx` + `EigenModeFieldResourceInspectorPanel` | React source/tests only; no native browser qualification |
| Unified viewport mode-field overlay | `apps/control-room/src/kernel/visualization/ModeFieldOverlayIntentController.ts` + `class ModeFieldOverlayIntentController` | Controller source/tests only; no WebGL/runtime qualification |
| Field-sweep plot and Inspector | `apps/control-room/src/modules/analysis-plots/hooks/useAnalysisFrequencyData.ts` and `apps/control-room/src/modules/inspector/panels/frequency-domain/FrequencyDomainFieldSweepPanel.tsx` | Currently hardcoded unsupported; requires typed series/availability implementation and real browser proof |
| Results mode availability and execution qualification | `apps/control-room/src/modules/explorer/builders/frequencyDomainExplorerNodes.ts` (`activeFrequencyDomainProduct`, `publishedFrequencyDomainArtifact`) and `apps/control-room/src/modules/inspector/panels/frequency-domain/FrequencyDomainPublishedState.ts` | Results children are now gated by the ready published manifest; backend/device/residency qualification and real browser evidence remain open |
| Results product classification for field sweeps | `crates/fullmag-runner/src/eigen/artifacts/common.rs` (`eigen_calculation_mode`) + `crates/fullmag-runner/src/fem/eigen_path_manifest.rs` (`eigen_path_calculation_mode`, `build_eigen_path_frequency_domain_manifest`) | Multi-sample `k=0` sweep is `free_modes`/`single`; nonzero `k_vector` is required for `dispersion_modal`/`path`; Rust regression tests pass, managed runtime unvalidated |
| Reference mode-field publication gate | `crates/fullmag-runner/src/fem/eigen_path.rs` (`mode_fields_requested`) + `crates/fullmag-runner/src/fem/eigen_path_artifacts.rs` (`eigen_path_mode_artifacts_from_result`); `crates/fullmag-runner/src/eigen/artifacts/mode_bundle.rs` (`write_mode_bundle`) and `crates/fullmag-runner/src/eigen/artifacts/common.rs` (`mode_source_mesh_identity`) | No hidden mode bundle for spectrum-only requests; explicit analytic mode request fails closed without mesh identity; dispatch and artifact tests pass |
| Field-sweep artifact axis | `crates/fullmag-runner/src/eigen/artifacts/field_sweep.rs` + `field_sweep_axis` | Writer emits `bias_field_a_per_m` and `mu0_H`; verifier consistency is a separate gate |

## 8. Discrete realization and validation strategy

The CPU and GPU lanes share the FEM weak-form physics and descriptor signs,
but use separate PETSc runtime realizations. CPU source uses host vectors, a
persistent Schur MatShell and an exact materialized shifted preconditioner only
through dimension 1024. GPU source uses PETSc/SLEPc CUDA types and materializes
the shifted operator only through dimension 1024. Both materialized paths are
validation-only. The future production bindings require
`matrix_free_schur_selected_spectrum`, including a measured
`operator_dimension > 1024`; HYPRE and scalable matrix-free convergence remain
unvalidated until executed evidence exists. No transfer, allocation, residency
or readiness claim is promoted from source inspection.

Validation proceeds in this order:

1. Manufactured Robin and Dirichlet potential tests establish weak-form signs
   and gauge policy.
2. Sphere/ellipsoid tests establish demag field sign and energy positivity.
3. Primitive/supercell x/y PBC tests establish airbox periodic reduction.
4. Physical `BiasFieldSweep` samples establish K0-1, K0-2 and K0-3 Larmor,
   local-stiffness and thin-film Kittel behavior; analytical Kittel metadata
   participates only after each solve.
5. Multi-mode selected-spectrum tests establish the target transformation.
6. CPU `frequency_window` tests perturb both shift schedule and `nev`, preserve
   degenerate clusters by rank, compare invariant subspaces, and fail closed on
   disagreement, cancellation, or diagnostic truncation.
7. GPU `frequency_window` source tests exercise the same two-pass certificate,
   rank-two degeneracy, split-cluster disagreement, failed refinement,
   between-pass cancellation, and schedule truncation; runtime execution is a
   separate gate.
8. CPU/GPU parity applies only after both operate on the same real assembled
   blocks and both certify the original descriptor residual.
9. Component-participation oracle uses a complex two-object P1/tet4 fixture,
   checks global/object/component sums, scale invariance, consistent-mass
   weighting against a hand-evaluated element result, unavailable reasons and
   solver-device versus `observable_lane` provenance. It is not complete
   until Task 2 adds the runner implementation and its focused oracle.

(validation)=
## 9. Validation evidence and completion gates

The current snapshot has source contracts and focused synthetic tests for the
claims introduced here. A managed CPU antidot run reached shared-domain
assembly but stopped before spectrum production, and it predates the latest
certificate-bound field-tolerance source change; it is therefore not current
completion evidence. Older
Kittel-driven fixtures also cannot qualify the physical field-sweep contract
when analytical samples supplied the field.

Promotion of either exact scope requires a fresh managed runtime tied to the
exact source snapshot, request/shared-payload ABI v19 and result ABI v18, then:

1. three-to-five physical bias samples with accepted equilibrium provenance;
2. P1 mesh and airbox-padding convergence plus original-block residuals;
3. CPU/GPU block, action, frequency, residual and accepted/rejected parity;
4. GPU device identity, no-fallback, persistent-state, allocation and transfer
   evidence;
5. three-size scaling including at least one measured
   `operator_dimension > 1024` on `matrix_free_schur_selected_spectrum`,
   Compute Sanitizer and immutable release evidence;
6. artifact, OpenAPI/Control Room and browser-native provenance checks.

Until all applicable gates pass, `validated_scope` and `executable_scope` stay
null for the production CPU/GPU readiness cells.

### 9.1 K0-G0–K0-G9 qualification gates

These gates are cumulative. A source symbol, a declared zero counter or a
materialized oracle cannot replace measured managed-runtime evidence. Host
boundaries for native modal setup, `EPSSolve` and final vector export use the
same monotonic clock as CUPTI. The vector-export envelope starts at the first
host copy and ends at the last completed host copy. It can include the device
reconstruction of intervening modes. These boundaries remain useful when the
raw capture reaches its size or duration limit. They locate phases in the raw
trace and do not establish transfer coverage. In headless modal capture,
`fullmag_fem_cuda_trace_start_modal_v1` applies the size and duration budgets
to the NDJSON sample. Tagged native phase collection continues until the
collector closes. A sample cut-off preserves the real collector loss counters.
Activity loss and incomplete native phase coverage still invalidate the
measurement. Runtime qualification of this capture mode is pending.
The collector aggregates timed records as they arrive and chains bounded
groups into the versioned phase digest. The solve interval is half-open. A
device fence after the recorded end lets CUPTI deliver pending activity
without adding that fence to the interval counters.

| Gate | Required evidence and threshold |
|---|---|
| K0-G0 identity/preflight | Host and managed container agree on GPU UUID/name/compute capability; PETSc CUDA initialization succeeds; source snapshot equals the runtime manifest; unavailable GPU fails closed. |
| K0-G1 negative contracts | Missing CUDA, CPU-backed Vec, wrong HYPRE policy, stale digest, illegal scope, NaN/zero count and fallback attempts reject before solve with stable reasons. |
| K0-G2 runtime substrate | A real modal mini-problem executes the complete `MatShell + STSINVERT + KSP + PCHYPRE + BV` object graph. |
| K0-G3 measured residency/scaling | `measurement_state=measured`; hot-loop computational H2D bytes, D2H bytes, full-vector crossings and host synchronizations are each zero; each scalar telemetry payload is at most 256 bytes and count is monitor-callback-bounded; native and external trace agree; three measured matrix-free dimensions are distinct and increasing, with at least one `operator_dimension > 1024`. |
| K0-G4 CPU oracle | CPU has a complete window, finite positive modes, original block residuals and independent postsolve Kittel certificate. |
| K0-G5 GPU physics | GPU passes manufactured/action parity, full residuals, physical Kittel sweep, mesh convergence and airbox-padding convergence without reference data in solver input. |
| K0-G6 CPU/GPU parity | Relative cluster-frequency delta $\le 10^{-8}$; sine of largest invariant-subspace angle $\le 10^{-8}$; aligned complex mode-field relative delta $\le 10^{-7}$; accepted/rejected mismatch count is zero; each lane has original $\epsilon_{\mathrm{full}}\le 10^{-8}$. |
| K0-G7 Kittel/antidot | Uniform overlap $\ge 0.95$; branch/subspace continuity $\ge 0.85$; residual, tangent leakage and seam mismatch $\le 10^{-8}$; Kittel maximum/median relative error $\le 2\times10^{-2}/10^{-2}$; finest-two mesh/airbox deltas $\le 10^{-2}/5\times10^{-3}$; fitted $M_{\mathrm{eff}}$ mesh/truncation/error deltas $\le 10^{-2}/5\times10^{-3}/5\times10^{-3}$; fitted relative standard uncertainty $\le 2.5\times10^{-3}$; scaled-Jacobian condition $\le 10^6$; Poisson original constraint residual $\le 10^{-8}$; the periodic antidot preserves mesh/equilibrium identity and emits nonempty spectrum and mode fields. |
| K0-G8 robustness/performance | Repetition, reuse/invalidation, cancellation, OOM admission and device loss preserve lifecycle without leaks; equal-physics CPU/GPU performance is reported without an invented minimum speedup; `memcheck`, `racecheck` and `synccheck` have separate sidecars. |
| K0-G9 UI/release | Typed API/resources, Results attestation, binary fields, native browser/WebGL/source-mesh proof and an immutable, hash-bound, two-identity release/promotion chain all pass. |

## 10. Completeness checklist

- [x] Public `BiasFieldSweep` Python/IR/planner/runner source contract
- [x] Request-v19/result-v18 native MFEM `A_qq` source owner for bounded P1 `tet4|prism6` exchange and certificate-consistent field terms
- [x] Shared-domain BC/gauge, rotated-pencil and original-block residual source contracts
- [x] Source-level two-pass CPU window refinement certificate with cluster-rank
  and invariant-subspace comparison
- [x] Source-level two-pass GPU window refinement certificate with cluster-rank
  and invariant-subspace comparison
- [x] `AcceptedFemRelaxStageHandoff.v3` with certified fields and source material/static-physics/static-BC identity checks at source/test level
- [x] Publication contract for `volume_weighted_complex_l2_fraction.v1`, including consistent P1/tet4 mass form, scopes, units and unavailable semantics
- [x] Runner source implementation, managed transport, append-only `spectrum.v3`
  publication and complex two-object oracle for
  `volume_weighted_complex_l2_fraction.v1`; managed-runtime qualification remains open
- [ ] `LinearizationState.v7` and `equilibrium_artifact.v8` migration with old-schema rejection tests
- [ ] Fresh authoritative managed-runtime execution of the CPU window certificate
- [ ] Fresh authoritative managed-runtime execution of the GPU window certificate
- [ ] Independent K0-3 physical sweep convergence and managed CPU/GPU parity
- [ ] Full persistent GPU EPS/ST/KSP/BV state and explicit invalidation proof
- [ ] GPU matrix-free convergence and scaling beyond the materialized bound
- [ ] Nonzero-k Floquet dynamic demag

(limitations)=
## 11. Known limits and deferred work

Nonzero-k dynamic demag, damping qualification, nonuniform-texture
qualification, arbitrary mesh-size coverage, GPU matrix-free convergence,
large-problem scaling, anisotropy/DMI in native `A_qq` and broad
periodic-airbox release gates remain open.
They must fail explicitly rather than reuse this bounded k=0 path.

The component-participation contract is documentation-complete but artifact
unavailable until its P1/tet4 consistent-mass implementation, membership
oracle and provenance writer land. It must not be presented as FEM/FDM parity
or GPU postprocessing qualification before the corresponding runtime evidence.

The two-pass window certificate establishes stability of the requested modal
prefix under one deterministic shift-grid and `nev` perturbation. It is not a
contour-integral eigenvalue count and must not be interpreted as a mathematical
proof that every eigenvalue in an arbitrary interval was found.

(scientific-bibliography)=
## 12. Scientific bibliography

- W. F. Brown Jr., “Micromagnetics,” *Interscience Tracts on Physics and
  Astronomy*, no. 18, Wiley, 1963. Stable catalogue:
  [WorldCat 459671](https://search.worldcat.org/title/459671).
- D. R. Fredkin and T. R. Koehler, “Hybrid method for computing demagnetizing
  fields,” *IEEE Transactions on Magnetics* 26(2), 415–417 (1990),
  [doi:10.1109/20.106342](https://doi.org/10.1109/20.106342).
- C. Kittel, “On the Theory of Ferromagnetic Resonance Absorption,”
  *Physical Review* 73, 155–161 (1948),
  [doi:10.1103/PhysRev.73.155](https://doi.org/10.1103/PhysRev.73.155).
- V. Hernandez, J. E. Roman and V. Vidal, “SLEPc: A Scalable and Flexible
  Toolkit for the Solution of Eigenvalue Problems,” *ACM Transactions on
  Mathematical Software* 31(3), 351–362 (2005),
  [doi:10.1145/1089014.1089019](https://doi.org/10.1145/1089014.1089019).
- NVIDIA, *cuDSS 0.8.0 Data Types*, `CUDSS_DATA_MEMORY_ESTIMATES`,
  [official documentation](https://docs.nvidia.com/cuda/cudss/0.8.0/types.html).

(source-code-index)=
## 13. Source-code index

Stable `path + symbol` is the primary current-source identity. The immutable
links below preserve the last committed documentation baseline
`fe73ad661c55cc490faf076eb88f9ba387a9ac01`; they do not include dirty recovery
changes based on `2e7ce7579ca5879901a297f23d8bffbe475d9b8d`. Runtime or
qualification claims therefore require a fresh committed source and matching
managed manifest, not these links alone.

| Equation/claim | Lane | Repository path + stable symbol | Responsibility | Tests | Evidence status | Immutable link |
|---|---|---|---|---|---|---|
| source-gpu-window-discovery | FEM GPU | `backends/fem/gpu/frequency_domain/modal_petsc_slepc.cpp` + `solve_gpu_frequency_window_locked` | Retain certified interior modes from shifted GPU solves for global cluster selection. | three-mode discovery with two-mode publication | native regression pending | source checkpoint pending |
| source-gpu-window-discovery-regression | FEM GPU | `backends/fem/tests/frequency_domain/gpu_k0_modal_petsc_slepc_test.cpp` + `main` | Execute the frequency-window discovery regression. | FrequencyWindowPublishesSelectedSearchWithoutCount | native execution pending | source checkpoint pending |
| source-scene-pbc-script | Python authoring | `packages/fullmag-py/src/fullmag/runtime/script_builder/render.py` + `render_scene_document_as_script` | Recreate editable public scripts without losing the independently authored PBC policy. | interpreted round-trip regression | source-visible; runtime pending | source checkpoint pending |
| source-finite-layer-nodal-ms-static | FEM CPU | `backends/fem/cpu/mfem/interactions/demag_poisson_recovery.cpp` + `recover_demag_poisson_field_impl` | Apply quadrature-interpolated nodal Ms in the field numerator and nodal lumped Ms in the denominator; keep visual H unweighted. | nodal_ms_recovery_matches_lumped_modal_dual_mass | prepared, not compiled | source checkpoint pending |
| source-finite-layer-nodal-ms-modal | FEM CPU | `backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp` + `recompute_shared_domain_static_demag_p1` | Use interpolated nodal Ms in static recovery numerator and nodal dual mass in its denominator. | finite-airbox static reassembly path | prepared, not compiled | source checkpoint pending |
| source-finite-layer-nodal-ms-modal-assembly | FEM CPU | `backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp` + `assemble_poisson_airbox_shared_domain_payload` | Assemble modal nodal-Ms source and B_qq consistently with the lumped dual mass. | independent P2 A_phiq and B_qq oracle | prepared, not compiled | source checkpoint pending |
| source-finite-layer-nodal-ms-regression | FEM CPU | `backends/fem/tests/demag_poisson_contract.cpp` + `nodal_ms_recovery_matches_lumped_modal_dual_mass` | Compare cached and direct static recovery with an independent quadrature oracle; visualization gradient stays unweighted. | nodal_ms_recovery_matches_lumped_modal_dual_mass | prepared, not compiled | source checkpoint pending |
| source-finite-layer-nodal-ms-modal-regression | FEM CPU | `backends/fem/tests/frequency_domain/poisson_airbox_shared_domain_test.cpp` + `main` | Check P2 A_phiq against interpolated-Ms quadrature and B_qq against the nodal lumped dual mass. | finite_airbox_p2 nodal-Ms oracle | prepared, not compiled | source checkpoint pending |
| source-finite-layer-nodal-ms-cuda-csr | FEM GPU | `backends/fem/gpu/cuda/demag_poisson/mixed_operator_assembly_csr.cpp` + `assemble_mixed_demag_operators_with_csr` | Use interpolated nodal Ms in the physical recovery numerator and nodal Ms in the lumped dual-mass denominator. | CUDA CSR recovery fixture | prepared, not compiled | source checkpoint pending |
| source-finite-layer-nodal-ms-cuda-maps | FEM GPU | `backends/fem/gpu/cuda/demag_poisson/mixed_operator_assembly_maps.cpp` + `assemble_mixed_demag_operators_with_row_maps` | Apply the same nodal-Ms moments through CUDA row-map assembly. | CUDA row-map path source review | prepared, not compiled | source checkpoint pending |
| source-finite-layer-nodal-ms-cuda-regression | FEM GPU | `backends/fem/tests/demag_poisson_contract.cpp` + `mixed_p1_gpu_rhs_and_magnetic_recovery_match_cpu_mfem` | Compare CSR recovery to CPU quadrature and check the analytic nodal-Ms prism moment. | mixed_p1_gpu_rhs_and_magnetic_recovery_match_cpu_mfem | prepared, not compiled | source checkpoint pending |
| source-finite-layer-p2-native-gradient | FEM CPU | `native/include/fullmag_fem.h` + `fullmag_fem_p2_volume_average_gradient_workspace_evaluate_v1` | Declare the full MFEM H1(P2) gradient evaluator for tet/prism/hex elements, including face and cell DOFs. | p2_volume_average_gradient_workspace_uses_prism_face_dofs | prepared, not compiled | source checkpoint pending |
| source-finite-layer-p2-prism-regression | FEM CPU | `backends/fem/tests/frequency_domain/poisson_airbox_shared_domain_test.cpp` + `main` | Invoke the prism quadrilateral-face regression against a complete MFEM H1(P2) quadrature oracle. | p2_volume_average_gradient_workspace_uses_prism_face_dofs | prepared, not compiled | source checkpoint pending |
| source-finite-layer-p2-artifact-manifest | FEM CPU | `crates/fullmag-runner/src/fem/eigen_physical_potential.rs` + `physical_potential_artifacts_for_profile_with_p2` | Keep vertex trace distinct from full H1(P2) coefficients and save element-associated physical fields with explicit basis metadata. | Rust artifact regressions | prepared, not run | source checkpoint pending |
| source-nearest-ksp-shared-consumer | FEM CPU | `scripts/de_shifted_ksp_trial.py` + `_validate_shifted_solve_diagnostics` | Shared strict true-residual configuration/count/criterion validation for nearest and window; no synthetic window or recursive residual substitution. | interpreted regression | source/fixtures only; managed nearest NOT VERIFIED | current task checkpoint required |
| source-nearest-ksp-selection-consumer | FEM CPU | `scripts/de_shifted_ksp_trial.py` + `validate_shifted_ksp_trial` | Single nonzero indexed Floquet nearest metadata, target, restart and EPS-dimensions binding; selected-only result, no spectrum completeness. | interpreted regression | source/fixtures only; managed nearest NOT VERIFIED | current task checkpoint required |
| source-nearest-ksp-driver-admission | FEM CPU | `scripts/run_de_100nm_pilot.py` + `_validate_shifted_ksp_trial_request` | Admit explicit native single-nonzero DE/BV nearest trial; reject dense/Gamma/grouped selection. | interpreted regression | source/fixtures only; managed nearest NOT VERIFIED | current task checkpoint required |
| source-nearest-ksp-driver-receipt | FEM CPU | `scripts/run_de_100nm_pilot.py` + `_validate_krylov_trials` | Forward resolved selection, target Hz and integer restart to nearest consumer while retaining separate Gamma/window routes. | interpreted regression | source/fixtures only; managed nearest NOT VERIFIED | current task checkpoint required |
| source-nearest-ksp-consumer-tests | FEM CPU | `scripts/test_de_shifted_ksp_trial.py` + `test_nearest_accepts_single_de_bv_positive_negative_gmres_and_fgmres` | Interpreted synthetic positive/negative telemetry regression; not native runtime or physical qualification. | interpreted regression | source/fixtures only; managed nearest NOT VERIFIED | current task checkpoint required |
| source-nearest-ksp-driver-tests | FEM CPU | `scripts/test_run_de_100nm_pilot.py` + `test_nearest_krylov_receipt_receives_target_and_integer_restart` | Interpreted driver admission/forwarding/rejection regression; no solver execution. | interpreted regression | source/fixtures only; managed nearest NOT VERIFIED | current task checkpoint required |
| source-nearest-floquet-ksp-telemetry | FEM CPU | `backends/fem/cpu/frequency_domain/production_cpu_modal_eigen.cpp` + `floquet_shifted_ksp_diagnostics_json_fields` | Serializes cached true-residual and monitor progress for actual Floquet nearest success/error and window; preserves unavailable values and separates recursive residual. | prepared native production-path regression | source review PASS; native compilation/runtime NOT VERIFIED | new task checkpoint required; runtime228 predates producer |
| source-nearest-floquet-ksp-monitor-capture | FEM CPU | `backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp` + `capture_floquet_shifted_ksp_progress` | Copies monitor callback values to a plain snapshot before hard-error unwind; callback reason is observation only, never final reason. | prepared hard-error fixture | source review PASS; native compilation/runtime NOT VERIFIED | new task checkpoint required |
| source-nearest-floquet-ksp-failure-regression | FEM CPU | `backends/fem/tests/frequency_domain/floquet_modal_solver_test.cpp` + `main` (invokes `executes_native_sparse_matshell_above_dense_bound`) | Prepared hard EPSSolve failure fixture checks cached progress survives while final-query diagnostics remain unavailable; source only. | native regression source | prepared; not compiled or run | new task checkpoint required |
| source-nearest-floquet-ksp-failed-consumer | FEM CPU | `scripts/de_failed_modal_diagnostic.py` + `_validate_ksp_monitor_progress` | Preserves terminal failure monitor telemetry and rejects inconsistent availability/final-query claims. | interpreted failed-log regressions | interpreted checks PASS; native runtime NOT VERIFIED | new task checkpoint required |
| source-nearest-floquet-ksp-regression | FEM CPU | `backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp` + `main` | Invokes actual shared-domain nearest producer and generic/K0 absence checks; algebraic fixture, no physical qualification. | modal_nonzero_k_floquet_shared_domain_nearest_reports_shifted_ksp_diagnostics; modal_shift_invert_sparse_payload_can_be_assembled_from_mfem_operator | prepared only; native compilation/execution NOT RUN; hard-error fixture source prepared | new task checkpoint required |
| source-de-air-layer-planner / eq-de-air-grading-controlled-sequence | FEM CPU | `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py` + `_box_airbox_layer_levels` | Exact film planes and capped exterior growth recurrence; no convergence claim. | controlled input and actual-mesh comparison | source inspected; controlled runtime pending | immutable runtime source 57182911c6e8e721b8ee9705aa7f70491c70fe94 |
| source-de-air-request-admission | FEM CPU diagnostic input | `scripts/run_de_100nm_pilot.py` + `_validate_air_growth_rate_request` | Reject ambiguous/builtin/parallel requests; require standalone single-k DE and explicit versioned input. | focused interpreted input/metadata regressions | source under review; runtime pending | task source commit will bind input; native capsule remains57182911c6e8e721b8ee9705aa7f70491c70fe94 |
| source-de-air-resolved-metadata | FEM CPU diagnostic input | `scripts/run_de_100nm_pilot.py` + `validate_air_growth_rate_metadata` | Require matched requested, declared and effective mesh growth; reject ignored controls and nonfinite/bool/missing metadata. | focused interpreted input/metadata regressions | source under review; runtime pending | task source commit will bind input; native capsule remains57182911c6e8e721b8ee9705aa7f70491c70fe94 |
| source-de-air-input-growth | FEM CPU diagnostic input | `examples/fem_de_smoke_numeric.py` + `AIR_GROWTH_RATE` | Read validated diagnostic growth setting with historical default1.3; author existing universe mesh intent and declare runtime provenance. | focused interpreted input/metadata regressions | source under review; runtime pending | task source commit will bind input; native capsule remains57182911c6e8e721b8ee9705aa7f70491c70fe94 |
| source-k0-request-vector | FEM CPU | `backends/fem/src/frequency_domain/modal_eigen_solver.cpp` + `modal_request_k_vector_json_field` | Publish declared request-derived wavevector provenance on the direct K0 result and diagnostics path without inventing an undeclared zero vector. | prepared native actual-entry regression; strict consumer cases | source WIP; managed runtime NOT VERIFIED | current source; checkpoint pending |
| source-k0-eps-hard-error | FEM CPU | `backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.cpp` + `fail_production_schur` | Preserve terminal status, failure message and stop reason when a hard EPS error aborts the production Schur solve. | source lifetime review; isolated failure-path gate pending | source WIP; managed runtime NOT VERIFIED | current source; checkpoint pending |
| source-gamma-query-trial | FEM CPU | `scripts/de_gamma_krylov_trial.py` + `validate_gamma_krylov_trial` | Verify actual per-Gamma and per-pass EPS/ST configuration against requested tuning, independently of physical residual qualification. | scoped source regression; interpreted query cases | source WIP; managed runtime NOT VERIFIED | current source; checkpoint pending |
| source-k0-linear-progress | FEM CPU | `backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.cpp` + `production_modal_ksp_convergence_test` | Emit actual KSP norm and explicit Poisson/ST role, independently of physical modal residual. | prepared native/consumer regression | source WIP; managed runtime NOT VERIFIED | current source; immutable checkpoint pending |
| source-modal-progress-json | FEM CPU | `backends/fem/cpu/frequency_domain/poisson_airbox_modal_eigen.hpp` + `poisson_airbox_modal_emit_progress` | Publish nullable physical residual and distinct tagged linear-solver diagnostics without invalid nonfinite JSON. | prepared native/consumer regression | source WIP; managed runtime NOT VERIFIED | current source; immutable checkpoint pending |
| source-modal-progress-decoder | FEM CPU | `crates/fullmag-runner/src/fem/eigen_progress.rs` + `native_modal_progress_event` | Keep outer iteration, subwindow index and tagged linear norm distinct. | prepared native/consumer regression | source WIP; managed runtime NOT VERIFIED | current source; immutable checkpoint pending |
| source-modal-progress-runtime | FEM CPU | `crates/fullmag-runner/src/lib.rs` + `fem_eigen_progress_update` | Preserve typed solver diagnostics in the existing progress scalar envelope. | prepared native/consumer regression | source WIP; managed runtime NOT VERIFIED | current source; immutable checkpoint pending |
| source-modal-progress-cli | FEM CPU | `crates/fullmag-cli/src/orchestrator.rs` + `append_fem_eigen_step_progress` | Label KSP norm/iteration independently of modal relative residual and window progress. | prepared native/consumer regression | source WIP; managed runtime NOT VERIFIED | current source; immutable checkpoint pending |
| Common modal Krylov tuning | FEM CPU | `backends/fem/cpu/frequency_domain/modal_krylov_tuning.hpp` + `resolve_modal_krylov_tuning` | Validate common runtime controls and adapter-specific legacy aliases | prepared native parser cases; interpreted pilot tests | source reviewed; managed native runtime NOT VERIFIED | new source; immutable commit link pending |
| Physical sweep API | common | `packages/fullmag-py/src/fullmag/model/eigen.py` + `class BiasFieldSweep` | Validate SI samples and lower declared ordering/policies | `test_eigenmodes_bias_field_sweep_serializes_declared_si_samples` | source tested | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/packages/fullmag-py/src/fullmag/model/eigen.py) |
| Stage-first modal authoring | common | `packages/fullmag-py/src/fullmag/world.py` + `eigenmodes_stage` | Lower the stage builder to public `Eigenmodes` | `test_study_stage_builder_bias_field_sweep_roundtrips_cpu_and_gpu_intent` | source tested | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/packages/fullmag-py/src/fullmag/world.py) |
| User-authored relaxation stop | common | `packages/fullmag-py/src/fullmag/world.py` + `_resolve_flat_relax_stop` | Normalize authored `tolA`, `tolT` and energy tolerance into the canonical relaxation stop contract | focused Python relaxation serialization tests | source tested | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/packages/fullmag-py/src/fullmag/world.py) |
| Accepted relaxation handoff | common | `crates/fullmag-runner/src/fem/eigen_equilibrium_contract.rs` + `from_completed_relax` | Validate and bind a completed user-authored relaxation criterion to the immutable stage handoff | runner handoff acceptance tests | source tested; managed CPU reached native assembly | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-runner/src/fem/eigen_equilibrium_contract.rs) |
| Certified final FEM fields | common | `crates/fullmag-runner/src/types.rs` + `CertifiedFemEquilibriumFields::from_fields`; `crates/fullmag-runner/src/fem/relax/finalize.rs` + `finalize_native_fem_relaxation` | Freeze and write accepted `H_ex/H_demag/H_ext/H_eff/phi` with an exact digest | focused runner tests | source implemented; managed runtime unvalidated | [types](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-runner/src/types.rs) |
| Handoff v3 and split equilibrium signatures | common | `crates/fullmag-runner/src/fem/eigen_equilibrium_contract.rs` + `AcceptedFemRelaxStageHandoff`; `crates/fullmag-runner/src/fem/eigen_equilibrium.rs` + `materialize_equilibrium`; `crates/fullmag-runner/src/fem/eigen_shared_domain.rs` + `build_shared_domain_linearization_state` | Bind certified fields plus source material/static-physics/static-BC identities separately from modal identities | runner v3 negative tests and offline validator v2/v3 tests | source/test implemented; managed runtime unvalidated | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-runner/src/fem/eigen_shared_domain.rs) |
| Equilibrium materialization | common | `crates/fullmag-runner/src/fem/eigen_shared_domain.rs` + `build_shared_domain_linearization_state` | Materialize the accepted equilibrium, retain relative torque as diagnostics and extend operator-only air nodes deterministically | runner equilibrium materialization tests | source tested; managed CPU reached native assembly | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-runner/src/fem/eigen_shared_domain.rs) |
| Sweep `ProblemIR` | common | `crates/fullmag-ir/src/study.rs` + `BiasFieldSweepIR` | Canonical physical request | `eigenmodes_bias_field_sweep_deserializes_and_rejects_invalid_physical_samples` | source tested | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-ir/src/study.rs) |
| Sweep lifecycle and oracle isolation | common | `crates/fullmag-runner/src/fem/eigen_execution.rs` + `execute_bias_field_sweep`; `crates/fullmag-runner/src/fem/eigen_sweep.rs` + `validate_bias_field_sweep_oracle_contract` | Keep Kittel postsolve-only and reject execution that lacks a certified per-sample relaxation contract | runner oracle and fail-closed tests; stage-expansion design pending approval | source-visible / incomplete | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-runner/src/fem/eigen_sweep.rs) |
| {eq}`eq-poisson-airbox-weak-form` and native `A_qq` | FEM CPU/common assembly | `backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp` + `assemble_native_magnetic_a_qq`, `assemble_poisson_airbox_shared_domain_payload`, `assemble_poisson_airbox_shared_domain` | MFEM P1 magnetic, scalar and mixed assembly | `poisson_airbox_shared_domain_test.cpp` | source tested; runtime unvalidated | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp) |
| Native magnetic `A_qq` declaration | FEM CPU/common assembly | `backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp` + `assemble_native_magnetic_a_qq` | Stable declaration for the implementation in `poisson_airbox_shared_domain.cpp` | `poisson_airbox_shared_domain_test.cpp` | source tested; runtime unvalidated | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp) |
| {eq}`eq-poisson-airbox-modal-block`, residuals and CPU window | FEM CPU | `backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.hpp` + `solve_poisson_airbox_modal_eigen_cpu_schur` | Stable declaration for the Schur solve, original residuals and two-pass certificate | focused CPU synthetic window tests | source tested; managed runtime missing | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.hpp) |
| GPU selected-spectrum adapter | FEM GPU | `backends/fem/include/frequency_domain/modal_gpu_krylov.hpp` + `solve_poisson_airbox_modal_eigen_gpu_petsc_slepc` | Declare the PETSc/SLEPc CUDA adapter implemented in `modal_petsc_slepc.cpp` | `run_n3_w1_focused_tests` | source tested; device runtime unvalidated | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/backends/fem/include/frequency_domain/modal_gpu_krylov.hpp) |
| GPU persistent solver state | FEM GPU | `backends/fem/gpu/frequency_domain/modal_petsc_slepc.cpp` + `create_gpu_solver_state` | Construct the source-visible GPU solver state whose reuse and residency still require runtime proof | focused GPU adapter tests | source tested; persistence unvalidated | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/backends/fem/gpu/frequency_domain/modal_petsc_slepc.cpp) |
| GPU matrix-free Schur action | FEM GPU | `backends/fem/gpu/frequency_domain/modal_petsc_slepc.cpp` + `split_schur_matmult` (entrypoint `apply_schur`) | Apply the Schur operator used by the scalable selected-spectrum lane | focused GPU adapter tests | source tested; greater-than-1024 convergence unvalidated | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/backends/fem/gpu/frequency_domain/modal_petsc_slepc.cpp) |
| Native solver diagnostics projection | common | `crates/fullmag-runner/src/fem/eigen_native_window.rs` + `native_solver_diagnostics_json` | Project native convergence, solver-state and residency diagnostics into artifact JSON | runner tests | source tested; managed evidence missing | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-runner/src/fem/eigen_native_window.rs) |
| Eigen-v2 bundle writer | common | `crates/fullmag-runner/src/fem/eigen_output.rs` + `write_eigen_v2_bundle` | Write spectrum, diagnostics and mode-field resources with source provenance | runner artifact tests | source tested; qualification bundle missing | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-runner/src/fem/eigen_output.rs) |
| Component participation observable | common CPU postprocess after CPU/GPU solve | `crates/fullmag-runner/src/eigen/types.rs` + `ModalParticipationMeshContext::compute`; `crates/fullmag-runner/src/fem/eigen_certificate.rs` + `modal_participation_mesh_context`; `crates/fullmag-runner/src/fem/eigen_path_artifacts.rs` + `eigen_path_component_participation_from_json` | Evaluate `volume_weighted_complex_l2_fraction.v1` with the full consistent P1/tet4 mass form, aggregate canonical mesh parts by object ID, carry typed unavailable states through managed execution, and publish the result append-only in `eigen/spectrum.v3.json` while leaving v2 unchanged | focused two-object scale-invariance, incomplete-membership, same-object multipart, managed round-trip and dual-writer tests | source tested; managed runtime and real-artifact qualification missing | — |
| Component participation publication guard | documentation | `scripts/test_frequency_domain_math_contract_docs.py` + `test_component_participation_publication_contract_is_mass_consistent_and_mapped` | Require definition ID, mass-consistent equations, unit, scope semantics, unavailable behavior and source-map identities | focused pytest | source tested | — |
| Eigen diagnostics API | common | `crates/fullmag-api/src/router_v2/handlers/analysis/frequency_domain.rs` + `json_artifact_resource_first_existing_with_context` (handler `get_frequency_domain_eigen_diagnostics_v2`) | Serve the typed session-scoped diagnostics resource | API tests | source visible; native browser proof missing | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-api/src/router_v2/handlers/analysis/frequency_domain.rs) |
| Mode-field metadata API | common | `crates/fullmag-api/src/router_v2/handlers/analysis/frequency_domain.rs` + `eigen_mode_field_metadata_in_source` (handler `get_frequency_domain_eigen_mode_field_meta`) | Serve typed metadata for the binary mode-field data plane | API tests | source visible; native browser proof missing | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-api/src/router_v2/handlers/analysis/frequency_domain.rs) |
| Results mode-field Inspector | UI | `apps/control-room/src/modules/inspector/inspectors/results/frequency-domain/FrequencyDomainResourceSpecs.tsx` + `EigenModeFieldResourceInspectorPanel` | Inspect selected mode-field identity, availability and provenance | focused React tests | source visible; browser qualification missing | [blob](https://github.com/MateuszZelent/fullmag/blob/dec31b1c59aed4924e5adc6557292003004aaa8c/apps/control-room/src/modules/inspector/inspectors/results/frequency-domain/FrequencyDomainResourceSpecs.tsx#L104) |
| Unified viewport overlay intent | UI | `apps/control-room/src/kernel/visualization/ModeFieldOverlayIntentController.ts` + `activate` on `class ModeFieldOverlayIntentController` | Bind the selected eigen mode and phase to the unified viewport overlay | focused controller tests | source visible; WebGL qualification missing | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/apps/control-room/src/kernel/visualization/ModeFieldOverlayIntentController.ts) |
| Artifact axis `bias_field_a_per_m` | common | `crates/fullmag-runner/src/eigen/artifacts/field_sweep.rs` + `field_sweep_axis` | Freeze writer axis, unit and display conversion | field-sweep artifact writer tests | source tested | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-runner/src/eigen/artifacts/field_sweep.rs) |
| K0 field-sweep product classification | common | `crates/fullmag-runner/src/eigen/artifacts/common.rs` + `eigen_calculation_mode`; `crates/fullmag-runner/src/fem/eigen_path_manifest.rs` + `eigen_path_calculation_mode` | Distinguish a multi-sample Gamma-field sweep from nonzero-k dispersion and condition manifest paths/resources | `eigen_manifest_does_not_publish_dispersion_for_multi_sample_k0_field_sweep`, `k0_multi_sample_path_is_not_classified_as_dispersion` | source tested; managed runtime unvalidated | [runner](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-runner/src/fem/eigen_path_manifest.rs) |
| Reference mode-field publication gate | common/UI | `crates/fullmag-runner/src/fem/eigen_path.rs` + `mode_fields_requested`; `crates/fullmag-runner/src/fem/eigen_path_artifacts.rs` + `eigen_path_mode_artifacts_from_result`; `crates/fullmag-runner/src/eigen/artifacts/mode_bundle.rs` + `write_mode_bundle`, `crates/fullmag-runner/src/eigen/artifacts/common.rs` + `mode_source_mesh_identity` | Prevent placeholder analytic vectors from entering the mesh-bound mode-field data plane | `de_bv_low_k_dispersion_validation_uses_analytic_reference_solver`, `mode_bundle_rejects_invalid_source_mesh_identity_before_publication` | source tested; native browser qualification missing | [runner](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-runner/src/fem/eigen_path_artifacts.rs) |
| Request v19 and legacy result v18 | common | `native/include/fullmag_fem.h` + `FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION`, `FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_ABI_VERSION`, `FullmagFemModalLinearizationDescriptor` | Version the append-only request/acceptance handoff while preserving the frozen by-value result layout | FFI ABI tests | source tested; latest source snapshot not exported | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/native/include/fullmag_fem.h) |
| Caller-sized GPU attestation boundary | common/GPU | `backends/fem/src/api.cpp` + `fullmag_fem_modal_eigen_solve_v20` | Return the frozen v18 scientific result plus a caller-sized v20 attestation envelope without promoting unavailable measurements | ABI layout and ownership tests | source visible; measurement unavailable | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/backends/fem/src/api.cpp) |
| Runner GPU attestation validation | GPU | `crates/fullmag-runner/src/native_fem/frequency_domain.rs` + `validate_modal_gpu_attestation_v1` | Fail closed on invalid, incomplete or unavailable device execution evidence | focused Rust FFI/validation tests | source visible; managed GPU proof absent | [blob](https://github.com/MateuszZelent/fullmag/blob/fe73ad661c55cc490faf076eb88f9ba387a9ac01/crates/fullmag-runner/src/native_fem/frequency_domain.rs) |


## Jawne okno diagnostyczne benchmarku DE-SMOKE

Model `examples/fem_de_smoke_numeric.py` może otrzymać parę `FULLMAG_DE_SMOKE_FREQUENCY_MIN_GHZ` i `FULLMAG_DE_SMOKE_FREQUENCY_MAX_GHZ`. Oba parametry są wymagane razem, muszą być skończone, dodatnie i uporządkowane. Wartości wejściowe GHz są mnożone przez 10^9 i trafiają w Hz do istniejącego `EigenTargetIR::FrequencyWindow`; metadane publikują faktycznie użyte granice. Przy `nearest` takie nadpisanie jest odrzucane. Brak obu parametrów zachowuje dotychczasowe okna.

To parametr wyboru częstotliwości, bez zmiany LLG, geometrii, materiałów, demagu, fazy Floqueta, siatki, liczby modów ani progu `eps_full <= 1e-8`. Dotyczy istniejącego benchmarku FEM CPU double; nie rozszerza FDM ani FEM GPU. Publiczny DSL, ProblemIR, OpenAPI i zasoby GUI zachowują swoje kontrakty.

Dla diagnostyki ±10 rad/µm używamy jawnego okna 10.9–11.5 GHz wokół referencji n=0 11.2354 GHz. To odrębne wejście obliczeń, zapisane w provenance, a nie dowód pełnego spektrum 8.5–12 GHz. Szerokie przeszukiwanie pozostaje otwarte: aktualny runtime przerwał je na pustym pierwszym podoknie [8.5,10.25] GHz mimo kandydata 11.2053 GHz, którego niezależnego residualu jeszcze nie oceniono. Nie wolno wnioskować o akceptacji z samej częstotliwości ani z zera w niezmierzonym residualu.

Źródła: `_configured_frequency_window_hz` i `study.stages.add_eigenmodes` w przykładzie oraz regresje wejścia `scripts/test_de_smoke_model.py`. Weryfikacja Python sprawdza lowering do Hz, parowanie parametrów, odrzucenie nieprawidłowych wartości i zachowanie modelu. Dowód managed solvera, walidacja artefaktów i zgodność z analityką pozostają wymagane osobno.


(de-physical-potential-roundoff)=
## Niezależna rekonstrukcja pola potencjału i błąd zaokrągleń

<!-- DOC-ANCHOR:de-physical-potential-roundoff -->

Artefakt `fem_modal_physical_potential.v1` publikuje węzłowy potencjał P1
oraz stałe elementowo składowe
$H_{e,a}=-\sum_{i=0}^{3}\phi_i g_{i,a}$, gdzie
$g_{i,a}=\partial_aN_i$. Walidator odtwarza ten wzór z zapisanej łączności i
współrzędnych. Producent oraz walidator wykonują rekonstrukcję niezależnie,
więc przy składowej bliskiej zeru nie wolno używać stałego absolutnego progu
oderwanego od skali składników.

Dla arytmetyki IEEE-754 binary64 przyjmujemy $u=2^{-53}=\epsilon/2$ oraz
standardowy bound $\gamma_n=nu/(1-nu)$. Lokalny bound dla porównywanej
składowej ma postać:

```{math}
:label: eq-poisson-airbox-p1-gradient-roundoff
B_{e,a}=\gamma_{104}
 \left(\sum_{i=0}^{3}|\phi_i|\right)
 \left(\sum_{i=0}^{3}|g_{i,a}|\right),
\qquad
|H^{\mathrm{stored}}_{e,a}-H^{\mathrm{reconstructed}}_{e,a}|
\le r\,\max\left(|H^{\mathrm{stored}}_{e,a}|,
 |H^{\mathrm{reconstructed}}_{e,a}|,s_0\right)+B_{e,a}.
```

| Symbol | Meaning | SI unit |
|---|---|---|
| $u=2^{-53}$ | IEEE-754 binary64 unit roundoff | $1$ |
| $\gamma_n=nu/(1-nu)$ | standard finite-operation forward-error factor | $1$ |
| $B_{e,a}$ | local P1 gradient reconstruction roundoff bound | $\mathrm{A\,m^{-1}}$ |

Liczba $104$ nie jest dopasowana do wyniku. Obejmuje dwa niezależne
obliczenia (producent i walidator), z których każde ma konserwatywnie
20 operacji dla jednej składowej gradientu Tet4 (9 operacji iloczynów
wektorowych, 5 dla wyznacznika, 3 dzielenia i 3 sumowania węzła zerowego)
oraz 32 operacje dla czterech zespolonych iloczynów i akumulacji pola:
$2(20+32)=104$. Implementacja oblicza $\gamma_{104}$ jawnie; nie zmienia
`rtol=1e-10` ani skali $s_0=1\,\mathrm{A\,m^{-1}}$, lecz dodaje wyłącznie
lokalny bound propagacji roundoff. Pole z błędem większym od tej sumy nadal
jest odrzucane.

Zakres tego boundu jest ograniczony do skończonej arytmetyki rekonstrukcji na
tej samej, nieosobliwej geometrii Tet4. Kontrola orientacji, degeneracji,
hasha topologii i zgodności metadanych pozostaje wymagana; bound nie jest
certyfikatem jakości siatki, demagnetyzacji ani fizyki T4. Przy zmianie
geometrii lub źródłowej łączności wynik wymaga ponownej walidacji, a nie
zwiększenia $\gamma_n$.

Niezależne obliczenie w 80-cyfrowej arytmetyce dziesiętnej dla zachowanego
artefaktu DE przy $k_y=+10\,\mathrm{rad/\mu m}$ potwierdziło przyczynę.
W najgorszym elemencie 29924 składowa $H_x$ ma wartość wysokiej precyzji
około $10^{-71}\,\mathrm{A\,m^{-1}}$, rekonstrukcja binary64 daje zero,
a zapisany producentem field ma
$(-1.8940503\cdot10^{-7}-9.8003304\cdot10^{-8}i)\,\mathrm{A\,m^{-1}}$.
Różnica $2.13258\cdot10^{-7}\,\mathrm{A\,m^{-1}}$ wynika z kasowania
składników gradientu, nie z innego wzoru fizycznego. Dla $k_y=-10$ ten sam
element ma wysokoprecyzyjną składową $H_x$ około $10^{-70}$, a różnica
binary64–artefakt wynosi $4.75595\cdot10^{-7}\,\mathrm{A\,m^{-1}}$.
Oba zachowane artefakty mają zgodny fingerprint siatki i przechodzą walidację
po zastosowaniu lokalnego boundu. Test syntetyczny używa znanego potencjału
afinicznego, którego dokładny field jest znany analitycznie; akceptuje błąd
roundoff i odrzuca perturbację $10^{-2}\,\mathrm{A\,m^{-1}}$.

Źródła: `scripts/validate_de_physical_potential.py` (`_gamma`,
`_reconstruct_field_with_bounds`, `validate_physical_potential`) oraz
`scripts/test_de_physical_potential.py`
(`test_near_zero_p1_component_uses_forward_roundoff_bound`). Jest to
niezależna kontrola spójności zapisu pola; jej status `consistent` nie
kwalifikuje solvera, demagnetyzacji ani zgodności dyspersji z analityką.

| Źródło | Symbol |
|---|---|
| `examples/fem_de_smoke_numeric.py` | `_configured_frequency_window_hz` |
| `scripts/validate_de_physical_potential.py` | `_gamma` |
| `scripts/validate_de_physical_potential.py` | `_reconstruct_field_with_bounds` |
| `scripts/validate_de_physical_potential.py` | `validate_physical_potential` |
| `scripts/test_de_physical_potential.py` | `test_near_zero_p1_component_uses_forward_roundoff_bound` |

## Konfiguracja shifted KSP przed EPSSolve — diagnostyka addytywna

Pole `shifted_ksp_configuration_before_eps` w diagnostyce podokna Floqueta
zapisuje wartości odczytane przez KSPGetPCSide/KSPGetNormType bezpośrednio
przed EPSSolve. Przy poprawnym odczycie obiekt ma `phase=before_eps_solve`,
`pc_side` i `norm_type` jako liczby enum PETSc. Przy braku obserwacji ma null;
wartości nie są zastępowane stałą oczekiwaną z konfiguracji.

To konfiguracja przed lazy setup EPS/ST, nie dowód końcowego rozstrzygnięcia
ani zbieżności. Dotychczasowe `ksp_pc_side`/`ksp_norm_type` i dostępność true
residual pozostają osobnym pomiarem z wykonanego shifted solve. Po twardym
EPSSolve failure nie odpytujemy obiektów EPS/ST/KSP z możliwym borrowed view;
zachowana wcześniejsza kopia nie wymaga dotykania ich podczas unwind.

Zapis nie zmienia operatora Schura, faktoryzacji, fazy Floqueta, tolerancji
KSP/EPS ani fizycznej bramki residualu 1e-8. Właściciele:
`floquet_modal_solver.cpp` (bezpieczny moment obserwacji),
`slepc_modal_eigen.hpp` (wartości i jawna dostępność),
`production_cpu_modal_eigen.cpp` (diagnostyka podokien). Bramki: regresja
kontraktu natywnego, produkcyjny managed build i rzeczywisty pilot z kontrolą
raportu także przy błędzie. Przed ich wykonaniem runtime pozostaje NOT VERIFIED.

## Opt-in action-only probe Schura przed EPSSolve

Dodano odrębną, domyślnie wyłączoną sondę diagnostyczną. Włącza ją wyłącznie
zmienna środowiskowa:

```text
FULLMAG_FLOQUET_SCHUR_ACTION_DIAGNOSTIC=1
```

Wynik jest publikowany pod kluczem `floquet_schur_action_diagnostic` ze schematem
`floquet_schur_action_diagnostic.v1`. Sonda wykonuje dziewięć ograniczonych
zastosowań produkcyjnego działania Schura na własnych wektorach roboczych:
trzy powtórzenia tego samego wejścia, skale $0.5$, $2$ i $10^{-12}$ oraz dwa
niezależne wejścia potrzebne do kontroli addytywności. `action_count` ma więc
górne ograniczenie $9\le 10$ dla wywołań działania Schura; osiem pomiarów
blokowych korzysta z własnych wektorów, a dziewiąty dodatkowo wywołuje ten sam
callback `native_floquet_matmult` przez klon `MatShell`. Sonda nie wykonuje
`MatComputeOperator` i nie materializuje gęstego operatora.

Działanie obserwowane przez sondę jest tym samym blokowym działaniem, które
wywołuje produkcyjny `MatShell`:

```{math}
:label: eq-floquet-schur-action-diagnostic
\widehat{\mathcal S}_{\sigma} q
 = \kappa_{\mathrm{op}}\,
   \mathcal R_{\sigma}\left(
     A_{qq}q + A_{q\phi}\left[-P^{-1}(A_{\phi q}q)\right]
   \right).
```

gdzie $\mathcal R_{\sigma}$ jest normozachowującą rotacją real-split zależną od znaku fazy $\sigma=\texttt{context\_phase\_sign}\in\{-1,+1\}$. W tym równaniu $A_{qq}$ i $A_{q\phi}$ oznaczają złożone bloki przed normalizacją; kontekst mnoży oba przez rzeczywisty, akumulowany czynnik $\kappa_{\mathrm{op}}$ (`operator_normalization_scale`), natomiast $P$ i $A_{\phi q}$ pozostają w skali używanej do rekonstrukcji potencjału. Wobec tego sonda mierzy dokładnie znormalizowane działanie produkcyjnego MatShella, nie drugi model operatora. Czynnik skali jest stosowany spójnie do obu stron uogólnionego problemu własnego; nie jest tolerancją fizyczną.
Raport zawiera rzeczywisty `q_complex_dof_count`, `real_split_dimension`, znak
fazy, obie skale normalizacji (`operator_normalization_scale` oraz
`preconditioner_normalization_scale`) i fazę pomiaru
`measurement_phase=before_eps_solve`. Oddzielnie zapisywane są normy części
magnetycznej $A_{qq}q$, sprzężenia zwrotnego $A_{q\phi}\phi$ oraz ich sumy,
minimalny współczynnik kasowania pośród zmierzonych wejść

```{math}
:label: eq-floquet-cancellation-ratio
\rho_{\mathrm{cancel}}
 = \frac{\lVert\mathbf y_{\mathrm{mag}}
                  +\mathbf y_{\mathrm{feedback}}\rVert_2}
        {\max\!\left(
          \lVert\mathbf y_{\mathrm{mag}}\rVert_2
          +\lVert\mathbf y_{\mathrm{feedback}}\rVert_2,
          \delta_{\mathrm{fp}}
        \right)}.
```

Sonda zapisuje także maksymalny względny residual równania potencjału,
oba indywidualne defekty powtarzalności (`repeatability_first_relative_defect`
i `repeatability_second_relative_defect`), osobne defekty jednorodności
(`homogeneity_half_relative_defect`, `homogeneity_double_relative_defect`,
`homogeneity_tiny_relative_defect`) dla skal $0.5$, $2$ i $10^{-12}$ oraz ich
maksimum, a także addytywność. W mianowniku residualu Poissona używane jest `max(norm_rhs, std::numeric_limits<double>::min())`; jest to arytmetyczna ochrona przed zerowym mianownikiem w tej reprezentacji, a nie epsilon ani fizyczny próg residualu. Współczynnik z równania {eq}`eq-floquet-cancellation-ratio` jest liczony dla każdego pomiaru; raport publikuje jego minimum. Wektory $\mathbf y_{\mathrm{mag}}$ i $\mathbf y_{\mathrm{feedback}}$ są składowymi po wspólnej normalizacji operatora, przed rotacją; są bezwymiarowe, podobnie jak mianownikowy floor $\delta_{\mathrm{fp}}$.

`status=measured` oznacza wyłącznie, że ograniczony pomiar został wykonany,
`failed` — że sonda nie ukończyła pomiaru, a `unavailable` — że nie mogła
zostać uruchomiona. Ten obiekt nie ma pola `passed` i nie jest dołączany do
`dynamic_demag_operator_probe`; powtarzalność lub addytywność działania nie
certyfikują fazy Floqueta, znaku operatora, demagnetyzacji ani fizyki modelu.
Nawet błędny, lecz liniowy operator może przejść te metryki, dlatego wynik
pozostaje obserwacją do diagnostyki błędu ±2.

Sonda działa przed `EPSSolve`, korzysta z własnych ograniczonych wektorów i
izolowanego klonu kontekstu callbacku (`workspace_scope=
isolated_clone_of_production_context`). Klon współdzieli wyłącznie niezmienne
macierze blokowe i scalar KSP; jego `phi_rhs`, `phi_solution`, `feedback` oraz
`error_message` są prywatne. Sonda nie zapisuje oryginalnego
`context.error_message`, produkcyjnych buforów ani tolerancji KSP/EPS.
Współdzielony scalar KSP pozostaje obserwowalnym stanem solvera: sondowane
`KSPSolve` może zmienić jego ostatni `reason` i liczbę iteracji. Następne
produkcyjne działanie wykonuje własne rozwiązanie i nadpisuje te wartości;
sonda nie zmienia opcji, tolerancji ani faktoryzacji i nie jest przedstawiana
jako pełna izolacja stanu KSP.
Po twardym błędzie `EPSSolve` kod nie odpytuje EPS/ST/KSP ani obiektów z
pożyczonym widokiem. Brak ustawienia zmiennej środowiskowej publikuje
`floquet_schur_action_diagnostic:null`. Gdy zmienna jest ustawiona, lecz
solver zakończy się przed przygotowaniem sondy, publikowany jest obiekt
`status=unavailable`, `available=false` i powód
`diagnostic_not_reached_before_solver_setup_failure`; liczniki pozostają zerowe,
a nieznane skale i metryki są serializowane jako JSON `null`. Dzięki temu
`unavailable` nie jest mylone z wyłączonym `null`. Awaria sondy nie zmienia
wyniku produkcyjnego solvera. Wykonanie managed runtime, porównanie z analityką oraz
bramka certyfikacji pozostają osobnymi wymaganiami i przed ich wykonaniem mają
status NOT VERIFIED.

Źródła implementacji i regresji przygotowanej do uruchomienia:
`backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp`,
`backends/fem/cpu/frequency_domain/slepc_modal_eigen.hpp` oraz
`backends/fem/cpu/frequency_domain/production_cpu_modal_eigen.cpp`;
`backends/fem/tests/frequency_domain/floquet_modal_solver_test.cpp` sprawdza
optymalizowany przypadek powyżej limitu gęstego oracle, rekonstrukcję callbacku
oraz ścieżkę twardego błędu. Kompilacja i wykonanie regresji native pozostają
do potwierdzenia przez managed build.


Symbole użyte w równaniach sondy:

| Token | Znaczenie | Jednostka SI |
|---|---|---|
| $\sigma$ | znak fazy Floqueta używany przez transformację real-split; należy do $\{-1,+1\}$ | $1$ |
| $\kappa_{\mathrm{op}}$ | akumulowany czynnik `operator_normalization_scale` wspólny dla bloków operatora Schura | $\mathrm{s\,m^{-3}}$ |
| $\widehat{\mathcal S}_{\sigma}$ | znormalizowane, obrócone działanie operatora Schura obserwowane przez MatShell | $1$ |
| $\mathcal R_{\sigma}$ | normozachowująca rotacja real-split zależna od znaku fazy | $1$ |
| $\mathbf y_{\mathrm{mag}}$, $\mathbf y_{\mathrm{feedback}}$ | znormalizowane składowe magnetyczna i sprzężenia zwrotnego przed rotacją | $1$ |
| $\rho_{\mathrm{cancel}}$ | współczynnik kasowania dla jednego wejścia diagnostycznego; nie jest testem akceptacji | $1$ |
| $\delta_{\mathrm{fp}}$ | `std::numeric_limits<double>::min()` po normalizacji; wyłącznie numeryczny floor mianownika | $1$ |

`DBL_MIN` nie jest progiem błędu ani skalą fizyczną. Użycie flooru chroni wyłącznie sam iloraz przed dzieleniem przez dokładne zero. `status=measured` oznacza wykonany pomiar, a nie przejście testu ani certyfikat liniowości/fizyki.

Mapowanie diagnostyki w source index (ścieżka + stabilny symbol):

| Source ID | Path + symbol | Odpowiedzialność | Dowód / ograniczenie |
|---|---|---|---|
| source-floquet-operator-normalization | `backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp` + `normalize_native_floquet_pencil` | Skaluje wspólnie bloki magnetyczne Schura i gyrotropiczną prawą stronę; zapisuje akumulowany czynnik operatora. | review źródłowy; kompilacja/runtime NOT VERIFIED |
| source-floquet-schur-components | `backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp` + `apply_native_floquet_schur_components` | Oblicza znormalizowaną składową magnetyczną i sprzężenie zwrotne przez scalar Poisson KSP. | review źródłowy; kompilacja/runtime NOT VERIFIED |
| source-floquet-action-probe | `backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp` + `run_floquet_schur_action_diagnostic` | Wykonuje ograniczoną sondę przed EPSSolve na prywatnych wektorach; wynik w typie FloquetSchurActionDiagnostic zadeklarowanym w backends/fem/cpu/frequency_domain/slepc_modal_eigen.hpp. | review źródłowy; kompilacja/runtime NOT VERIFIED |
| source-floquet-diagnostic-initialization | `backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp` + `solve_floquet_shared_domain_sparse_modal_spectrum_reusing_context` | Przed setupem wywołuje initialize_floquet_schur_action_diagnostic i zachowuje requested/unavailable także przy wcześniejszych return. | review źródłowy; kompilacja/runtime NOT VERIFIED |
| source-floquet-diagnostic-serialization | `backends/fem/cpu/frequency_domain/production_cpu_modal_eigen.cpp` + `solve_sparse_production_modal_payload` | Wynik diagnostyczny jest serializowany przez floquet_schur_action_diagnostic_json_field i dołączany do success/error JSON. | review źródłowy; kompilacja/runtime NOT VERIFIED |
| source-floquet-pre-eps-query | `backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp` + `solve_floquet_shared_domain_sparse_modal_spectrum` | Odczytuje rzeczywiste PC side i KSP norm type tuż przed EPSSolve, osobno od telemetry ostatniego solve. | review źródłowy; kompilacja/runtime NOT VERIFIED |
| source-floquet-pre-eps-query-json | `backends/fem/cpu/frequency_domain/production_cpu_modal_eigen.cpp` + `floquet_shifted_ksp_configuration_json_field` | Publikuje oba skopiowane enumy tylko przy udanym odczycie; null zachowuje brak obserwacji. | review źródłowy; kompilacja/runtime NOT VERIFIED |
| source-floquet-native-regressions | `backends/fem/tests/frequency_domain/floquet_modal_solver_test.cpp` + `main` | Native test harness invokes reports_opt_in_action_diagnostic_unavailable_before_setup, executes_native_sparse_matshell_above_dense_bound, and normalizes_si_scale_floquet_pencil. Tests remain prepared only. | test source prepared; not compiled or run |

(modal-normalization-common-scale)=
## Wspólna skala normalizacji sprzężonego modu — korekta 2026-10-03

Pełny descriptor opisuje jeden zespolony mod: współczynniki magnetyczne $q$, potencjał $\delta\phi$ i ewentualny mnożnik gauge muszą otrzymać ten sam dodatni, skończony dzielnik. `unit_l2` korzysta z bieżącej geometrycznej metryki objętościowej; `unit_max_amplitude` zachowuje dotychczasowe maksimum modułu skalarnego współczynnika. Ta korekta nie wprowadza powierzchniowej normy falowodu z 0833 ani nie zmienia publicznych tokenów Python/IR.

Historyczny dense consumer obliczał skalę certyfikatu jako pierwiastek z nieujemnej normy, ograniczony od dołu przez 1e-30, lecz dla $q$ ograniczał od dołu normę kwadratową przez 1e-30 przed pierwiastkiem. Dawało to różne skale dla dodatniej normy kwadratowej mniejszej niż 1e-30. Nowy consumer ma obliczyć skalę raz i użyć jej zarówno do wektora magnetycznego, jak i rekonstruowanego potencjału/certyfikatu. Zero, ujemna norma kwadratowa, niefinitywne współczynniki, niezgodny rozmiar metryki oraz overflow normalizowanych współczynników są błędem przed publikacją wyniku; nie zastępować ich sztucznym floor. Underflow obliczonej normy do zera wymaga jawnego błędu, nie publikacji pozornie znormalizowanego modu.

Właściciele źródłowi: `crates/fullmag-runner/src/fem/eigen_solve.rs` + `normalize_complex_mode_and_scale` oraz `crates/fullmag-runner/src/fem/eigen_native_result.rs` + `normalize_complex_block_mode`. Obie realizacje postprocess korzystają ze wspólnego checked scale i nie zmieniają operatora MFEM, eigenvalue, tolerancji residualu ani jednostek artefaktów. Regresje obejmują normę poniżej historycznego floor, równą skalę magnetyzacji/potencjału, normę zerową/ujemną/niefinitywną i niedopasowaną metrykę. Kompilacja i managed runtime tej korekty pozostają NOT VERIFIED.

| Source ID | Path + symbol | Odpowiedzialność | Lane | Dowód |
|---|---|---|---|---|
| source-modal-common-normalization | crates/fullmag-runner/src/fem/eigen_solve.rs + normalize_complex_mode_and_scale | Jedna sprawdzona skala q/potencjału, bez floor | FEM postprocess CPU/GPU | source-only; runtime NOT VERIFIED |
| source-modal-block-normalization | crates/fullmag-runner/src/fem/eigen_native_result.rs + normalize_complex_block_mode | Atomowe zastosowanie skali i zwrócenie jej dla certyfikatu | FEM postprocess CPU/GPU | source-only; runtime NOT VERIFIED |

(modal-mass-norm-outward-interval)=
## Kontrola rzeczywistej normy modalnej przez przedziały — 2026-10-03

Dla bieżącej geometrycznej metryki masy pełnego 3D (nie gyroscopic B) sprawdzamy rzeczywistą normę kwadratową konkretnego modu:

```{math}
:label: eq-modal-mass-norm-interval
\begin{aligned}
Q &= q^\dagger M_g q
   =\sum_{i,j}\overline{q_i}(M_g)_{ij}q_j,
&[Q]&=\mathrm{m^3},\\
\operatorname{Re}Q&\in I_R=[r_-,r_+],
&\operatorname{Im}Q&\in I_I=[s_-,s_+],\\
r_-&>0,\qquad 0\in I_I,
&s_{L2}&=\sqrt{\operatorname{Re}Q_{\mathrm{fl}}}>0.
\end{aligned}
```

$Q_{\mathrm{fl}}$ jest wartością bezpośredniej sumy wkładów w binary64, liczoną w tych samych jawnych operacjach skalarnych co enclosure. Historyczna obserwacja `complex_mass_norm`, która grupuje sumy wierszami, nie wyznacza tej skali i pozostaje osobną ścieżką obserwacji. Stored finite coefficients traktowane są jako dokładne wejścia analizy roundoff; błąd samego assembly i poprawność macierzy operatora mają osobne bramki. Zgodność pojedynczego Q z rzeczywistą dodatnią normą NIE dowodzi globalnej Hermitowskości ani dodatniej określoności M_g. Nie zastępować tym kontroli operatora ani convergence.

Przedziały obu części Q powstają podczas przejścia przez rzeczywiste wkłady, włącznie z powtórzonymi wpisami sparse. Każdy wynik podstawowego dodawania, odejmowania lub mnożenia rozszerza się na zewnątrz do sąsiednich binary64, bez arbitralnego relative epsilon:

```{math}
:label: eq-modal-outward-interval-operations
\begin{aligned}
[a,b]\oplus[c,d]
 &= [\operatorname{nextDown}(a+c),\operatorname{nextUp}(b+d)],\\
[a,b]\ominus[c,d]
 &= [\operatorname{nextDown}(a-d),\operatorname{nextUp}(b-c)],\\
[a,b]\otimes[c,d]
 &= [\operatorname{nextDown}(\min\{ac,ad,bc,bd\}),
     \operatorname{nextUp}(\max\{ac,ad,bc,bd\})].
\end{aligned}
```

Dokładne strukturalne zero jest zachowane: iloczyn z dokładnym zerowym przedziałem i dodawanie dokładnego zera nie wymagają rozszerzenia. Działania zespolone są rozwinięte na powyższe działania rzeczywiste. Granice finite wymagają braku overflow; niefinitywne wejścia/granice są błędem. Gradual underflow binary64 musi działać: przed ewaluacją wykonuje się kontrolę runtime z black-box wejściami, która odrzuca FTZ/DAZ. Nie stosujemy fast-math ani zmiany trybu FPU. Real interval zawierający zero oznacza niepewną dodatniość, nie poprawną normę. Imaginary interval nieobejmujący zera oznacza istotnie zespoloną normę i błąd przed normalizacją. Pozostają wcześniejsze guardy dodatniej skali oraz overflow q/potencjału.

| Token | Znaczenie | Jednostka SI |
|---|---|---|
| $M_g$ | geometryczna metryka masy pełnego 3D | $\mathrm{m^3}$ |
| $Q$, $Q_{\mathrm{fl}}$ | dokładna i obliczona norma kwadratowa raw shape | $\mathrm{m^3}$ |
| $s_{L2}$ | wspólna skala raw shape full3D | $\mathrm{m^{3/2}}$ |
| $a$, $b$, $c$, $d$ | końce lokalnych przedziałów; wymiar zależy od operandu | $1\ \text{lub}\ \mathrm{m^3}$ |
| $\oplus$, $\ominus$, $\otimes$ | outward-rounded operacje przedziałowe | $1$ |
| $i$, $j$ | indeksy współczynników | $1$ |
| $I_R$, $I_I$ | przedziały części rzeczywistej i urojonej Q | $\mathrm{m^3}$ |
| $r_-$, $r_+$, $s_-$, $s_+$ | granice przedziałów normy | $\mathrm{m^3}$ |
| $\operatorname{nextDown}$, $\operatorname{nextUp}$ | sąsiednie binary64; jednostka wyniku zgodna z argumentem | $1$ |

API Python, ProblemIR i wire artefaktów nie otrzymują nowych pól ani norm. Implementacja jest postprocessem normy, nie nowym właścicielem FEM. Dense koszt pozostaje O(n²); sparse koszt wynosi O(liczby rzeczywistych wpisów), a dodatkowa pamięć O(1). Nie materializować macierzy dense z liczby DOF. Kontrola zwiększa koszt normalizacji; pomiar runtime i wydajności pozostaje otwarty. Nie wykonuje się w hot loop Krylova ani przez dotychczasowe quadratic_form używane do innych obserwacji.

Źródła: `eigen_normalization_metric.rs` + `checked_mass_quadratic`, `eigen_mass_metric.rs` + `ModalMassMetric::normalization_quadratic_form`, `eigen_solve.rs` + `checked_complex_normalization_scale`. Kontrole metody porównują enclosure z dokładną arytmetyką Fraction; native regressions i cały JSON consumer wymagają osobnego managed runtime. Podstawa sąsiednich liczb: [Rust f64 next_up/next_down](https://doc.rust-lang.org/std/primitive.f64.html#method.next_up). Jest to wyprowadzenie przedziałowe Fullmaga, nie twierdzenie o algorytmie COMSOL.

| Source ID | Path + symbol | Odpowiedzialność | Lane | Dowód |
|---|---|---|---|---|
| source-modal-interval-norm | crates/fullmag-runner/src/fem/eigen_normalization_metric.rs + checked_mass_quadratic | Outward enclosure rzeczywistych wpisów Q | FEM postprocess | source-only; runtime NOT VERIFIED |
| source-modal-interval-metric | crates/fullmag-runner/src/fem/eigen_mass_metric.rs + ModalMassMetric | Osobne dense/sparse iteratory bez materializacji | FEM postprocess | source-only; runtime NOT VERIFIED |
| source-modal-interval-oracle | scripts/test_modal_norm_interval_source.py + class ModalNormIntervalOracleTests | Dokładne rational counterexamples i enclosure | algebraic verification | 9 interpretowanych kontroli PASS; nie jest runtime Rust |


(modal-equilibrium-field-replay-domain)=
## Replay pola równowagi: dziedzina magnetyczna i airbox

Zmiana dotyczy porównania pola efektywnego zaimportowanego certyfikatu z ponownie obliczonym polem przed złożeniem operatora. Równania LLG/Floquet i ich normalizacja pozostają w tej nocie oraz [0828](0828-fem-frequency-domain-floquet-demag.md). Dyskretne stopnie swobody magnetyzacji istnieją tylko na nośniku materiału magnetycznego. Wartości w pełnowęzłowej tablicy $\mathbf H_{\mathrm{eff},0}$ poza tym nośnikiem są konwencją ekstensji danych: natywny producent może zachować tam pole przyłożone, a referencyjny `FemLlgProblem` zapisuje zera. Tych wartości nie używa się do porównania równań magnetycznych. Nie dotyczy to potencjału magnetostatycznego $\phi_0$, którego równanie i kontrola nadal obejmują cały airbox.

```{math}
:label: eq-modal-magnetic-field-replay
\mathcal I_m=\{i:w_i^{(m)}>0\},\qquad
\epsilon_H=\max_{i\in\mathcal I_m}\max_{\alpha\in\{x,y,z\}}
\left|H^{\mathrm{stored}}_{\mathrm{eff},0,i\alpha}
-H^{\mathrm{recomputed}}_{\mathrm{eff},0,i\alpha}\right|
\le 10^{-8}\ \mathrm{A\,m^{-1}}.
```

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $w_i^{(m)}$ | lumped volume magnetycznych tetraedrów przypisany węzłowi i | $\mathrm{m^3}$ |
| $\mathcal I_m$ | niepusty zbiór węzłów nośnika magnetycznego | $1$ |
| $i,\alpha$ | indeks węzła i składowa kartezjańska x, y albo z | $1$ |
| $H^{\mathrm{stored}}_{\mathrm{eff},0,i\alpha}$ | składowa pola efektywnego w certyfikacie | $\mathrm{A\,m^{-1}}$ |
| $H^{\mathrm{recomputed}}_{\mathrm{eff},0,i\alpha}$ | odpowiadająca składowa odtworzona z tego samego modelu | $\mathrm{A\,m^{-1}}$ |
| $\epsilon_H$ | największa różnica na nośniku magnetycznym | $\mathrm{A\,m^{-1}}$ |
| $\phi_0$ | statyczny potencjał całej domeny | $\mathrm{A}$ |

Przed redukcją zakresu wymagane są zgodne pełne długości obu tablic i wag, skończone składowe wszystkich węzłów, skończone nieujemne wagi i co najmniej jeden węzeł magnetyczny. Niefinity w airboxie również oznacza błędne dane. Tolerancja pola 1e-8A/m nie jest zwiększana; zakłócenie na węźle magnetycznym nadal odrzuca replay. Kontrole m0, h_demag0, phi0, certyfikatu, materiału, fizyki, boundary i signature pozostają bez zmian. Nadal wymagamy zgodnego dyskretnego problemu demag: ta korekta nie usprawiedliwia zamiany periodic Poisson na open/Robin ani interpolacji stanu.

Python `equilibrium_source="artifact"` i `equilibrium_artifact`, ich mapowanie do `study.equilibrium.kind/path`, publiczne API, ProblemIR, urządzenie i requested/resolved provenance nie zmieniają się. Nie wprowadzamy nowego schematu ani akceptacji niecertyfikowanych pól. Zmiana jest kontrolą reprezentacji zaimportowanych tablic w istniejącym shared-domain adapterze, nie nowym operatorem FEM. Koszt O(liczby węzłów), bez nowej macierzy dense; kontrola poprzedza Krylov i nie dodaje transferów hot-loop.

| Realizacja | Zakres i dowód |
|---|---|
| FEM CPU | shared-domain import certyfikatu; kod i regresje przygotowane, nowy managed runtime wymagany |
| FEM GPU | wspólny kontrakt importu; urządzenie/GPU replay NOT VERIFIED |
| FDM CPU | nie dotyczy tego importera i siatki airboxu; własny owner FDM |
| FDM GPU | nie dotyczy tego importera; brak cichej zmiany urządzenia |

Przypadek diagnostyczny z #222: certyfikat po poprawnym seed -25rad/µm ma6138 węzłów,396 magnetycznych i5742 airbox-only; H_eff=79577.47154594767A/m w kierunku x we wszystkich węzłach, natomiast m0=0 w airbox-only. Worker -20 odrzucono wcześniej różnicą7.958e4A/m. Jest to dowód rozbieżnej ekstensji tablic; nie dowód sukcesu nowego runtime. Regresje wymagają akceptacji różnej skończonej ekstensji w airboxie, odrzucenia perturbacji magnetic node i nieprawidłowej długości/wagi/niefinity oraz zachowania kontroli pełnego phi0. Kompilacja unit tests jest tymczasowo zabroniona; testy Rust pozostają NOT VERIFIED do odwołania zakazu. Nowy managed runtime-v2 ma sprawdzić rzeczywisty seed/replay i artefakty15 punktów. Parytet, identyfikacja modów, Γ i zbieżności pozostają osobnymi bramkami.

| Source ID | Path + symbol | Odpowiedzialność i ograniczenie |
|---|---|---|
| source-modal-field-replay-scope | crates/fullmag-runner/src/fem/eigen_equilibrium.rs + max_vector_field_difference_on_magnetic_nodes | zakres nośnika i fail-closed tablic |
| source-equilibrium-materialization | crates/fullmag-runner/src/fem/eigen_shared_domain.rs + build_shared_domain_linearization_state | próg epsilon_H i niezmienione phi0/signatures |
| source-reference-external-field-scope | crates/fullmag-engine/src/fem.rs + external_field_vectors | istniejąca ekstensja referencji przez zero poza nośnikiem |
| source-modal-field-replay-regression | crates/fullmag-runner/src/fem/eigen_equilibrium.rs + finite_air_extension_does_not_change_magnetic_comparison | sześć przygotowanych regresji; kompilacja testów NOT VERIFIED |

Podstawa: ten sam dyskretny nośnik masy magnetycznej i weak form opisany w rozdziale governing-equations oraz [0828](0828-fem-frequency-domain-floquet-demag.md); źródłem stanu implementacji są powyższe symbole i receipty, nie manual COMSOL. Ta sekcja nie promuje realizacji do validated.


(modal-static-demag-replay-preimage)=
## Replay podpisu statycznego demag: integralność i porównanie numeryczne

`static_demag_signature` wiąże dokładną serializację `realization`, `h_demag0_a_per_m` i `phi0_a` opublikowanych w equilibrium artifact. Dla importowanego artefaktu weryfikujemy ten preimage z jego zapisanych pól oraz realizacji demag żądanej przez bieżący plan. Osobno porównujemy zapisane pola z przeliczeniem: H_demag na całej domenie z progiem 1e-8 A/m, phi0 na całej domenie z progiem 1e-10 A; kontrola H_eff na nośniku magnetycznym i m0 pozostaje wyżej opisana. Zgodność numeryczna nie wymaga identycznej serializacji dwóch wyników solvera.

Nie zastępujemy SHA tolerancją, zaokrągleniem ani skopiowanym deklarowanym podpisem. SHA nadal musi dokładnie zgadzać się z przeliczonym preimage przechowywanych pól. Content digest całego artefaktu, mesh/material/physics/boundary signatures i ich porównanie z bieżącym planem pozostają obowiązkowe. W szczególności zmiana realization jest nadal odrzucana. Dla nowego artefaktu z accepted relax handoff używamy świeżych pól; import zachowuje dokładne pola źródła w LinearizationState, więc oba podpisy wiążą ten sam persisted field payload. Nie zmieniamy v7/v8 lub LinearizationState v6/v7 ani ich kluczy.

Dowód #223: bootstrap ukończył pierwszy solve, worker sample1 dla ky=-20e6 rad/m odrzucono `equilibrium_static_demag_hash_mismatch`. Podpis zapisany 4baa61f6… został niezależnie odtworzony z dokładnych lexemes JSON oraz `fem_poisson_dirichlet`; wyniki przeliczenia tworzyły 3db7210e…. Wszystkie wcześniejsze kontrole pól i konfiguracji przeszły. Zapisany H_demag ma maksimum 4.745828944e-11 A/m, phi0 1.318713396e-18 A; bitowa równość wyników arytmetyki nie jest fizycznym kryterium replay. Nie jest to dowód poprawnego nowego runtime: nowy build i ponowienie sweepa nadal wymagane.

Python `equilibrium_source="artifact"` / `equilibrium_artifact` oraz ProblemIR `study.equilibrium.kind/path` bez zmiany. Poprawka jest kontrolą integralności metadata, nie zmianą operatora, normalizacji, jednostek, boundary ani dynamicznego demag. FEM CPU: kod/regresje źródłowe, managed replay OPEN; FEM GPU: wspólny importer, GPU replay NOT VERIFIED; FDM CPU/GPU: importer nie dotyczy ich realizacji. Koszt pozostaje liniowy w liczbie węzłów, bez nowej macierzy i transferów hot-loop.

Źródła: `crates/fullmag-runner/src/fem/eigen_shared_domain.rs` + `shared_domain_static_demag_signature` oraz `build_shared_domain_linearization_state`; `eigen_equilibrium.rs` + `load_equilibrium_artifact`; `eigen_digest.rs` + `shared_domain_content_digest`. Przygotowane regresje sprawdzają roundoff-compatible replay bez zmiany źródłowego digestu, nowy producent z fresh fields, zmianę realization i odrzucenie niefinity/niepełnych pól. Zakaz kompilacji unit tests zachowany; nauka, 15 punktów, Γ, parity i zbieżność pozostają OPEN.


| Source ID | Path + symbol | Zakres |
|---|---|---|
| source-static-demag-replay-preimage | crates/fullmag-runner/src/fem/eigen_shared_domain.rs + shared_domain_static_demag_signature | dokładny persisted preimage; odrębna kontrola numeryczna w build_shared_domain_linearization_state |

Dodatkowa kontrola fail-closed: `max_vector_field_difference` i `max_scalar_field_difference` odrzucają również puste, różnej długości oraz nieskończone/NaN tablice po obu stronach porównania, na całej domenie. Zapobiega to pominięciu NaN przez `f64::max` podczas replay demag/phi0. Piąta przygotowana regresja obejmuje NaN na drugim węźle, obie strony, puste/krótsze tablice i nieskończoność; niekompilowana zgodnie z zakazem.


## Spójna stała przenikalności w shared-domain FEM CPU

Status: poprawka źródeł; świeży build i powtórny managed runtime **NOT VERIFIED**.
Ta sekcja określa spójność istniejącego modelu, a nie migrację wartości stałych SI.

W aktualnej konwencji projektu $\mu_0$ ma jednostkę
$\mathrm{T\,m\,A^{-1}}$ i wspólną wartość `fullmag::fem::kMu0`:

```{math}
:label: eq-shared-domain-mu0-convention

\mu_0 = 1.2566370614359172\times 10^{-6}
\;\mathrm{T\,m\,A^{-1}}.
```

Jest to używane w Fullmag przybliżenie odpowiadające tradycyjnej wartości
`4.0e-7 * pi`. Po redefinicji SI w 2019 roku przenikalność próżni jest
wyznaczana doświadczalnie; powyższa konwencja projektu nie oznacza, że współczesna
wartość SI jest dokładnie ustalona na `4*pi*1e-7`.
Źródło metrologiczne: [BIPM, Resolution 1 (2018)](https://www.bipm.org/en/committees/cg/cgpm/26-2018/resolution-1).

Producent `assemble_poisson_airbox_shared_domain_payload` przekazuje tę samą
wartość do sprzężenia `A_qphi`, macierzy gyrotropowej `B_qq` oraz probe demag.
`assemble_native_magnetic_a_qq` korzysta z niej przy składaniu magnetycznej
części operatora. Dotychczas dwa przypisania w tym producencie używały
`1.25663706212e-6`, podczas gdy Python, IR i zamrożony model używały wspólnej
konwencji. Zmiana wyłącznie pola diagnostyki ukryłaby różnicę rzeczywistego operatora.

Nie zmieniamy publicznego Python DSL, parametrów materiału, serializacji IR,
planera, wyboru CPU/GPU, jednostek, pola zewnętrznego, demag ani warunków brzegowych.
Niższa warstwa assemblera nadal obsługuje jawny request stałej; poprawka dotyczy
producenta wartości dla publicznego shared-domain modelu. FEM CPU wymaga świeżej
kompilacji i pomiaru. FEM GPU może używać wspólnych złożonych bloków, lecz jego
wykonanie i zgodność po poprawce pozostają NOT VERIFIED. FDM CPU/GPU nie są
modyfikowane tym przyrostem.

Dowód starego runtime #226: nearest Γ zakończył solver kodem 0, zapisał
9,299249697068216 GHz i względny pełny residual 6,3964287916e-11 przy progu 1e-8.
Driver prawidłowo odrzucił wynik: różnica stałej względem modelu wynosiła
około 5,44e-10 względnie, przy bramce spójności 1e-12. Nie zmieniamy tej bramki,
nie podmieniamy starego artefaktu i nie deklarujemy zamknięcia pełnego okna widma.

Walidacja: przygotowana regresja rzeczywistego importera ma sprawdzać wartość
probe względem `kMu0`; fixture wzajemności Floqueta również używa wspólnej stałej.
Testów C++ nie kompilujemy ani nie uruchamiamy do odwołania zakazu użytkownika.
Po nowym managed buildzie trzeba powtórzyć nearest Γ, odczytać query i pełny
residual, sprawdzić demag, zgodność stałej z niezmienionymi metadata oraz
binding równowagi i siatki. Pełne okno, signed15, porównania DE/BV/COMSOL,
zbieżność i GPU pozostają osobnymi otwartymi bramkami.

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-shared-domain-canonical-mu0 | crates/fullmag-engine/src/lib.rs + MU0 | Wspólna konwencja, równoważna kMu0 w fem_common.hpp |
| source-shared-domain-mu0-magnetic | backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp + assemble_native_magnetic_a_qq | Deklaracja; implementacja w sąsiednim .cpp używa kMu0; runtime NOT VERIFIED |
| source-shared-domain-mu0-payload | backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp + assemble_poisson_airbox_shared_domain_payload | Sprzężenie, masa i probe; source review, runtime NOT VERIFIED |
| source-shared-domain-mu0-regression | backends/fem/tests/frequency_domain/poisson_airbox_shared_domain_test.cpp + main | Przygotowany test prawdziwego importera; niekompilowany |
| source-shared-domain-mu0-gate | scripts/validate_de_smoke_rows.py + validate_gamma_demag_probe | Niezmieniona bramka zgodności z zamrożonym modelem |

## Zakończenie EPS osobno dla każdego podokna

Status: przygotowany przyrost diagnostyki źródłowej; wykonanie poprawionego runtime
**NOT VERIFIED**. Nie zmienia operatora, kryterium certyfikacji, tolerancji,
budżetów iteracji, wymiaru bazy ani limitu dokładnego preconditionera.

Run Γ #226 zakończył poprawnie 43 z 50 podokien. Siedem otrzymało
`slepc_diverged`, lecz obecny zapis podokna pomija odczytany kod zakończenia
EPS i liczbę wykonanych iteracji. Globalny kod i suma iteracji nie opisują
przyczyny zakończenia konkretnego przesunięcia. Nie dowodzi to wyczerpania
budżetu KSP ani konieczności zwiększenia limitu preconditionera.

Każde podokno ma zachować `eps_reason_available`, signed
`slepc_converged_reason_code` i `outer_iterations` z tej samej próby EPS.
Dostępność ustawiamy dopiero po udanym odczycie wyników EPS; znane zero jest
liczbą, a nie brakiem. Brak konfiguracji/odczytu albo hard error EPSSolve
pozostawia brak danych (`null`) i fałszywą dostępność. Nie wolno dodawać
getterów, teardown ani retry po hard error tylko w celu uzupełnienia metryk.
Przygotowana regresja ma badać rzeczywisty formatter i rozróżnić known zero,
ujemny reason, nieznane dane oraz stan hard error. Jest source-only, bez
kompilacji testów C++ do odwołania zakazu użytkownika.

To diagnostyka obserwowanego wykonania, nie osobna bramka fizyczna. Zapis
ujemnego kodu nie może promować częściowej zbieżności do certyfikacji okna.
Po świeżym managed buildzie trzeba powtórzyć identyczny eksperyment i dopiero
na podstawie kodów, liczników oraz effective Krylov configuration wybrać
następne strojenie. FEM GPU/FDM nie otrzymują przez ten przyrost kwalifikacji.

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-cpu-schur | backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.hpp + solve_poisson_airbox_modal_eigen_cpu_schur | K0 EPS i agregacja podokien w sąsiednim .cpp; przygotowana poprawka źródeł, runtime NOT VERIFIED |
| source-k0-subwindow-termination-format | backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.hpp + format_poisson_airbox_subwindow_termination_json | Rzeczywisty formatter nullable EPS termination, bez getterów; runtime NOT VERIFIED |
| source-k0-subwindow-termination-test | backends/fem/tests/frequency_domain/poisson_airbox_schur_matshell_test.cpp + main | Przygotowana regresja formattera; niekompilowana |

## Odczyt wymiarów EPS osobno od żądania

Status: kontrakt przygotowanego przyrostu diagnostyki FEM CPU/K0; poprawiony
native/runtime **NOT VERIFIED**. Wymiar żądany w `requested_nev`/`requested_ncv`
nie jest automatycznie wymiarem odczytanym z biblioteki. Konfiguracja podokna
ma dodatkowo zachować wynik `EPSGetDimensions` w istniejącym snapshotcie
`modal_krylov_tuning`: `eps_dimensions.query_succeeded`, `nev`, `ncv`, `mpd`.

NEV oznacza liczbę żądanych par, NCV maksymalny wymiar podprzestrzeni, MPD
maksymalny wymiar problemu rzutowanego. Są to całkowite liczby w jednostce
$1$. Wartości getterów zapisujemy jako signed integers, także zero i sentinel
ujemny. Nie podstawiamy ustawień żądanych w miejsce brakującego pomiaru.
Faza `configured_before_eps` opisuje odczyt przed setup/solve; nierozwiązany
jeszcze MPD nie jest wtedy dowodem rzeczywistego rozmiaru problemu po solve.
Faza `queried_after_eps` oznacza odczyt z tej samej, poprawnie dostępnej próby.
Błąd getterów wymiaru daje `query_succeeded=false` i trzy `null`, nie nową
bramkę akceptacji fizycznej ani zmianę parametrów EPS.

Żaden nowy getter nie może wykonać się po hard error EPSSolve lub na
nieważnym kontekście. Istniejąca wcześniejsza bezpieczna migawka nie staje
się migawką postsolve przez sam wpis do JSON. Dodanie obserwacji nie zmienia
operatora, NEV/NCV/MPD, tolerancji, limitów, preconditionera, warunków brzegu
ani certyfikacji pełnego residualu. Snapshot pozostaje małym fragmentem
diagnostyki; nie tworzy osobnego endpointu lub alternatywnego planera.

Konsument `validate_gamma_krylov_trial` zachowuje ten mały obiekt osobno
dla globalnej migawki, próbki i każdego podokna: opcjonalne
`eps_dimensions` na poziomie root raportu, `by_sample[i].eps_dimensions`
oraz `by_sample[i].subwindows[j].eps_dimensions`. W mixed sweep root
nie otrzymuje wymiarów nieistniejącego globalnego snapshotu Γ. W historycznych artefaktach
brak obiektu pozostaje brakiem dodatkowego pomiaru; jawne null zamiast
obiektu, nieboolowski status, brak klucza lub wartość poza signed int64 są
błędem kontraktu danych. Przy `query_succeeded=false` wszystkie trzy wartości
muszą być null. Nie porównujemy wymiarów między podoknami, bo base/refinement
mogą legalnie żądać innych baz. Walidacja kształtu telemetry nie zastępuje
fizycznego residualu ani nie ustala polityki strojenia.

Regresja ma wywołać rzeczywisty formatter dla poprawnych wymiarów, znanego
zera, ujemnego sentinela, braku odczytu i zbyt małego bufora. Test C++ jest
przygotowany i niekompilowany zgodnie z zakazem użytkownika. Źródłowe review
i walidacja noty nie dowodzą wykonania getterów ani bramki naukowej. Źródło
znaczenia NEV/NCV/MPD: [dokumentacja SLEPc EPSGetDimensions](https://slepc.upv.es/release/manualpages/EPS/EPSGetDimensions.html).

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-cpu-schur | backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.hpp + solve_poisson_airbox_modal_eigen_cpu_schur | Odczyt EPS w istniejących fazach; runtime NOT VERIFIED |
| source-k0-eps-dimensions-format | backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.hpp + format_poisson_airbox_eps_dimensions_json | Signed nullable wymiary odczytane, bez setterów/getterów w formatterze |
| source-k0-subwindow-termination-test | backends/fem/tests/frequency_domain/poisson_airbox_schur_matshell_test.cpp + main | Regresja actual formattera wymiarów; niekompilowana |
| source-gamma-query-trial | scripts/de_gamma_krylov_trial.py + validate_gamma_krylov_trial | Zachowanie opcjonalnych rzeczywistych wymiarów osobno dla każdego podokna |


### Indeks źródeł korekty nodalnego Ms

| ID | Path + symbol | Dowód |
|---|---|---|
| source-nodal-ms-floquet-contract | `docs/physics/0828-fem-frequency-domain-floquet-demag.md` + `DOC-ANCHOR:nodal-ms-floquet-source` | plan korekty, nie kwalifikacja |
| source-nodal-ms-floquet-assembly | `backends/fem/cpu/frequency_domain/floquet_bloch_scalar.cpp` + `assemble_floquet_bloch_scalar_tangent_source` | native CPU/MFEM assembly GHA38298716226 PASS; full eigen/GPU/science NOT VERIFIED |

| source-nodal-ms-floquet-moments | `backends/fem/tests/frequency_domain/floquet_bloch_scalar_test.cpp` + `floquet_bloch_scalar_heterogeneous_source_moment_contract` | source prepared, native CI pending |
| source-nodal-ms-floquet-gamma | `backends/fem/tests/frequency_domain/floquet_bloch_scalar_test.cpp` + `floquet_bloch_scalar_heterogeneous_source_k0_consistency` | native CPU/MFEM assembly GHA38298716226 PASS; full eigen/GPU/science NOT VERIFIED |


Native CPU/MFEM assembly korekty nodalnego Ms: GHA38298716226 PASS, clean090c13b,1/1CTest i marker hetero moments/Gamma observed. SLEPc OFF; dowód nie obejmuje pełnego eigensolve, GPU ani naukowej kwalifikacji dyspersji. Receipt d6b173bb /native log1ea7cf63, pełne SHA w ci-evidence-20261010.json.

## Realizacja LU dokładnego rozwiązania Poissona (MUMPS/METIS)

Status: zmiana realizacji FEM CPU w toolchainie Docker DEV; build i runtime
nowego toolchainu **NOT VERIFIED** do czasu świeżego managed buildu i
porównania residuali na identycznym modelu. Operator, równania, tolerancje,
budżety iteracji, preconditioner shift-invert i bramki certyfikacji nie
zmieniają się.

Każde zastosowanie operatora Schura z {eq}`eq-poisson-airbox-modal-block`
wymaga dokładnego rozwiązania skalarnego bloku Poissona:

```{math}
:label: eq-poisson-airbox-exact-poisson-lu
\phi=-P^{-1}A_{\phi q}q,
\qquad
\Pi_{r}\,P\,\Pi_{c}=L\,U .
```

Faktoryzacja jest wykonywana raz na kontekst operatora i używana przez
`KSPPREONLY`; rozwiązanie pozostaje dokładną odwrotnością w precyzji
podwójnej. Zmienia się wyłącznie pakiet rzadkiej faktoryzacji. Gdy PETSc
udostępnia MUMPS (`PETSC_HAVE_MUMPS`), blok Poissona K0 i blok $P(k)$ Floqueta
używają MUMPS z porządkowaniem METIS (`ICNTL(7)=5`, przy `PETSC_HAVE_METIS`).
MUMPS stosuje progowe częściowe pivotowanie, więc strukturalnie zerowa
diagonala wiersza gauge w rozszerzonym bloku Poissona nie wymaga przesunięcia
faktoryzacji. Natywne LU PETSc stosowało tu `MAT_SHIFT_NONZERO`, które przy
zerowym pivocie zaburza odwrotność. Bez MUMPS zachowana jest natywna ścieżka
z dotychczasową polityką przesunięcia (`MAT_SHIFT_NONZERO` dla K0,
`MAT_SHIFT_NONE` dla $P(k)$). Nieodwracalny $P(k)$ nadal kończy się
fail-closed, bez regularyzacji.

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $P$ | skalarny blok sztywności Poissona | $\mathrm{m}$ |
| $\phi$ | wektor współczynników dynamicznego potencjału | $\mathrm{A}$ |
| $A_{\phi q}$ | blok sprzężenia magnetyzacja→potencjał | $\mathrm{A\,m}$ |
| $q$ | współczynniki modalne w płaszczyźnie stycznej | $1$ |
| $L$, $U$ | trójkątne czynniki faktoryzacji LU bloku $P$ | $1$, $\mathrm{m}$ |
| $\Pi_{r}$, $\Pi_{c}$ | permutacje wierszy (pivotowanie) i kolumn (METIS) | $1$ |

| Solver | Urządzenie | Stan | Uzasadnienie |
| --- | --- | --- | --- |
| FEM | CPU | zmieniona realizacja, NOT VERIFIED | Poisson K0 i $P(k)$ przez MUMPS/METIS, gdy PETSc go udostępnia; pakiet w provenance `poisson_factorization_package` |
| FEM | GPU | bez zmian | lane GPU rozwiązuje Poissona przez CG+BoomerAMG na urządzeniu |
| FDM | CPU | nie dotyczy | FDM nie używa tego bloku Poissona |
| FDM | GPU | nie dotyczy | FDM nie używa tego bloku Poissona |

Provenance: diagnostyka K0 zapisuje `poisson_factorization_package`, a wynik
Floqueta pole o tej samej nazwie, z wartością `mumps_lu_metis`, `mumps_lu` albo
`petsc_default_lu`. Toolchain zapisuje rozwiązaną konfigurację PETSc w
`share/fullmag/petsc-build-metadata.json` każdego prefiksu i przerywa build,
gdy brakuje MUMPS, METIS, ScaLAPACK lub OpenBLAS. Preconditionery shifted
KSP (LU bloku magnetycznego z jawnym przesunięciem) pozostają przy natywnym
LU, ponieważ ich konfiguracja przesunięcia jest częścią opisanej diagnostyki.
Obraz CI `docker/fem-cpu` zachowuje natywne LU do czasu osobnej zmiany jego
kontraktu.

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-modal-poisson-lu | backends/fem/cpu/frequency_domain/modal_poisson_lu.hpp + configure_modal_poisson_lu | Wybór MUMPS/METIS albo natywnego LU; NOT VERIFIED runtime |
| source-cpu-schur-poisson-lu | backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.cpp + configure_production_context | Poisson K0 przez wspólny helper |
| source-floquet-poisson-lu | backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp + solve_floquet_shared_domain_sparse_modal_spectrum_reusing_context | $P(k)$ Floqueta przez wspólny helper i provenance pakietu |
| source-petsc-build-metadata | docker/fem-gpu/write_petsc_build_metadata.py + main | Metadane PETSc i wymagane pakiety w toolchainie |

## Dokładny shift-invert K0 przez rzadki układ rozszerzony (q, φ)

Status: zmiana realizacji kroku shift-invert FEM CPU K0 (audyt
`2026-11-18-eigensolve-performance-and-gpu-readiness-audit.md`, pozycja A1).
Build Docker DEV i runtime headless CPU zmierzone A/B na jednym modelu
(tabela niżej); qualification, GPU, Floquet $k\neq0$ i run zaakceptowany
**NOT VERIFIED**. Pencil własny, cel, wymiary Krylova, tolerancje, residual oryginalnego
deskryptora i bramki certyfikacji nie zmieniają się. Zmienia się wyłącznie
preconditioner KSP wewnątrz `STSINVERT`.

Krok shift-invert rozwiązuje układ z przeskalowanym, rozszczepionym na część
rzeczywistą i urojoną operatorem Schura przesuniętym o $\hat\tau$. Ten operator jest
dopełnieniem Schura bloku $q$ rzadkiej macierzy rozszerzonej, więc jego
odwrotność jest blokiem $q$ jednego rozwiązania rzadkiego układu:

```{math}
:label: eq-poisson-airbox-augmented-shift
K_{\hat\tau}=
\begin{bmatrix}
s\,\mathcal R(A_{qq})+\hat\tau m_{s}\,J(B_{qq}) & s\,\mathcal R(A_{q\phi})\\
\mathcal R(A_{\phi q}) & \mathcal R(P_{g})
\end{bmatrix},
\qquad
\Bigl(s\,\mathcal R\bigl(A_{qq}-A_{q\phi}P_{g}^{-1}A_{\phi q}\bigr)-\hat\tau m_{s}\,\mathcal B\Bigr)^{-1} b
=\Pi_{q}\,K_{\hat\tau}^{-1}
\begin{bmatrix} b\\ 0\end{bmatrix}.
```

Tożsamość wynika z eliminacji wierszy Poissona,
$\phi=-P_{g}^{-1}A_{\phi q}q$ (blok $\phi$), identycznej z akcją operatora Schura z
{eq}`eq-poisson-airbox-modal-block` i
{eq}`eq-poisson-airbox-exact-poisson-lu`. $J(B_{qq})$ jest obróconym blokiem masy
real-split, tym samym, którego używa macierz masy pencilu ($\mathcal B$). Skale
$s=m_s/a$ i $m_s$ są tymi samymi skalami deskryptora, których używa operator
EPS, więc $K_{\hat\tau}$ odtwarza dokładnie operator przesunięty widziany przez ST.

### Zespolony układ rozszerzony FEM GPU dla otwartego airboxa Robin

W trybie ścisłym FEM GPU zapisany stan początkowy może spełnić warunek
równowagi już w kroku zero. Natywny pomiar momentu musi obejmować każdy
wymagany operator pola i redukcji na urządzeniu, z zerową liczbą transferów
obliczeniowych na host i bez zmiany ścieżki wykonania. Wynik
`cuda_fem_initial_equilibrium` zapisuje zero zaakceptowanych kroków i maskę
zaobserwowanych operatorów. Potwierdzenie `cuda_fem` dla przebiegu
minimizacji wymaga zaakceptowanego kroku. Solver modalny może dzięki temu
użyć zapisanej równowagi z zachowaniem tego samego pola magnetyzacji.
Odpowiednie punkty kodu to
`gpu_execution_receipt_commit_equilibrium_observation` i
`FemGpuMinimizerExecutionReceipt::validate_strict_initial_equilibrium`.

Złożenie rzadkiej macierzy do blokowej iteracji CUDA używa tych samych wejściowych
bloków FEM. Natywna słaba forma ma $A_{q\phi}=-\mu_0 A_{\phi q}^{\mathsf T}$.
Mnożnik wierszy potencjału $\rho=-s\mu_0$ zachowuje równanie Poissona i daje
postać hermitowską dla $B_{qq}^{\mathsf T}=-B_{qq}$. Macierz do faktoryzacji
otrzymuje dodatkowo obustronną diagonalną ekwilibrację.

```{math}
:label: eq-poisson-airbox-gpu-hermitian-augmented-shift
\mathcal K=
\begin{bmatrix}
s A_{qq}-\mathrm{i}\hat\tau m_s B_{qq} & s A_{q\phi}\\
\rho A_{\phi q} & \rho P
\end{bmatrix},
\quad
D_{jj}=\left(\sum_\ell |\mathcal K_{j\ell}|\right)^{-1/2},
\quad
(D\mathcal K D)y=D\begin{bmatrix}b\\0\end{bmatrix},
\quad
Dy=\begin{bmatrix}q\\\phi\end{bmatrix}.
```

Pozostałe bloki, $b$, $s$, $m_s$ oraz $\hat\tau$ mają definicje z
{eq}`eq-poisson-airbox-augmented-shift`. Przed obliczeniem skali współczynniki
czyta się w ustalonych jednostkach SI. Kod sprawdza skończoność, indeksy CSR,
zgodność par sprzężonych i dodatnie normy wierszy. Dotyczy to wyłącznie
otwartego airboxa Robin bez zmiennej cechowania. Obecny kontrakt obejmuje
złożenie macierzy w `gpu::assemble_open_airbox_augmented_pencil` i
faktoryzację cuDSS w zarządzanym runtime. Kwalifikacja wymaga dowodu
wykonania i zgodności widma dla danego układu.

Blok rozwiązania przesuniętego ma w przeskalowanych współrzędnych część
magnetyczną $X$ i część potencjału $\Psi$. Gdy $X=QR$ i $R$ jest odwracalna,
prawe rozwiązanie trójkątne przenosi oba bloki do tej samej bazy. Kolejność
operacji zachowuje $R$ do momentu obliczenia potencjału.

```{math}
:label: eq-poisson-airbox-gpu-lifted-qr
\begin{bmatrix}Q\\ \Psi R^{-1}\end{bmatrix}
=\begin{bmatrix}X\\ \Psi\end{bmatrix}R^{-1},
\qquad
\Pi_{\phi}(D\mathcal K D)\begin{bmatrix}Q\\ \Psi R^{-1}\end{bmatrix}=0.
```

$X,\Psi,Q,R$ są tu bezwymiarowymi blokami numerycznymi po podstawieniu SI.
Do projekcji nieprzesuniętego hesjanu wystarczy zastosować $D\mathcal K D$
do tej bazy i dodać człon przesunięcia w wierszach magnetycznych. Zależność
eliminuje dodatkową faktoryzację Poissona. Wewnętrzny solver blokowy wykonuje na CUDA akcje operatorów, projekcję
i rekonstrukcję wektorów. Współrzędne fizyczne odzyskuje przez przemnożenie
przez $D$. W akceptacji używa maksimum względnych residuów oryginalnych
bloków magnetycznego i Poissona. Każdy mianownik zawiera sumę norm osobnych
członów danego wiersza blokowego, zgodnie z normą pełnego deskryptora.

Liczność modów dodatnich wyznacza różnica indeksów bezwładności przy obu
końcach okna. Dla koercywnego bloku Poissona Robin stabilny problem ma w
zerze dokładnie tyle ujemnych kierunków, ile wynosi wymiar bloku potencjału. Przez kongruencję eliminującą
potencjał wzrost indeksu przy dodatnim przesunięciu odpowiada przejściu
przez dodatnią częstotliwość własną. Dwa przesunięcia po obu stronach
każdego niezerowego krańca sprawdzają stabilność tego zliczenia. Zmieniony
indeks lub perturbacja pivota uniemożliwia certyfikację takiego krańca.

Zatwierdzony przedział musi zawierać tyle kandydatów spełniających próg
oryginalnego residuum, ile wskazała faktoryzacja. Nierozstrzygnięty
przedział można podzielić i sprawdzić oba rozłączne podprzedziały.
Dla wyszukiwania najbliższych częstotliwości poszerza się symetryczne okno
wokół celu, a przy zerze obcina dolną granicę do zera. Gdy ma ono
dostateczną poświadczoną liczność, tryb wybiera mody według odległości od
celu. Próba pełnego publicznego wejścia eigensolve GPU i pomiar transferów
natywnej iteracji pozostają **NOT VERIFIED**.

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-gpu-initial-equilibrium-receipt | backends/fem/gpu/cuda/runtime/execution_receipt.cpp + gpu_execution_receipt_commit_equilibrium_observation | Natywne potwierdzenie równowagi z kroku zero. |
| source-gpu-initial-equilibrium-validation | crates/fullmag-runner/src/types.rs + validate_strict_initial_equilibrium | Walidacja właściwej maski operatorów bez zaakceptowanego kroku minimizacji. |
| source-gpu-augmented-ritz | backends/fem/gpu/frequency_domain/modal_augmented_ritz.cu + solve_open_airbox_augmented_ritz | Jedno przesunięcie, projekcja i residua kandydatów na CUDA; NOT VERIFIED runtime |
| source-gpu-augmented-window-count | backends/fem/gpu/frequency_domain/modal_augmented_window_count.cpp + count_open_airbox_augmented_window | Zliczanie przez inercję i bramki krańców; NOT VERIFIED natywny runtime |
| source-gpu-augmented-window | backends/fem/gpu/frequency_domain/modal_augmented_window.cpp + solve_open_airbox_augmented_window | Porównanie liczności z residuami modów i wybór zatwierdzonego prefiksu; NOT VERIFIED natywny runtime |
| source-gpu-lifted-qr | backends/fem/gpu/frequency_domain/modal_augmented_qr.hpp + class AugmentedModalQr | QR na CUDA i odzyskanie potencjału ze wspólnego rozwiązania; NOT VERIFIED runtime |
| source-gpu-augmented-pencil-test | backends/fem/tests/frequency_domain/gpu_augmented_modal_pencil_contract.cpp + verify_gpu_augmented_modal_pencil | Kontrola ortogonalności i równania Poissona; NOT VERIFIED runtime |

Realizacja: jedna faktoryzacja LU macierzy $K_{\hat\tau}$ (MUMPS, porządkowanie
METIS `ICNTL(7)=5`, progowe częściowe pivotowanie) na każde przesunięcie,
podana jako prawy preconditioner `PCSHELL` metody FGMRES
(`PC_RIGHT`, `KSP_NORM_UNPRECONDITIONED`). Test zbieżności KSP sprawdza więc
residuum operatora przesuniętego z {eq}`eq-poisson-airbox-augmented-shift`
dla prawej strony $b$. FGMRES składa rozwiązanie z bazy już
przekształconej przez $K_{\hat\tau}^{-1}$, więc jego residuum jest
residuum prawdziwym. Standardowy GMRES (lewy albo prawy) wykonuje
dodatkowe zastosowanie $K_{\hat\tau}^{-1}$, którego błąd zaokrągleń nie
wchodzi do szacowanego residuum. Na modelu z wymiarem real-split 4824 EPS
z GMRES nie zbiegł w 2412 restartach przy obu stronach preconditionera,
a z FGMRES zbiegł w 20. Ścieżka $K_{\hat\tau}$ zawsze wybiera FGMRES
(`shifted_ksp_type` w diagnostyce). Przy dokładnej odwrotności FGMRES
zbiega w 1–2 iteracjach, a tolerancja `shifted_ksp_rtol` i limit iteracji
pozostają bez zmian. Macierz
magnetyczna bez sprzężenia demag pozostaje macierzą preconditionera ST
i ścieżką zapasową, gdy PETSc nie ma MUMPS, gdy
`FULLMAG_K0_AUGMENTED_SHIFT=0` albo gdy faktoryzacja się nie powiedzie.
Dokładna gęsta materializacja operatora przesuniętego pozostaje dla
wymiaru real-split do 512 (status `exact_preconditioner.status` bez zmian).
Powyżej tego progu, gdy MUMPS jest dostępny, zastępuje ją faktoryzacja
$K_{\hat\tau}$ (status `superseded_by_augmented_shift`), ponieważ gęsta
materializacja wymaga dwóch rozwiązań Poissona na kolumnę i gęstego LU.
Nieudana faktoryzacja $K_{\hat\tau}$ przechodzi wtedy na preconditioner
magnetyczny.

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $K_{\hat\tau}$ | rzadka macierz rozszerzona (q, φ) przesunięta o $\hat\tau$ | $1$, $\mathrm{A^{-1}}$, $\mathrm{A\,m}$, $\mathrm{m}$ |
| $\hat\tau$ | przeskalowane przesunięcie widmowe $\omega_{\mathrm{target}}/a$ | $1$ |
| $s$, $m_s$, $a$ | skale deskryptora: operatora, masy i częstości | $\mathrm{s\,m^{-3}}$, $\mathrm{m^{-3}}$, $\mathrm{s^{-1}}$ |
| $J(B_{qq})$, $\mathcal B$ | obrócony blok masy real-split | $\mathrm{m^3}$ |
| $P_{g}$ | blok Poissona z wierszem i kolumną cechowania | $\mathrm{m}$, $\mathrm{m^3}$ |
| $\Pi_{q}$ | restrykcja do bloku $q$ | $1$ |
| $b$ | prawa strona kroku shift-invert | $1$ |

| Solver | Urządzenie | Stan | Uzasadnienie |
| --- | --- | --- | --- |
| FEM | CPU | zmieniona realizacja; K0 i Floquet zmierzone w Docker DEV (headless) | K0 Schur: preconditioner `augmented_exact_shift_mumps`, gdy MUMPS jest dostępny (`shifted_preconditioner_kind`); Floquet: `factorization_shift_policy` |
| FEM | GPU | bez zmian | lane GPU zachowuje AMG na bloku magnetycznym |
| FDM | CPU | nie dotyczy | FDM nie używa tego pencilu |
| FDM | GPU | nie dotyczy | FDM nie używa tego pencilu |

Provenance: `shifted_preconditioner_kind` przyjmuje
`augmented_exact_shift_mumps`, `exact_shifted_schur_action` albo
`magnetic_shift_preconditioner`; `shifted_preconditioner_setup_seconds`
obejmuje faktoryzację $K_{\hat\tau}$, a `shift_linear_iteration_count` pokazuje
liczbę iteracji FGMRES/GMRES.

(k0-cudss-memory-budget)=
### Fail-closed budżet pamięci cuDSS dla K0

Zarządzany test `fem-k0-modal-gpu-adapter-scale` wykonał poprawną
faktoryzację oraz odmowę przy limicie 1 B. Próba najbliższego modu na sferze
potwierdziła działanie z rzeczywistym budżetem urządzenia. Bramki zachowują
pencil, cel, kryteria residuum i semantykę eigenmodes.

Przed numeryczną faktoryzacją `CudssModalShift::Impl::initialize` ma pobrać
po analizie `CUDSS_DATA_MEMORY_ESTIMATES` przez `cudssDataGet`. Pozycja `[1]`
(zero-based) tej tablicy jest szacowanym szczytowym zapotrzebowaniem urządzenia
w bajtach. W cuDSS 0.8.0 zapytanie jest wykonywane po fazie analysis; wynik
może być niedostępny, a jego interpretacja jest związana z analizowanym
układem i liczbą prawych stron [NVIDIA cuDSS 0.8.0, Data Types](https://docs.nvidia.com/cuda/cudss/0.8.0/types.html).

Niezależnie od prognozy cuDSS implementacja ma odczytać całkowitą i wolną
pamięć aktualnego urządzenia. Dopuszcza faktoryzację tylko wtedy, gdy
szacowany szczyt mieści się poniżej wolnej pamięci pomniejszonej o rezerwę:

```{math}
:label: eq-poisson-airbox-cudss-memory-budget
M_{\mathrm{reserve}}=\max\!\left(512\cdot 2^{20}\,\mathrm{B},\;0.05 M_{\mathrm{device}}\right),\qquad
M_{\mathrm{budget}}=M_{\mathrm{free}}-M_{\mathrm{reserve}},\qquad
0\le \widehat M_{\mathrm{peak}}\le M_{\mathrm{budget}}.
```

`cudss_peak_memory_estimate_unavailable` oznacza brak poprawnej prognozy po
analysis; `cudss_device_memory_budget_unavailable` oznacza brak poprawnego
odczytu pamięci urządzenia; `cudss_peak_memory_budget_exceeded` oznacza
ujemny pozostały budżet albo prognozę ponad budżetem. Każdy z tych stanów
kończy żądanie GPU przed faktoryzacją i nie przełącza go na CPU.

`count_open_airbox_augmented_window` i `solve_open_airbox_augmented_ritz`
wywołują wspólny `CudssModalShift::create`, którego właścicielem jest
`CudssModalShift::Impl::initialize`; kontrola obejmuje zarówno faktoryzację
używaną do bezwładności, jak i przesunięte solve'y Ritz. W wyszukiwaniu
FrequencyWindow jedno wywołanie `AugmentedWindowSolves` zapamiętuje udaną,
nieperturbowaną bezwładność dla dokładnego współczynnika przeskalowanego
przesunięcia. Gdy bisekcja lub podział przedziału wraca do identycznego
przesunięcia, ponownie używa wyłącznie wyniku indeksu bezwładności i pomija
powtórną analizę/faktoryzację. Cache jest lokalny dla jednego solve; nie
recyklinguje faktora numerycznego w solve'ach Ritz i nie stanowi twierdzenia o
czasie wykonania. Test i implementacja są wspólne dla K0 oraz Floquet.
Wyliczony limit jest wewnętrzny: bez nowej opcji publicznego DSL, pola
`ProblemIR` ani zmiennej środowiskowej. Wyłącznie natywny test może wstrzyknąć
mniejszy limit do `CudssModalShift::create`; domyślne wywołanie produkcyjne
nie otrzymuje testowego override.

Prognoza po analysis nie jest ograniczeniem całkowitego zużycia VRAM procesu.
Nie cofa pamięci użytej podczas samej analizy i nie obejmuje niezależnych
późniejszych alokacji, w tym buforów bazy kandydatów i projekcji Ritz. Sukces
kontroli nie gwarantuje więc powodzenia każdej późniejszej alokacji ani nie
zastępuje kontroli błędów alokacji.

`verify_gpu_augmented_modal_pencil` zachowuje kontrolę macierzy i par QR oraz
sprawdza poprawny przypadek in-budget i deterministyczną odmowę po
przekroczeniu wewnętrznego limitu wstrzykniętego do `CudssModalShift::create`.
Brak prognozy ma kończyć się
kontrolowanym błędem w kodzie; test nie fałszuje odpowiedzi cuDSS ani nie
wymaga dodatkowego mechanizmu testowego do symulowania niedostępnego estimate.
Zidentyfikowane archiwum accepted K0
sphere zawiera 91 plików checkpointu, oryginalną siatkę o SHA-256
`d181307812e2eea1781680136727d63f1923743345188aa9901672efd5295dfa` i
zarchiwizowany wynik CPU. `validate_checkpoint_source` i `load_case` wiążą
przygotowanie oraz odtworzenie tego samego wejścia. W zarządzanym Docker DEV na RTX 4080 SUPER, na migawce źródeł
`35da95f2a202fdae838bc5950e53d78ad88fe9f031564c8714df8b46be80367b`,
zmierzono po jednym przebiegu najbliższego modu przy celu 1,56 GHz. CPU
PETSc/SLEPc osiągnął 125,61 s, GPU cuDSS 82,71 s wraz z uruchomieniem
i ponowną certyfikacją zapisanego stanu. Różnica względna częstotliwości
wyniosła 5,0 × 10⁻¹⁵, zgodność profilu po wyrównaniu fazy 1,0, a
residuum GPU 6,3 × 10⁻¹² przy progu 10⁻⁸. W GPU wykonano pięć
faktoryzacji do obliczenia bezwładności i użyto ponownie pięciu wyników.
Porównanie z poprzednim GPU oraz pełna kampania okna są kolejnymi
bramkami [ADR 0084](../adr/0084-accepted-fem-eigenmodes.md#accepted-fem-eigenmodes-cudss-open-airbox).

| Source ID | Path + stable symbol | Responsibility and evidence |
| --- | --- | --- |
| source-cudss-memory-budget-contract | `docs/physics/0830-fem-poisson-airbox-modal-eigen.md` + `DOC-ANCHOR:k0-cudss-memory-budget` | Kontrakt fail-closed potwierdzony w natywnym teście GPU i pojedynczym przebiegu sfery. |
| source-cudss-memory-admission | `backends/fem/gpu/frequency_domain/modal_cudss_shift.cpp` + `check_device_memory_budget` | Odczyt prognozy po analysis i limitu urządzenia przed faktoryzacją; natywny kontrakt GPU przeszedł. |
| source-cudss-memory-budget-regression | `backends/fem/tests/frequency_domain/gpu_augmented_modal_pencil_contract.cpp` + `verify_gpu_augmented_modal_pencil` | Sprawdza udany in-budget solve i refusal po wewnętrznym małym limicie, obok kontroli macierzy/QR; test natywny przeszedł w zarządzanym Docker DEV. |
| source-cudss-window-inertia-cache | `backends/fem/gpu/frequency_domain/modal_augmented_window_count.cpp` + `count_airbox_augmented_window` | Cache dokładnego współczynnika scaled shift w granicach jednego solve; ponowne użycie indeksu bezwładności bez deklaracji zysku czasu. |
| source-cudss-window-owner | `backends/fem/gpu/frequency_domain/modal_augmented_window.cpp` + `solve_airbox_augmented_window` | Przekazuje wspólny cache do wyszukiwania K0 i Floquet; nie współdzieli faktora z solve Ritz. |
| source-cudss-accepted-sphere-checkpoint | `docs/adr/0084-accepted-fem-eigenmodes.md` + `DOC-ANCHOR:accepted-fem-eigenmodes-cudss-open-airbox` | Porównanie jednego modu CPU/GPU na checkpointcie 8006 wykonane; pomiar starej i nowej wersji GPU pozostaje otwarty. |
| source-k0-cudss-checkpoint-admission | `scripts/prepare_fem_open_airbox_k0_convergence.py` + `validate_checkpoint_source` | Validate archived accepted-case source identity and checkpoint admission. |
| source-k0-cudss-checkpoint-case | `examples/fem_eigen_k0_open_airbox_checkpoint_repeat_case.py` + `load_case` | Load the archived exact K0 sphere case with its accepted checkpoint identity. |

### Wariant Floquet

Status: zmiana realizacji preconditionera wewnętrznego shifted KSP Floqueta
(k ≠ 0 oraz Γ w przebiegu Floqueta). Build Docker DEV i runtime headless CPU
zmierzone A/B na jednym modelu (tabela niżej). Qualification, GPU, ścieżka k
z wieloma próbkami i run zaakceptowany: **NOT VERIFIED**. Operator macierzowo-wolny Floqueta stosuje obrót fazowy
$\mathcal R_{\sigma}$ do wyniku działania Schura, a jego macierzą masy jest
rozszczepienie real-split $\mathcal R(B_{qq})$ bez obrotu. Ta sama eliminacja
wierszy Poissona daje układ rozszerzony dla danego wektora falowego:

```{math}
:label: eq-poisson-airbox-augmented-shift-floquet
K_{\hat\tau}=
\begin{bmatrix}
\mathcal R_{\sigma}A_{qq}-\hat\tau\,\mathcal R(B_{qq}) & \mathcal R_{\sigma}A_{q\phi}\\
A_{\phi q} & P
\end{bmatrix},
\qquad
\bigl(\mathcal R_{\sigma}(A_{qq}-A_{q\phi}P^{-1}A_{\phi q})-\hat\tau\,\mathcal R(B_{qq})\bigr)^{-1}b
=\Pi_{q}\,K_{\hat\tau}^{-1}
\begin{bmatrix} b\\ 0\end{bmatrix}.
```

Bloki $A_{qq}$, $A_{q\phi}$ i masa niosą tę samą normalizację co MatShell
(`normalize_native_floquet_pencil`). $P$ i $A_{\phi q}$ pozostają w
jednostkach fizycznych, tak jak w działaniu Schura. Wszystkie bloki są
rozszczepione real-split. $\mathcal R_{\sigma}A_{q\phi}$ powstaje jako
iloczyn rzadkiej macierzy obrotu i bloku $A_{q\phi}$. Faktoryzacja MUMPS z
METIS zastępuje magnetyczne LU tylko poza gęstą materializacją dokładną
(wymiar real-split ≤ 512). Kolejne próby EPS przy tym samym celu
wykorzystują ją ponownie. Wewnętrzny shifted KSP pozostaje prawostronnym
GMRES z certyfikowanym testem prawdziwego residuum, więc niedokładne
zastosowanie preconditionera nie może zostać uznane za zbieżne.
`factorization_shift_policy` w wyniku przyjmuje wtedy wartość
`augmented_exact_shift_mumps`, a `factorization_shift_amount` wartość 0.
`FULLMAG_FLOQUET_AUGMENTED_SHIFT=0` lub nieudana faktoryzacja zachowują
dotychczasowe magnetyczne LU z przesunięciem pivotów.

Pomiar A/B (2026-11-19): model `examples/fem_eigen_k0_poisson_airbox_production.py`
(z gałęzi PR #452: relaksacja, potem jeden mod najbliższy 2 GHz) z
`k_vector=(5·10⁶ rad/m, 0, 0)`, `FloquetBC` na ścianach x i y oraz
`magnetostatic_bc="floquet_airbox"`. Uruchomienie headless bez live API, w
kontenerze backend grupy Docker DEV.

| $q$ | Wariant | Wynik | Rozwiązania przesunięte | Iteracje KSP | Częstotliwość | Czas całkowity [s] |
| --- | --- | --- | --- | --- | --- | --- |
| 44 | gęsta dokładna (bez zmian) | zbieżny | 32 | 288 | 6,05560 GHz | 20,4 |
| 644 | magnetyczne LU (przed) | błąd: EPSSolve 91, wewnętrzny KSP bez zbieżności | — | — | — | 11,9 |
| 644 | $K_{\hat\tau}$ | zbieżny | 32 | 288 | 6,05683 GHz | 15,9 |
| 2412 | magnetyczne LU (przed) | błąd: EPSSolve 91, wewnętrzny KSP bez zbieżności | — | — | — | 44,3 |
| 2412 | $K_{\hat\tau}$ | zbieżny | 32 | 288 | 6,05686 GHz | 65,9 |

Dla $q \ge 644$ dotychczasowy preconditioner nie daje wyniku na tym modelu.
Z $K_{\hat\tau}$ przebieg zbiega, a częstotliwość zbiega wraz z zagęszczaniem
siatki.

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-floquet-augmented-shift | backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp + create_native_floquet_augmented_shift_solver | Bloki $K_{\hat\tau}$ Floqueta z obrotem fazowym i faktoryzacja; runtime zmierzony w Docker DEV (headless) |

Pomiar A/B (2026-11-18): `examples/fem_eigen_k0_poisson_airbox_production.py`
z gałęzi PR #452 (relaksacja, potem jeden mod najbliższy 2 GHz). Uruchomiono
`fullmag-bin <skrypt> --backend fem --headless` bez live API, w kontenerze
backend grupy Docker DEV z limitem 16 CPU. „Bez $K_{\hat\tau}$” oznacza
`FULLMAG_K0_AUGMENTED_SHIFT=0` na tym samym buildzie albo build sprzed
zmiany. Częstotliwość we wszystkich przypadkach wynosi 6,0100362431 GHz,
a residuum deskryptora jest certyfikowane.

| Wymiar real-split ($\phi$) | Wariant | Rozwiązania Poissona | EPS [s] | Restarty EPS | Czas całkowity [s] |
| --- | --- | --- | --- | --- | --- |
| 344 (386) | gęsta dokładna (bez zmian) | 790 | 0,02 | 13 | 7,1 |
| 1288 (1510) | bez $K_{\hat\tau}$: gęsta dokładna | 2748 | 0,68 | 16 | 11,8 |
| 1288 (1510) | $K_{\hat\tau}$ + FGMRES | 186 | 0,28 | 16 | 9,8 |
| 4824 (5244) | bez $K_{\hat\tau}$: gęsta dokładna (budowa 58,6 s) | 9886 | 28,7 | 21 | 132 |
| 4824 (5244) | $K_{\hat\tau}$ + GMRES | 28 928 operatorów | 471 | 2412, bez zbieżności | — |
| 4824 (5244) | $K_{\hat\tau}$ + FGMRES | 228 | 2,7 | 20 | 21,7 |
| 10816 (11352) | bez $K_{\hat\tau}$: preconditioner magnetyczny | — | > 3300 | brak zbieżności w czasie pomiaru | > 3300 |
| 10816 (11352) | $K_{\hat\tau}$ + FGMRES | 328 | 14,2 | 30 | 54,7 |

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-augmented-shift-solver | backends/fem/cpu/frequency_domain/modal_augmented_shift_solver.hpp + create_augmented_shift_solver | Składanie i faktoryzacja $K_{\hat\tau}$, akcja bloku $q$; runtime zmierzony w Docker DEV (headless) |
| source-gpu-augmented-pencil | backends/fem/gpu/frequency_domain/modal_augmented_pencil.hpp + assemble_open_airbox_augmented_pencil | Bind the native reciprocal Robin blocks to one scaled Hermitian complex CSR. source_visible; native_build_NOT_VERIFIED |
| source-gpu-augmented-pencil-test | backends/fem/tests/frequency_domain/gpu_augmented_modal_pencil_contract.cpp + verify_gpu_augmented_modal_pencil | Check the shifted signs and scales entry-wise and reject invalid Robin inputs. source_visible; native_build_NOT_VERIFIED |
| source-cpu-schur-augmented-shift | backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.cpp + configure_production_refinement_ksp | Wybór preconditionera shift-invert i ścieżka zapasowa |

## Wymiar bazy Krylova dla pojedynczego przesunięcia

Status: zmiana parametru solvera EPS ścieżki FEM CPU K0 Schur dla pojedynczego
celu (bez okien częstotliwości). Build Docker DEV i runtime headless CPU
zmierzone A/B na jednym modelu (tabela niżej). Qualification, GPU, Floquet i
run zaakceptowany: **NOT VERIFIED**. Pencil, cel, `nev`, tolerancje EPS i
shifted KSP, residuum oryginalnego deskryptora i bramki certyfikacji nie
zmieniają się. Zmienia się wyłącznie wymiar podprzestrzeni Krylova `ncv`
przekazywany do `EPSSetDimensions`.

Dotychczas pojedyncze przesunięcie używało `ncv = 2 nev`, czyli 4 wektorów
dla pary $\pm\omega$. Krylov-Schur przy każdym restarcie zachowuje do `nev`
wektorów Ritza i dokłada tylko `ncv - nev` nowych kierunków, więc przy `ncv = 4`
każdy restart dodaje dwa rozwiązania przesunięte. Na dużym modelu daje to
30 restartów. Teraz pojedyncze przesunięcie przyjmuje domyślną regułę SLEPc
$\mathrm{ncv}=\min\bigl(n,\max(2\,\mathrm{nev},\,\mathrm{nev}+15)\bigr)$,
gdzie $n$ to wymiar real-split. Okna częstotliwości zachowują
`ncv = 4 nev`. Baza zajmuje `ncv` wektorów długości $n$, więc dodatkowa pamięć
przy $n = 10816$ wynosi około 1,3 MiB.

Pomiar A/B (2026-11-19): ten sam model co w tabeli $K_{\hat\tau}$ (wymiar
real-split 10816, $\phi$ 11352), jeden build z tymczasowym przełącznikiem
dolnej granicy `ncv` (usuniętym przed scaleniem), uruchomienie headless w
kontenerze backend grupy Docker DEV. Częstotliwość we wszystkich przypadkach
wynosi 6,0100362431 GHz, a residuum deskryptora jest certyfikowane.

| `ncv` | Restarty EPS | Zbieżne pary | Iteracje FGMRES | Rozwiązania Poissona | EPS [s] |
| --- | --- | --- | --- | --- | --- |
| 4 (poprzednio) | 30 | 2 | 124 | 328 | 14,9 |
| 10 | 7 | 5 | 80 | 216 | 9,2 |
| 17 (reguła SLEPc) | 4 | 4 | 82 | 212 | 10,0 |
| 24 | 2 | 4 | 72 | 188 | 8,2 |
| 32 | 2 | 2 | 96 | 216 | 11,4 |

Różnice między `ncv` od 10 do 24 mieszczą się w zmienności zbieżności
pojedynczego pomiaru. Każda z tych wartości skraca EPS o 30–45% względem
`ncv = 4`. Reguła SLEPc jest domyślną wartością biblioteki i nie wymaga
strojenia pod model. Na małym modelu z gęstą dokładną odwrotnością
(wymiar 344) czas EPS pozostaje poniżej 0,01 s dla każdego `ncv`.

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| `nev` | liczba żądanych par Ritza (para $\pm\omega$ na mod) | $1$ |
| `ncv` | wymiar podprzestrzeni Krylova EPS | $1$ |
| $n$ | wymiar real-split operatora Schura | $1$ |

| Solver | Urządzenie | Stan | Uzasadnienie |
| --- | --- | --- | --- |
| FEM | CPU | zmieniony `ncv` dla pojedynczego przesunięcia K0; zmierzone w Docker DEV (headless) | `modal_krylov_tuning.eps_dimensions` publikuje odczytane `nev/ncv/mpd` |
| FEM | GPU | bez zmian | lane GPU ma własną konfigurację EPS |
| FDM | CPU | nie dotyczy | FDM nie używa tego pencilu |
| FDM | GPU | nie dotyczy | FDM nie używa tego pencilu |

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-cpu-schur-krylov-basis | backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.cpp + bounded_krylov_dimensions | Reguła `ncv` dla pojedynczego przesunięcia i okien; runtime zmierzony w Docker DEV (headless) |

## Otwarte pudełko powietrza bez periodyczności (`open_airbox_k0`)

Status: otwarta domena FEM K0 obejmuje izolowany obiekt magnetyczny w pudełku
powietrza z brzegiem Robin na wszystkich ścianach zewnętrznych. Runtime CPU
headless w Docker DEV opisuje tabela dowodów niżej. Ścieżka GPU korzysta z
tej samej linearyzacji i wymaga dowodu wykonania CUDA oraz parytetu.
Kwalifikacja GPU i run zaakceptowany przez API DEV pozostają
**NOT VERIFIED**. Równania {eq}`eq-poisson-airbox-strong-form`,
{eq}`eq-poisson-airbox-weak-form` i {eq}`eq-poisson-airbox-modal-block` nie
zmieniają się. Zmienia się tylko dziedzina brzegowa: zbiór szwów
periodycznych jest pusty, a $\Gamma_{\mathrm{open}}=\partial D$.

### Problem fizyczny

Izolowane ciało $\Omega_m$ (np. powłoka zaimportowana z STL, z wnęką
powietrzną) leży w prostopadłościennym pudełku powietrza
$\Omega_{\mathrm{air}}$. Pole rozproszone zanika w nieskończoności, więc
otwarty brzeg obcina się na $\partial D$ warunkiem Robina dla dipolowego
zaniku potencjału $\delta\phi\propto r^{-2}$:

```{math}
:label: eq-open-airbox-k0-robin
\frac{\partial\,\delta\phi}{\partial n}+\beta\,\delta\phi=0
\quad\text{na }\partial D,
\qquad
\beta=\frac{c_\beta}{R_\ast},
\qquad
R_\ast=\tfrac12\max_{a\in\{x,y,z\}}\bigl(x_a^{\max}-x_a^{\min}\bigr).
```

Przy braku osi periodycznych $R_\ast$ jest połową największego wymiaru
pudełka, a domyślne $c_\beta=2$ odpowiada zanikowi dipolowemu. Blok $P$ jest
wtedy symetryczny i dodatnio określony (człon Robina usuwa stałe jądro), więc
nie ma cechowania: `gauge_policy=none`, `gauge_reason=coercive_outer_boundary`
i brak wiersza $\eta$ w {eq}`eq-poisson-airbox-modal-block`.

### Klasy równoważności węzłów

W trybie periodycznym klasy skalarne i magnetyczne są ilorazem przez pary
węzłów certyfikowane w `periodic_mesh_certificate.v6`. W trybie otwartym
zbiór par jest pusty, więc odwzorowanie jest tożsamością:

```{math}
:label: eq-open-airbox-k0-identity-classes
\kappa_\phi(i)=i,\quad i=0,\dots,N_D-1,
\qquad
\kappa_m(i)=i,\quad i=0,\dots,N_m-1,
```

gdzie węzły magnetyczne tworzą prefiks numeracji siatki. Ładunek
natywny niesie tożsamościowy wariant certyfikatu `periodic_mesh_certificate.v6`
z pustym zbiorem relacji periodycznych. Importer natywny sprawdza wtedy: brak par
periodycznych w siatce, brak ścian `PERIODIC_SEAM`, istnienie ściany
`EXTERIOR` z markerem $\Gamma_{\mathrm{open}}$, tożsamościowe klasy
{eq}`eq-open-airbox-k0-identity-classes` i zerowe liczniki par. Każde inne
odstępstwo kończy się błędem walidacji bez fallbacku.

### Wyrocznia analityczna: kula Kittla

Dla jednorodnie namagnesowanej kuli w polu $H_b$ współczynniki
odmagnesowania są równe, $N_x=N_y=N_z=\tfrac13$, więc dynamiczny i statyczny
demag znoszą się w modzie jednorodnym:

```{math}
:label: eq-open-airbox-k0-sphere-kittel
f_{\mathrm{sph}}=\frac{\gamma_0H_b}{2\pi}
=\frac{|\gamma|\,\mu_0H_b}{2\pi}.
```

Operator bez dynamicznego sprzężenia $\delta\phi$ (statyczny demag w
$\mathbf H_{\mathrm{eff},0}$) dałby
$f=\gamma_0(H_b-M_s/3)/(2\pi)$, więc test odróżnia pełne sprzężenie od
przybliżenia statycznego o $\gamma_0M_s/(6\pi)$. Błąd fasetowania kuli i
obcięcia Robina maleje z gęstością siatki i rozmiarem pudełka; tolerancja
testu jest więc względna i jawna w skrypcie, a nie dowodem zbieżności.

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $\partial D$ | cały brzeg zewnętrzny pudełka powietrza | $\mathrm{m^2}$ |
| $n$ | normalna zewnętrzna do $\partial D$ | $1$ |
| $c_\beta$ | bezwymiarowy współczynnik Robina (`robin_beta_factor`, domyślnie 2) | $1$ |
| $R_\ast$ | promień odniesienia Robina | $\mathrm{m}$ |
| $x_a^{\min}$, $x_a^{\max}$ | skrajne współrzędne węzłów siatki wzdłuż osi $a$ | $\mathrm{m}$ |
| $\kappa_\phi$, $\kappa_m$ | odwzorowania węzłów na klasy skalarne i magnetyczne | $1$ |
| $N_D$, $N_m$ | liczba węzłów dziedziny i węzłów magnetycznych | $1$ |
| $N_x$, $N_y$, $N_z$ | współczynniki odmagnesowania | $1$ |
| $f_{\mathrm{sph}}$ | częstotliwość modu jednorodnego kuli | $\mathrm{Hz}$ |
| $\gamma$ | współczynnik żyromagnetyczny | $\mathrm{rad\,s^{-1}\,T^{-1}}$ |

### Python API, `ProblemIR` i planowanie

Żądanie jest jawne: `study.stages.add_eigenmodes(..., bc="free",
magnetostatic_bc="open_airbox_k0", operator="full_2x2",
damping_policy="ignore", k_vector=(0, 0, 0))` z
`study.demag(realization="poisson_robin")`, `study.mode("strict")` i
precyzją `double`. Domyślne `magnetostatic_bc="open"` nie zmienia znaczenia
ani trasy. Walidacja Pythona i IR odrzuca `open_airbox_k0` z
`spin_wave_bc` innym niż `free`, z niezerowym `k`, z tłumieniem innym niż
`ignore` oraz z mieszanką periodycznych par w `bc`.

`MagnetostaticBoundaryConditionIR::OpenAirboxK0` serializuje się jako
`open_airbox_k0`. Planner przepisuje ten token do
`FemEigenPlanIR.magnetostatic_bc` (pominięty w serializacji dla `open`, więc
istniejące plany są bajtowo niezmienione) i rozwiązuje wykonanie przez
`resolve_open_airbox_k0_execution` z powodem wyboru
`fem_eigen.open_airbox_k0.*`. Jawne `gpu` wybiera `gpu_modal_device_krylov`
i adapter PETSc/SLEPc CUDA. Brak GPU lub niespełniony kontrakt natywny kończy
jawne żądanie błędem bez fallbacku. `auto` domyślnie wybiera CPU i zapisuje
tę decyzję w provenance.

Runner traktuje plan `open_airbox_k0` jak żądanie shared-domain K0
(`shared_domain_k0_modal_requested`), buduje ładunek z tożsamościowymi
klasami, zerowymi licznikami par i tożsamościowym certyfikatem v6, a
`demag_kind` natywnego problemu i wyniku ma wartość `open_airbox_k0`.

| Solver | Urządzenie | Stan | Uzasadnienie |
| --- | --- | --- | --- |
| FEM | CPU | `source_visible`; runtime headless Docker DEV — patrz dowody | Schur/SLEPc z tożsamościowymi klasami i Robinem na całym $\partial D$ |
| FEM | GPU | `source_visible / unvalidated` | CUDA Schur/Krylov z tożsamościowymi klasami i Robinem na całym $\partial D$ |
| FDM | CPU | nie dotyczy | FDM ma osobnego właściciela demagnetyzacji |
| FDM | GPU | nie dotyczy | FDM ma osobnego właściciela demagnetyzacji |

### Walidacja i ograniczenia

- Test kuli {eq}`eq-open-airbox-k0-sphere-kittel` w
  `examples/fem_eigen_k0_open_airbox_sphere.py` (headless CPU).
- Przypadek buckyballa `examples/buckyball/eigen_k0_open_airbox.py`
  (relaksacja, potem eigen CPU) jest uruchomieniem użytkowym, nie
  kwalifikacją: siatka 64 nm jest grubsza niż długość wymiany.
- Porównanie CPU/GPU obejmuje te same dane materiałowe i siatkę, residua
  pełnego problemu, częstotliwość Kittela, zespolone profile z ważeniem
  masowym i zbieżność przy zmianie siatki oraz rozmiaru airboxa.
- Ścieżki API DEV oraz kwalifikacja zbieżności i pokrycia okna wymagają
  osobnych zapisanych przebiegów.
- Przy ściśle dodatnim $f_{\min}$ pierwsza sonda refinamentu GPU ma
  częstotliwość $f_{\min}-\min(f_{\min}/2,\Delta f/2)$ w Hz. Gdy odjęcie
  zaokrągla się do brzegu, solver wybiera najbliższą reprezentowalną liczbę
  poniżej $f_{\min}$ i wymaga, aby była dodatnia. Ostatnia sonda nadal
  leży powyżej $f_{\max}$. Obie sondy są wykonywane z przesunięciami
  raportowanymi w harmonogramie. Jest to kontrola pokrycia przeszukiwania.
  Pełna liczność dodatnich modów wymaga niezależnego certyfikatu.

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-open-airbox-k0-ir | crates/fullmag-ir/src/execution.rs + MagnetostaticBoundaryConditionIR | Token `open_airbox_k0` w `ProblemIR` |
| source-open-airbox-k0-plan | crates/fullmag-plan/src/fem.rs + open_airbox_k0_execution_requested | Rozwiązanie wykonania CPU i błąd GPU bez fallbacku |
| source-open-airbox-k0-runner | crates/fullmag-runner/src/fem/eigen_policy.rs + shared_domain_k0_modal_requested | Trasa shared-domain K0 dla planu otwartego |
| source-open-airbox-k0-native | backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp + assemble_poisson_airbox_shared_domain_payload | Walidacja tożsamościowych klas i brzegu Robin bez par |
| source-modal-window-refinement-shifts | backends/fem/include/frequency_domain/modal_frequency_window_shift_bounds.hpp + compute_modal_window_refinement_shift_bounds | Regresje CPU i GPU sprawdzają zgodność wykonanych przesunięć z harmonogramem dla dolnego brzegu 1 Hz. |

## Brzeg zewnętrzny filmu periodycznego k=0 (korekta 2026-11-19)

Status: korekta ścieżki shared-domain K0 dla siatek periodycznych w dwóch
osiach. Źródło: patrz tabela niżej. Runtime headless CPU w Docker DEV
(2026-11-19, `examples/fem_eigen_k0_poisson_airbox_production.py` z
`grading="geometric"`): sonda $N_{zz}=1.0000000000000058$, $N_{yy}\approx0$,
$f=6.4324\,\mathrm{GHz}$ wobec Kittla filmu
$\gamma_0\sqrt{H_b(H_b+M_s)}/2\pi=6.438\,\mathrm{GHz}$ (przed korektą
6.010 GHz). Qualification i run przez API DEV: **NOT VERIFIED**.

Dla filmu periodycznego w $x$ i $y$ składowa $\mathbf G=0$ potencjału zależy
tylko od $z$. Na zewnątrz filmu $\partial_z^2\phi_0=0$, a fizyczne
rozwiązanie bez pola przyłożonego ma $H_z=-\partial_z\phi_0=0$. Dokładnym
warunkiem k=0 na ścianach $z=z_{\min},z_{\max}$ jest więc Neumann:

```{math}
:label: eq-k0-film-neumann
\frac{\partial\,\delta\phi}{\partial n}=0\quad\text{na }\Gamma_{\mathrm{open}},
\qquad
\int_D w\,\delta\phi\,\mathrm dV=0 ,
```

z cechowaniem `mean_zero_augmented` (`gauge_reason=pure_neumann_nullspace`),
bo $P$ ma wtedy stałe jądro. Składowe $\mathbf G\neq0$ zanikają jak
$e^{-|\mathbf G|d}$, więc błąd Neumanna dla nich jest wykładniczo mały w
grubości warstwy powietrza $d$.

Dipolowy warunek {eq}`eq-open-airbox-k0-robin` jest na tych ścianach błędny
rzędu jedności. Rozwiązanie 1D dla jednorodnego $M_z$, filmu grubości $t$ i
warstw powietrza $d$ z Robinem daje

```{math}
:label: eq-k0-film-robin-defect
N_{zz}^{\mathrm{Robin}}
=\Bigl(1+\frac{\beta t/2}{1+\beta d}\Bigr)^{-1},
```

czyli $N_{zz}=13/15$ dla $t=10\,\mathrm{nm}$, $d=20\,\mathrm{nm}$ i
$\beta=8\cdot10^{7}\,\mathrm{m^{-1}}$ zamiast $N_{zz}=1$. Sonda
`poisson_airbox_k0_demag_operator_probe` zmierzyła dokładnie
$0.86666666666667$.

Reguła runnera (`shared_domain_modal_outer_boundary`): jeśli plan wybiera
Robina, a siatka ma translacje periodyczne w dokładnie dwóch osiach, operator
modalny K0 używa `pure_neumann` z $\beta=0$. Jawne `dirichlet` lub
`pure_neumann` z planu pozostają bez zmian. Ciała izolowane
(`open_airbox_k0`) i struktury periodyczne w jednej osi zachowują
{eq}`eq-open-airbox-k0-robin`.

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $\mathbf G$ | wektor sieci odwrotnej w płaszczyźnie filmu | $\mathrm{m^{-1}}$ |
| $\phi_0$ | składowa $\mathbf G=0$ potencjału | $\mathrm A$ |
| $t$ | grubość filmu | $\mathrm m$ |
| $d$ | grubość warstwy powietrza po każdej stronie | $\mathrm m$ |
| $w$ | wagi cechowania średniej zerowej | $1$ |
| $N_{zz}^{\mathrm{Robin}}$ | współczynnik odmagnesowania z brzegiem Robina | $1$ |

## Brzeg Neumanna w statycznym demag filmu periodycznego (korekta 2026-11-20)

Status: kod źródłowy natywnego CPU i współdzielonej ścieżki GPU. Runtime w
Docker DEV i qualification: **NOT VERIFIED**.

Producent stanu równowagi dla K0 (relaksacja z demag Poissona w
`docs/physics/0800-fem-static-pbc-demag.md`) stosował dotąd Robina także dla
siatki periodycznej w dwóch osiach. Wtedy statyczne $\mathbf H_{\mathrm d,0}$
filmu ma błąd {eq}`eq-k0-film-robin-defect`, a operator modalny już używa
Neumanna. Ta sama reguła obowiązuje teraz w solwerze statycznym
(`initialize_demag_poisson_boundary_operator`). Gdy plan wybiera
`poisson_robin`, a pary periodyczne siatki dają translacje w dokładnie dwóch
osiach, przyjmujemy $\beta=0$. Dirichlet z planu pozostaje bez zmian, a jedna
oś periodyczna lub brak periodyczności zachowuje Robina.

```{math}
:label: eq-static-film-neumann-gauge
N_{zz}^{\mathrm{Robin}}=\frac{1+\beta d}{1+\beta L},
\qquad
\sum_i b_i=\int_{\Omega_m}M_s\,\mathbf m\cdot\nabla\Bigl(\sum_i N_i\Bigr)\,\mathrm dV=0,
\qquad
\phi_{i_\star}=0 .
```

Pierwsza równość to {eq}`eq-k0-film-robin-defect` zapisane przez połowę
wysokości komórki $L=t/2+d$. Ponieważ $R_\ast=L$, mamy $\beta L=c_\beta$ i
$N_{zz}=1-c_\beta t/\bigl(2(1+c_\beta)L\bigr)$: błąd maleje algebraicznie, a
nie wykładniczo z grubością powietrza. Dla $\beta=0$ dostajemy $N_{zz}=1$ i
zerowe pole w powietrzu.

Bez Robina zredukowany operator $P^{\mathsf T}KP$ ma stałe jądro. Prawa strona
jest zgodna, bo funkcje P1 tworzą rozkład jedności (druga równość). Cechowanie
ustala eliminacja jednego stopnia swobody potencjału $i_\star$ na otwartym
brzegu, którego klasa periodyczna jest jednoelementowa
(`film_neumann_gauge_pin_tdof`). Taki węzeł leży poza szwami, więc eliminacja
usuwa dokładnie stałą. Zredukowany solve CPU zeruje prawą stronę klas
wyeliminowanych, tak jak robi to już ścieżka urządzenia. Dla zgodnego
$\mathbf b$ rozwiązanie z przypięciem równa się rozwiązaniu Neumanna minus
jego wartość w $i_\star$.

Pole $-\nabla\phi$ i energia $\tfrac{\mu_0}{2}\phi^{\mathsf T}\mathbf b$ nie
zależą od cechowania. Człon brzegowy Robina znika przy $\beta=0$. Decyzję
zapisuje linia logu
`[fullmag-fem] static demag 2D-periodic film: pure Neumann outer boundary (Robin beta=0), gauge pin potential DOF <n>`.
Brak jednoelementowego stopnia swobody na otwartym brzegu kończy przebieg
błędem; solwer nie dostaje wtedy układu osobliwego.

Ograniczenia:

- Referencyjny silnik CPU w Rust (`crates/fullmag-engine/src/fem.rs`) nadal
  stosuje Robina dla dwóch osi periodycznych.
- Provenance zapisuje żądane `poisson_robin`; rozstrzygnięte $\beta=0$ widać
  tylko w logu natywnym.

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $L$ | połowa wysokości komórki filmu, $t/2+d$ | $\mathrm m$ |
| $b_i$ | składowa statycznej prawej strony Poissona $\int M_s\mathbf m\cdot\nabla N_i\,\mathrm dV$ | $\mathrm{A\,m}$ |
| $i_\star$ | indeks stopnia swobody potencjału przypiętego do cechowania | $1$ |

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-static-film-neumann-boundary | backends/fem/cpu/mfem/interactions/demag_poisson_boundary.cpp + initialize_demag_poisson_boundary_operator | $\beta=0$ i eliminacja $i_\star$ dla filmu periodycznego w dwóch osiach |
| source-static-film-gauge-pin | backends/fem/cpu/mfem/interactions/demag_poisson_boundary.cpp + film_neumann_gauge_pin_tdof | Wybór jednoelementowej klasy na otwartym brzegu |
| source-static-film-periodic-rhs | backends/fem/cpu/mfem/interactions/demag_poisson_periodic.cpp + solve_demag_periodic_poisson_reduced | Zerowanie prawej strony klas wyeliminowanych w zredukowanym solve CPU |

## Spójne pole statyczne w linearyzacji K0 (korekta 2026-11-19)

Status: runtime headless CPU w Docker DEV (2026-11-19,
`examples/fem_eigen_k0_open_airbox_sphere.py`, siatka 4/25 nm): średnie
przesunięcie $h_\parallel$ $+11.27\,\mathrm{kA/m}$ na 625 węzłach,
$f=2.80352\,\mathrm{GHz}$ wobec {eq}`eq-open-airbox-k0-sphere-kittel`
$2.80250\,\mathrm{GHz}$ (błąd $0.04\,\%$; przed korektą 2.402 GHz),
certyfikowane residuum. Dla filmu periodycznego przesunięcie jest na poziomie
zaokrągleń ($\le10^{-10}\,\mathrm{A/m}$). Qualification i run przez API DEV:
**NOT VERIFIED**.

Część dynamiczna operatora K0 jest P1:
$\mathbf h_d(\mathbf q)=-A_{q\phi}P^{-1}A_{\phi q}\mathbf q$. Człon
przywracający $h_\parallel=\mathbf m_0\cdot\mathbf H_{\mathrm{eff},0}$ w
$A_{qq}$ pochodzi natomiast z producenta równowagi. Statyczny solver relaksacji
używa potencjału P2 dla siatek nieperiodycznych bez piramid
(`potential_order=2`). Hesjan łączy wtedy dwa różne dyskretne funkcjonały
energii. Dla kuli o siatce 4/25 nm zmierzono $N^{\mathrm{P1}}=0.3189$
(sonda dynamiczna) i $N^{\mathrm{P2}}=0.333$ (pole relaksacji). Mod
jednorodny przesuwa się wtedy o

```{math}
:label: eq-k0-static-dynamic-mismatch
f=\frac{\gamma_0}{2\pi}\bigl(H_b+(N_\perp^{\mathrm{P1}}-N_\parallel^{\mathrm{P2}})M_s\bigr)
\approx2.405\,\mathrm{GHz}
```

zamiast 2.8025 GHz. Zmierzono 2.402 GHz.

Korekta: natywny ładunek shared-domain rozwiązuje statyczny problem P1 z tym
samym $P$, tymi samymi klasami skalarnymi i tym samym brzegiem co blok
dynamiczny:

```{math}
:label: eq-k0-consistent-static-demag
P\,\phi_0^{\mathrm{P1}}=\mathbf b,\qquad
b_i=\int_{\Omega_m}M_s\,\mathbf m_{0,h}\cdot\nabla v_i\,\mathrm dV,
\qquad
\mathbf H^{\mathrm{P1}}_{d,0,i}=
-\frac{\int_{\Omega_m}N_i\nabla\phi_0^{\mathrm{P1}}\,\mathrm dV}
{\int_{\Omega_m}N_i\,\mathrm dV}.
```

Następnie podmienia tylko składową równoległą pola efektywnego:

```{math}
:label: eq-k0-consistent-h-parallel
\mathbf H_{\mathrm{eff},0,i}'=\mathbf H_{\mathrm{eff},0,i}
+\mathbf m_{0,i}\,\bigl[\mathbf m_{0,i}\cdot
(\mathbf H^{\mathrm{P1}}_{d,0,i}-\mathbf H^{\mathrm{prod}}_{d,0,i})\bigr].
```

Składowa poprzeczna (kryterium momentu równowagi) i wszystkie digesty
wejściowe pozostają bez zmian. Dla Neumanna $\mathbf b$ jest rzutowane na
średnią zerową przed rozwiązaniem. Dirichlet zeruje $\mathbf b$ na węzłach
istotnych. Dla kuli zastąpienie przywraca symetrię
$N_\perp=N_\parallel$, a więc {eq}`eq-open-airbox-k0-sphere-kittel` z
dokładnością do błędu rozwiązania liniowego. Bezwzględna dokładność $N$
pozostaje dokładnością P1 i maleje z zagęszczeniem siatki powietrza przy
ciele. Moment poprzeczny pola P1 (różnica P1/P2) nie wchodzi do Hesjanu; to
przybliżenie pierwszego rzędu w różnicy dyskretyzacji.

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $\phi_0^{\mathrm{P1}}$ | statyczny potencjał P1 dla $\mathbf m_0$ | $\mathrm A$ |
| $\mathbf b$ | wektor źródła ładunków magnetycznych | $\mathrm{A\,m}$ |
| $v_i$, $N_i$ | funkcje bazowe P1 | $1$ |
| $\mathbf H^{\mathrm{P1}}_{d,0,i}$ | węzłowe statyczne pole demag P1 | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H^{\mathrm{prod}}_{d,0,i}$ | pole demag producenta równowagi | $\mathrm{A\,m^{-1}}$ |
| $N_\perp$, $N_\parallel$ | dynamiczny i statyczny współczynnik odmagnesowania | $1$ |

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-k0-film-neumann-runner | crates/fullmag-runner/src/fem/eigen_shared_domain_geometry.rs + shared_domain_modal_outer_boundary | Wybór Neumanna dla filmu periodycznego w dwóch osiach |
| source-k0-consistent-static-demag | backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp + recompute_shared_domain_static_demag_p1 | Statyczne pole P1 i podmiana $h_\parallel$ przed złożeniem $A_{qq}$ |

## Wymuszona akceptacja niezrelaksowanego stanu (`equilibrium_acceptance="force"`)

Status: źródło; runtime **NOT VERIFIED**. Opcja diagnostyczna, wyłączona
domyślnie. Wynik nie jest certyfikowanym spektrum równowagi.

Linearyzacja {eq}`eq-poisson-airbox-modal-block` zakłada równowagę
$\mathbf m_0\times\mathbf H_{\mathrm{eff},0}=0$. Gdy relaksacja kończy się
limitem kroków, w węzłach zostaje moment resztkowy

```{math}
:label: eq-k0-forced-residual-torque
\tau_{\max}=\max_{i\in\Omega_m}
\bigl|\mathbf m_{0,i}\times\mathbf H_{\mathrm{eff},0,i}\bigr| .
```

Operator K0 bierze z $\mathbf H_{\mathrm{eff},0}$ tylko skalar
$h_\parallel=\mathbf m_0\cdot\mathbf H_{\mathrm{eff},0}$
({eq}`eq-k0-consistent-h-parallel`). Składowa poprzeczna, czyli człon
napędzający dryf stanu, zostaje pominięta. Mody są wtedy drganiami wokół
chwilowego $\mathbf m_0$ w polu $h_\parallel$. Błąd częstotliwości jest
rzędu $\gamma_0\tau_{\max}/2\pi$ w obszarach z dużym momentem. Mogą też
pojawić się mody o ujemnej lub zespolonej częstotliwości, gdy stan jest
bliski punktu siodłowego.

Kontrakt: `study.stages.add_eigenmodes(..., equilibrium_source="relax",
equilibrium_acceptance="force")`. Orkiestrator buduje handoff z niezbieżnej
relaksacji tylko wtedy, gdy bezpośrednio następny etap eigen o to prosi.
Certyfikat akceptacji ma `criterion="torque"`, `metric_value`$=\tau_{\max}$
z {eq}`eq-k0-forced-residual-torque`, `threshold`$=\tau_{\max}(1+10^{-6})$,
prawdziwe `converged=false` i `stop_reason` relaksacji oraz `forced=true`.
Flaga `forced` jest serializowana tylko gdy prawdziwa, więc certyfikaty
zbieżnych relaksacji i ich digesty są bajtowo niezmienione. Walidacja
wiązania handoffu przelicza $\tau_{\max}$ z certyfikowanych pól i porównuje
cały certyfikat. Wymuszony stan nie publikuje „accepted equilibrium” dla
anten. Ścieżka `equilibrium_source="artifact"` nadal przyjmuje tylko
certyfikaty zbieżne.

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $\tau_{\max}$ | maksymalny moment resztkowy w węzłach magnetycznych | $\mathrm{A\,m^{-1}}$ |
| $\Omega_m$ | węzły magnetyczne | $1$ |

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-k0-forced-acceptance | crates/fullmag-runner/src/fem/eigen_equilibrium_contract.rs + forced_equilibrium_criterion | Wymuszony certyfikat momentu z prawdziwym stanem zbieżności |
| source-k0-forced-acceptance-cli | crates/fullmag-cli/src/orchestrator.rs + forced_relax_acceptance_requests | Handoff niezbieżnej relaksacji tylko dla żądającego etapu eigen |

(finite-layer-p1-p2-equilibrium-and-operator)=
## Skończona warstwa otwarta: rozdzielone przestrzenie $V_m$ (P1) i $V_\phi$ (P2) oraz kontrola stacjonarności

Status: źródło C++/Rust zaktualizowane; testy regresji nodalnego $M_s$ i pryzmatu P2 są przygotowane, ale niekompilowane. Wykonanie w Docker DEV, testy C++/Rust i kwalifikacja GPU/zbieżności **NOT VERIFIED** do czasu uruchomienia buildu w kontenerze. Korekta nodalnego $M_s$ obejmuje producent statycznego pola, modalne składanie CPU oraz dwie ścieżki składania CUDA; ten opis źródeł nie zastępuje walidacji runtime.

### Problem fizyczny i niespójność P1/P2

W skończonej warstwie bez periodyczności (`open_airbox_k0`) relaksacja FEM (`demag_poisson_lifecycle.cpp`) wyznacza statyczny potencjał rozproszony w przestrzeni kwadratowej $V_\phi = \mathrm H^1_2(D)$ (na siatkach bez piramid), zachowując węzłowe namagnesowanie $V_m = \mathrm H^1_1(\Omega_m)$. Złożenie operatora modalnego w przestrzeni P1 dla potencjału wprowadza rozbieżność pola statycznego i dynamicznego demagu oraz niespójny moment poprzeczny $\max_{i\in\Omega_m}\|\mathbf m_{0,i}\times\mathbf H_{\mathrm{eff},0,i}^{\mathrm{modal}}\|_2$.

Rozdzielenie przestrzeni na poziomie operatora zachowuje ten sam układ blokowy bez podnoszenia magnetyzacji do P2:

```{math}
:label: eq-open-airbox-p1-p2-coupling
\int_D \nabla v \cdot \nabla \delta\phi\,\mathrm dV
+ \int_{\partial D} \beta v\,\delta\phi\,\mathrm dS
= \int_{\Omega_m} M_s\,(T_h q)\cdot\nabla v\,\mathrm dV,
\qquad
v,\delta\phi \in V_\phi = \mathrm H^1_{p_\phi}(D),
\qquad
q \in \mathbb C^{2N_m},\quad p_\phi\in\{1,2\}.
```

Blok sprzężenia $C_{\phi q}\in\mathbb R^{N_\phi\times 2N_m}$ jest prostokątny ($N_\phi = \dim V_\phi \ge N_D$), a bloki układu zachowują ścisłą wzajemność energetyczną:

```{math}
:label: eq-open-airbox-p1-p2-blocks
A_{\phi q} = -C_{\phi q},
\qquad
A_{q\phi} = \mu_0 C_{\phi q}^{\mathsf T} = -\mu_0 A_{\phi q}^{\mathsf T},
\qquad
L = A_{qq} - A_{q\phi} P^{-1} A_{\phi q} = A_{qq} + \mu_0 C_{\phi q}^{\mathsf T} P^{-1} C_{\phi q}.
```

### Nodalny $M_s$: ta sama interpolacja w źródle modalnym i polu statycznym

Dla nodalnego pola P1 $M_{s,h}=\sum_j N_j M_{s,j}$ dynamiczny blok źródłowy używa wartości kwadraturowej $M_{s,h}(x_q)$, a pole statyczne jest rzutowane na tę samą magnetyczną przestrzeń P1 w masie skupionej. Przy węźle magnetycznym $i$ stosuje się

```{math}
:label: eq-open-airbox-nodal-ms-static-recovery
\mathbf H_{d,0,i}^{\mathrm{lump}} =
-\frac{\displaystyle\int_{\Omega_m} N_i M_{s,h}\,\nabla\phi_0^{V_\phi}\,\mathrm dV}
{\displaystyle M_{s,i}\int_{\Omega_m}N_i\,\mathrm dV}.
```

Różne współczynniki w liczniku i mianowniku wynikają z pochodnej dyskretnej energii względem węzłowego momentu przy lumped dual mass. Licznik musi zachować interpolację materiału w punktach kwadratury; mianownik jest węzłowym metrycznym momentem $M_{s,i}\int N_i$. Ten sam podział występuje w modalnym $A_{\phi q}$ (interpolowane $M_{s,h}$) i skupionej masie gyrotropowej $B_{qq}$ (węzłowe $M_{s,i}\int N_i$). Mieszanie obu wielkości albo skrócenie nodalnego $M_s$ z licznika i mianownika nie jest równoważne operatorowi LLG. Jednorodne $M_s$ oraz elementowe DG0 zachowują swoje oddzielne realizacje. Zmiana nodalnego $M_s$ po przygotowaniu operatora jest wykrywana przez klucz zależności Poissona i wymaga ponownego przygotowania przed zastosowaniem operatora.

Zakres tej poprawki obejmuje nodalne $M_s$ z masą skupioną, w tym przygotowanie operatorów przez CUDA CSR i CUDA row maps. DG0 przy `use_consistent_mass` pozostaje odrębnym, dotychczasowym modelem: nie jest zamieniany na nodalne pole zastępcze, a zgodność jego odzyskiwania statycznego z pochodną energii dla spójnej masy nie jest tu wykazana.

### Eksport pola P2 na całej dopuszczonej topologii

Fizyczne pole modalne P2 powstaje z pełnej natywnej przestrzeni MFEM $H^1(P2)$ przez elementową średnią objętościową $-\nabla\phi_h$. Ewaluator przestrzeni zachowuje wszystkie węzłowe, krawędziowe oraz dostępne stopnie swobody ścian prostokątnych i wnętrza komórki; dotyczy to pryzmatów i heksaedrów obok tetraedrów. Ręczne odtwarzanie tylko sześciu krawędzi tetraedru nie reprezentuje ogólnego P2. `demag_element_full.bin` ma asocjację `source_mesh_elements` i zapisuje po trzy zespolone składowe na komórkę.

```{math}
:label: eq-open-airbox-p2-element-field-export
\overline{\mathbf H}_{d,K}^{P2} = -\frac{1}{|K|}\int_K \nabla\phi_h^{H^1(P2)}\,\mathrm dV.
```

`potential_full.bin` pozostaje śladem wartości potencjału na wierzchołkach: dla P2 ma projekcję `h1_p2_vertex_nodal_trace`, nie zawiera wszystkich współczynników ani nie pozwala odtworzyć wkładu DOF ściennych. Pełne współczynniki modalne są przechowywane w payloadzie `eigen/modes/mode_NNNN.json` w polach `phi_real` i `phi_imag`, w jawnej kolejności natywnych true DOF MFEM H1(P2). Manifest fizycznego pola wskazuje tę bazę i referencję. Przy odczycie z innego profilu storage konsument musi użyć pełnego wektora H1(P2) albo zachowanego `demag_element_full.bin`; nie może rekonstruować pola P2 z samego wierzchołkowego śladu P1.

### Spójne pole statyczne, bramka stacjonarności i test różnicy centralnej

Statyczny demag równowagi odtwarza się w tej samej przestrzeni $V_\phi$ i z tym samym warunkiem brzegowym $\partial D$ co blok dynamiczny $P$, rzutując $-\nabla\phi_0^{V_\phi}$ na węzły $V_m$ tą samą masą skupioną co relaksacja. Dla każdego węzła magnetycznego mierzy się pełny moment poprzeczny

```{math}
:label: eq-open-airbox-stationary-torque-gate
\tau_{\max}^{V_\phi}
= \max_{i\in\Omega_m}
\left\lVert \mathbf m_{0,i} \times \bigl(\mathbf H_{\mathrm{eff},0,i}
+ \mathbf H_{d,0,i}^{V_\phi} - \mathbf H_{d,0,i}^{\mathrm{prod}}\bigr)\right\rVert_2
\le \tau_{\mathrm{cert}},
```

rejestrując wartość maksymalną i indeks węzła. Przy nie-wymuszonym certyfikacie typu `torque` flaga `FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_ENFORCE_STATIC_DEMAG_P1_TORQUE` przerywa złożenie fail-closed, gdy $\tau_{\max}^{V_\phi} > \tau_{\mathrm{cert}}$.

Zgodność dyskretnego Hesjanu Schura $L$ na rozmaitości sfery jednostkowej $S^2$ weryfikuje różnica centralna po lokalnej retrakcji węzłowej $\mathcal R(q) = \operatorname{normalize}(\mathbf m_0 + T_h q)$ dla rzeczywistych perturbacji $v$, uwzględniająca człon krzywiznowy retrakcji (Weingartena) $-\langle \mathbf m_0, \nabla_{\mathbf m} E_h(\mathbf m_0)\rangle v$:

```{math}
:label: eq-open-airbox-central-diff-hessian
\frac{T_h^{\mathsf T}\!\left[\nabla_{\mathbf m}E_h(\mathcal R(+\epsilon v)) - \nabla_{\mathbf m}E_h(\mathcal R(-\epsilon v))\right]}{2\epsilon}
- \bigl(\mathbf m_0 \cdot \nabla_{\mathbf m} E_h(\mathbf m_0)\bigr) v
= L v + \mathcal O(\epsilon^2),
```

oraz pełna węzłowa weryfikacja wektorowa Jakobianu LLG w trybie `FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG`, w którym złożony operator $B_E^{-1} K v$ odpowiada różnicy centralnej prawej strony dyskretnego równania LLG z dokładnością $\mathcal O(\epsilon^2)$ (złożenie zeemana, wymiany, anizotropii, demagnetyzacji P2, członu żyroskopowego i tłumienia Gilberta $\alpha$).

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $V_m$, $V_\phi$ | Przestrzeń węzłowa P1 namagnesowania oraz przestrzeń potencjału P1/P2 | $1$ |
| $p_\phi$ | Rząd przestrzeni potencjału (`potential_order` $\in\{1,2\}$) | $1$ |
| $N_\phi$ | Liczba stopni swobody przestrzeni potencjału $V_\phi$ | $1$ |
| $C_{\phi q}$ | Prostokątna macierz sprzężenia magnetostatycznego P1/P2 | $\mathrm{A\,m}$ |
| $\tau_{\max}^{V_\phi}$, $\tau_{\mathrm{cert}}$ | Maksymalny moment poprzeczny w operatorze modalnym i próg certyfikatu | $\mathrm{A\,m^{-1}}$ |
| $\mathcal R(q)$ | Lokalna retrakcja na sferę jednostkową $|\mathbf m|=1$ | $1$ |
| $\epsilon$ | Krok bezwymiarowy różnicy centralnej | $1$ |

| Solver | Urządzenie | Stan | Uzasadnienie |
| --- | --- | --- | --- |
| FEM | CPU | `source_visible / unvalidated` | Rozdzielone $V_m$ (P1) / $V_\phi$ (P2) w `poisson_airbox_shared_domain.cpp` oraz Schur `poisson_airbox_schur_matshell.cpp`; brak uruchomionego buildu Docker DEV w bieżącej sesji |
| FEM | GPU | `source_visible / unvalidated` | Układ powiększony `modal_petsc_slepc.cpp` konsumuje niezależne `phi_dof_count`; brak dowodu wykonania CUDA |
| FDM | CPU | nie dotyczy | Odrębna dyskretyzacja FDM bez przestrzeni FEM $V_\phi$ |
| FDM | GPU | nie dotyczy | Odrębna dyskretyzacja FDM bez przestrzeni FEM $V_\phi$ |

| Source ID | Path + symbol | Odpowiedzialność i dowód |
| --- | --- | --- |
| source-finite-layer-p1-p2-payload | backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp + assemble_poisson_airbox_shared_domain_payload | Rozdzielone przestrzenie $V_m$ (P1) i $V_\phi$ (P1/P2), prostokątne $A_{\phi q}$, ścisła transpozycja $A_{q\phi}=-\mu_0 A_{\phi q}^{\mathsf T}$ i bramka stacjonarności |
| source-finite-layer-p1-p2-static | backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp + recompute_shared_domain_static_demag_p1 | Odtwarzanie statycznego pola demagnetyzującego w przestrzeni $V_\phi$ (P1/P2) z rzutem masowym na $V_m$ |
| source-finite-layer-p1-p2-runner | crates/fullmag-runner/src/fem/eigen_shared_domain.rs + build_native_shared_domain_modal_problem | Wybór `potential_order` zgodny z relaksacją oraz egzekwowanie bramki stacjonarności |
| source-finite-layer-p1-p2-flags | crates/fullmag-fem-sys/src/lib.rs + FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2 | Append-only flagi wyboru rzędu potencjału P2/P1 w ABI rozszerzenia interakcji |
