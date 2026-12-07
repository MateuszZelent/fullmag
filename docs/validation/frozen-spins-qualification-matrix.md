# Macierz kwalifikacji `frozen_spins.v1`

- Status: `QUALIFIED` (60/60 obowiązkowych `FS-P*` test case IDs zaliczonych na clean tree `65a4b2376abbe6bf91551e805dbda22c45faab7f`)
- Ostatnia aktualizacja: 2026-12-06
- Kontrakt: `docs/physics/0996-frozen-spins-constraint.md`
- Normatywny zakres: `docs/validation/frozen-spins-v1-scope.yaml`
- Clean source baseline: commit `65a4b2376abbe6bf91551e805dbda22c45faab7f`, tree `3caf92e4440b60fadfc5c4970cd943f35ec5d062`, `source_snapshot_id = sha256:4b53e7c82d725e33b226d9f8be0aaaacd252750caf4d33f5b8c0691e5cfc2473`, `canonical_source_snapshot_sha256 = 0e85501d1e9970633f43fc63c891743841a0d3eeb04d19044e1b2e5aa01c9c21`
- Zasada: obecność źródła, wykonanie i kwalifikacja produkcyjna są odrębnymi osiami

## Statusy

| Oś | Dozwolone wartości | Znaczenie |
|---|---|---|
| `scope_status` | `REQUIRED`, `OUT_OF_SCOPE` | Decyzja produktowa z normatywnego scope ledgeru |
| `implementation_status` | `NOT_IMPLEMENTED`, `SOURCE_CONFIRMED`, `RUNTIME_CONFIRMED` | Stan kodu i wykonania; nie jest kwalifikacją release |
| `qualification_status` | `UNQUALIFIED`, `BLOCKED`, `QUALIFIED` | `QUALIFIED` wymaga ważnego immutable receiptu |
| `gate_result` | `PASS`, `FAIL`, `SKIP`, `NOT_RUN` | Wynik dokładnie nazwanej bramki |

Stan implementacji oraz pełnej kwalifikacji P15/P16 jest potwierdzony
kryptograficznie na czystym drzewie `65a4b2376abbe6bf91551e805dbda22c45faab7f`
(`git_dirty=false`, 11 niezmiennych receiptów `fullmag.frozen_spins_qualification.v1`,
ledger `fcaf51b6a99a9275b4961cd4f3e27bba48934b94fa4c2cc11ce4033e3dcf4880`, bramka
`python3 scripts/verify_frozen_spins_qualification.py` → `PASS: 60/60 required test cases covered`,
`33/33` unit testów kwalifikacyjnych Python). Polityka progów
`frozen_spins_performance_thresholds.v1.json` pozostała niezmieniona
(`provisional_engineering_gate`) i została spełniona bez modyfikacji na `48` wątkach
Rayon (`0` alokacji / `0 B` w steady-state przy `1 000 000` komórek).

## Główna macierz lane

Poniższe statusy pochodzą z ujednoliconego czystego przebiegu P15/P16 na
commitcie `65a4b2376abbe6bf91551e805dbda22c45faab7f` (`NVIDIA GeForce RTX 4080 SUPER`,
driver `617.42`, `UUID GPU-fcb9fbf1-8284-37c7-af5b-76bcbf2d2937`; CPU
`AMD Ryzen Threadripper 3960X 24-Core Processor`; obraz
`sha256:9b85d1b6cb037b50f2f0c8ebf206cc04773b3c65f4ed3218f5506a8cc3b015f2`).

| Lane | `scope_status` | `implementation_status` | `qualification_status` | `gate_result` | Stan dowodu (clean tree `65a4b2376a`) |
|---|---|---|---|---|---|
| FDM CPU/reference FP64 single-grid | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipt `FS-EV-P7-FDM-CPU-SCIENTIFIC` (`49a4b36298f4265b...`, 13 IDs) + `FS-EV-P15-PERFORMANCE-MILLION-SITES` (`520808793875c8e2...`, 2 IDs): invariant/mobility/influence, two-spin oracle, free-only telemetry/stopping, no-mask parity, fixed-seed thermal reproducibility, monotoniczne minimizery, all-frozen relaxation, ABM3 checkpoint/resume; 1 000 000 komórek na 48 wątkach Rayon `85.084 ms` vs `51.699 ms` (`1.646×` median / `1.620×` p95 ≤ `3.0×`), `0` alokacji / `0 B` w steady-state. |
| FDM CPU/reference FP64 multilayer + ABM3 | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipt `FS-EV-P8-FDM-MULTILAYER` (`ec8844eb851d00de...`, 2 IDs): 29 testów runnera + 1 test planera (`30/30 PASS`), invariant, wpływ frozen→free, Heun/RK4/RK23, all-frozen/no-mask parity, stanowy ABM3 checkpoint/resume i offsety. CUDA device-resident multilayer v2 pozostaje jawnie `OUT_OF_SCOPE` / `FAIL_CLOSED_UNQUALIFIED`. |
| FDM CUDA FP64 single-grid | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipt `FS-EV-P9-P10-FDM-CUDA` (`94e24f0f799cb37d...`, 5 IDs) na `NVIDIA GeForce RTX 4080 SUPER` (`sm_89`): Heun/RK4/RK23/DP45/ABM3, zero-ULP exact restore, checkpoint/resume, accepted-step interactive CUDA hot-rebuild, CPU↔CUDA parity, zero fallbacku i zero hot-loop H2D/D2H transferów. |
| FDM CUDA FP32 | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Ten sam czysty receipt `FS-EV-P9-P10-FDM-CUDA` (`94e24f0f799cb37d...`) potwierdza pełną macierz FP32 na RTX 4080 SUPER, zero-ULP restore i brak cichego fallbacku. |
| FEM CPU/MFEM FP64 explicit/minimizer/TPI | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipt `FS-EV-P11-FEM-CPU` (`0cbafbf1eafa260e...`, 3 IDs): explicit RK, PG-BB, NCG i TPI na prawdziwej siatce MFEM wraz z bitwise restore, free-node mobility oraz kontynuacją `CaptureCurrentAtActivation`. |
| FEM GPU MFEM/hypre/libCEED/CUDA FP64 | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipt `FS-EV-P12-FEM-GPU` (`04ba701f5bbd8b0a...`, 2 IDs) na `NVIDIA GeForce RTX 4080 SUPER` (`MFEM 4.10` / `Hypre 3.1.0` / `CUDA 12.6`): device-resident Heun/PG-BB/NCG, interactive hot-rebuild PASS, brak fallbacku, `0` hot-loop transferów; GPU TPI jawnie fail-closed (`frozen_spins_fem_gpu_tpi_unqualified`). |
| API v2 + standard quantity FDM/FEM | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipt `FS-EV-P13-API-V2-QUANTITIES` (`d6400eca692bd25a...`, 4 IDs): `37/37` testów `frozen_spins` API v2 + test regresyjny stabilności `source_state_revision` przy odświeżaniu display (`idle_display_refresh_preserves_magnetization_source_state_revision`); katalog/metadata/payload, `ExplicitLocalToGlobal`, airbox, bezbłędne sesje lokalne CLI (`/data/observation-frames` → puste `200 OK`). |
| Control Room + browser/WebGL FDM CPU | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipt `FS-EV-P14-P15-BROWSER-WEBGL` (`83879871206a1fde...`, 3 IDs): live Chromium WebGL `frozen-spins-browser-bd28894a-64a4-4ef1-b03c-0b9be010c742` (`384/0`, `epoch=1`, `resolved_constraint_set_revision=1`, `source_state_revision=1`, `rendered_ack_revision=2`, `fdm-cuboid-instance-colors`, WebGL `780×412`, `context_lost=false`, **0 błędów konsoli**), agregat `frozen-spins-preview-solver-parity-1cc41f6ed34f...` (`11/11` kontraktów `PASS`). |
| Control Room + browser/WebGL FEM serial P1 | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Ten sam czysty receipt `FS-EV-P14-P15-BROWSER-WEBGL` (`83879871206a1fde...`): live Chromium WebGL `frozen-spins-browser-89c55b9a-27cc-47b0-82c9-01400462a207` (`124/0`, `epoch=1`, `resolved_constraint_set_revision=1`, `source_state_revision=1`, `fem-surface-vertex-colors`, WebGL `780×412`, `context_lost=false`, **0 błędów konsoli**); `fullmag.fem-local-node-render.v1` pozostaje fail-closed poza serial P1. |

### Zestawienie 11 kryptograficznych receiptów P16 (`65a4b2376abbe6bf91551e805dbda22c45faab7f`, `60/60` IDs)

| Evidence ID | Pokryte `FS-P*` IDs | `receipt_sha256` | Środowisko wykonania | Wynik |
|---|---:|---|---|---|
| `FS-EV-P4-AUTHORING-PLANNER` | 19 | `980edb3d8abcbf8b5a69da9a3beb8f5cf625513e8cff1a01b908220611be6afa` | Threadripper 3960X (container `fem-gpu`) | `PASS` |
| `FS-EV-P5-P6-LIFECYCLE-RESUME` | 6 | `821c9a16acb6140338f253aaa741527722b3f493a2245d758223f4032b60b0a1` | Threadripper 3960X (container `fem-gpu`) | `PASS` |
| `FS-EV-P7-FDM-CPU-SCIENTIFIC` | 13 | `49a4b36298f4265bd1947717ff8c6b7a383497fa94b148093590c43be70e72d7` | Threadripper 3960X (container `fem-gpu`) | `PASS` |
| `FS-EV-P8-FDM-MULTILAYER` | 2 | `ec8844eb851d00de143dade922ff4d36b5511ececb667e493a8ccd83e01f5744` | Threadripper 3960X (container `fem-gpu`) | `PASS` |
| `FS-EV-P9-P10-FDM-CUDA` | 5 | `94e24f0f799cb37d2da52f385e88cb8016970b1d68088611451ef8364997202e` | NVIDIA GeForce RTX 4080 SUPER (`sm_89`) | `PASS` |
| `FS-EV-P11-FEM-CPU` | 3 | `0cbafbf1eafa260ef162a7c7f66ee2ee52433372c6684f6955e170e028217f1e` | Threadripper 3960X (container `fem-gpu`) | `PASS` |
| `FS-EV-P12-FEM-GPU` | 2 | `04ba701f5bbd8b0a63368d08ef7ecec0b794f59e4dd9cccbafb18d851039ec8a` | NVIDIA GeForce RTX 4080 SUPER (`sm_89`) | `PASS` |
| `FS-EV-P13-API-V2-QUANTITIES` | 4 | `d6400eca692bd25a8aef81bf19237ff50d2b6e140be969eb030e252be5e6af94` | Threadripper 3960X (container `fem-gpu`) | `PASS` |
| `FS-EV-P14-P15-BROWSER-WEBGL` | 3 | `83879871206a1fde3386cef8951c63c9ceec208a63f001bae447172e51fff329` | Chromium WebGL + API v2 + static Control Room | `PASS` |
| `FS-EV-P15-CROSS-DISCRETIZATION` | 1 | `23e3ac84a678d5f25c8bf10eff936b91662f93446a3b6623762fbfb3ab2fa654` | Threadripper 3960X (6/6 FDM↔FEM) | `PASS` |
| `FS-EV-P15-PERFORMANCE-MILLION-SITES` | 2 | `520808793875c8e283bb054098982a2c63d671717913adddab5c2012f2bcccc5` | Threadripper 3960X (48t Rayon, 0 B steady-state) | `PASS` |

Aktualizacja 2026-12-06 — zamknięcie P15 + P16 (`65a4b2376abbe6bf91551e805dbda22c45faab7f`, **`QUALIFIED`, `60/60` IDs**):
- Wyeliminowano alokację kolejki Rayon (`1520 B`) w steady-state przy `RAYON_NUM_THREADS=48` (`6d50d0df7e`) bez zmiany żadnego progu w `frozen_spins_performance_thresholds.v1.json`: dla `4 096` komórek `partial_mask` `0.301 ms` vs `no_mask` `0.361 ms` (`0.834×`), dla `1 000 000` komórek `85.084 ms` vs `51.699 ms` (`1.646×` median / `1.620×` p95 ≤ `3.0×`), **`0` alokacji / `0 B`** we wszystkich 5 powtórzeniach steady-state oraz `9` alokacji (`26.0 B/site` ≤ `64 B/site`) przy aktywacji.
- Domknięto pełne live-browser WebGL E2E dla obu torów (`fdm_cpu_reference` i `fem_cpu_native`, `0` błędów konsoli, `65a4b2376a`): ustabilizowano `source_state_revision` dla odświeżeń display i przejść `LegacyLiveMagnetization → Preview`, zsynchronizowano `preview_field.source_revision` w lokalnym hostcie CLI, usunięto zbędny HTTP 500 w `/data/observation-frames` bez durable store, wyeliminowano nieuprawnione HTTP 409 `commit` dla skryptów dyskowych (`scriptRevision === 0`) oraz dodano obsługę lokalnego `runtime-initialized` w `livePreparationMaterialization.ts` dla `fullmag -i --backend fem`.
- Wszystkie 11 kryptograficznych receiptów `fullmag.frozen_spins_qualification.v1` zostało wygenerowanych ze wspólnego czystego drzewa `65a4b2376abbe6bf91551e805dbda22c45faab7f` (`source_snapshot_id = sha256:4b53e7c82d725e33b226d9f8be0aaaacd252750caf4d33f5b8c0691e5cfc2473`) i zweryfikowanych przez fail-closed `python3 scripts/verify_frozen_spins_qualification.py` (`PASS: 60/60`) oraz `33/33` unit testów Python. Uwaga: plik progów `frozen_spins_performance_thresholds.v1.json` zachowuje pole `provisional_engineering_gate` bez zmian; wszystkie jego wymagania numeryczne i alokacyjne są spełnione.

Aktualizacja 2026-08-31: po propagacji `source_state_revision` przez IR/API/CLI/planner ponowne pełne E2E zakończyły się `PASS`: FEM `frozen-spins-browser-77ee3ce1-9b78-4616-9afd-c35678936f07` oraz FDM `frozen-spins-browser-2a185f77-03c7-4116-ab14-0728fceae6e7`. Fail-closed agregat `preview-solver-parity/frozen-spins-preview-solver-parity-v1.json` potwierdza dla obu lane dokładny schema, solver-owned certificate, dodatnie i zgodne source-state revisions, mask/reference/topology identity i counts, standardowy scalar carrier, właściwy render path, `rendered` ACK oraz zdrowy WebGL 703×478. Zalicza `FS-P15-PREVIEW-SOLVER-PARITY`, ale pozostaje `UNQUALIFIED` bez clean-tree source identity.

Aktualizacja 2026-08-31 — managed FDM CUDA: przebieg `4193247f-4b90-46fc-9ee9-33660acc572c` zakończył wszystkie bramy receptury jako `PASS` (`gate_result=PASS`, `implementation_status=RUNTIME_CONFIRMED`). Receipt zawiera GPU identity (NVIDIA GeForce RTX 4080 SUPER, compute capability 8.9), FP64/FP32, pięć integratorów, checkpoint, hot-rebuild, CPU↔CUDA parity (`max_abs_component_diff=1.1102230246251565e-16`, `max_normalized_error=2.220446049250313e-11`) oraz `source_snapshot_dirty=false`. `qualification_status` pozostaje `UNQUALIFIED`, ponieważ receipt pochodzi z izolowanego snapshotu i nie zamyka globalnej macierzy P15/P16.

Aktualizacja 2026-12-05 — Track C2 clean-tree RTX 4080 SUPER re-weryfikacja (`2e2c150e8` / `67bbb7cba`, single-OpenMP `libgomp.so.1` 3/3 PASS): na czystym drzewie po zmergowaniu v2.2 (`G12`/`G13`, PR #661–#662) i Issue #584 (PR #660) ponownie zaliczono wszystkie natywne pakiety `frozen_spins.v1` — walidację scope (`28` required, `1` out-of-scope) i authoringu, `fdm-cpu` scientific (`14/14 PASS`, `fdm-cpu-scientific-v1.json`), `fdm-multilayer` + stanowy ABM3 (`30/30 PASS`, `fdm-multilayer-v1.json`), `cross-discretization` runtime (`6/6` planów FDM↔FEM `PASS`, `cross-discretization-runtime-evidence-v1.json`), `fdm-cuda` single-grid (ABI, capability, 3/3 boundary rejections, CPU↔CUDA parity `max_abs_component_diff=1.1102230246251565e-16`, `max_normalized_error=2.2204460492503128e-11`, interactive CUDA hot-rebuild `PASS`) oraz `fem-gpu` capability i interactive FEM GPU hot-rebuild (`PASS`). `qualification_status` pozostaje uczciwie `UNQUALIFIED` do czasu domknięcia ujednoliconego czystego receiptu P15/P16 obejmującego również live browser WebGL (`FS-P15-BROWSER-QUANTITY`, `FS-P15-PREVIEW-SOLVER-PARITY`) i wydajnościowy benchmark `FS-P15-MILLION-SITES`.

Aktualizacja 2026-12-06 — Wave 2 clean-tree RTX 4080 SUPER (`1b6503b28abd`, `source_snapshot_id = sha256:93160056635ed8df...`, wspólny czysty `source-baseline.json`):
- Naprawiono regresję wydajnościową ścieżki AoS w `fullmag-engine` (chunkowanie równoległe Rayon `AOS_PAR_CHUNK = 4096` w `fields.rs`, `exchange.rs`, `zeeman.rs`, `anisotropy.rs`, `integrators.rs` i `vector.rs`), redukując czas `4 096` komórek `partial_mask` z `133,0 ms` (`87×` narzutu) do **`1,49 ms`** (**`1,02×`** wobec `no_mask` `1,45 ms`, **`0` alokacji** w steady-state) oraz `1 000 000` komórek z `1 168 ms` do **`724 ms`** (**`1,58×`** wobec `no_mask` `459 ms`, w limicie `<= 3,0×`).
- Zaliczono na czystym drzewie wszystkie 5 natywnych pakietów dowodowych oraz bramki scope/authoring/agregatora (13/13 unit tests): `fdm-cpu` scientific (`14/14` + ABM3, `sha256: 42d0cdfb9285cf56...`), `fdm-multilayer` + stanowy ABM3 (`30/30`, `sha256: 6a584507e4ea5c5c...`), `cross-discretization` (`6/6` planów FDM↔FEM, `sha256: a8f7c1909ce06f15...`, błąd względny `0.0`), `fdm-cuda` single-grid (`FP64`+`FP32`, `sha256: d4accd8423446662...`, `run_id = b9c3baae-ef7d-48b8-bbc0-dbd1dc861255`, `max_abs_component_diff = 1.110e-16`, `max_normalized_error = 2.220e-11`, RTX 4080 SUPER) oraz `fem-gpu` (`MFEM 4.10` / `Hypre 3.1.0` / `CUDA 12.6`, `sha256: dc1e49c0e35edaf7...`, zero transferów w hot-loop, hot-rebuild PASS).
- `qualification_status` pozostaje uczciwie i fail-closed **`UNQUALIFIED`** z trzech jawnych powodów: (1) polityka `frozen_spins_performance_thresholds.v1.json` ma status `provisional_engineering_gate` / `draft_pending_owner_approval`, wymaga `RAYON_NUM_THREADS = 48` (host ma `40` wątków logicznych — oversubskrypcja na 1M komórek wyzwala 2 alokacje kolejki Rayon `1520 B` > limitu `1` alokacji/próbkę) i celowo pozostawia globalne `FS-P15-PERFORMANCE` / `FS-P15-MILLION-SITES` niezadeklarowane bez osobnych receiptów GPU H2D/D2H i czasu preview; (2) brak czystych live-browser WebGL receiptów (`FS-P15-BROWSER-QUANTITY`, `FS-P15-PREVIEW-SOLVER-PARITY`) z tego samego clean tree; (3) brak zunifikowanych receiptów release `fullmag.frozen_spins_qualification.v1` pokrywających wszystkie 60 case ID z `frozen-spins-v1-scope.yaml`.

Żadna komórka nie może zostać podniesiona przez samą zmianę tego dokumentu.
Awans wymaga wpisu: pełny commit SHA, dokładna komenda, wynik, urządzenie/runtime
identity, artefakt, workload i reviewer.

## P15 scientific cross-discretization runtime

| Case ID | `implementation_status` | `qualification_status` | `gate_result` | Dowód bieżący |
|---|---|---|---|---|
| `FS-P15-CROSS-DISCRETIZATION` | `RUNTIME_CONFIRMED` (reference FDM/FEM) | `QUALIFIED` | `PASS` | Czysty receipt `FS-EV-P15-CROSS-DISCRETIZATION` (`23e3ac84a678d5f2...`, commit `65a4b2376a`): 6/6 planów coarse/medium/fine przez produkcyjne `compile_fdm_frozen_spins`/`compile_fem_frozen_spins`, monotone convergence do analitycznego $4.0\times 10^{-28}\;\mathrm{m^3}$ (błąd względny `fine` FDM `2.17% < 3.0%`), `10/10` kontraktów `PASS`, `resolved_mask_sha256` nie jest porównywany między dyskretyzacjami. |

Uruchomienie referencyjnego dowodu:

```text
cargo run -p fullmag-runner --example frozen_spins_cross_discretization_runtime -- --output artifacts/qualification/frozen-spins/cross-discretization/frozen-spins-cross-discretization-runtime-v1.json
python scripts/build_frozen_spins_cross_discretization_runtime_evidence.py --input artifacts/qualification/frozen-spins/cross-discretization/frozen-spins-cross-discretization-runtime-v1.json --output artifacts/qualification/frozen-spins/cross-discretization/frozen-spins-cross-discretization-runtime-evidence-v1.json
python -m unittest scripts.test_build_frozen_spins_cross_discretization_runtime_evidence scripts.test_build_frozen_spins_cross_discretization_evidence
```

Ten dowód zamyka wykonanie naukowego case ID, ale nie promuje żadnego lane do
`QUALIFIED`: do tego potrzebne są właściwe managed binary, urządzenie/runtime,
source snapshot i immutable receipt związane z tym samym clean tree.

## Wymagania osi

### IR

- typed `SelectionExprIR`, `MagnetizationConstraintIR::FrozenSpins` i
  `deny_unknown_fields`;
- `selection_expr.v1`, `frozen_spins.v1`, migracja i deterministic
  serialization;
- canonical `boundary=inclusive` z wersjonowanymi tolerancjami oraz
  deterministyczny default membership: geometry-only -> static,
  state-dependent -> snapshot_at_activation;
- odrzucenie jawnego `static` dla state-dependent AST;
- identyczny lowering jawnego API, convenience regionu i eksportu UI;
- negative fixtures referencji, cykli, wersji, unknown fields i complexity.

### Planner

- canonical geometry evaluator, object/world affine i jawna granica;
- authoritative FDM cell-center albo FEM true-DOF materialization;
- atomic snapshot i capture na tej samej rewizji;
- epoki dla kolejnych i nieciągłych stage IDs, inactive-to-active oraz active
  checkpoint resume bez recapture;
- authored raw `warn_and_intersect` rozdzielone od twardego błędu resolved mask
  poza aktywną domeną;
- dokładna zgodność resolved references na overlap, także dla capture z różnych
  epok, sprawdzona przed atomowym committem;
- certificate i fingerprint;
- all-frozen detection oraz fail-closed unsupported combinations;
- requested intent i resolved execution bez cichego fallbacku.

### Runtime

- final-RHS masking po LLG, STT, SOT i termice;
- candidate restore dla każdego podkroku, trial, normalizacji, retrakcji i
  accepted state;
- free-domain reductions dla integratorów i minimizatorów;
- `max_rhs_all` i `max_torque_all_Apm` z pełnego złożonego pre-constraint
  RHS/torque na tej samej rewizji co redukcje `free`;
- dense mask/reference, no-mask fast path i brak niejawnego host transferu w
  GPU hot loop;
- checkpoint/restart z zachowaniem epoki bez recapture, topology/stage mismatch
  i dokładny stop reason.

### Scientific

- exact/bitwise frozen invariant w precyzji lane;
- two-spin exchange oracle zachowujący wpływ frozen na free;
- pinned boundary/domain wall i pinned vortex albo skyrmion fragment;
- relaksacja i dynamika;
- dynamika raportuje czas fizyczny w sekundach, a PG-BB/NCG bezwymiarowy indeks
  iteracji bez pseudoczasu;
- STT, SOT i termika z deterministycznym RNG free DOF;
- all-frozen no-op;
- parity CPU/GPU wewnątrz dyskretyzacji i zbieżność FDM/FEM, bez wymagania
  identycznych pól między różnymi dyskretyzacjami.

### Managed

- FDM CUDA proof na rzeczywistym urządzeniu z device identity;
- FEM/MFEM/CUDA/hypre/libCEED proof wyłącznie przez właściwą container-backed
  recepturę repozytorium `just`;
- wymuszone GPU bez fallbacku, jawna precision i runtime build identity;
- immutable artefakty oraz brak promocji z host-only build/unit tests.

### Browser

- typed HTTP v2 resources, generowane typy/transport i revision-safe preview;
- authoritative preview fingerprint zgodny z solver planem;
- dedykowany Explorer node i Inspector bez remount/focus/scroll regression;
- widoczny overlay/standard quantity dla FDM i FEM bez obniżania jakości innych warstw; FEM serial P1 używa zweryfikowanego local-node → published vertex carrier, a inne przestrzenie FE kończą się fail-closed;
- browser smoke: aktualny resource, canvas visible, WebGL context healthy,
  drawing buffer niezerowy.

## Macierz algorytmów i predykatów wykonania

Tabela nie publikuje statusu kwalifikacji. Jest wejściem do testów capability
covering-array; każda wymagana dodatnia komórka pozostaje `UNQUALIFIED`, dopóki
agregator nie znajdzie receiptu dla jej pełnej krotki.

| Algorytm / efekt | FDM CPU | FDM CUDA | FEM CPU | FEM GPU |
|---|---|---|---|---|
| explicit LLG fixed/adaptive RK | runtime potwierdzony | FP64 i FP32 pełna macierz runtime | runtime potwierdzony | Heun runtime potwierdzony na GPU |
| `projected_gradient_bb` / `nonlinear_cg` | runtime potwierdzony | runtime potwierdzony | runtime potwierdzony | runtime potwierdzony device-resident |
| ABM3/history | runtime potwierdzony | FP64 i FP32 runtime potwierdzony | nie dotyczy | nie dotyczy |
| `tangent_plane_implicit` | nie dotyczy | nie dotyczy | runtime potwierdzony | fail-closed: `frozen_spins_fem_gpu_tpi_unqualified` |
| STT / SOT / termika | wymagane testy pairwise P7 | wymagane testy pairwise P9/P10 | wymagane testy pairwise P11 | wymagane testy pairwise P12 |
| all-frozen relaxation | wymagane zero-ULP P7 | wymagane zero-ULP P9/P10 | wymagane zero-ULP P11 | wymagane zero-ULP P12 |
| all-frozen time evolution | wymagany analityczny advance P7 | wymagany analityczny advance P9/P10 | wymagany analityczny advance P11 | wymagany analityczny advance P12 |

## Kryterium promocji capability

Capability `constraint.frozen_spins.*` może być `supported=true` po zamknięciu
IR, planner i runtime dla dokładnego tuple. `qualified=true` wymaga dodatkowo
scientific oraz właściwego managed proof. `browser=true` jest oddzielnym
warunkiem udostępnienia authoringu/overlayu w Control Room i nie promuje
backendowej fizyki.

Przykładowy klucz tuple:

```text
schema=frozen_spins.v1
selection=selection_expr.v1
discretization=fdm|fem
device=cpu|gpu
precision=single|double
stage=relaxation|dynamics
algorithm=<exact id>
membership=static|snapshot_at_activation
reference=capture_current_at_activation|initial_state|explicit_field_asset
```

Tryb `strict` odrzuca brak exact capability. `extended` może użyć wyłącznie
jawnie zadeklarowanego legalnego resolved lane i zapisuje fallback; forced
backend/device/precision nie może się zmienić. `auto` nie może użyć lane'u,
który nie obsługuje constraintu, ani pominąć constraintu.

## Stan infrastruktury dowodowej 2026-12-06

| Element | `implementation_status` | `qualification_status` | `gate_result` | Dowód bieżący (`65a4b2376abbe6bf91551e805dbda22c45faab7f`) |
|---|---|---|---|---|
| P0 scope ledger | `SOURCE_CONFIRMED` | `QUALIFIED` | `PASS` | `28` funkcji `REQUIRED`, `1` jawnie `OUT_OF_SCOPE`; `13` obowiązkowych bramek naukowych P15, `validate_frozen_spins_v1_scope.py` + `5/5` testów PASS |
| Authoring IR/Python | `SOURCE_CONFIRMED` | `QUALIFIED` | `PASS` | `verify_frozen_spins_authoring.py` + receipt `FS-EV-P4-AUTHORING-PLANNER` (`980edb3d8abcbf8b...`, 19 IDs) PASS |
| Agregator receiptów | `SOURCE_CONFIRMED` | `QUALIFIED` | `PASS` | `6/6` testów negatywnych/pozytywnych + `33/33` testów kwalifikacyjnych Python PASS |
| Finalny zestaw receiptów P16 | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Wspólny `source-baseline.json` (`git_dirty=false`, `source_snapshot_id = sha256:4b53e7c82d725e33b226d9f8be0aaaacd252750caf4d33f5b8c0691e5cfc2473`), `11` kryptograficznych receiptów, ledger `fcaf51b6a99a9275...`, `verify_frozen_spins_qualification.py` → `PASS (60/60 required test cases covered)` |
| FDM CUDA runtime | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipt `FS-EV-P9-P10-FDM-CUDA` (`94e24f0f799cb37d...`, 5 IDs) na RTX 4080 SUPER: FP64+FP32, 5 integratorów, zero-ULP restore, checkpoint, interactive hot-rebuild PASS |
| FEM GPU runtime | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipt `FS-EV-P12-FEM-GPU` (`04ba701f5bbd8b0a...`, 2 IDs) na RTX 4080 SUPER (`MFEM 4.10` / `Hypre 3.1.0`): Heun/PG-BB/NCG, hot-rebuild PASS, `0` transferów w hot-loop |
| FEM CPU runtime | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipt `FS-EV-P11-FEM-CPU` (`0cbafbf1eafa260e...`, 3 IDs): explicit RK, PG-BB, NCG i TPI na clean tree |
| P5/P6 activation lifecycle & resume | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipt `FS-EV-P5-P6-LIFECYCLE-RESUME` (`821c9a16acb61403...`, 6 IDs): epoch/set revision, reaktywacja, `CaptureCurrentAtActivation` z continuation state, checkpoint/resume z budżetem kroków |
| API/Control Room quantity i browser WebGL | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Receipty `FS-EV-P13-API-V2-QUANTITIES` (`d6400eca692bd25a...`, 4 IDs) + `FS-EV-P14-P15-BROWSER-WEBGL` (`83879871206a1fde...`, 3 IDs): live Chromium WebGL dla FDM CPU (`384/0`) i FEM CPU (`124/0`), `0` błędów konsoli, `11/11` kontraktów parity PASS |

`just verify-frozen-spins-qualification` jest bramką fail-closed. Najpierw
waliduje P0 i authoring oraz własne testy agregatora, a następnie kończy się
niezerowym kodem, dopóki trwały katalog
`artifacts/qualification/frozen-spins/receipts` nie zawiera poprawnych receiptów
pokrywających wszystkie 60 obowiązkowych test case IDs na jednym clean tree.
