# Capability matrix v0

## Purpose

The capability matrix answers two questions before execution:

1. Is a Python-authored `ProblemIR` legal for the requested backend and mode?
2. If it is legal, what planning path should be selected?

For the STT / STNO roadmap slice, the canonical machine-readable source is:

- `docs/specs/capability-matrix-v0.json`

That JSON file is the authoritative status source for:

- the four-state vocabulary,
- Oersted alignment,
- STNO benchmark / report status,
- explicit semantic-only status for deferred FEM periodic / eigen parity items.

The broader Markdown tables below remain a wider repository snapshot during the
status-model migration, but the JSON slice above wins if there is any conflict
for STT / STNO roadmap items.

## Product-facing status vocabulary

Every product-facing feature should be described with one of these statuses:

| Status | Meaning |
|--------|---------|
| **`unsupported`** | Not executable on the current lane. |
| **`source_visible`** | Source code or scaffolding exists, but the lane is not publishable as an executable production path. |
| **`semantic_only`** | Legal in Python API and `ProblemIR`, but not executable on the current public path. |
| **`reference_executable`** | Executable on the trusted reference lane used for correctness and validation. |
| **`development_executable`** | Executable only in an explicitly selected development mode; not production-qualified. |
| **`partial_production_executable`** | Executable only for the explicitly documented bounded production workload. |
| **`implemented`** | Implementation exists, but production execution and validation are separate states. |
| **`production_executable`** | Executable on the intended production lane. For `Relaxation(*)`, this label additionally requires an exact source-bound managed receipt. |
| **`validated`** | Executable and benchmarked with explicit regression coverage for the documented workload. For `Relaxation(*)`, this additionally requires an exact source-bound managed receipt. |

### Geometria wspólnej siatki FEM

Ustawienie `study.fem_geometry_order()` określa odwzorowanie współrzędnych
przy przygotowaniu siatki, również dla niemagnetycznych materiałów
i powietrza. Status `implemented` dla zakrzywionego Tet4 dotyczy wąskiej
ścieżki FEM CPU FP64, z magnetyzacją P1 lub P2, masą skupioną, jednym
jednorodnym materiałem i wspólną domeną Poissona. Zakres obejmuje PG-BB
i odpowiedź wymuszoną dla wymiany, jednorodnego pola oraz demagnetyzacji
z jednorodnym warunkiem Dirichleta lub stałym współczynnikiem Robina.
Do kwalifikacji pozostają wykonanie w zarządzanym środowisku i konfrontacja
wyników z niezależnym obliczeniem. Pozostałe zestawy operatorów i urządzeń
wymagają osobnego dopuszczenia. Tryb automatyczny na płaskim CAD może zwrócić dotychczasową
siatkę liniową. FDM CPU i GPU nie korzystają z tego parametru.
Szczegóły zawierają [ADR 0095](../adr/0095-fem-coordinate-order.md) i
[nota 0100](../physics/0100-mesh-and-region-discretization.md).

### Rząd magnetyzacji FEM na liniowej geometrii Tet4

P1 jest wyborem domyślnym. Opcjonalne `study.fem_magnetization_order(2)`
zapisuje rząd pola. [ADR 0094](../adr/0094-fem-magnetization-order.md)
określa tożsamość współczynników i niezależność od siatki geometrycznej.
Status `implemented` oznacza tu obecność implementacji w źródłach.
Kwalifikacja wykonania konkretnego obciążenia wymaga osobnego dowodu.

| Żądanie | Zakres P2 |
|---|---|
| FEM CPU, double, strict | Jeden jednorodny materiał, dodatnia baza H1 na Tet4, masa skupiona. Relaksacja PG-BB, stałe pole, wymiana ze swobodną granicą oraz opcjonalne rozmagnesowanie Poissona z warunkiem Robina lub Dirichleta. |
| FEM CPU, odpowiedź liniowa | Wymuszona LLG w Γ, jednorodne wzbudzenie, nieperiodyczna domena, zgodny stan początkowy i pełne współczynniki. Częstotliwości użytkownika oraz rzeczywista i urojona część pola. Brak kwalifikacji eigensolve P2. |
| FEM GPU, FDM CPU, FDM GPU, wybór automatyczny lub pojedyncza precyzja | Brak ścieżki P2 magnetyzacji. Wymagany jawny wybór FEM CPU double. Nie ma niejawnej zmiany rzędu ani urządzenia. |
| Extended lub przyszły hybrid | Brak dodatkowej realizacji P2. Tryb nie rozszerza listy interakcji i urządzeń. Zarządzana odpowiedź RF wymaga strict. |
| PBC, nierównomierne materiały, anizotropia, DMI, transport, dodatkowe siły i mechanika sprzężona | Poza zakresem nowej przestrzeni magnetyzacji. Obowiązują osobne kontrakty historycznej mechaniki. |

### Docker accepted Workspace GPU

[ADR 0060](../adr/0060-accepted-fem-gpu-docker-workspace.md) opisuje
rozszerzenie accepted producer FEM GPU. Jest to stan `implemented` w toku
kwalifikacji, z runtime **NOT VERIFIED**; nie przyznaje statusu
`production_executable` ani `validated` żadnej interakcji. Wspólny Workspace
korzysta z istniejącego API v2, compute profiles i typed study outputs.
GPU oferta musi pochodzić z aktualnego natywnego probe i host ledgeru,
a forced GPU nie może konsumować lease CPU.

Pierwszy accepted FEM GPU zakres obejmuje H1/P1, double, strict, time evolution,
LLG-overdamped relaxation oraz jawnie wybrany FEM `ProjectedGradientBb` z
realizacją `native_cuda_pgbb`, `final_state` i opcjonalnym `total_energy`.
Native strict-device receipt, mapa węzłów, indexed geometry i zegar finalnego
snapshotu są wymagane do publikacji; ich brak kończy attempt failure.
Bez odpowiedniego profilu hosta GPU pozostaje niedostępne dla accepted runs,
nawet gdy istniejący managed CLI umie je wykonać. FDM GPU zachowuje własny
worker i ograniczenia capability; wspólny profil zasobów nie jest dowodem
wykonania ani parytetu fizyki. Requested `auto` jest zachowane osobno od
resolved execution i rzeczywistego UUID.

### Accepted Workspace — obserwacje końcowe i carrier live (20.10.2026)

Odczyt opublikowanego `prepared_initial_state` dla `m` ma osobny kontrakt
w `resource-first-control-room-api-v2.md`: może być czytelny przed rozwiązaniem
runtime lane, przy zgodnych preparation/plan/frame/domain/topology/layout.
Nie promuje `provider`, legalności Compute, strict/extended, backendu,
urządzenia ani precyzji. `auto` i requested intent pozostają zachowane.
Dotyczy odczytu danych początkowych, nie nowego ewaluatora fizyki; semantyka
`m` pozostaje w `../physics/0150-exchange-only-geometry-and-magnetization-bootstrap.md`.
Implementacja i runtime tej poprawki wymagają odrębnych dowodów.

Stan tej poprawki: `source_visible`, `validation_state=unvalidated`,
`validated_workloads=[]`; kompilacja i runtime **NOT VERIFIED**. Nie promuje
ona wykonania solvera, strategii demag ani kwalifikacji czterech lane.
Dotyczy obserwabli i transportu, nie zmiany równań. Kontrakty metod pozostają
w `docs/physics/0400-fdm-exchange-demag-zeeman.md` i
`docs/physics/0410-fem-exchange-demag-zeeman-mfem-gpu.md`;
szczegóły adaptera i ograniczenia zapisano w
`docs/reports/2026-10-20/mx3-materialization-live-checkpoint.md` (pierwszy etap)
oraz `docs/reports/2026-10-20/mx3-materialization-live-continuation.md`
(usunięcie ograniczeń w źródłach, bez dowodu wykonania).

Accepted-worker materializuje H_demag/H_eff i dostępne gęstości energii dla
dokładnego końcowego m pod swoim lease. CAS bundle wiąże accepted state,
oryginalny plan, zegar, SHA state output i osobną tożsamość buildu ewaluatora.
Terminalny projektor oraz API compute_fields/compute_energies jedynie adoptują
tę paczkę. Nowe runy mogą przekazać obserwacje z oryginalnego kontekstu solvera,
bez rekonstrukcji RNG, transportu i dynamicznych wejść z samego m. Capture jest
wiązany z dokładnym końcowym m, layoutem, zegarem i mapą węzłów przed CAS.
Obecny, ale niezgodny capture powoduje odmowę; nie jest zastępowany ewaluacją
od czasu zero. Globalne
energie w J korzystają z istniejącego current-energy resource; nie stanowią
pola komórkowego ani syntetycznej historii. Terminalny postprocessing ma
osobne readiness; nie otwiera pozostałych mutacji ani sesji closed/imported.

| Lane | Zakres adaptera widoczny w źródłach | Jawne ograniczenia |
|---|---|---|
| FDM CPU | Single-grid i multilayer, native layer order; original-context capture oraz bezpieczna rekonstrukcja statyczna. CPU target-only Airbox według istniejącego ewaluatora. | Historyczny wynik bez capture nadal nie odtwarza brakujących realizacji thermal, Frozen Spins i transportu. Capture single-grid uwzględnia zaakceptowaną realizację termiczną i pole Oersteda sprzężonego transportu. |
| FDM GPU | Single-grid CUDA, native multilayer convolution/stacked oraz legalny `cuda_assisted_multilayer`. Target-only H_demag Airbox ma osobny kontekst CUDA i jawny hostowy transfer fizycznego M. | Assisted zachowuje własny engine i udział hosta. Target ma własny certyfikat grida; nie zastępuje warstw ani FFT scratch. Historyczne dynamiczne wyniki bez capture nadal odmawiają nieodtwarzalnych pól. Target-only H_eff wymaga dodatkowych kompletnych primary carriers. |
| FEM CPU | Native H1/P1, rzeczywista mapa local nodes i representation receipt; wspólna ścieżka CPU ma granicę feature `fem-native`. Oryginalny kontekst dostarcza obserwacje bez nowego kroku. | Feature-only compile/link pozostaje NOT VERIFIED. Jawny konstruktor CPU odrzuca GPU intent. Nodalne gęstości zachowują nazwany rodzaj projekcji; liczba próbek nie zmienia ich na DG0. |
| FEM GPU | Native H1/P1, exact local-node map, urządzenie i konfiguracja operatorów; original-context capture, bez reference/CPU fallback. | Nadal wymaga `fem-gpu`; nie fabrykuje się kroku RK dla obserwacji. Historyczne dynamiczne wyniki bez capture odmawiają nieodtwarzalnych pól. Statyczna certyfikacja modalna pozostaje osobną, węższą bramką niż accepted time-domain state. |

Live m/scalars/pola mają wspólny zegar generacji: FEM przenosi native node-map
digest i mesh generation; FDM multilayer kanoniczną kolejność/offsety warstw.
Pełny aktywny katalog H i gęstości może być przechwytywany przy każdym
zaakceptowanym kroku, jeżeli cała generacja mieści się w minimum 128 MiB,
1/8 storage lease i 1/8 memory lease. W większych domenach pozostaje bounded
m/preview z kadencją 100; maksymalny live m to 2²¹ próbek. UI odczytuje
najnowszą generację i nie gwarantuje renderu każdego kroku. Terminalny capture
i CAS również podlegają limitom lease. Nie ustanawia to exact restartu.
Zakres accepted przyjęcia pozostaje double/strict; nie dodaje się tu nowej
legalności extended/hybrid, publicznego Python/IR słownika ani schematu OpenAPI.

### Nieliniowe orbity HBM-S2 i dobór urządzenia

W skryptach Pythona rozróżniamy żądany silnik i urządzenie.
Silnik `auto` wybiera FEM dla etapu nieliniowego. Urządzenie `auto`
zachowuje dotychczasowe wykonanie CPU. Jawne `gpu` wymaga `strict`,
`double` i obsługi wszystkich składników danego etapu. Brak urządzenia,
nieobsługiwana metoda, `extended`, `hybrid`, obniżona precyzja lub
niezgodność z orbitą źródłową powodują odmowę. Runner nie uruchamia
zastępczego zadania CPU. Zmiana dotyczy skryptów i CLI. Słownik
`ProblemIR` i schematy zasobów Control Room pozostają bez zmian.

| Reżim | FEM CPU | FEM GPU | FDM CPU i GPU |
| --- | --- | --- | --- |
| `conservative_nnm`, 2A | HBM-S2 lub TW-Bloch-S2 w odpowiedniej geometrii | HBM-S2 w skończonym P1. Pole stałe, wymiana, anizotropia lokalna i zerowe tłumienie, bez demagnetyzacji. | Niedostępne. |
| `auto_oscillator`, 2C | HBM-S2 i PALC na skończonym P1 z momentem CPP lub SOT. | Jawne `gpu`, `strict`, `double`. Skończone P1 z dodatnim tłumieniem, pojedynczy prąd stały CPP Slonczewskiego lub zadany SOT. Jedna orbita lub kontynuacja po podpisanej gęstości prądu. Analiza Hilla przy $Q=0$. | Niedostępne. |

[Nota 0853](../physics/0853-fem-gpu-nonlinear-orbits-and-floquet.md)
określa granice wykonania, udział hosta i niezależne próby numeryczne.
Przejście próby dla konkretnego modelu nie kwalifikuje pozostałych geometrii
ani wydania.

### Nieliniowa odpowiedź wymuszona `driven_frc`

`study.stages.add_nonlinear_frequency_response` jest etapem skryptów w
zarządzanym FEM P1 FP64. Dopuszcza dodatnie tłumienie w co najmniej
jednym aktywnym węźle i jawny jednorodny napęd RF. `auto` zachowuje
intencję w metadanych i wybiera CPU. FDM, FP32 i niespójny nośnik
siatki kończą planowanie błędem.

| Tor | Zakres |
| --- | --- |
| FEM CPU | HBM-S2 i PALC po częstotliwości na małej siatce FEM P1 w FP64, w skończonej geometrii lub komórce o zgodnych kartezjańskich szwach okresowych. |
| FEM GPU | HBM-S2 i PALC po częstotliwości dla jawnego GPU w FP64. Obie kwadratury RF w skończonym P1 albo na okresowej komórce w Γ. Dopuszczalny operator Poissona z warunkiem Dirichleta opisano w nocie 0853. |
| FDM CPU | Niedostępny dla `driven_frc`. |
| FDM GPU | Niedostępny dla `driven_frc`. |

[Nieliniowa odpowiedź wymuszona i walidacja](../physics/0843-driven-nonlinear-frequency-response-frc.md).

### Stabilność okresowa i dyspersyjne zagadnienie własne

| Etap | FEM CPU | FEM GPU | FDM CPU i GPU |
| --- | --- | --- | --- |
| `floquet_stability` | Natywny P1 FP64, skończona domena HBM przy $Q=0$, osiowe sektory Blocha dla ukończonego falowodu TW-Bloch-S2 2A oraz sektory Blocha na osiach okresowych wymuszonej komórki HBM-S2 2B. W periodycznym sektorze $Q\ne0$ dla 2B obowiązuje zakres pól podany w nocie 0844. Rozmiar macierzy Hilla jest ograniczony. | Skończone źródło HBM-S2 2A, 2B lub 2C przy $Q=0$. Dla 2C wariacja LLGS zachowuje prąd orbity i różniczkuje moment. Dla okresowego 2B także sektory Blocha ze stałym $Q$ na każdym rzędzie czasowym. Gęsta macierz Hilla w zespolonej podwójnej precyzji. | Niedostępne. |
| `dispersive_nep` | Natywny P1 FP64, skończona pasywna domena sprężysta oraz komórka okresowa z wektorem $\mathbf k$ na zgodnych osiach magnetycznych i sprężystych. Periodyczna demagnetyzacja korzysta z rozwiązania Poissona Blocha z warunkiem Dirichleta na nieperiodycznej granicy airboxu. Rozszerzenie wymierne SLEPc EPS i certyfikat operatora Schura. | Niedostępne. | Niedostępne. |

Jawna intencja urządzenia i silnika pozostaje w planie i wynikach obu etapów.
Wzory, warunki i przypadki weryfikacyjne zawierają
[nota 0844](../physics/0844-fem-periodic-orbit-floquet-stability.md)
oraz [nota 0845](../physics/0845-fem-dispersive-nep-omega.md).

### Fixed-step ABM3 capability

`time_integrator.abm3.fixed.v1` is `reference_executable` only for the FDM CPU
double-precision single-grid lane with a finite positive fixed timestep. The
runtime stores accepted corrected endpoint RHS history, restarts on timestep or
revision changes, publishes typed reset/RHS telemetry, and emits a plan-bound
versioned checkpoint that restores exact continuation state. Adaptive ABM3,
Brown thermal noise, Frozen Spins, regional discontinuous drives, multilayer
execution, FDM GPU, and native FEM GPU fail closed. Source tests establish the
bounded numerical and restart contract, but no managed qualification receipt
or `validated` status is claimed.

Promocja `Relaxation(*)` jest fail-closed. Receipt musi wskazywać kanoniczny
identyfikator feature i algorytmu, kanoniczny backend/device/precision lane'u,
pełną, kanoniczną listę workloadów związaną z `(lane, algorithm)`, runtime/device
identity, precision, oracle, mesh refinement, repeatability oraz dowody D4, D5 i
D6 z niepustymi, sha256-zgodnymi manifestami artefaktów. Receipt musi zawierać
zgodny hash artefaktu, `source_clean=true` oraz czysty commit/tree wraz z
czystymi zagnieżdżonymi gitlinkami; assume-unchanged i skip-worktree są
odrzucane. Pole `managed_command` może wskazywać tylko istniejącą receptę z
allowlisty z dokładnym sha256 jej kanonicznego body. Aktywne polecenia tej
recepty muszą uruchamiać zarządzany runtime i kontener, a receipt TPI wymaga
recepty jawnie dopuszczonej do `tangent_plane_implicit`. Deklarowane w wierszu
`qualification_requirements` nie zastępuje tych kanonicznych reguł.

### Active-session UI operation projection

`GET /v2/sessions/current/status` projects planner truth through
`capabilities.active_lane` for unified-workspace command and panel gating. Its
UI operation states are deliberately narrower than the repository-wide
promotion vocabulary:

| State | UI meaning |
|---|---|
| `supported` | The resolved planner capability profile advertises the operation for the current lane. |
| `semantic_only` | Canonical authoring semantics exist, but the active planner lane is not executable for the operation. |
| `deferred` | The operation has an explicit future lifecycle but is not currently available. |
| `unsupported` | The active lane explicitly does not provide the operation. |
| `stale` | Planner capability truth is missing; clients fail closed. |

Every active-session operation also carries a stable `reason_code` matching
its canonical capability classification (`capability_supported`,
`capability_semantic_only`, `capability_deferred`, `capability_unsupported`, or
`capability_stale`). UI projections may present `unsupported` as
`not-applicable` and `stale` as `not-materialized`, but must preserve the
original machine code and human-readable reason.

Authored ProblemIR backend/discretization/device/precision/mode and the
effective request after launch overrides always remain separately visible.
Resolved values are present only when runtime resolution explicitly supplied
every lane dimension; they are never filled from requested values or inferred
from an engine name. `source.authored_intent` and
`source.effective_request` identify provenance, while `source.kind` identifies
the planner profile. `qualification`
remains a separate `not_asserted` value because operation availability alone
is not scientific or production qualification. Interaction operations map the
canonical interaction catalog plus explicit STT/SOT/thermal execution gates;
study operations distinguish time-domain, eigenmode, frequency-response, and
FFT availability. Without a planner snapshot, solver operations are `stale`.

## Field-guided conforming Tet4 preparation

| Capability | FEM CPU | FEM GPU | FDM CPU/GPU | Evidence |
|---|---|---|---|---|
| `mesh.automatic` | Implemented for isolated Poisson Dirichlet and dipolar Robin | Same host preparation before native GPU solve | Unsupported | Unit and Gmsh checks. Device execution and accuracy are qualified per case. |
| Automatic Tet4 with local sizing | Inherited/projected box, cylinder or sphere sizing on magnetic bodies. Conformal subdivision and regional material or texture overrides reject before sampling. | Same host preparation | Unsupported | Preparation only. Combined device accuracy unqualified. |
| Named `LocalRule` targets | Stable owner, region and pair references. Lost references block mesh generation until rebound or disabled. Tet4 centroid diagnostics are separate from field application. | Same host preparation | Both FDM devices and hybrid reject. Backend `auto` requires FEM. | Authoring and preparation contract. No evidence of solver convergence follows from field application. |
| [CAD entity selection](mesh-roundtrip-semantics-v1.md#cad-entity-selection) | Explicit entities and queries on post-Boolean OCC geometry. One shared mesh. | Same host preparation | Unsupported on both grids | Preview and preparation contract. No claim for imported facet history or solver accuracy. |
| Parametric [Woodpile](../physics/woodpile-geometry.md) | Generated OCC geometry, explicit union, partition or separate rods. Singular contacts reject before meshing. | Same geometry and host preparation | Both FDM devices and hybrid reject, including transformed stacks. Backend `auto` requires FEM. | Preview capability. Numerical and device qualification remain separate. |

The opt-in policy covers airbox extent, local air sizing and magnetic-body
sizing. [Scientific contract](../physics/fem-field-guided-meshing.md)

A connected FEM session can build its shared-domain mesh before solver
resolution when the current session exposes an enabled `mesh_build` control.
Solver execution capabilities still require the resolved planner lane.

## Mixed-P1 shared-domain target vocabulary

The canonical target is defined by
`docs/physics/0106-fem-mixed-prism-pyramid-shared-domain.md` and ADR 0021.
These IDs expose one cross-layer vocabulary without claiming execution or
validation:

| Capability | Current product status | implementation_state | Evidence now | First promotion scope |
|---|---|---|---|---|
| `mesh.topology.mixed_p1` | CPU/GPU `implemented`; FDM `unsupported` | implemented | complete source-report/certificate validation, deterministic clone packing, final fingerprint rebinding, and runner/native contract gates exist; managed public-runtime proof is missing | one axis-aligned P1 Box in one conforming airbox |
| `mesh.swept.prism` | CPU/GPU `implemented`; FDM `unsupported` | implemented | native Python meshing and native contract tests preserve `prism6` without tet conversion; managed public-runtime proof is missing | `prism6` magnetic cells with no tet conversion |
| `mesh.transition.pyramid_tet` | CPU/GPU `implemented`; FDM `unsupported` | implemented | conforming `pyramid5` transition and `tet4` far-air topology remain certificate-bound in source and contract tests | `pyramid5` air transition and `tet4` far air |
| `mesh.exact_layer_count` | CPU/GPU `implemented`; FDM `unsupported` | implemented | accepted certificate requires requested = realized = `L`, exact `L+1` magnetic planes for `L in {1,2,3}`, empty report/certificate fallbacks, and `degraded=false` | exact `layers` in `{1,2,3}` for one physical film |
| `fem.cpu.exchange_demag.mixed_p1` | `implemented` | implemented | bounded CPU/strict/double P1 exchange/Poisson/relaxation contracts accept uniform or nodal-P1 uniaxial and cubic anisotropy plus interfacial/bulk DMI on the magnetic prism oracle; evidence is source/contract only | MFEM/hypre CPU double, exchange + uniform Zeeman + uniform/nodal uniaxial/cubic anisotropy + CPU DMI + Poisson Robin/Dirichlet |
| `fem.gpu.exchange_demag.mixed_p1` | `implemented` | implemented | bounded GPU/strict/double P1 contracts accept uniform or nodal-P1 uniaxial and cubic anisotropy; DMI remains fail-closed as `gpu_dmi_kernel_not_mixed_p1`; evidence is source/contract only and no runtime qualification is claimed | MFEM/libCEED/CUDA GPU double with uniform/nodal uniaxial/cubic anisotropy on the same certified mesh; GPU DMI rejected |
| `mesh.topology.mixed_p1.v2.disconnected_bodies` | CPU/GPU source-contract `implemented`; FDM `unsupported` | implemented | Python v2 producer, typed IR certificate validation, planner/native preflight, per-body markers and exact-sweep/gap evidence exist; v1 readers reject v2; managed runtime and physics evidence are **NOT VERIFIED** | one positive-gap shared-domain mesh with body-owned material records; no contact or bridge |
| `fem.cpu.exchange_demag.mixed_p1.disconnected_bodies` | source-contract `implemented` | implemented | source lowering and body-local exchange/shared-domain Poisson paths exist with body-owned nodal P1 fields; managed CPU runtime, operator execution and physics evidence are **NOT VERIFIED** | FEM CPU double, body-specific `Ms/Aex/alpha/Ku1/anisU`, PG-BB/LLG after managed validation |
| `fem.gpu.exchange_demag.mixed_p1.disconnected_bodies` | source-contract `implemented` | implemented | source lowering and typed GPU/native ingress preserve the CPU marker, quadrature, weak-form and provenance contract; managed GPU runtime, device residency, parity and physics evidence are **NOT VERIFIED**; forced GPU has no CPU fallback | FEM GPU double, the same positive-gap workload and device-resident operator evidence after managed validation |

The current first-slice legality is explicit FEM, explicit CPU or GPU, strict mode,
double precision, P1, one Box, an exact layer count in `{1,2,3}`, one shared-domain airbox,
uniform `Ms`/`Aex`, exchange, optional uniform Zeeman, uniform or nodal-P1
uniaxial/cubic anisotropy with normalized material axes, CPU-only interfacial
or bulk DMI, and Poisson Robin/Dirichlet,
and PG-BB, NCG, or overdamped LLG. `auto`, single, extended, and hidden
fallback remain illegal.
Every mixed-P1 mesh feature capability publishes
`supported_layer_counts=[1,2,3]`. Control Room authoring fails closed when an
executable capability omits or changes that machine-readable scope, and the
canonical object-mesh export rejects exact prism layer counts outside it.
Strict execution requires both the certificate and enclosing build report to
record `fallbacks_triggered=[]`, plus build-report `degraded=false`; no prism-to-tet, GPU-to-CPU,
or mixed-to-free-tetrahedral fallback is legal.

Nodal `Ku1`/`Ku2` and `Kc1`/`Kc2`/`Kc3` fields and cubic anisotropy are part of
the bounded source-contract slice. Nodal `Ms`/`Aex`/`alpha` fields remain
rejected before backend startup for certificate v1; the v2 disconnected-body
rows above define the implemented body-owned P1 source contract without hidden
smoothing. Managed runtime, operator execution, parity and physics qualification
remain **NOT VERIFIED**.
GPU DMI is rejected with the stable
`gpu_dmi_kernel_not_mixed_p1` predicate; CPU DMI is admitted by the CPU row.
Until separately qualified, all modes reject before backend startup when a
mixed-P1 request includes FEM/BEM, PBC/Floquet, GPU DMI, STT, thermal,
magnetoelasticity, regional projections, eigen/frequency-domain studies,
DG0/material interfaces, order greater than one, arbitrary OCC shapes,
touching/overlapping multiple bodies, or multilayers. Disconnected multiple
bodies remain rejected by v1 and are admitted at source/contract level only
through the implemented v2 rows. FDM and hybrid lanes are unsupported. The
Gmsh 4.15.2 fixture and source contracts do not promote any row to
`production_executable` or `validated`. Promotion requires a fresh managed
public CPU/GPU run of the exact SP4 relaxation stage with immutable
fingerprint, device/engine, fallback, telemetry, and artifact evidence.

The Control Room may display typed mixed-certificate quality gates and
structured mixed-P1 rejection evidence without changing any capability row.
Typed orphan-entity diagnostics invalidate the Inspector topology-integrity
gate when non-empty. Tet4-only histogram selection returns the typed
`mixed_topology_not_supported` conflict for mixed topology instead of silently
omitting prism or pyramid cells.
Per-family quality evidence proves only the identity and acceptance checks of
the current certified mesh. Missing-capability IDs, requested/resolved
execution, `fallback=none`, and the `free_tetrahedral` alternative are
diagnostics supplied by the planner/runtime path; rendering them must never be
used to infer executable availability or validation.

### FEM GPU selection for models without demagnetization

The runtime checks device hypre support when the authored FEM model contains
`EnergyTermIR::Demag`. Strict GPU selection for a model without this term
still requires the native CUDA backend and all other operator checks. The
[Zhang–Li example](../../examples/fem_zhang_li_skew_tetra_runtime.py) uses
this path on a fixed P1 mesh with demagnetization disabled, as described in
the [FEM spin-torque contract](../physics/fem_stt.md). A successful run
provides no evidence for a GPU Poisson solve. A strict GPU request with
demagnetization and no device hypre support must fail, with no CPU fallback.

### FEM Fredkin-Köhler capability reporting reconciliation

The existing `Demag` row includes the initial body-only Fredkin-Köhler FEM/BEM
CPU source path. `RequestedFemDemagIR` and the FEM planner also recognize this
model, while native provenance has separate CPU and GPU realizations. The
runner time-domain FEM capability projection now includes `fredkin_koehler`
in `supported_demag_realizations` for CPU and GPU. Eigen and frequency-response
profiles use the common base profile and retain only Poisson realizations.
This policy-only reconciliation follows the existing
[FEM/BEM contract](../physics/0870-fem-bem-demag-open-boundary.md); it changes
neither equations nor planner legality. Its regression source has been updated,
but execution of that check and API runtime verification remain **NOT VERIFIED**.

The existing list is a static profile, not proof that a runtime is available for
every mesh or workflow. No new public status row or `supported_terms` vocabulary
is introduced; the existing API still reports generic `interaction.demag`.
GPU prerequisites include body-only P1, double precision, unconstrained true
DOFs matching mesh nodes, nonperiodic geometry and the required device stack.
Requested intent and dispatch rejection/fallback policy remain unchanged.
CPU and GPU evidence remain separate: CPU `hierarchical_h2` and GPU
`device_hypre_fem_bem` are distinct runtime realizations when selected by their
respective branches. Source presence or provenance does not promote either
realization to `production_executable` or `validated`; each needs its own
managed receipt, parity and physics gates.

### Execution-device cardinality and multi-GPU device selection (ADR 0090)

The public execution vocabulary accepts a device target (`auto | cpu | gpu`), `gpu_count`, and typed single-device GPU placement intent under `compute_resources.gpu` (`selector: any_compatible | allow_list | required`, canonical `device_uuids`, `selection_policy: auto | most_free_vram | least_utilized | highest_compute_capability`, `allocation_mode: on_compute | session_reserved`, and optional `vram_per_device_bytes`). Current FDM and FEM realizations execute on **one** physical GPU per task (`gpu_count=0` or `1`, `devices_per_task=1`); multi-GPU single-task execution (`gpu_count>1` or `devices_per_task>1`) remains rejected fail-closed by the Python DSL, ProblemIR validator, and planner in `strict`, `extended`, and `hybrid` modes.

On hosts with multiple physical GPUs (including heterogeneous compute capabilities such as `sm_86` and `sm_75`):
- Physical GPUs are identified canonically by `GPU-<uuid>` rather than fragile CUDA ordinals.
- `selection_policy` governs deterministic ranking among eligible, architecture-compatible, policy-allowed, unreserved GPUs; incompatible compiled architectures are explicitly reported (`incompatible_architecture`) and never selected silently by `auto`.
- `allocation_mode=on_compute` (default) defers GPU locking until Compute starts; `allocation_mode=session_reserved` acquires a durable cross-process session GPU lease (`GpuReservationRegistry`) that other sessions and scripts skip during `auto` selection and that the owning session promotes seamlessly at Compute time.
- Explicit GPU requests (`device=gpu`, `selector=required`, `selector=allow_list`) are hard constraints and never fall back silently to CPU or to an unselected GPU. `auto` preserves requested intent, resolved physical GPU identity, and selection reason in provenance (`GpuSelectionProvenanceIR`).

### FEM automatic device crossover

FEM keeps the public `cpu | gpu | auto` device vocabulary. Explicit CPU and
GPU requests are hard constraints: performance policy never changes them, and
an unavailable explicit GPU request fails closed. Only `auto` may consume a
qualified, versioned, hash- and identity-verified crossover profile described
by ADR 0021. Without a matching profile, `auto` remains availability-first and
prefers an executable GPU lane; this is not benchmark qualification.

Current production activation is fail-closed because the runtime registry does
not yet join the selected manifest, actually loaded library hashes, and
detected GPU into one authoritative identity. Matching caller-controlled JSON
files cannot qualify a profile. Schema v1 rejects non-null signatures because
no algorithm, trusted key, or verifier is defined.
`FULLMAG_FEM_CROSSOVER_RUNTIME_IDENTITY` is ignored and untrusted; it has no
production or diagnostic consumer and cannot attest to runtime identity.

The crossover feature vector includes node count, optional native assembled
matrix nonzero count, demag state, relaxation algorithm, and preview state.
Missing `matrix_nnz` stays missing rather than being estimated. Requested and
resolved device, selection reason, calibration ID, and confidence are runtime
provenance and resource-first v2 status fields.
Preview state is derived from actual execution cadence, and the selected
decision is pinned through engine, session, artifact, and persistent-runtime
provenance without reloading mutable profile data.

### FEM dynamic-solver evidence overlay

FEM modal and driven solvers also record independent evidence axes so a narrow
executable or algebra oracle cannot promote a broader capability:

```text
implementation_state = absent | contract_only | source_visible | executable
validation_state = unvalidated | algebra_validated | physics_validated | production_qualified
validated_scope = bounded workload description
```

The product-facing status above remains the availability summary. These axes
state what exists and what the evidence actually covers. Synthetic periodic
airbox algebra, a one-thread dense GPU adapter, and the narrow cuSolverDN K0
macrospin exception are three different scopes and must never promote one
another.

## Native FEM qualification overlay

The 2026-05-16 native FEM audit adds a stricter reading rule for FEM CPU/GPU:
executor availability is not the same thing as solver qualification.

For native FEM, `production_executable` means the public lane can execute the
feature. It does **not** mean the feature is validated for production workloads
unless the row or related note lists explicit validated workloads.

Native FEM GPU runtime provenance uses `fem_gpu_qualification_status` with the
ladder `unsupported`, `source_visible`, `production_executable`, `validated`.
The current strict GPU path may publish `production_executable` only when the
resolved device-resident operator modes and hot-loop synchronization audit are
clean; it must not publish `validated` until the documented validation workload
has passed.

Dla FDM GPU istnieje ograniczony receipt strict residency
`fdm_gpu_execution_receipt_evidence.v2`. Publikacja wymaga pełnego
`source_commit`, SHA-256 diffu względem `HEAD`, `requested=gpu`,
`resolved=device_resident`, `executed=cuda_fdm`, kompletnych masek device,
zerowego fallbacku oraz zerowych pełnych transferów i host compute w hot loop.
Aktualny artefakt obejmuje wyłącznie bounded fixture FP64/Heun; nie promuje
publicznej ścieżki bez E2E, oracle trajektorii i time-to-accuracy.

Dla natywnego FEM GPU kwalifikacja receipt ma stan
`implemented/unvalidated`. Artefakt musi mieć dokładny schemat
`fullmag.fem_gpu_execution_receipt.native_projection.v1`, projekcję Rust
`FemGpuExecutionReceipt.v1` i bezstratny handshake append-only ABI v1.
Wymaga jawnych `requested`, `resolved`, `executed`,
`execution_class=device_resident`, pełnej równości required/resolved/executed
device masks, zerowych host/unknown masks, `fallback_count=0`, kompletnych
liczników accepted/rejected/failed, `accounting_valid=true` oraz zerowych
compute H2D/D2H/host-sync. Artefakt i parity muszą mieć ten sam
`source_snapshot_sha256` oraz kompletną listę operator IDs wynikającą z
required mask. Brak receipt, source-hash mismatch, pole nieznane/niekompletne
albo `hybrid_cpu_poisson` oznacza fail-closed i nie zmienia statusu na
`production_executable` lub `validated`.

Canonical references:

- `docs/adr/0014-native-fem-backend-modularization.md`
- `docs/specs/native-fem-backend-architecture-v1.md`
- `docs/physics/0900-native-fem-operator-contracts-and-validation.md`
- `docs/reports/16.05.2026/fullmag_fem_cpu_validation_matrix.md`

Native FEM release documentation must use this minimum target as the first
qualified CPU FEM scope unless a narrower release note says otherwise:

```text
FEM CPU P1
no PBC unless feature-specific PBC gates pass
exchange
Zeeman
uniaxial anisotropy
cubic anisotropy after derivative tests
Poisson demag airbox with documented boundary limits
explicit RK fixed/adaptive with stop-reason telemetry
```

The following native FEM features may be executable in the current code, but
must not be described as `validated` until their feature-specific gates pass:

```text
Slonczewski STT
Zhang-Li STT
DMI interfacial/bulk
thermal noise
generalized/current-solution Oersted on FEM
two-way magnetoelasticity
high-order FEM
general FEM GPU parity
```

The thermal finite-`k` spectrum is source-visible for native FEM CPU double
time evolution on an open P1 tetrahedral mesh with a Brown bath. It reuses the
thermal LLG realization with no driven source and publishes the FFT of
cross-section magnetization probes. Statistical and managed-runtime
qualification remain open. See [thermal-noise physics](../physics/0406-thermal-noise.md#finite-fem-thermal-spectrum).

### Spin torque, transport, SHE, and dynamic Oersted M0–M3 overlay

The normative physics sources are 0960–0980 and the runtime target is
`docs/specs/spin-transport-runtime-contract-v1.md`. Existing rows below retain
their historical executable-slice meaning. They must not be widened by name:

The following rows are normative PR-00 snapshots. A row is identified by the
tuple `(capability_id, formula/operator/realization version, discretization,
device, precision, execution mode, workload)`, never by capability name alone.
An omitted tuple is `unsupported`.

PR-15 does not promote FDM GPU/FP64 M1. The bounded native charge-only slice
has an actual CUDA FV/CG/AMG implementation, an immutable snapshot, and an
exact-identity checkpoint contract proof, so the aggregate has
`implementation_state=partial`. The public `ProblemIR`--planner--runner path
now executes only the separately specified, bounded `CurrentTransport`
charge-only realization for FDM/CUDA/FP64/strict; steady spin, direct SHE,
mixing, and torque still have no CUDA realization. For
`transport.charge.ohmic`, `transport.spin.steady_drift_diffusion`,
`transport.spin.direct_she`, `transport.spin.mixing_conductance` i
`coupling.transport_llg.one_way`, the FDM/GPU/double/strict tuple remains
`semantic_only`, with `validation_state=unvalidated` and
`validated_workloads=[]`. Forced GPU remains fail-closed without CPU fallback
or reduced precision. Only the charge row has a partial implementation; the
other four capabilities do not inherit an executable state from it.

| Capability id | Version scope | Backend / device / precision / mode | Workload scope | Status | Promotion rule |
|---|---|---|---|---|---|
| `spin_torque.prescribed_sot` | `prescribed_sot.legacy_fullmag.v0` | FDM / CPU / double / strict | existing single-grid local SOT payload | `reference_executable` | compatibility only; no v1 or SHE claim |
| `spin_torque.prescribed_sot` | `prescribed_sot.legacy_fullmag.v0` | FDM / GPU / double or single / strict | existing single-grid native CUDA integrators | `production_executable` | compatibility only; no v1 or validated claim |
| `spin_torque.prescribed_sot` | `prescribed_sot.fullmag.v1` | FDM / CPU / double / strict | canonical signed-current macrospin and target-mask reference workload | `reference_executable` | independent SI/Gilbert algebra and CPU reference path pass; stage-time envelopes, nonlinear sweeps, and cross-backend qualification remain open |
| `spin_torque.prescribed_sot` | `prescribed_sot.fullmag.v1` | FDM / GPU / double / strict | canonical signed-current macrospin and target-mask workload | `production_executable` | managed CUDA FP64 eight-step CPU-reference trajectory and isolated `0.5×/1×/2×` target-mask scaling pass; FP32, nonlinear/stage-time, and qualification evidence remain open |
| `spin_torque.prescribed_sot` | `prescribed_sot.fullmag.v1` | FEM / CPU / double / strict | canonical signed-current macrospin, non-tabulated stage-time envelope, and target-node-mask one-step reference workload | `reference_executable` | managed MFEM CPU result matches an independent SI Heun oracle and Rust FEM reference for magnetization, `H_eff`, and max RHS at constant and sinusoidal stage times; event alignment, FEM multi-grid, long trajectory, and FEM↔FDM continuum qualification remain open |
| `spin_torque.prescribed_sot` | `prescribed_sot.fullmag.v1` | FEM / GPU / double / strict | canonical signed-current macrospin, non-tabulated stage-time envelope, target-node-mask one-step reference workload | `reference_executable` | managed CUDA interaction and native MFEM GPU steps match an independent SI Heun oracle and FEM CPU reference for `m`, `H_eff`, and max RHS at constant and sinusoidal stage times; event alignment/rollback, tabulated artifacts, FP32, long trajectories, multi-grid, and FEM↔FDM qualification remain open |
| `spin_torque.zhang_li` | `zhang_li.fullmag.v1` | FDM / CPU or GPU / any precision / any mode | canonical domain-wall/PBC workloads | `semantic_only` | signed-current, operator-version, convergence and lane parity gates; legacy executable slices are not v1 evidence |
| `spin_torque.zhang_li` | `zhang_li.mumax3.v1` + `zl_mumax3_central_v1` | FDM / CPU / double / strict | fixed-step MuMax3 Standard Problem 5 with explicit `converged_demag` reference and central-stencil oracle | `reference_executable`; validated workload | exact CPU/GPU schedule and full-field parity pass for `dt=1e-13 s` and `dt/2`; full field passes `1e-4` against MuMax3 `DemagAccuracy=24`; literal default-accuracy golden remains a separately visible failure |
| `spin_torque.zhang_li` | `zhang_li.mumax3.v1` + `zl_mumax3_central_v1` | FDM / GPU / double / strict | same fixed-step FP64 SP5 workload on native CUDA | `production_executable`; validated workload | device execution, executed-module provenance, full trajectory CPU↔CUDA parity and `converged_demag` reference pass; adaptive, FP32, other grids and `zhang_li.fullmag.v1` remain unvalidated |
| `spin_torque.zhang_li` | `zhang_li.mumax3.v1` + `zl_mumax3_central_v1` | FEM / CPU or GPU / any precision / any mode | MuMax3-compatible FDM-only operator | `unsupported` | planner fails closed; FEM uses `zhang_li.fullmag.v1` with `zl_central_reference_v1` instead |
| `spin_torque.slonczewski` | `slonczewski.fullmag.v2` + `slonczewski_thin_layer_homogenized.v1` | FDM / CPU / double / strict | canonical macrospin/current-scaling workloads | `reference_executable` | corrected hbar/e SI/Gilbert oracle, signed `J_n`, target mask, CPU regression gates, independent eight-step fixed-step trajectory prefixes, and bounded isolated 0.5×/1×/2× current-increment scaling; nonlinear current-sweep qualification remains open |
| `spin_torque.slonczewski` | `slonczewski.fullmag.v2` + `slonczewski_thin_layer_homogenized.v1` | FDM / GPU / single or double / strict | canonical macrospin/current-scaling workloads | `production_executable` | managed native CUDA descriptor, signed `J_n`, separate target mask, one-step FP64 CPU↔device parity, eight-step fixed-step trajectory parity, and bounded isolated 0.5×/1×/2× current-increment scaling pass; FP32, nonlinear current sweep, and qualification artifact remain open |
| `spin_torque.slonczewski` | `slonczewski.fullmag.v2` + `slonczewski_interface_flux.v1` | FDM / CPU or GPU / any precision / any mode | oriented interface flux | `unsupported` | fail in planning; no homogenized `1/t_F` substitution |
| `spin_torque.zhang_li` | `zhang_li.fullmag.v1` + `zl_central_reference_v1` | FEM / CPU / double / strict | canonical target-masked P1/lumped-projection operator | `reference_executable` | signed-current and independent algebraic oracle pass; domain-wall convergence and lane parity remain open |
| `spin_torque.zhang_li` | `zhang_li.fullmag.v1` + `zl_central_reference_v1` | FEM / GPU / double / strict | canonical target-masked operator | `unsupported` | fails closed before GPU provenance until an identical qualified device realization exists |
| `spin_torque.slonczewski` | `slonczewski.fullmag.v2` + `slonczewski_thin_layer_homogenized.v1` | FEM / CPU / double / strict | canonical target-masked local torque | `reference_executable` | signed `J dot n_stack`, explicit thickness and independent algebraic oracle pass; macrospin/current-scaling qualification remains open |
| `spin_torque.slonczewski` | `slonczewski.fullmag.v2` + `slonczewski_thin_layer_homogenized.v1` | FEM / GPU / double / strict | canonical target-masked local torque | `reference_executable` | managed one-step plus bounded eight-step fixed-step Heun FP64 CPU↔GPU parity, signed `J dot n_stack`, complete descriptor forwarding, current reversal, target-mask, and isolated tangential 0.5×/1×/2× current-scaling contracts pass; full integrator-family, multi-grid convergence, and cross-backend qualification remain open |
| `spin_torque.slonczewski` | `slonczewski.fullmag.v2` + `slonczewski_interface_flux.v1` | FEM / CPU or GPU / double / strict | oriented interface functional | `semantic_only` | planner and native import fail closed until a separate surface functional exists; bulk `1/t_F` lowering is forbidden |
| `transport.charge.ohmic` | `current_transport.fullmag.v1` + `fv_charge_harmonic_v1` or FEM operator | FDM/FEM / CPU/GPU / double / strict | M1 uniform/layered bar with declared BC/gauge | `semantic_only` | conservative solve, balance, convergence and managed lane evidence; bounded public FDM/CUDA charge-only E2E is tracked separately and does not widen this general tuple; zero-mean gauge, current-density electrodes, scaling, mesh convergence and production gates remain open |
| `transport.charge.magnetoresistive` | `transport_constitutive.reciprocal.fullmag.v1` | FDM/FEM / CPU/GPU / double / strict | M2 AMR/PHE/AHE and reciprocal workloads | `semantic_only` | complete material schema, positivity, Onsager and nonlinear gates |
| `transport.charge.magnetoresistive` | `transport_constitutive.reciprocal.fullmag.v1` + `fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1` | FEM / CPU / double / strict | bounded full-domain conforming H1/P1 M2 with uniform anisotropic charge tensor and Dirichlet voltage reference | `reference_executable` | managed planner, ABI, materialization, and native reciprocal-diagnostics tests pass; heterogeneous tensors, interfaces, nonlinear iteration, mesh convergence, GPU and production gates remain open |
| `transport.spin.steady_drift_diffusion` | `transport_constitutive.one_way.fullmag.v1` | FDM or FEM GPU / CPU or GPU / double / strict | M1 `spin_1d_diffusion_v1`, interface BC explicitly scoped | `semantic_only` | analytic profile, balance, convergence and managed lane proof |
| `transport.spin.steady_drift_diffusion` | `transport_constitutive.one_way.fullmag.v1` + `fv_spin_upwind_v1` | FDM / CPU / double / strict | M1 one-way structured-grid reference workflow with explicit six-face BC | `reference_executable` | runner-level charge/spin materialization and artifact tests pass; mixing/SML, GPU and cross-backend qualification remain open |
| `transport.spin.steady_drift_diffusion` | `transport_constitutive.one_way.fullmag.v1` + `fem_charge_spin_conforming_h1_p1.transparent.v1` | FEM / CPU / double / strict | full-domain conforming H1/P1, transparent interface, shared exact v1 linear policy | `reference_executable` | `implementation_state=executable`, `validation_state=algebra_validated`, scope `fem_cpu_double_conforming_h1_p1_transparent_m1`; analytic convergence and cross-backend qualification remain open; no fallback/degradation |
| `transport.spin.steady_drift_diffusion` | `transport_constitutive.reciprocal.fullmag.v1` + `fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1` | FEM / CPU / double / strict | bounded reciprocal M2 full-domain conforming H1/P1 block with no internal spin interfaces | `reference_executable` | uniform materials, Dirichlet charge reference, no reciprocal nonlinear policy, no LLG/Oersted stage coupling; native M2 diagnostics and fail-closed planner/runner tests pass; convergence and production remain open |
| `transport.spin.direct_she` | `transport_constitutive.one_way.fullmag.v1` | FDM or FEM GPU / CPU or GPU / double / strict | M1 `she_1d_film_v1` with declared BC | `semantic_only` | signed tensor-source oracle and charge-to-spin evidence |
| `transport.spin.direct_she` | `transport_constitutive.one_way.fullmag.v1` + `fv_spin_upwind_v1` | FDM / CPU / double / strict | M1 `she_1d_film_v1` structured-grid reference workflow with explicit insulating spin BC | `reference_executable` | runner-level signed `sinh/cosh` profile, charge-current, residual, spin-balance and three-resolution h-refinement gates pass; BORIS executable parity and FDM/FEM continuum comparison remain open |
| `transport.spin.direct_she` | `transport_constitutive.one_way.fullmag.v1` + `fem_charge_spin_conforming_h1_p1.transparent.v1` | FEM / CPU / double / strict | same transparent conforming H1/P1 M1 reference slice | `reference_executable` | emits revisioned canonical transport quantities; signed vector-profile, residual and three-mesh h-refinement gates pass in the managed native contract; cross-backend continuum, BORIS parity and production qualification remain open |
| `transport.spin.direct_she` | `transport_constitutive.reciprocal.fullmag.v1` + `fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1` | FEM / CPU / double / strict | bounded reciprocal M2 direct-SHE source coupled to the iSHE charge block | `reference_executable` | executable native reciprocal block and diagnostic identity pass; Onsager/dissipation sweep, reciprocal mesh convergence, FDM/FEM common-limit, BORIS parity, GPU and production gates remain open |
| `transport.spin.inverse_she` | `transport_constitutive.reciprocal.fullmag.v1` | FDM / CPU / double / strict | bounded four-cell homogeneous M2 manufactured state with specified charge and spin potentials | `reference_executable` | engine constitutive oracle plus runner/ProblemIR materialization, simultaneous iSHE/direct-SHE channels, residual and balance gates; Onsager sweep, nonlinear/heterogeneous/interface, BORIS inverse parity, FEM/GPU and production gates remain open |
| `transport.spin.inverse_she` | `transport_constitutive.reciprocal.fullmag.v1` | FDM/FEM / CPU/GPU / double / strict | broader M2 reciprocal benchmark | `semantic_only` | Onsager, dissipation, nonlinear-coupling and cross-backend gates |
| `transport.spin.inverse_she` | `transport_constitutive.reciprocal.fullmag.v1` + `fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1` | FEM / CPU / double / strict | bounded full-domain M2 iSHE feedback with explicit anisotropic tensor and Dirichlet voltage reference | `reference_executable` | ABI nested-prefix, planner materialization, and managed native reciprocal-diagnostics tests pass; this is not validated and excludes heterogeneous/interface/nonlinear/GPU/production workloads |
| `transport.spin.mixing_conductance` | `magnetoelectronic.fullmag.v2` | FDM/FEM / CPU/GPU / double / strict | `mixing_flux_balance_v2` | `semantic_only` | oriented two-trace law, backflow and torque balance; old v1 is read-only |
| `transport.spin.memory_loss` | `sml_reservoir.fullmag.v2` | FDM CPU reference / double / strict | `sml_reservoir_balance_v2`, `sml_reservoir_entropy_v2` | `reference_executable` | statically eliminated local reservoir, trace/power artifact and balance gate are executable in the bounded FDM M2 reference lane; native production, FEM and GPU remain unsupported |
| `transport.spin.transient_drift_diffusion` | `coupled_imex_ark2.v1` | FDM / CPU / double / strict | single-grid one-way M3 decay/order/restart workloads | `reference_executable` | qualified by canonical Python authoring at 300 K through public ProblemIR planning, runner artifacts, and a separate built `fullmag resume-json` process in `just verify-fdm-transient-spin-m3-reference`; API restore does not auto-relaunch the separate CLI process |
| `transport.spin.transient_drift_diffusion` | `coupled_imex_ark2.v1` | FDM GPU and FEM CPU/GPU / double / strict | M3 decay/order/restart workloads | `semantic_only` | no public executable realization or qualification workload |
| `field.oersted.dynamic` | `current_transport.prescribed_density.legacy_fullmag.v0` + `oersted_analytic_cylinder.v1` or `oersted_direct_biot_savart.v1` | FDM / CPU / double / strict | documented prescribed-current single-grid cylinder/midpoint slices only | `reference_executable` | bounded legacy execution; no canonical v1 closure, cadence, FFT, or H(curl) inference |
| `field.oersted.dynamic` | `current_transport.prescribed_density.legacy_fullmag.v0` + `oersted_analytic_cylinder.v1` or `oersted_direct_biot_savart.v1` | FDM / GPU / double or single / strict | documented prescribed-current single-grid native CUDA cylinder/midpoint slices only | `production_executable` | executable is not `validated` and is not the M1 FFT realization |
| `field.oersted.dynamic` | `current_transport.prescribed_density.legacy_fullmag.v0` + `oersted_analytic_cylinder.v1` or `oersted_direct_biot_savart.v1` | FEM / CPU or GPU / double / strict | documented prescribed-current native FEM cylinder/midpoint slices only | `production_executable` | executable is not canonical v1 or general H(curl)/airbox validation |
| `field.oersted.fdm_fft` | `fdm_oersted_cell_integrated_open.v1` + `oersted_fdm_fft_open.v1` | FDM / CPU or GPU / double / strict | M1 closed open-boundary circuit | `semantic_only` | direct cell-integrated oracle and convergence |
| `field.oersted.fem_direct_quadrature` | `fem_conservative_current_rt0_view.v1` + optional `fem_closed_current_extension.v1` + `fem_oersted_direct_tetra_quadrature.v1` + `oersted_direct_biot_savart.v1` | FEM / CPU / double / strict | small M1 volumetrically closed tetrahedral circuit or meshed lead extension; analytic return is a separate OE-F1-only additive realization | `semantic_only` | OE-T0/OE-F1 native publication and managed CPU fixture pass; bounded `steady_source_invariant.v1` exact-key cache and runner checkpoint/rollback contract exist for one-way `closed_geometry`, but native RK/FSAL callback, external-lead, OE-F2 normal runtime, GPU, cross-backend and production gates remain open |
| `field.oersted.fem_vector_potential` | `fem_conservative_current_rt0_view.v1` + optional `fem_closed_current_extension.v1` + `fem_oersted_hcurl_h1_gauge.v1` + `oersted_fem_vector_potential.v1` | FEM / CPU or GPU / double / strict | M1 volumetrically closed conductor+lead circuit contained in airbox; analytic return unsupported | `semantic_only` | Append-only OE-F2 ABI/native publication and managed CPU fixture pass on the exact immutable RT0 view, including A/gauge, compatible B/H and residual certificate; normal-runtime IR/planner method selection, stage LLG publication, exact-sequence/topology/direct-oracle/airbox/device gates and production qualification remain open; zero-mean is separate |
| `coupling.transport_llg.one_way` | `transport_constitutive.one_way.fullmag.v1` | FDM/FEM / CPU/GPU / double / strict | M1 stage-consistent LLG workloads | `semantic_only` | accepted-state equality and temporal-order proof |
| `coupling.transport_llg.bidirectional` | `transport_constitutive.reciprocal.fullmag.v1` | FDM/FEM / CPU/GPU / double / strict | M2 nonlinear stage solve | `semantic_only` | residual/LTE, rejection and rollback proof |

No PR-00 documentation change promotes a runtime lane. `validated` always
requires a named workload, discretization, device, precision, boundary scope,
artifact hash, and the applicable managed-runtime gate.

### Multilayer MTJ stack, tunnel barrier, external circuit, and electrical sweep overlay

Normative physics: `docs/physics/1010`–`1050`. Governing ADRs: `docs/adr/0088`, `0089`. Runtime contract: `docs/specs/mtj-dynamics-runtime-contract-v1.md`. Clean-tree qualification matrix: [`docs/validation/mtj-qualification-matrix.md`](../validation/mtj-qualification-matrix.md). On clean commit `c3c8642eb27c4ca3cfc7e0bf9094ce562afbe9e1` (`NVIDIA GeForce RTX 3080`, `FULLMAG_REQUIRE_CUDA_TESTS=1`), all 11 solver/physics MTJ capabilities (`M1`–`M3.3`, `22/22` native CPU+GPU `--release` suites) passed and are promoted to `production_executable` / `partial_production_executable` (`physics_validated`); M3.4 Control Room UI remains `implemented` (`unvalidated`) until live headless Chromium CI `smoke:mtj-authoring-ui` lands in Stage 2, and forced GPU / `FP32` / granular AF / deferred topologies fail closed with zero CPU fallback.

| Capability id | Version scope | Backend / device / precision / mode | Workload scope | Status | Promotion rule |
|---|---|---|---|---|---|
| `mtj.interlayer_exchange` | `interlayer_exchange_bilinear_biquadratic.fullmag.v1` | FDM/FEM / CPU/GPU / double / strict,extended | SAF AFM ($J_1<0$), composite FL FM ($J_1>0$), biquadratic ($J_2$) | `production_executable` (`physics_validated`, `M1`/`M2` `c3c8642eb27c`) | Verified in `MTJ-EV-M1-1-SAF-B1` & `MTJ-EV-M2-1-B1-FEM-SAF`; INL `1050` B1 spin-flop & B2 $R(H)$ |
| `mtj.exchange_bias` | `exchange_bias_unidirectional.fullmag.v1` (rotatable AF deferred) | FDM/FEM / CPU/GPU / double / strict,extended | IrMn/CoFe30 static unidirectional pinning (`EB-1`); `GranularThermalAf`/`MauriDomainWall` fail closed | `production_executable` (`physics_validated`, `EB-1`, `c3c8642eb27c`) | Verified in `MTJ-EV-M1-1-SAF-B1` & `MTJ-EV-M2-1-B1-FEM-SAF`; granular/rotatable AF deferred & fail closed |
| `mtj.interfacial_pma_vcma` | `interfacial_pma_vcma.fullmag.v1` | FDM/FEM / CPU/GPU / double / strict,extended | MgO/CoFeB surface $K_s$ + bias-coupled $\xi_{\mathrm{VCMA}}\Delta\Phi/t_{\mathrm{MgO}}$ | `production_executable` (`physics_validated`, `c3c8642eb27c`) | Verified across `MTJ-EV-M1-1-SAF-B1`, `M1-2-TRANSPORT-CIRCUIT`, `M2-1-B1-FEM-SAF`, `M2-2E-FEM-GPU-PARITY` |
| `mtj.tunnel_barrier.charge_stt` | `tunnel_barrier_bdr_torkance.fullmag.v1` + `mtj_tier1_ohm_robin_tunnel.v1` | FDM / CPU/GPU / double / strict,extended | Variable-$dz$ multilayer FVM charge + MgO Robin $g(\theta,\Delta\Phi)$ + dynamic-RL DL/FL STT | `production_executable` (`physics_validated`, `c3c8642eb27c`) | Verified on RTX 3080 (`MTJ-EV-M1-2-TRANSPORT-CIRCUIT`, `B2`, `B4`, `B6`); flux balance $\le 10^{-10}$, `0` warm transfers |
| `mtj.tunnel_barrier.charge_stt` | `tunnel_barrier_bdr_torkance.fullmag.v1` + `fem_charge_tunnel_broken_h1_robin.v1` | FEM / CPU/GPU / double / strict,extended | Broken-$H^1$ subdomain-$P_1$ Robin jump (`Formulation 2A`) + `mixed_certificate_v3` | `production_executable` (`physics_validated`, `c3c8642eb27c`) | Verified on RTX 3080 (`MTJ-EV-M2-2A..2E`, `M3-1C`); `cuDSS`/PCG+AMG parity & FDM↔FEM parity |
| `mtj.tunnel_barrier.volumetric_ref` | `fem_charge_tunnel_volumetric_sigma.v1` | FEM / CPU/GPU / double / strict,extended | Explicit opt-in Tier-2 Fiorentini comparative reference (`Formulation 2B`) | `partial_production_executable` (`physics_validated` opt-in FEM, `c3c8642eb27c`) | Verified in `MTJ-EV-M3-1B-VOLUMETRIC-2B` (`4/4` PASS); FDM/`Relaxation`/`auto` fail closed or never select implicitly |
| `mtj.external_circuit` | `mtj_circuit_lumped_dae.fullmag.v1` (`4T`, `2T+FL`, `series_rectenna`) | FDM/FEM / CPU/GPU / double / strict,extended | Native per-RK-stage circuit DAE + multi-source pillar/field-line Oersted superposition | `production_executable` (`physics_validated`, `c3c8642eb27c`) | Verified on RTX 3080 (`MTJ-EV-M1-2-TRANSPORT-CIRCUIT`, `B4`, `B6`, `M2-2D/2D2/2E`, `M3-1A`) |
| `mtj.voronoi_granular` | `voronoi_granular_field.v1` + `Sampled` `Ku1`/`AnisotropyAxis` | FDM/FEM / CPU/GPU / double / strict,extended | Polycrystalline pinning grains, inter-grain $A_{\mathrm{ex}}$, core-local $E_{\mathrm{core}}$ ($T=0$ & $T=300\;\mathrm{K}$) | `production_executable` (`physics_validated`, `c3c8642eb27c`) | Verified across all 4 lanes at $T=0$ (`MTJ-EV-M3-2A/2B/2C`) and $T=300\;\mathrm{K}$ (`MTJ-EV-M3-3B/3C`) |
| `mtj.sweeps_and_observables` | `mtj_iv_sweep_stage.v1`, `mtj_rf_frequency_sweep_stage.v1`, `mtj_bias_current_sweep_stage.v1`, `QuantityId` electrical/vortex additions | FDM/FEM / CPU/GPU / double / strict,extended | Electrical $R(H)$, $I(V)$ breakdown watch, lock-in $V_{\mathrm{rec}}$, online $(x_c, y_c, P, C)$, $E_{\mathrm{core}}$, 2D spatial FFT | `production_executable` (`physics_validated`, `c3c8642eb27c`) | Verified across `MTJ-EV-M1-2-B2/B3/B4/B6`, `MTJ-EV-M2-2D2`, and `MTJ-EV-M2-2E-FEM-GPU-PARITY` |
| `mtj.control_room_authoring_and_analysis` | `mtj-authoring-parameter-parity-v1` + OpenAPI v2 MTJ model/analysis endpoints | Control Room API v2 + UI / FDM & FEM planning & authoring | Tunnel barrier, exchange bias, interfacial anisotropy/VCMA, and external circuit CRUD + clone-only validate + Python round-trip export; electrical hysteresis channels, I-V / bias / spin-diode charts, and shared 3D/2D vortex-core & spatial-FFT overlays | `implemented` (`unvalidated`; API/4L-parity/Vitest receipts PASS) | Clean-tree `MTJ-EV-M3-4-API-V2` (5/5), `MTJ-EV-M3-4-AUTHORING-PARITY` (5/5, 0 skipped), `MTJ-EV-M3-4-CONTROL-ROOM-UI` (22/22) PASS on `c3c8642eb27c`; CI live Chromium smoke pending Stage 2 |

### FDM periodic demagnetization boundary semantics

The FDM CPU reference and CUDA production lanes share one resolved boundary
realization.  A demagnetization request with any periodic local axis and
`pbc.demag = "open"` is unsupported and fails in planning; it must not be
silently interpreted as truncated images by one lane.  Legal periodic demag
resolves to `PeriodicTruncatedImages { image_counts }` with the same image
counts on CPU and CUDA.  Requested policy and resolved realization are both
published in artifact metadata.

Capability changes for those features must update both the capability row and
the relevant physics note with units, field/torque interpretation, validation
coverage, and known limits.

## Bloch dynamic-matrix eigenmodes

| Study | FDM CPU | FDM GPU | FEM CPU | FEM GPU |
|---|---|---|---|---|
| [BDMM](../physics/0854-bloch-dynamic-matrix.md) | FP64 reference, periodic x, invariant y, open layered z, conservative modes, full or reduced Fourier and thickness basis | Unsupported | Strict FP64, periodic 3D P1 tetrahedra, full tangent basis, signed path, frequency window, consistent-mass harmonic weights | Unsupported |

The study requests CPU double explicitly. The returned spatial weights do
not include excitation, linewidth or detector response. Timings and
convergence depend on the basis, grid, equilibrium and sampled path.

The FEM implementation uses a certified equilibrium. With demagnetization,
one or two Cartesian periods close the shared magnetic and air mesh.
Without demagnetization, one to three independent translations and uniform
magnetic saturation are required. The magnetic-only assembly uses dense
matrices. Extended mode, hybrid execution, grid truncation and device
fallback are unavailable for FEM BDMM.

Serial FEM CPU airbox paths may reuse the magnetic block before Bloch
reduction when all assembly inputs agree. In a best-effort frequency window
with 1–8 requested modes and more than 256 complex magnetic degrees of
freedom, the undamped real PETSc and MUMPS solver can also use the previous
modes to build a new trial space. It checks the interval count and full
equations before accepting the result. The first point, zero phase and
uncertified samples retain their full solves. This is automatic and leaves
the requested solver, mesh, number of bands and output contract unchanged.

## Drive / STNO alignment slice

The following status statements are intentionally explicit because older docs and examples drifted:

| Feature | Status summary | Alignment note |
|---|---|---|
| `OerstedCylinder` on FDM and MFEM FEM | `reference_executable` on CPU FDM, `production_executable` on GPU FDM plus MFEM/libCEED/hypre CPU and MFEM/libCEED/CUDA GPU FEM for constant / sinusoidal / pulse envelopes | `piecewise_linear` is still rejected on the public planner path. The FDM status covers current single-grid lanes; public multilayer FDM rejects Oersted terms until staged CPU/GPU multilayer RHS coverage exists. |
| `OerstedField(model="from_current_solution")` for cylindrical `prescribed_density` sources | `reference_executable` on CPU FDM, `production_executable` on GPU FDM plus MFEM/libCEED/hypre CPU and MFEM/libCEED/CUDA GPU FEM | Executable only for `CurrentTransport(model="prescribed_density")` with cylindrical `solve_region` and axis-aligned current; planner lowers to the exact infinite-cylinder Oersted realization. The FDM status covers current single-grid lanes; public multilayer FDM rejects Oersted terms until staged CPU/GPU multilayer RHS coverage exists. |
| `OerstedField(model="from_current_solution")` for general `prescribed_density` sources | `reference_executable` on CPU FDM, `production_executable` on GPU FDM plus MFEM/libCEED/hypre CPU and MFEM/libCEED/CUDA GPU FEM | Non-cylindrical prescribed-current sources lower to a midpoint Biot-Savart `H_oe(x)` realization with explicit provenance. The current FDM slice is still single-body and capped by planner source-cell count, but both CPU reference and native CUDA now execute the resulting per-cell field. Public multilayer FDM rejects Oersted terms until staged CPU/GPU multilayer RHS coverage exists. |
| `CurrentTransport(model="prescribed_density")` | `reference_executable` on CPU FDM, `production_executable` on GPU FDM plus MFEM/libCEED/hypre CPU and MFEM/libCEED/CUDA GPU FEM | Emits `current_transport/<name>.json` as an auxiliary artifact. On single-grid FDM and MFEM FEM it can bind named current sources into OerstedField and prescribed Slonczewski / Zhang-Li torque modules. Public multilayer FDM rejects Oersted and spin-torque/current bindings until staged CPU/GPU multilayer RHS coverage exists. |
| `SlonczewskiSTT` / `ZhangLiSTT` | Version-dependent; see tuple rows above | Legacy FDM and FEM executable labels apply only to `*.legacy_fullmag.v0` and remain compatibility behavior. Canonical FDM GPU now executes the target-masked `slonczewski.fullmag.v2` thin-layer descriptor with managed one-step and eight-step fixed-trajectory FP64 CPU↔device parity plus bounded isolated 0.5×/1×/2× current-increment scaling, but is not `validated`; FP32 and nonlinear current-sweep qualification remain open. Canonical FEM CPU double/strict implements target-masked `slonczewski.fullmag.v2` thin-layer and `zhang_li.fullmag.v1` central-reference contracts as `reference_executable`, not `validated`. Canonical FEM GPU is now `reference_executable` for bounded one-step and eight-step fixed-step Heun FP64 descriptor/mask/reversal/trajectory parity plus isolated tangential 0.5×/1×/2× current scaling, not production or validated; full integrator-family, multi-grid, and cross-backend parity remain open. Interface-flux Slonczewski rejects rather than bulk-lowering. Public multilayer FDM and the Rust FEM reference runner remain unsupported as previously documented. `slonczewski.fullmag.v1` is read-only provenance. |
| `SlonczewskiSTT(time_expression)` | Single-grid FDM CPU reference and CUDA FP64 RK45, explicit `extended` mode | **implemented in source; qualification pending** | Constant-current path is unchanged. The expression multiplies canonical `current_density` at each global physical RK stage time. Heaviside use requires declared absolute `event_times_s`; CPU and CUDA align to those events and apply matching one-sided endpoint values. Strict/FP32/non-RK45/multilayer/active-relaxation/coupled-transport plans fail closed. No managed, browser, parity, or scientific qualification is claimed. |
| `examples/stno_vortex_ref_minimal.py` | `reference_executable` on the reference FDM lane | This is the canonical minimal STNO benchmark; full solver CI validation remains separate work. |
| `examples/stno_vortex_mtj_workflow.py` | non-canonical workflow example | Do not treat this generated workflow as the golden benchmark. |
| Artifact-backed STNO report | `validated` on the reference FDM lane | Uses real solver artifacts, not synthetic demonstration data, and has regression coverage for the analysis path. |
| FEM periodic / Floquet spin-wave support | `partial_production_executable` for k=0 static-periodic driven response on native FEM CPU and native FEM GPU magnetic slices, with ordinary k=0 demag supplied by the backend demag-tangent provider; narrow CPU/GPU nonzero-k Floquet no-demag phase projection; `semantic_only`/`unsupported` for broader Floquet lanes | Static-periodic response requires `mesh.periodic_node_pairs` plus boundary-pair metadata with translation/tolerance diagnostics, and stays separate from full nonzero-k Floquet/Bloch demag support. The current CPU/GPU static-periodic response can run on a magnetic-body mesh or on the compacted magnetic slice extracted from a shared-domain airbox mesh; dynamic demag on GPU is a hybrid CUDA local/exchange plus backend demag-provider path, not device-resident periodic Poisson. The current driven Floquet no-demag slice phase-projects the complex response block for local terms plus a supplied exchange-edge tangent operator; the high-level planner/runner can reach it for complete pair metadata and Bloch-phased tangent drive when demag and DMI are not requested. It is not periodic demag, full periodic exchange-graph assembly, periodic Poisson, or production k-path response. Floquet dynamic demag remains gated. |
| FEM eigen equilibrium import for STNO parity | `semantic_only` | Do not describe as end-to-end public STNO support yet. |
| FEM eigen frequency-window target | `semantic_only` for public authoring; `implementation_state=source_visible`, `validation_state=unvalidated` for production selected-spectrum qualification | Intended public contract: `frequency_min_hz`, `frequency_max_hz`, and `count` as max returned modes in the interval. The native CPU Schur and GPU PETSc/SLEPc adapters implement the managed real-scalar `real_frequency_rotated` pencil with `tau=omega_target`, original-block residual certification, and explicit requested/resolved provenance. Current managed production evidence is still bounded/stale relative to the dirty recovery snapshot, so no COMSOL-class large-object or production capability claim is legal. |
| FEM modal interior-window eigensolve | `source_visible`; `implementation_state=source_visible`, `validation_state=unvalidated`, `validated_workloads=[]` | This row is the modal `modal_eigen` product only. `Eigenmodes` uses `L q = lambda B_alpha q`, `lambda=i omega`, tangent variables, and explicit interval targets such as `frequency_min_hz` / `frequency_max_hz`. For the strict P1/double `periodic_airbox_k0` request, planner provenance preserves requested device/precision/engine and resolves exactly one CPU `k0_poisson_airbox_cpu_schur_slepc` or GPU `gpu_modal_device_krylov` engine. The GPU token names the device-resident modal lane; `k0_poisson_airbox_gpu_petsc_slepc` remains native adapter provenance only. Explicit CPU/GPU requests never use a hidden override or fallback. Materialized descriptor dimensions at or below 1024 are `validation_only`; production uses `matrix_free_schur_selected_spectrum` and requires a measured `operator_dimension > 1024`. The future non-promotional catalog bindings are `modal_cpu_k0_periodic_airbox_real_shared_domain.production` and `modal_gpu_k0_periodic_airbox_scalable.production`. The source implements the rotated real-frequency target, shared-domain assembler, Schur reduction, and original-block residuals, but no executable or validated scope is promoted until fresh managed CPU/GPU convergence, performance, DOD, and browser evidence pass. Its status does not promote driven response. Synthetic Poisson-airbox algebra oracles remain non-production: `assembly_kind=synthetic_algebraic_oracle` must keep `production_periodic_airbox_claim=false` until a real shared-domain FEM assembly is validated. |
| FEM relax-to-modal certified handoff | `source_visible`; `implementation_state=source_visible`, `validation_state=unvalidated`, `validated_workloads=[]` | `CertifiedFemEquilibriumFields.v1` and accepted completion transport exist in source, but the expanded handoff is still labeled `AcceptedFemRelaxStageHandoff.v2` and target-only signatures do not certify source material, static physics, or static BC identity. Production requires frozen-v2 migration to `AcceptedFemRelaxStageHandoff.v3`, separate source-equilibrium and modal signatures, `LinearizationState.v7`, `equilibrium_artifact.v8`, negative mutation tests, and fresh managed relax-to-eigen evidence. This row does not promote the CPU or GPU modal solver rows; `executable_scope` and `validated_scope` remain null. |
| FEM Poisson-airbox K0 modal algebra oracle | `source_visible`; `implementation_state=executable`, `validation_state=algebra_validated`, `validated_scope=tiny synthetic full-descriptor fixtures` | `assembly_kind=synthetic_algebraic_oracle` exercises descriptor, Schur reconstruction, sign, and verifier algebra only. It is not a publishable physical reference lane, cannot carry `production_periodic_airbox_claim=true`, and does not qualify real MFEM weak-form assembly, mesh convergence, or production Poisson physics. |
| FEM open Robin airbox K0 modal | `source_visible` for GPU; `validation_state=unvalidated` | Strict FEM P1/double uses identity classes and Robin on the full exterior. Explicit GPU selects `gpu_modal_device_krylov`. A managed runtime built with cuDSS resolves this scope to `k0_poisson_airbox_gpu_augmented_cudss` and requires measured V20 execution evidence. Auto selects CPU. Explicit GPU rejects unavailable execution without fallback. Qualification requires matching CPU/GPU residual, frequency, mode-profile and refinement evidence. |
| FEM Poisson-airbox K0 modal CPU production | `source_visible`; `implementation_state=source_visible`, `validation_state=unvalidated` | Future scope `modal_cpu_k0_periodic_airbox_real_shared_domain.production` is a non-promotional catalog binding. The public `BiasFieldSweep` is a physical Python/`ProblemIR`/planner/runner request, while Kittel is postsolve-only. Request/shared-payload ABI v19 with frozen by-value result ABI v18 imports a backend-neutral descriptor without preassembled `A_qq`; `assemble_native_magnetic_a_qq` owns bounded P1 `tet4|prism6` exchange and certificate-consistent field assembly on the native MFEM mesh, with anisotropy/DMI unavailable and dynamic demag in the mixed Schur blocks. Materialized dimensions at or below 1024 remain validation-only; production requires measured greater-than-1024 matrix-free selected-spectrum evidence. Fresh request-v19/result-v18 managed CPU sweep convergence/parity, the certified handoff row above, and complete DOD evidence are still required; `executable_scope` and `validated_scope` remain null. |
| FEM GPU Poisson-airbox scalable shared-domain modal | `source_visible`; `implementation_state=source_visible`, `validation_state=unvalidated` | Future scope `modal_gpu_k0_periodic_airbox_scalable.production` is a non-promotional catalog binding. The PETSc/SLEPc CUDA adapter and two-pass window certificate are source-visible, and the public physical sweep preserves requested GPU intent without fallback. Materialized dimensions at or below 1024 are validation-only and cannot qualify this scope. No current-snapshot request-v19/result-v18 managed execution proves a measured `operator_dimension > 1024` on `matrix_free_schur_selected_spectrum`, device residency, persistent EPS/ST/KSP/BV ownership, allocation/transfer bounds, matrix-free convergence or K0-3 parity. The caller-sized v20 attestation currently reports measurement unavailable. `executable_scope` and `validated_scope` remain null until the certified handoff, fresh managed GPU, browser and DOD gates pass. |
| FEM GPU Poisson-airbox dense G5a oracle | `source_visible`; `implementation_state=executable`, `validation_state=algebra_validated`, `validated_scope=bounded one-thread dense GPU fixture` | The truthful lane is `gpu_dense_modal_validation`. It is a separate validation oracle, not the production shared-domain adapter; it is one-shot and non-scalable and cannot emit a broad `gpu_device_resident_modal_eigensolver=true` claim. The `gpu_dense_k0_macrospin_modal_eigen` cuSolverDN exception remains limited to the no-demag macrospin scope. |
| FEM modal k-path dispersion | `reference_executable` for the CPU reference/MVP modal artifact lane; `partial_production_executable` for the managed native CPU selected-spectrum no-demag `Full2x2` Floquet k-path slice and for the gamma-equivalent production CPU provenance bridge; `partial_production_executable`/validated for the managed native GPU K0 no-demag macrospin/Kittel slice only | COMSOL-style nonzero-k dispersion maps to `Eigenmodes` over a Floquet/Bloch k path, not to driven `FrequencyResponse`. `/v2/sessions/current/analysis/frequency-domain/manifest.v1` exposes `capabilities.dispersion.reference_cpu`, `capabilities.dispersion.production_cpu`, `capabilities.dispersion.production_cpu_gamma_k_path`, and `capabilities.dispersion.production_gpu`: the reference CPU lane can emit spectrum, branches, `dispersion.csv`, and mode-field artifacts; `production_cpu_gamma_k_path` proves only that legal gamma-equivalent samples can preserve selected-spectrum production CPU provenance through the multi-k orchestrator; `production_cpu` is the managed native CPU selected-spectrum nonzero-k Floquet slice with labelled Bloch/Floquet tangent payloads, `lambda_eq_i_omega`, `exp_i_omega_t`, persisted mode-field payloads, and analytic/reciprocal exchange-only gates; and `production_gpu` is currently limited to the K0 no-demag macrospin/Kittel validation lane using `gpu_dense_k0_macrospin_modal_eigen` with cuSolverDN dense generalized solve, `device_residency=gpu_device_resident`, and no CPU fallback. Dynamic demag-k ma trasę FEM CPU `FloquetAirbox` Schur/SLEPc. Aktualny wąski dowód to baseline15 DE od −25 do +25 rad/µm: 14 rzeczywiście zaakceptowanych nonzero-k z managed #228 oraz Γ selected-only z #227; osobno zaakceptowano dwa dodatnie refinements air growth1,15 przy +10/+25. Residuale, szwy i potencjał tych punktów przeszły kontrole; wyniki zachowują `completed_unqualified`, a szeroki scope pozostaje `validation_state=unvalidated`. To nie jeden zakończony native signed15 sweep ani kwalifikacja zbieżności/adaptive parity/GUI/COMSOL A1. [Raport baseline15](../raports/2026-10-04-de-signed15-runtime.md) i [raport air refinement](../raports/2026-10-04-de-air-grading-two-points.md) wiążą źródła i ograniczenia. Ścieżka CPU obejmuje jednorodne $K_{u1}$ ze stałą osią dla zachowawczego eigensolve bez prądu. Zakres i kryteria weryfikacji opisuje [kontrakt 0828](../physics/0828-fem-frequency-domain-floquet-demag.md#floquet-cpu-uniform-ku1). Wcześniejsze dwa punkty #203 oraz nieudana para ±2 są historią, nie bieżącym brakiem wyniku nonzero-k. Nonzero-k Floquet GPU modal operators and broader sparse/matrix-free Floquet validation remain gated. The driven-response GPU Floquet smoke must not be reused as modal dispersion proof. |
| Adaptacyjne procesy niezależnych k FEM CPU | `source_visible`; managed runtime i browser/parity `NOT VERIFIED` | Polityka wykonania z [ADR 0034](../adr/0034-adaptive-dispersion-process-pool.md) i planu adaptacyjnego, bez zmiany fizyki z noty 0830. Brak polityki zachowuje serial. Jawne adaptive wymaga FEM CPU oraz niezależnych próbek na wspólnej certyfikowanej równowadze; continuation pola i GPU nie otrzymują cichego CPU fallbacku. Cel CPU/RAM steruje dopuszczaniem procesów wewnątrz faktycznego przydziału cgroup/HPC. Requested policy, resolved allocation i powody wstrzymania muszą pozostać w provenance. Samo ustawienie UI/Python nie promuje kwalifikacji dyspersji. |
| Równowaga i RF z `lagrange_consistent` | `source_visible`, walidacja całej ścieżki `NOT VERIFIED` | [Nota 0700](../physics/0700-frequency-domain-linearized-llg.md) i [ADR 0094](../adr/0094-fem-magnetization-order.md). Tylko FEM CPU FP64, Tet4 afiniczne i Q2, jeden materiał, swobodna wymiana, otwarty Poisson P2 z Dirichletem lub stałym Robinem, `tangent_newton` i jedna częstotliwość `lagrange_direct_fp32`. RF wymaga zgodnego poprzednika i powtórnej kontroli momentu. FDM, GPU, dynamika czasowa i mody własne poza zakresem. |
| Odpowiedź wymuszona z magnetyzacją P2 w Accepted Study | `source_visible`, walidacja całej ścieżki `NOT VERIFIED` | [Model i baza Bernsteina](../physics/0700-frequency-domain-linearized-llg.md). Jawne FEM CPU, double, strict, Tet4, Γ, swobodne brzegi, jednorodny materiał i wymuszenie. Źródło `Provided` może otrzymać pełny stan od poprzedniego etapu Relax przez `final_state`. Wymagane są współczynniki na wierzchołkach i krawędziach. Odczyt w widoku liniowym korzysta z osobnego śladu wierzchołkowego. Obsługa `RelaxedInitialState`, GPU i periodyczności w P1 nie rozszerza zakresu P2. |
| Jawna korekta z potencjałem w wymuszonym RF | `source_visible`, skala Ni‑28 `NOT VERIFIED` | [Kryteria numeryczne](../physics/0700-frequency-domain-linearized-llg.md). P2 na geometrii Q2, FEM CPU double, Γ, jeden materiał, wspólne powietrze i jedna częstotliwość. `bernstein_poisson` oznacza cykl dwupoziomowy, `bernstein_poisson_ras` nakładające się podobszary, a `bernstein_poisson_fp32` jeden pełny rozkład w pojedynczej precyzji. Dwie ostatnie opcje wymagają oneMKL. Operator i odbiór wyniku pozostają w FP64. Budżet korekty jest oddzielny od baz GMRES. |
| FEM driven frequency response | `partial_production_executable` for the native FEM CPU gamma/free-boundary, k=0 static-periodic magnetic/compacted shared-domain, diagnostic `periodic_airbox_k0` Schur/provider, and no-demag nonzero-k Floquet phase-projection slices; `partial_production_executable` for the native FEM GPU gamma/free-boundary, k=0 static-periodic magnetic/compacted shared-domain, guarded `gpu_sparse_direct` (`cuDSS`) direct sparse lane for open/no-demag/`periodic_airbox_k0` Poisson sweeps, narrow `periodic_airbox_k0` Schur/provider slice with GPU demag tangent-with-potential provider, and no-demag nonzero-k Floquet phase-projection slice; explicit `DenseReference` is `unsupported` (no dense LLG assembly) | This row is the driven `driven_response` product only. `Frequency Response` solves the unified causal linearized LLG system `(i sigma_conv omega M - A) q = b` (with `M = [[1, alpha], [-alpha, 1]]`, ABI v16 `fullmag_fem_frequency_domain_solve_driven_response_v16`, v15 without the full RF field norm) at requested frequencies. Its status does not promote modal eigensolve. The CPU/GPU slices include exact P1 FEM exchange stiffness with nodal volume scaling (`a_field` supported), Zeeman, full static equilibrium restoring field `-(m0 . H_eff0) I`, uniaxial anisotropy (`H_k [u u^T - (u.m0)^2 I]`), uniform or nodal damping, ordinary k=0 dynamic demag through a backend demag-tangent provider (or direct coupled Poisson CSR blocks in `gpu_sparse_direct` / cuDSS with P2 `ess_tdofs`, `IR_N_STEPS=4`, and adaptive Ruiz re-equilibration), and P1 interfacial/bulk DMI for open/gamma and k=0 static-periodic magnetic slices when the native element tangent payload is complete. Observables compute volume-weighted drive-projected dimensionless SI susceptibility `chi` and physical absorbed power density `p_abs` (`W/m^3`) honoring `phase_convention`. No plan falls back to a dense validation response, explicit `DenseReference` requests are rejected, and `ExecutionDevice::Auto` is preserved in planner/runtime provenance while GPU plans report `fem_frequency_response_production_gpu`. Unsupported `ProblemIR` features (drives, currents, frozen spins, nonzero temperature, MTJ interfaces) fail closed in planning. The nonzero-k Floquet no-demag slice phase-projects local terms and a supplied exchange-edge tangent operator via BFS equivalence classes with `floquet_phase_projection=true`; high-level planning requires magnetic-body or compacted magnetic-slice geometry, no demag, no DMI, complete pair metadata, and Bloch-phased tangent drive unless a complete lane-appropriate coupled-block provider is supplied. Full periodic exchange-graph assembly, nonzero-k Floquet DMI assembly on GPU, native nonzero-k demag-k Poisson assembly, dense coupled-block GPU response, magnetoelastic response, fully device-resident Krylov, and validated production k-path response remain explicitly gated. |
| `StudyIR::FrequencyResponse` | `partial_production_executable` for the native FEM CPU gamma/free-boundary, k=0 static-periodic magnetic/compacted shared-domain, diagnostic `periodic_airbox_k0` Schur/provider, and no-demag nonzero-k Floquet phase-projection slices; `partial_production_executable` for the native FEM GPU gamma/free-boundary, k=0 static-periodic magnetic/compacted shared-domain, guarded `gpu_sparse_direct` (`cuDSS`) direct sparse lane, narrow `periodic_airbox_k0` Schur/provider slice with GPU demag tangent-with-potential provider, and no-demag nonzero-k Floquet phase-projection slice; explicit `DenseReference` is `unsupported` (no dense LLG assembly) | Public Python/API/IR semantics exist (including `solver_method="gpu_sparse_direct"` and `SpatialRfProfile` round-trip). The runner rejects explicit `DenseReference` plans because it has no dense assembly of the linearized LLG operator, exposes the native MFEM production CPU response engine as `fem_frequency_response_production_cpu`, and routes GPU frequency response (including `ExecutionDevice::Auto` when GPU-resolved) to `fem_frequency_response_production_gpu` for gamma/free-boundary, k=0 static-periodic magnetic slices, guarded `gpu_sparse_direct` (`cuDSS`) open/no-demag/`periodic_airbox_k0` sweeps, the narrow `periodic_airbox_k0` Schur/provider slice, and no-demag nonzero-k Floquet phase projection. Static-periodic response requires `mesh.periodic_node_pairs`; explicit CPU/GPU response may use a shared-domain airbox mesh by compacting the native request to magnetic nodes. CPU dynamic demag is supplied to the driven operator through a matrix-free backend demag-tangent provider. GPU ordinary k=0 dynamic demag uses `cuDSS` (under `auto` within VRAM budget or forced `gpu_sparse_direct`) or the backend provider with persistent CUDA magnetic-operator context; open/gamma and k=0 static-periodic GPU DMI are enabled through that context with a CUDA weak-residual tangent kernel when complete P1 element DMI payloads are supplied; GPU `periodic_airbox_k0` additionally requires the demag tangent-with-potential provider to be created on the GPU demag backend, accepts lane-appropriate matrix-free coupled-block providers, rejects explicit CPU dense/coupled-block payloads, and preserves `requested_execution_lane="production_gpu"` in artifacts. The current nonzero-k Floquet slice requires supplied Floquet pair metadata and remains limited to no-demag/no-DMI phase projection of local terms plus a supplied exchange-edge tangent operator. Full nonzero-k Floquet/Bloch production response without a supplied coupled-block provider, missing periodic pair metadata, nonzero-k Floquet DMI on GPU, magnetoelastic response, native nonzero-k demag-k Poisson assembly, dense coupled-block GPU response, fully device-resident Krylov, and broader production GPU response remain explicitly gated. |

FEM eigen `solver_policy` controls (`residual_tolerance`,
`max_outer_iterations`, `max_linear_iterations`) apply only to structurally
selected native PETSc/SLEPc modal paths. Explicit nonempty controls on a
reference dense/LOBPCG path must fail planning and direct runtime admission,
without changing the selected equation or silently selecting another family.
An omitted, empty or all-null policy retains reference compatibility. Structural
legality is distinct from native provider availability; a Free Gamma frequency
window can use the native path without an execution-resolution object. This
policy-only gate follows [the eigen note](../physics/0600-fem-eigenmodes-linearized-llg.md);
its implementation and targeted hosted planner/reference admission regressions passed in GHA37979402458/Rust113985786699. This does not promote native provider or physical qualification.

Runtime capability payloads expose five separate deferred booleans for this scope: `supports_frequency_response`, `supports_coupled_magnetoelastic_quasistatic`, `supports_coupled_magnetoelastic_elastodynamic`, `supports_frequency_domain_elastodynamics`, and `supports_coupled_eigenmodes`; all remain `false` for current engines until the matching solver family is implemented and validated. The frequency-domain analysis manifest is the precise UI gate for modal dispersion lane status and must keep `dispersion.reference_cpu`, `dispersion.production_cpu`, `dispersion.production_cpu_gamma_k_path`, and `dispersion.production_gpu` aligned with the rows above.

The frequency-domain UI may expose the diagnostic readiness labels `periodic_airbox_k0.production_cpu_not_validated` and `periodic_airbox_k0.production_gpu_not_validated` only as temporary rejection/degraded-state reasons. They mean that the requested k=0 periodic-airbox driven response lacks the matching managed production proof for that lane; they must not be converted into user-selectable execution modes or treated as successful capability states.

## Microwave antenna field-basis slice

Aktualizacja24.10.2026: addytywny `analytic_rt0_surface` dla prepared closed-loop
ma publiczne authoring/IR/planner oraz compiled native FEM CPU/double/strict
adapter i odrębny inspection evidence. Pakiet4b64b46b6025e2ddb0534135c904f58541a3ee9251b1af2cd93ec22c1b4b9453
potwierdza build/start; nowy native run i publiczny odczyt surface nadal
NOT VERIFIED. Wariant nie jest kwalifikowaną bazą, nie odblokowuje FFT/LLG,
require_qualified ani GPU/FDM; inne kombinacje jawnie odmawiają. Pełne parametry
w nocie0950. Tabela historycznej ścieżki poniżej nie promuje tego wariantu.


The solved-antenna target is defined by
`docs/physics/0950-quasistatic-microwave-antenna-field-basis-and-k-selective-excitation.md`
and ADR 0017. The regional-drive target is defined independently by
`docs/physics/0920-regional-time-domain-field-drive.md` and ADR 0019.
Capability is split between layout authoring, field-solve
execution, field-basis consumption, and analysis. Source visibility in one
part does not promote the others.

| Capability | FDM CPU reference | FDM GPU production | FEM CPU public | FEM GPU public | Current truth |
|---|---|---|---|---|---|
| `RegionalFieldDrive` / `prescribed_zeeman_mask` import compatibility | `reference_executable` | `unsupported` with explicit rejection | `source_visible` only | `unsupported` | Current truth before ADR 0019 implementation: FDM CPU consumes the legacy materialized mask; native FEM has no qualifying projection/RHS proof. Planner-visible intent is not executable evidence. New authoring exports only `RegionalFieldDrive` and no lane may fall back to `SolvedAntennaDrive` or another device. |
| `MaskFieldDrive` (`mask_field_drive.v1`, hand-written masks, ADR 0081) | `reference_executable` | `development_executable` | `development_executable` | `development_executable` | Function and array masks times time functions, stage actions Add/Update/Remove, `H_drive`. Evidence through the managed DEV API (physics note 0922 section 10): a mask term equals the built-in regional drive bit for bit on FDM CPU and FEM CPU, to 2.2e-16 on FDM CUDA and 1.4e-17 on FEM GPU; one script on FEM CPU and FDM CPU agrees to 9.5e-15. Bounds: single-grid FDM with one magnet; P1 FEM, not the Rust reference reduction of statically periodic plans; at most 8 mask terms per stage on GPU lanes. No production receipt; Rust tests are not compiled locally; the 100 ps racetrack comparison with mumax3 gives the antenna response to 0.7 % (the whole solver differs by up to 1.9e-2 near the track). |
| variable-width 3D microstrip/CPW layout | `unsupported` | `unsupported` | `unsupported` | `unsupported` | Current constant-width antenna structs and box preview do not encode ordered width/gap stations or explicit return conductors. |
| `StudyIR::AntennaFieldSolve(model="quasistatic_conduction_biot_savart_3d")` | `unsupported` | `unsupported` | `unsupported` | `unsupported` | Initial target is native FEM CPU/MFEM H1 conduction plus adaptive 3D Biot-Savart. Current `mqs_2p5d_az` is an infinite-strip approximation and does not satisfy this row. |
| `SolvedAntennaDrive` consumption | `unsupported` | `unsupported` | `unsupported` | `unsupported` | Each lane is promoted independently after artifact compatibility, stale rejection, waveform, `H_ant`, and LLG parity gates pass. |
| source `W_H(k)` | `semantic_only` | `semantic_only` | `reference_executable` | `semantic_only` | Referencyjny runner FEM CPU wykonuje `source_k_profile` na zweryfikowanym, niezmiennym `antenna_field_solution.v1` i publikuje `antenna_source_spectrum_artifact.v2` jako cienki manifest oraz cztery hashowane payloady `float64_le`. Nie jest to odpowiedź magnetyzacji. Producent GPU/FDM, świeżość zasobu w API i browser E2E pozostają niezakwalifikowane; `transverse` bez zweryfikowanego equilibrium oraz `mode_basis_ref` są fail-closed. |
| local `W_H(u,k)` | `unsupported` | `unsupported` | `unsupported` | `unsupported` | Requires the new variable-width layout and windowed local-spectrum analysis contract. |
| Gamma time-domain response from `RegionalFieldDrive` | `unsupported` | `unsupported` | `unsupported` | `unsupported` | Promotion requires equilibrium transfer, exact cadence, `H_drive` RHS/readback identity, RK-time convergence, linear-response, mesh, and lane-parity gates from physics note 0920. |
| finite-k response `S_m(k,omega)` | `unsupported` | `unsupported` | `unsupported` | `unsupported` | Requires localized regional drive, open propagation supercell, absorber proof, uniform physical probe operator, and an artifact-backed response. It must not be inferred from source spectrum or a nonuniform FEM node FFT. |

Promotion order is fixed:

1. typed layout/port/stage/drive semantics;
2. native FEM CPU field solve with managed-runtime analytical and convergence
   evidence;
3. FDM CPU reference and FEM CPU field-basis consumption;
4. CUDA FDM and native FEM GPU consumption after double-precision parity;
5. source-spectrum and dynamic-response analysis products;
6. publication-aligned variable-width CPW benchmark.

An FDM downstream request may use an FEM CPU field-solve artifact only as
explicit cross-discretization state transfer. The field-solve and downstream
requested/resolved execution records remain separate. Forced unsupported
field-solve lanes fail; they do not silently choose another device.

## Current execution policy

### Planar monitor postprocessing capability

Planar sampling is postprocessing of a published spatial field. Solver
execution device and sampling execution are separate capability dimensions.
The implemented sampler runs on CPU with binary64 accumulation. A GPU-produced
field transported into that sampler is a GPU-source/CPU-sampling path; it does
not claim native GPU sampling. Current planar metadata does not expose source
backend/device/precision, so source/device qualification requires external
managed-run provenance.

| Source lane | Target/scope legality | Required source carrier | Current operators | Sampling execution | Current qualification |
|---|---|---|---|---|---|
| FDM CPU | `domain`: full rectangular carrier; `magnetic_domain`: all active cells; `region`: exact numeric membership; `object`: conditionally correct only when all active cells belong to the requested object and incorrect for a general multi-object grid; `mesh_part`/`airbox`: unsupported; all three dynamic extent tags reuse bounds from the post-target mask and are unqualified as distinct policies | Cell-centred structured-grid field; matching membership required for non-domain targets; explicit extent required | plane, slab, depth; surface unsupported | CPU | managed Task 0 science artifact passed only for its fixture at exact source `5138078f7fd7b65dfc231faa4aa11c02d8ebf52d`; dynamic extents, multi-object object targeting, and end-to-end runtime/browser/production remain unqualified because the same recipe exited 1 after 180000 ms waiting for a visible canvas |
| FDM GPU | Same target/scope and dynamic-extent restrictions as FDM CPU after compatible transport | Transported cell-centred structured-grid field; planar metadata does not identify source device/precision; explicit extent required | plane, slab, depth; surface unsupported | CPU | source-compatible by code path only; no fresh GPU source/device, distinct dynamic-policy, or multi-object object-target evidence and no native GPU sampler |
| FEM CPU | Target plus optional intersecting `mesh_part`/`airbox` element scope | Complete or explicitly mapped nodal P1 field on Tet4/Prism6; Pyramid5/Hex8, discontinuous, cell-centred, and higher-order carriers reject | plane, slab, depth, `object_boundary` surface | CPU | focused Tet4/Prism6 numerical and target tests; fresh managed FEM/browser/runtime/production evidence remains unqualified |
| FEM GPU | Same target/scope restrictions as FEM CPU after compatible transport | Transported nodal P1 Tet4/Prism6 field; planar metadata does not identify source device/precision | same CPU P1 postprocessor | CPU | source-compatible by code path only; no fresh GPU source/device evidence and no native GPU sampler |

| Capability | FDM source | FEM P1 source | FEM high-order | Failure/degraded rule |
|---|---|---|---|---|
| `planar_monitor_authoring` | implemented | implemented | authoring implemented | invalid authored frame/target rejects before execution |
| `planar_plane_sample` axis frame | implemented, CPU sampler | implemented, CPU sampler | unsupported | no hidden basis-order fallback |
| `planar_plane_sample` arbitrary frame | implemented, CPU sampler | implemented, CPU sampler | unsupported | invalid/unsupported frame returns stable reason |
| `planar_slab_average` | cell-volume weighted, CPU sampler | conservative native Tet4/Prism6 convex-cell measure, CPU sampler | unsupported | node-count averaging and hidden Prism6-to-Tet4 reduction forbidden |
| `planar_depth_projection` | cell-volume weighted, CPU sampler | conservative native Tet4/Prism6 convex-cell measure, CPU sampler | unsupported | unsupported reduction rejects |
| `planar_surface_projection` `object_boundary` | unsupported: boundary topology absent | native triangular/quadrilateral boundary-face measure, CPU sampler | unsupported | region/named FEM surfaces reject; folded/non-injective surfaces are diagnostic |
| `planar_vector_sampling` | implemented, browser unqualified | implemented for P1 nodal vectors, browser unqualified | unsupported | unavailable component returns stable reason |
| `planar_mesh_overlay` | `monitor_target` plane/slab/depth: proceduralny przekrój structured grid (`FMFG v1`), boundaries niedostępne | exact P1 section topology (`FMCS v4`), browser unqualified | unsupported poza wskazanymi scope/operatorami | overlay nie zmienia sampled values ani sample token; FDM nie udaje target boundary |
| `planar_target.domain` | full rectangular carrier | all Tet4/Prism6 elements with required mapped nodal values | unsupported | default `magnetic_only` quantities resolve `magnetic_domain`, not full-domain air |
| `planar_target.magnetic_domain` | all active cells | all elements with non-zero marker after full-nodal carrier load | unsupported | missing/stale membership or topology rejects |
| `planar_target.object` | conditional only: current mask selects all active cells after checking object existence; incorrect for general multi-object grids | mesh-part element selection after full-nodal carrier load | unsupported | FDM multi-object qualification is RED; no all-active substitution may be claimed |
| `planar_target.region` | exact numeric region membership | object/region mesh-part selection after full-nodal carrier load | unsupported | missing region legend/part rejects |
| `planar_fdm_multilayer_native_layer_carrier` | implemented for static `mat_ms/mat_aex/mat_alpha` with exact `scope_kind=layer`, per-layer native grid, object/region membership and plan-first/persisted cross-check; browser unqualified | not applicable | unsupported | no flattening/common-grid/scalar fallback; stale or corrupt declared carrier returns `409`, empty target `422`; dynamic `m/H` still requires a published field-store carrier |
| `planar_airbox_sampling` | unsupported runtime scope | element scope only after a compatible full-mesh nodal field loads; no scoped carrier support | unsupported | magnetic-only quantities do not become airbox fields; empty intersection rejects |
| `planar_dynamic_extent` | all three tags use one post-target selected-mask resolver: `target_bounds + object` is wrong for multi-object grids; `magnetic_domain + domain` may include inactive cells; `magnetic_domain + region` is too narrow; a corrected object mask would make `magnetic_domain + object` too narrow; `universe + magnetic_domain/object/region` is too narrow | all three dynamic tags currently use global FEM mesh nodes and are incorrect for scoped bounds | unsupported | use explicit extent on both FDM and FEM until target/scope-aware, tag-specific bounds pass |
| `planar_empty_extrema` | terminal contract excludes `empty` occupancy, but `include_air_as_zero` currently inserts finite zero into metadata extrema | same terminal contract; current metadata reduction is not occupancy-aware | unsupported | `include_air_as_zero` extrema/ranges remain unqualified until the empty mask gates min/max |
| `planar_target_boundary_overlay` | unavailable: FDM topology is not published, return `204` | `FMCS v4` exact selected-target boundary from native Tet4/Prism6 faces; browser unqualified | unsupported | `FMCS v3` is degraded only; no float-dedup inference, material-interface substitution, or monitor-rectangle fallback |

These entries separate legality from qualification. `implemented` is not a
`browser-verified`, scientifically `validated`, `runtime-qualified`, or
`production-ready` claim. Promotion requires the current artifacts specified
by `docs/physics/0970-planar-monitor-sampling-and-projection.md`. Strict and
extended modes preserve the same monitor intent; no mode silently substitutes
another operator. Hybrid sampling remains planned and must be requested
explicitly.

Stable capability reasons are:

- `quantity_not_spatial`;
- `quantity_not_materialized`;
- `target_outside_monitor`;
- `fem_topology_required`;
- `fem_basis_order_unsupported`;
- `surface_projection_non_injective`;
- `airbox_quantity_scope_unsupported`;
- `vector_component_unavailable`;
- `sampling_budget_exceeded`;
- `stale_mesh_scope`;
- `stale_monitor_revision`;
- `stale_field_revision`.

- `strict` means backend-neutral semantics only.
- `extended` is reserved for future backend-specific features.
- `hybrid` is explicit and requires both hybrid mode and hybrid backend.

## Authoring-layer note

- `SceneDocument` `scene.v1` is now the canonical control-room authoring document for geometry,
  material assignment, magnetization initialization, study defaults, and editor metadata.
- `study.exchange_enabled` and `study.demag_enabled` are authoring switches for active
  `ProblemIR.energy_terms`. Disabling either term removes that contribution from `H_eff`; it does
  not create a new solver capability or a per-object demag participation mask.
- This does not expand executable capability coverage by itself.
- Execution legality, planner resolution, requested-vs-resolved backend semantics, and runtime
  provenance remain governed by the same `ProblemIR` and backend capability rules listed below.

## Runtime engine naming

- `BackendPlanIR::Fem` on CPU resolves to `fem_cpu_native`.
- `fem_cpu_native` is the sole maintained CPU FEM engine and denotes the MFEM/libCEED/hypre
  runtime stack, not a generic "some CPU-native FEM" bucket.
- `fem_cpu_native` availability is `native_fem_cpu_available`: an MFEM/hypre CPU-capable
  native FEM stack is present. CUDA runtime support, visible CUDA devices, and MFEM CUDA device
  support are not prerequisites for this CPU lane.
- `BackendPlanIR::Fem` on GPU resolves to `fem_native_gpu`.
- `fem_native_gpu` availability is `native_fem_gpu_available` and remains separate from the
  CPU probe. The effective device request decides. An effective GPU request runs on
  the GPU or stops with an error, in every execution mode (ADR 0021). Only `auto` may
  fall back to `fem_cpu_native`, only when `native_fem_cpu_available=true`, and the run
  records the reason.
- In `strict` mode the GPU request of a FEM script wins over the environment. In
  `extended` and `hybrid` mode a live `FULLMAG_FEM_EXECUTION=cpu` or `auto` replaces that
  request, with a warning, unless the plan is bound to a device.
- `llg_overdamped`, `projected_gradient_bb`, and `nonlinear_cg` have current
  executable implementations, but their FEM demag lanes remain
  development-executable until an exact source-bound managed receipt is present.
  There is no hidden PG-BB-to-NCG fallback.
- `tangent_plane_implicit` is CPU/MFEM development-only. Strict mode rejects
  TPI, and every forced GPU TPI request rejects. Extended automatic selection
  may resolve TPI only to the CPU/MFEM development lane with explicit warning
  and requested/resolved provenance; no hidden GPU-to-CPU fallback is legal.
- FEM relaxation runtime proof must be container-backed. Host-side `cargo`,
  `cmake`, or direct native binaries are smoke checks only; final FEM runtime
  evidence comes from the managed `just` recipes such as
  `just ensure-managed-fem-runtime` and `just fem-gpu-headless ...`.
- Time-domain FEM has no CPU-reference fallback lane: if the local launcher lacks native MFEM
  support, it must hand off to the managed `fem-gpu-host` runtime or fail early with an explicit
  diagnostic.
- `fem_cpu_baseline_internal` is reserved for the Rust FEM baseline helper and must not appear as
  the public time-domain FEM `resolved_engine_id`.
- `BackendPlanIR::FemEigen` on CPU resolves to `fem_eigen_cpu_baseline`.
- `BackendPlanIR::FemEigen` on GPU resolves to `fem_eigen_native_gpu`.
- `FULLMAG_FEM_EXECUTION=cpu` selects the CPU lane, but the final engine id still depends on the
  workflow family (`fem_cpu_native` for time-domain FEM, `fem_eigen_cpu_baseline` for FEM eigen).
- `resolve_runtime_capabilities()` must return the same canonical engine ids as runtime/session
  resolution; capabilities metadata is part of the same public execution contract.
- Canonical reference: `docs/specs/runtime-engine-naming-v0.md`.

### LLG time-domain evidence overlay

Contract IDs: `LLG-TD-POLICY-V1`, `LLG-TD-ATTEMPT-V1`, and
`LLG-TD-STIFF-V1`, with `LLG-TD-FIRST-DT-V1`, `LLG-TD-MAX-ERR-V1`, and
`LLG-TD-ATOMIC-V1` as required policy semantics. Status describes publication availability; implementation
and validation remain separate evidence axes.

The validation vocabulary is exact and monotonic: `unvalidated`,
`algebra_validated`, `physics_validated`, and `production_qualified`. Runtime,
artifacts, API, and Control Room resolve the state from the checked-in registry;
they never infer it from an engine or qualification ID. The registry key is
capability ID + qualification ID + backend + device + precision + integrator +
timestep policy. Missing or mismatched artifact/source evidence fails closed to
`unvalidated`.

| Policy | Backend | Device | Precision | Product status | implementation_state | validation_state | validated_scope |
|---|---|---|---|---|---|---|---|
| explicit fixed | FDM | CPU | double | `reference_executable` | executable | unvalidated | RK23/RK45 AoS/SoA exact fixed-step contract tests pass; no adaptive retry or next-step suggestion; scientific qualification pending |
| explicit fixed | FDM | CPU | single | `unsupported` | absent | unvalidated | CPU reference is double-only |
| explicit fixed | FDM | CUDA | double | `production_executable` | executable | unvalidated | A managed CUDA checked-v2 ABI gate proves the complete versioned descriptor layout, fail-closed version/size rejection, full runner feature build, an actual-device fixed Heun macrospin oracle and zero-fallback execution receipt. Fixed RK23/RK45 semantics remain source-covered; broader integrator/interaction and time-to-accuracy qualification is still pending. |
| explicit fixed | FDM | CUDA | single | `production_executable` | executable | physics_validated (exact workloads) | Dokładna realizacja single-grid to `fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1` (FP32 storage/compute/FFT, FP64 reductions). Czysty receipt `a8ced10bc…` kwalifikuje field/RHS/stage/step parity dla Heuna, RK4, RK23, DP45 i ABM3, 256-krokową trajektorię fixed-Heun oraz aktualne orakle Newella thin-film i periodic truncated-images CPU↔GPU. Promocja dotyczy wyłącznie workloadów zapisanych w rejestrze; periodic exchange FP32, subcell boundary correction, termika, heterogeniczność/multilayer i szersze tuple interakcji nie dziedziczą tego dowodu. |
| explicit fixed | FEM | CPU | double | `production_executable` | executable | unvalidated | native explicit fixed execution; full interaction matrix not implied |
| explicit fixed | FEM | CPU | single | `unsupported` | absent | unvalidated | native FEM CPU is double-only |
| explicit fixed | FEM | GPU | double | `production_executable` | executable | unvalidated | native explicit fixed execution; no FP32 implication |
| explicit fixed | FEM | GPU | single | `unsupported` | absent | unvalidated | no qualified native FEM GPU FP32 lane |
| explicit adaptive | FDM | CPU | double | `reference_executable` | executable | unvalidated | RK23/RK45 AoS, buffer-SoA, and persistent-SoA retries use one bounded controller with typed terminal failure and no trial-state/RNG commit; constant-field Gilbert oracle, exact RHS accounting, durable accepted/terminal attempt traces, and the bounded steady-state allocation/work-to-accuracy gate pass. SoA permits zero measured allocations; parallel AoS permits only the process-measured Rayon scheduler injection budget of at most one allocation per accepted step. Registry promotion remains fail-closed until a clean hash-bound qualification artifact covers the exact integrator/interaction tuple. |
| explicit adaptive | FDM | CPU | single | `unsupported` | absent | unvalidated | CPU reference is double-only |
| explicit adaptive | FDM | CUDA | double | `production_executable` | executable | unvalidated | Headless RK23/RK45 wykonuje transakcyjne conditional-graph batch między granicami outputu. Managed CUDA potwierdza publiczny runner E2E, analityczny oracle Gilberta, rollback, parity czasu i pola, zero fallbacku oraz co najmniej 10× mniej synchronizacji bez hot-loop control-scalar D2H. Brak czystego hash-bound artefaktu dla dokładnego tuple interakcji i pełnego time-to-accuracy, więc rejestr pozostaje fail-closed `unvalidated`. |
| explicit adaptive | FDM | CUDA | single | `production_executable` | executable | unvalidated | RK23/RK45 FP32 używa `fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1` i przechodzi zarządzany natywny oracle conditional graph, rollback, telemetrykę synchronizacji oraz budżet parity zależny od precyzji. Publiczna ścieżka headless współdzieli architekturę wykonania FP64, ale nie ma czystego publicznego artefaktu E2E związanego ze źródłem dla dokładnego adaptive interaction tuple; lane nie dziedziczy kwalifikacji FP64, fixed-step ani multilayer i pozostaje `unvalidated`.  Runner wybiera odrębny `qualification_id=explicit_adaptive_fdm_cuda_single`; wpis pozostaje `unvalidated` i nie korzysta z tożsamości FP64. |
| explicit adaptive | FEM | CPU | double | `production_executable` | executable | unvalidated | prior managed FP64 RK45 evidence covers Gilbert macrospin, periodic exchange, fast-mode rejection, relax-to-run handoff, Poisson demag, replay, and the periodic-antidot fixture, but the current registry has no exact clean schema-v3 artifact/source binding; the lane therefore fails closed |
| explicit adaptive | FEM | CPU | single | `unsupported` | absent | unvalidated | native FEM CPU is double-only |
| explicit adaptive | FEM | GPU | double | `production_executable` | executable | unvalidated | prior strict-device FP64 RK45 evidence used CUDA RK kernels, device Hypre Poisson, no fallback, exact relax-to-run handoff, and the periodic-antidot fixture, but the current registry has no exact clean schema-v3 artifact/source binding; the lane therefore fails closed and FP32 remains unqualified |
| explicit adaptive | FEM | GPU | single | `unsupported` | absent | unvalidated | no qualified native FEM GPU FP32 adaptive lane |
| stiff time-domain | FEM | CPU | double | `unsupported` | absent | unvalidated | a physical-time tangent-plane integrator must be implemented separately |
| stiff time-domain | FEM | CPU | single | `unsupported` | absent | unvalidated | no implementation; CPU remains double-only |
| stiff time-domain | FEM | GPU | double | `unsupported` | absent | unvalidated | no implementation and no hidden CPU fallback |
| stiff time-domain | FEM | GPU | single | `unsupported` | absent | unvalidated | no implementation and no hidden CPU fallback |

## Capability matrix

FEM demag preserves requested versus resolved semantics: the default request `auto` resolves to
`poisson_robin` on shared-domain airbox plans, including strict mixed-P1 CPU/GPU planning.
Explicit `poisson_robin` and `poisson_dirichlet` remain legal; unsupported realizations fail
closed. Users do not need to author a backend-specific demag realization to enter this scope.

| Feature | FDM | FEM | Hybrid | Tier | Notes |
|---------|-----|-----|--------|------|-------|
| Frozen Spins stage handoff in the accepted worker | Single-grid CUDA FP64 source-visible | separate | unsupported | **unqualified** | Uses the existing typed state codec with active, unchanged constraints and a bitwise-matching predecessor. Transport, changed constraints, and standalone CUDA headless are outside this scope. |
| `Box` geometry | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | Box→grid lowering for FDM and Box→mesh lowering for FEM |
| `Cylinder` geometry | planned | planned | planned | semantic-only | Requires active-mask voxelizer for accurate curved-boundary FDM execution |
| `Sphere`, `Ellipsoid`, `Union`, `Intersection` geometry (FDM) | implemented | n/a (mesh path) | planned | **implemented but unqualified** (FDM) | The FDM planner voxelizes these shapes with the compiled selection predicate (cell-centre membership) on the single-grid and multilayer paths. Before this change every FDM `Sphere`/`Ellipsoid` and every `Union`/`Intersection` failed planning. They have no signed distance, so `boundary_correction` T0/T1 rejects them. Managed runs on 2026-10-31 matched the analytic volumes within staircase error; no scientific qualification is claimed. |
| Imported geometry ref | planned | planned | planned | semantic-only | FDM planner accepts it when a precomputed grid asset is attached; public execution still depends on voxelization extras |
| Material constants (`Ms`, `A`, `alpha`) | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | Used by the CPU reference FDM runner and the MFEM/libCEED/hypre CPU plus MFEM/libCEED/CUDA GPU FEM runners |
| Per-object absorbing boundary layer (`alpha.absorbing_boundary`) | reference executable | implemented (single grid) | implemented | implemented | Additive cellwise or nodal Gilbert damping with object or universe frames. Profiles include linear, quadratic, smootherstep, logarithmic, tanh and custom. Single-grid CUDA LLG consumes local alpha. Forced CUDA multilayer rejects nonuniform material fields. Spin-wave reflection and CPU/GPU parity require separate qualification. |
| Material constants (`Ku1`, `anisU`) | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | Local uniaxial anisotropy is executable on the current FDM and FEM lanes. CPU FDM, single-grid native CUDA FDM, and public multilayer FDM expose the derived `H_ani` observation boundary; native FEM CPU qualification includes `exchange_anis_uniaxial` and `exchange_demag_anis_uniaxial` readiness gates for the no-PBC adaptive slice. A separate managed uniform-`M_s` FEM GPU fixture compares projected `eden_ani` and `eden_total` with native `E_ani` and `E_total`; this is bounded observable qualification, not validation of every anisotropy/runtime combination. Shared-domain FEM may realize different per-object uniaxial axes as nodal axis fields when materialization proves ownership; cubic-axis heterogeneity and surface anisotropy remain separately gated. |
| Material constants (`Kc1`, `anisC1`, `anisC2`) | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | Local cubic anisotropy is executable on the current FDM and FEM lanes. CPU FDM, single-grid native CUDA FDM, and public multilayer FDM expose the derived `H_ani` observation boundary; native FEM CPU qualification includes `exchange_anis_cubic` and `exchange_demag_anis_cubic` readiness gates for the no-PBC adaptive slice. A separate managed uniform-`M_s` FEM GPU fixture selects `H_ani_cubic` and compares projected `eden_ani` and `eden_total` with native `E_ani` and `E_total`; this does not cover nonlocal or surface anisotropy. |
| Per-cell material fields (`ms_field`, `a_field`, `alpha_field`, `ku*_field`, `kc*_field`) | FDM CPU reference implemented for `Ms/Aex/alpha`; single-grid FDM CUDA implemented for `Ms/Aex/alpha` (fp64 parity evidence, see note) | bounded FEM exec | planned | **implemented but unqualified** (FDM CPU `Ms/Aex/alpha`); **partial-production-executable** (FEM CPU DG0 `M_s`) | Public multilayer FDM planning materializes native-layout `ms_field/a_field/alpha_field`, Task 10B wires them into CPU exchange, RHS, demag source, energy and moment, and Task 10C publishes per-layer artifacts plus plan-first/persisted native API/planar carriers. This is source/unit/API-test evidence only: no managed runtime, scientific or browser/WebGL qualification is claimed. Single-grid FDM CUDA consumes cellwise `Ms`/`alpha` and per-connection exchange coefficients (note 0104, `material-regions-fdm-lane-realization`); headless CPU/CUDA fp64 parity on 2026-11-01 (two materials with interface rules, 1024 grains) gave max |dm| <= 3.1e-7 and relative energy differences <= 4e-10 (`docs/audits/2026-11-01-fdm-unbounded-regions-benchmark.md`). This is runtime parity evidence, not scientific qualification. Bit identity is promised only in fp64; CUDA fp32 is qualified by tolerance against the CPU fp64 reference over 10 RK4 steps on the same cases (max |dm|, relative energy per term and relative `H_ex`/`H_eff` all <= 1e-5; measured <= 5.0e-7), not on long trajectories. Cellwise `Ms`/`alpha` with boundary correction T0/T1, thermal noise, spin torques or rotated DMI, and DMI with variable `A`, fail closed with `fdm_cuda_heterogeneous_material_unsupported:<owner>`. Multilayer CUDA material fields and per-cell anisotropy/DMI fields remain unsupported. FEM carries material field payloads through native material-field lanes where supported. The qualified sharp element-DG0 `M_s` slice is CPU/double ordinary time evolution with mandatory consistent-mass exchange; Poisson demag and Zeeman are optional additions, not standalone DG0 owners. GPU DG0, direct relaxation, DG0 anisotropy/DMI/thermal/STT/Oersted/magnetoelastic combinations, and discontinuous DG0 `A` remain unsupported and reject without nodal fallback. |
| Object-owned authored regions (`object_regions`, region material overrides, region mesh policy, region couplings) | public multilayer planner/IR plus per-layer artifacts/API/planar membership implemented; partial single-grid CUDA exec | partial FEM executable | planned | **implemented but unqualified / partial-executable** | Authored regions are visible in Python, ProblemIR, OpenAPI, and the Control Room. Public multilayer FDM planning materializes per-layer `native_region_mask` and stable legend plus `Ms/Aex/alpha` coefficient payloads; Task 10B consumes coefficient arrays on the CPU reference lane, while Task 10C publishes native per-layer mask/legend artifacts, JSON/FMRM API resources, central client/codec and exact `scope_kind=layer` planar target filtering. Plan-first active-session data and persisted artifacts are cross-checked fail-closed; no common-grid, scalar or all-active fallback is legal. This is source/unit/API/client-test evidence, not managed runtime, scientific or browser/WebGL qualification. Heterogeneous multilayer CUDA remains fail-closed/no-go. Region indices are unbounded `u32` (no 255/256 limit); region-region exchange rules (`harmonic_scale`, `explicit`, `disabled`) resolve per grid connection through one shared builder on both FDM CPU and single-grid FDM CUDA. FDM/FEM planning samples smooth `Ms/Aex` region material transitions into coefficient payloads using signed-distance weights; omitted `material_transition` defaults to `mesh_relative(cells=3, scope=boundary)` for `Ms/Aex`, while explicit `kind=sharp` remains the conformal/projection-gated discontinuous path. FEM also samples `Alpha` region overrides/fields into nodal coefficient payloads, records realization method plus min/max/mean statistics, and emits projection warnings for explicit sharp projection into runtime solver status. Python/Gmsh automatically creates conformal authored-region markers for fully contained box and cylinder regions on the OCC shared-domain path, including arbitrary cylinder axes; unsupported shapes, regions outside the owner, and overlapping conformal regions reject instead of degrading silently. Metadata-only markers do not qualify, and marker IDs cannot collide with object/domain `region_markers`. One bounded strict sharp-jump path is production-executable: conformal element-DG0 `M_s` on FEM CPU/double ordinary time evolution with mandatory consistent-mass exchange and optional Poisson demag/Zeeman. It preserves one shared P1 `m` field and uses no nodal fallback. This does not qualify discontinuous DG0 `A`, GPU DG0, other DG0 owners, region couplings, or general conformal coefficient runtime mapping. Explicit projection in extended mode remains the broader executable nodal-field path. Python `study.domain_mesh(..., object_region_markers=...)` preserves explicit precomputed markers through ProblemIR and script export. Unsupported `rkky` and `interlayer_exchange` runtime coupling diagnostics use the public snake_case kind tokens, not Rust enum debug names. Native single-grid multilayer CUDA records a region owner per body, so separate objects keep free-surface semantics without generating a rule for every object pair. |
| Ferromagnet + uniform `m0` | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | Lowered to per-cell vectors for FDM and per-node vectors for FEM |
| Ferromagnet + random `m0` | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | Deterministic xorshift64 RNG in planner |
| Multiple `Ferromagnet` bodies + global demag | CPU reference executable in source; heterogeneous material and native-layer carrier implemented but unqualified; bounded CUDA D-07 source path is implemented but not promoted | ✅ exec | planned | **partial-executable; heterogeneous CPU/API not managed/scientifically/browser qualified; heterogeneous CUDA unsupported** | FDM CPU uses descriptor-based multilayer convolution for eligible stacks. Task 10B wires per-layer `Ms/Aex/alpha` into CPU exchange, RHS, demag source, energy and moment. Task 10C publishes per-layer material/membership artifacts and a native API/planar carrier with object/region isolation, plan-first/persisted cross-check, hashes, revisions and ETag. Evidence remains source/unit/API/client-test only; no managed runtime, scientific or browser/WebGL qualification is claimed. The CUDA batched D-07 source path is bounded to scalar material payloads and 3-D identity descriptors; heterogeneous material fields, heterogeneous thickness, XY offset and `push_pull` must fail closed until the operator and managed device parity are qualified. A compatible native single-grid path is a distinct resolved realization and must not be presented as requested multilayer convolution without explicit provenance. Staged multilayer accepts fixed Heun/RK4/RK23 and rejects adaptive stepping, RK45 and ABM3. FP32 has no current managed qualification. Multilayer PG-BB has a bounded source implementation for open `three_d` FP64, identity or centered aligned equal-cell native grids, uniform Ms within each object, and no frozen spins. CPU reference and native CUDA field adapters share the BB controller; runtime/parity are NOT VERIFIED pending the scoped qualification in `docs/physics/0501-fdm-multilayer-projected-gradient-bb.md`. Aligned equal-cell FP64 CUDA PG-BB also has a source implementation for `truncated_images` with periodic X/Y and open Z. Device qualification and periodic airbox observation are NOT VERIFIED. NCG and other BB combinations remain rejected. Thermal, spin torque, Oersted, bulk DMI and magnetoelastic remain gated. Boundary containment is planner-only: exactly omitted/`none` `boundary_correction` with both tuning parameters omitted is accepted; `volume`, `full`, every explicit `boundary_phi_floor`, and every explicit `boundary_delta_min` (including `0.0`) reject before layer construction, including explicit single-layer `strategy="multilayer_convolution"`. FEM status is independent. |
| `Exchange` | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | CPU 6-point stencil in FDM and lumped-mass P1 operator in FEM |
| `Demag` | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM, validation pending for full FEM GPU demag) | FDM uses Newell tensor FFT. Executable FEM includes Poisson airbox (`poisson_robin` / `poisson_dirichlet`) on the MFEM/libCEED/hypre CPU lane and strict MFEM/libCEED/CUDA GPU lane. Strict FEM GPU demag mode is `device_hypre_poisson`: RHS, hypre solve, warm-start, recovery `H_demag`, and demag energy stay device-resident, with `uses_gpu_poisson=true`, `hypre_execution_policy=device`, and no hot-loop demag field/magnetization round-trip. `hybrid_cpu_poisson` is only an explicit compatibility/debug mode and must not be silently selected for `study.device("gpu")`. Initial strict GPU scope is P1, double precision, shared-domain airbox Dirichlet/Robin. High-order and public Fredkin-Koehler GPU demag remain gated. The static/time-domain k=0 periodic demag slice has ordinary managed CPU/GPU periodic-antidot relaxation evidence for seam continuity and device-Poisson provenance, but remains below validated production until strict M5 z-padding and primitive-vs-supercell reports pass for the same workload; it may execute only when `ProblemIR.pbc.demag="periodic_airbox_k0"`, the mesh carries `periodic_node_pairs`, `periodic_boundary_pairs`, periodic axes that match `ProblemIR.pbc.axes`, a shared-domain airbox, at least one open axis, and accepted `periodic_pairs.v1` diagnostics proving shared-airbox coverage, magnetic coverage where the magnetic body crosses the selected seam, and opposed-normal boundary-face pairs; selected periodic axes may include `z` for non-fully-periodic cells, while the current antidot qualification fixture remains the film-specific `x/y` periodic, open-`z` case. A historical managed 3x3 primitive-vs-periodic-supercell artifact `.fullmag/reports/fem-demag-periodic-airbox-validation-supercell-pbc/periodic_airbox_validation.csv` passed with `2.4167958871934916e-3` relative energy error against the `2.0e-2` tolerance and zero primitive `H_demag`/`phi` seam mismatch for its fixture; this is supporting evidence for the reduced Poisson path, not current M5 antidot acceptance. Strict GPU k=0 static periodic demag has source-contract support and ordinary managed periodic-antidot GPU gate evidence proving `uses_cuda_kernels=true`, `uses_gpu_poisson=true`, `demag_operator_mode="device_hypre_poisson"`, and zero accepted `H_demag`/normal-flux seam mismatch for `exchange_coupled` and `air_gap`; it must still not be reported as validated production until strict M5 z-padding and primitive-vs-supercell evidence pass. Fully periodic 3D, dynamic frequency-response demag, nonzero-k Floquet magnetostatics, and broader GPU periodic demag remain gated. The public nonzero-k Floquet demag request is `magnetostatic_bc=floquet_airbox`; it is accepted as IR/DSL intent but must fail capability planning until a validated Bloch/Floquet demag-k operator exists. Native FEM source includes an initial body-only `fredkin_koehler` FEM/BEM open-boundary path in the native MFEM CPU subsystem. The time-domain public capability projection now lists `fredkin_koehler` for CPU and GPU FEM profiles; eigen/frequency profiles remain Poisson-only. The source contract and 24-test runner regression pass, while API runtime and scientific qualification remain `NOT VERIFIED`; planner/native behavior is unchanged. Poisson requires a shared-domain mesh with air; `fredkin_koehler` must not require or allocate an airbox and uses the magnetic body boundary surface instead. The Fredkin-Koehler implementation is dense-reference/validation-scale until analytic and cross-model qualification are complete. Native FEM demag exposes an explicit backend-hint `FemLinearSolverPolicy` authoring contract (`CG/GMRES`, `AMG/JACOBI/NONE`, tolerances, iteration cap) while keeping `Demag()` physics-first. For explicit native `poisson_robin`, the managed runtime resolves directly to `hypre_pcg_boomeramg`; live session views preserve requested CPU threads, resolved Rayon threads, and requested/effective OpenMP threads when the native runtime reports them. |
| `InterfacialDMI` / `BulkDMI` | single-grid FDM exec; multilayer interfacial only | planned | planned | **lane-specific executable** (FDM); **bounded energy-observation qualification** (FEM GPU); **under-qualification** (FEM frequency response) | Bulk DMI on a grid with open axes requires a fully magnetic FP64 single grid with positive uniform isotropic exchange and no subcell correction (physics note 0710, FDM free faces). CPU FDM computes DMI field/energy in the reference lane and exposes `H_dmi` as a derived snapshot/preview observable. Public multilayer FDM carries global interfacial DMI through its current CPU/CUDA paths, but the multilayer planner rejects `BulkDMI` instead of silently dropping it. Separate managed uniform-`M_s` native FEM GPU fixtures select interfacial `H_dmi` and bulk `H_dmi_bulk`, and compare `eden_dmi`/`eden_total` with native `E_dmi`/`E_total` at the same source step. That evidence qualifies only the bounded time-evolution energy-observation workload; it does not promote GPU DG0 or every FEM DMI execution surface. The FEM driven frequency-response CPU/GPU P1 tetrahedral tangent DMI slices remain under their separate qualification. Per-layer/per-cell DMI fields remain deferred. |
| `RotatedInterfacialDMI` | FDM CPU/CUDA implemented; current Göbel runtime qualification `NOT VERIFIED` | FEM CPU/GPU implemented, runtime unverified; GPU limited to P1 tet4 | planned | **lane-specific implementation; qualification pending** | Python, `ProblemIR`, study-scoped UI authoring and script rewrite preserve signed finite `D`. Optional `RotatedInterfacialDMI.object_ids` selects whole disconnected FDM objects; resolved per-layer D=0 excludes other magnets. Absent scope retains legacy global behavior. Object-scoped FEM rejects before execution; this extension has no runtime/physics qualification yet. Single-grid FDM CPU/CUDA and bounded FEM paths carry the operator without GPU-to-CPU fallback; conventional and rotated DMI cannot be mixed, including object-scoped terms. Nonzero `D` at open magnetic boundaries requires Exchange and positive resolved local stiffness, including active-mask edges. FDM and FEM treat zero `D` as a no-op without Exchange, preserving explicit intent; zero FEM rDMI does not require periodic residual support. Native CUDA rejects cellwise material fields. `H_rotated_dmi` and on-demand `eden_rotated_dmi` are currently materialized only by FDM; scheduled scalar-field snapshots/autosave and FEM field requests reject. `E_dmi` includes `E_rotated_dmi`; total energy counts it once. The historical FP64 CUDA Göbel report passed 15 checks but does not qualify the current 19-check verifier. FEM rejects nonzero rDMI with PBC, and all rDMI eigenmode and frequency-response requests; FEM GPU also rejects prism, pyramid and mixed topology. |
| `Zeeman` | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | Public API authors `B`; planner normalizes to `H_ext` in A/m for CPU FDM and CPU FEM |
| `RegionalFieldDrive` / legacy prescribed antenna mask import | CPU reference executable; CUDA unsupported | source-visible planning only; native CPU/GPU consumption unqualified | planned | **mixed current status; see the microwave slice above** | Separate MuMax-style source governed by note 0920 and ADR 0019. It is not a conductor field solve and must not be used as a hidden fallback for `SolvedAntennaDrive`; this summary does not promote any lane beyond the detailed row above. |
| Variable-width 3D microstrip/CPW layout | planned | planned | planned | **planned** | Ordered width/gap stations along current flow, explicit signal/return conductors, and rigid 3D placement; the current constant-width preview does not qualify. |
| `AntennaFieldSolve` Tier 1 | artifact consumer planned | CPU solver planned; GPU unsupported | explicit state transfer planned | **planned** | Native FEM CPU owns the first H1 conduction plus adaptive 3D Biot-Savart solve. `mqs_2p5d_az` does not qualify. |
| `SolvedAntennaDrive` | planned | planned | planned | **planned** | Immutable per-ampere basis multiplied by canonical waveform; lane promotion requires stale-artifact rejection and field/LLG parity. |
| `ThermalNoise` | ✅ exec (single-grid & multilayer FP64 fixed-step Heun) | ✅ exec (FP64 dynamic Heun + DG0 $W_i$; GPU `CAP-THERM-GPU-001` closed for dynamic fixed-step Heun) | planned | **implemented (`unvalidated` release receipt pending)** | Single-grid FDM CPU/GPU, variable-$\Delta z_l$ multilayer FDM CPU/GPU (per-cell `ms_field`/`alpha_field`), and FEM CPU/GPU (Tet4 and `mixed_certificate_v3` Prism6 MTJ stacks via variational DG0 $W_i$) execute Brown thermal sLLG in FP64 fixed-step Heun with `SystemEntropy` resolved nonzero seed provenance and zero warm-step H2D/D2H transfers. Multilayer `FP32`/`RK4`/`ABM3`/adaptive, FEM GPU `FP32`/adaptive, `Relaxation`/`Eigenmodes`, and direct FDM `H_therm` output fail closed without CPU fallback. |
| `Magnetoelastic` | `validated` (FP64, `G1`–`G8` + `elastic_only`) | `validated` (FP64, `G1`–`G8` + `elastic_only`) | planned | **`validated`** (FP64 FDM/FEM across all 4 lanes; Hybrid planned) | Bidirectional small-strain magnetoelasticity, multi-domain $\Omega_{\text{FM}}\cup\Omega_{\text{NM}}$ elastodynamics, Langevin FDT, coupled magnon–polaron eigenmodes & harmonic response, and 0-magnet `elastic_only` mode qualified by `G1`–`G8` + 4-rank MPI (`docs/reports/2026-11-26-magnetoelastic-phonon-qualification-report.md`); see `docs/physics/0700-shared-magnetoelastic-semantics.md`, `0710`, `0720`, `0725` |
| `LLG` (Heun) | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | Heun stepper in `fullmag-engine` |
| LLG explicit fixed | see LLG time-domain evidence overlay | see LLG time-domain evidence overlay | `unsupported` | lane-specific | Existing fixed execution is retained, but `fix_dt` API/IR round-trip is not complete until Task 5. |
| LLG explicit adaptive | `source_visible` | `source_visible` | `unsupported` | **`source_visible`** | RK23/RK45 source exists, but production publication is blocked by findings `LLG-TD-API-001` through `LLG-TD-TEST-011`. |
| LLG timestep qualification registry | exact NUM-002 workloads `physics_validated`; all other entries retain their own status | exact NUM-002 workloads `physics_validated`; broader lanes `unvalidated` | `unsupported` | **fail-closed evidence owner with tuple-scoped promotion** | Exact lane identity includes integrator and timestep policy. FDM CUDA additionally binds the full storage/compute/FFT/reduction policy and requested/resolved/executed realization. NUM-002 is bound to clean commit `a8ced10bc56ad35d65c7549ef6574488def2fc8e`, empty-diff SHA-256 `e3b0c442…`, the RTX 3070 / CC 8.6 receipt and the exact workloads listed in the JSON registry. Physical Newell thin-film and periodic truncated-images gates passed on that clean source. FEM GPU and every broader FDM tuple keep their previous status. Missing, hybrid, stale, or incomplete evidence fails closed. |
| LLG stiff time-domain | `unsupported` | `unsupported` | `unsupported` | **`unsupported`** | The existing `Relaxation(tangent_plane_implicit)` is an energy minimizer, not full physical-time LLG. No explicit-to-stiff or GPU-to-CPU fallback is legal. |
| `Relaxation(llg_overdamped)` | FDM CPU reference executable; CUDA development executable | FEM CPU/GPU development executable | planned | **unvalidated** | Shared `StudyIR::Relaxation` with `RelaxStop` and structured execution-owned completion. This is the only relaxation algorithm that owns `dynamics`, RK, `dt`, and a stage-local relaxation clock. No exact source-bound managed receipt exists, so it is not production-qualified. |
| `Relaxation(projected_gradient_bb)` | FDM CPU reference executable; CUDA development executable | FEM CPU/GPU development executable | **planned** | **unvalidated** | Direct minimization with the physical `mu0 Ms V` energy metric, norm-preserving retraction, and native Armijo/BB control. Its accepted line-search step is in `m/A`; it owns no RK, `dt`, physical time, or pseudo-time. No exact source-bound managed receipt exists for PG-BB, including demag, so it is not production-qualified. Unsupported heterogeneous cellwise FDM CUDA material fields remain fail-closed. |
| `FemHintsIR.gpu_bb_preconditioner` | Explicit use rejected | FEM GPU BB only: `auto`, `none`, `exchange_mass` | **development** | **runtime qualification pending** | Omission, `auto`, and `none` retain the raw GPU tangent direction. Explicit `exchange_mass` selects cooperative device PCG/Jacobi. Unsupported CUDA cooperative launch or an uncertified solve fails without CPU fallback. See [note 0581](../physics/0581-fem-gpu-direct-minimizer-preconditioning.md). |
| `Relaxation(nonlinear_cg)` | FDM CPU reference executable; CUDA development executable | FEM CPU/GPU development executable | **planned** | **unvalidated** | PR+ direct minimization uses the same physical energy metric, retraction, and Armijo units as PG-BB. Its accepted line-search step is in `m/A`; it owns no RK or time controls. No exact source-bound managed receipt exists, so it is not production-qualified. |
| `Relaxation(tangent_plane_implicit)` | unsupported in strict production | CPU/MFEM development-only in extended mode; forced GPU unsupported | **planned** | **unvalidated** | Strict mode rejects TPI. Extended mode may resolve it only to the CPU/MFEM development lane with explicit requested/resolved provenance and warning. Forced GPU rejects; no hidden GPU-to-CPU fallback or GPU capability claim is permitted. No source-bound managed receipt exists. |

| `FrequencyResponse` | semantic-only (coupled elastodynamic FDM `partial_production_executable`) | `partial_production_executable` for native FEM CPU/GPU gamma/free-boundary, `k=0` static-periodic magnetic/compacted shared-domain, guarded `gpu_sparse_direct` (`cuDSS`) direct sparse lane (`open` and `periodic_airbox_k0`), narrow `periodic_airbox_k0` CPU/GPU Schur/provider slices, and no-demag nonzero-k Floquet phase-projection slices; explicit `DenseReference` is `unsupported` (no dense LLG assembly) | planned | partial production CPU/GPU executable, broader response still gated | First-class `StudyIR::FrequencyResponse` and Python `fm.FrequencyResponse` serialize the driven frequency-domain contract (see detailed rows `FEM driven frequency response` and `StudyIR::FrequencyResponse` above). This is COMSOL-like `Frequency Domain` forced harmonic response `(i sigma_conv omega M - A) q = b` (ABI v15), not COMSOL-like `Eigenfrequency`; response peaks are mode candidates, not modal proof. Explicit `DenseReference` plans are rejected and production plans never silently fall back to a synthetic validation oscillator, while `ExecutionDevice::Auto` routes shared-domain airbox and magnetic-body plans to `fem_frequency_response_production_gpu` (`cuDSS` or GPU operator + host Krylov) when GPU is available without silent CPU fallback for forced GPU. CPU/GPU slices include exact P1 FEM exchange stiffness with nodal volume scaling, Zeeman, full static equilibrium parallel restoring field `-(m0 . H_eff0) I`, uniform first-order uniaxial anisotropy, uniform or nodal Gilbert damping, ordinary `k=0` dynamic demag (matrix-free provider or direct coupled `H^1(P_2)` Poisson CSR blocks in `cuDSS` with `IR_N_STEPS=4` and adaptive Ruiz scaling), `periodic_airbox_k0` Schur/direct demag, P1 interfacial/bulk DMI for open/gamma and `k=0` static-periodic magnetic slices, and volume-weighted dimensionless SI susceptibility `chi` plus physical absorbed power density `p_abs` (`W/m^3`). Full nonzero-k `FloquetAirbox` dynamic demag-k, nonzero-k Floquet DMI on GPU, conformal multi-material element-wise `Ms`/`Aex` jumps, higher-order/spatial anisotropy, and 2D/3D driven `k`-grid maps remain fail-closed and capability-gated via `frequency_domain_capabilities.v1`. |
| Execution precision `double` | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | CPU reference FDM remains the trusted baseline; FEM executes through the MFEM/libCEED/hypre CPU and MFEM/libCEED/CUDA GPU runtimes |
| `FemLinearSolverPolicy.gpu_strategy="cudss_fp32"` | unsupported | strict FEM GPU Poisson with double state | **development** | **qualification pending** | FP32 Cholesky and correction solves with FP64 residual checks. Time evolution and relaxation only. No fallback. See [note 0997](../physics/0997-fem-gpu-poisson-direct-cudss.md). |
| Execution precision `single` | ✅ exec | planned | planned | **lane-specific public-executable** (single-grid CUDA FDM); **physics-validated only for registered NUM-002 workloads** | Dokładna publiczna polityka single-grid to `fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1`: FP32 storage/compute/FFT z redukcjami FP64. Czysty receipt `a8ced10bc…` promuje wyłącznie tuple wymienione w rejestrze i nie promuje periodic exchange, subcell boundary correction, termiki, pól heterogenicznych ani multilayer. Bounded device-resident multilayer CUDA odrzuca FP32; referencyjny CPU FDM pozostaje wyłącznie double. |
| Field/scalar outputs (`m`, `H_ex`, `H_ext`, `H_ani`, `H_dmi`, `H_eff`, `E_ex`, `E_ext`, `E_ani`, `E_dmi`, `E_total`) | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | Common artifact layout for current FDM/FEM executable slices; FDM `H_ani` is exposed by CPU reference, single-grid native CUDA copy/preview/snapshot endpoints, and public multilayer observable paths. FDM `H_dmi` remains CPU/reference plus current public multilayer observable coverage, with broader per-layer/per-cell native DMI still tracked separately. |
| Spatial energy densities (`eden_ex`, `eden_demag`, `eden_ext`, `eden_ani`, `eden_dmi`, `eden_total`) | ✅ reference | bounded CUDA exec | bounded FEM exec | **partial-production-executable** | Canonical IDs and `n_comp=1` cell scalar payloads. FDM CUDA requires the separate full-domain demag visual buffer and scalar device snapshot; FEM keeps its existing element/quadrature source and projection provenance. Availability and cache state are separate. |
| FEM live energy-density preview (`eden_ex`, `eden_demag`, `eden_ext`, `eden_ani`, `eden_dmi`, `eden_total`) | n/a | bounded CPU/GPU exec | planned | **partial-production-executable** | Managed qualification compares each advertised projected term and `eden_total` at source step 52 with the matching native scalar. CPU DG0 covers consistent-mass exchange with optional Poisson demag and Zeeman through `fem_nodal_conservative_tetra_projection`. Four separate uniform-`M_s` GPU fixtures cover uniaxial, cubic, interfacial DMI, and bulk DMI through `fem_nodal_visualization_projection`. Canonical element/quadrature density publication, GPU DG0, and broader interaction combinations remain unsupported or unqualified. |
| FEM demag outputs (`H_demag`, `demag_phi`, `E_demag`) | ✅ exec | ✅ exec | planned | **public-executable** (FDM/FEM) | The MFEM/libCEED/hypre CPU and MFEM/libCEED/CUDA GPU FEM lanes emit demag outputs through the same quantity/artifact contract as FDM. Static PBC equilibrium acceptance requires same-step `H_demag` and scalar-potential `demag_phi` field artifacts plus seam checks across explicit periodic node pairs; `demag_phi` is checked after removing the best constant gauge offset per periodic pair id. |
| Control Room `Compute Fields` before Study start | bounded single-grid CPU | bounded native CPU H1/P1 double | n/a | **partial-production-executable** | The active published FDM grid or verified shared-domain FEM mesh supplies the authored initial magnetization and spatial carrier. The command publishes the active fields at step zero and the initial time without advancing the Study. FEM requires explicit CPU selection and supports up to 65,536 nodes and 262,144 elements. Airbox demag uses the prepared full-domain mesh when the selected demag method provides that carrier. In the geometry-only FEM path, imported STL requires a content-pinned source on the object. |
| FDM hints | ✅ exec | n/a | planned | **public-executable** | Cell size → grid dims in planner |
| FEM hints | n/a | ✅ exec | planned | **public-executable** (FEM) | Planner builds `FemPlanIR`; execution currently requires `MeshIR` or external meshing extras |
| Hybrid hints | n/a | n/a | planned | semantic-only | Requires hybrid mode and backend |

All relaxation surfaces use defaults `1e-4 A/m` and `50000` steps. The exact
accepted-state residual is `max_torque_Apm` in `A/m`; `max_torque_T = mu0 *
max_torque_Apm` is its equivalent in `T`, while `max_rhs_norm_per_s` is a
separate dynamic observable in `1/s`. Budget exhaustion is completed but not
converged; numerical stagnation is failed/non-converged. The authoritative
completion record belongs to execution, never to sampled artifacts.

## Early planner rules

- `backend="auto"` resolves to `fdm` for `strict` and `extended` during execution planning.
- `backend="auto"` does not resolve hybrid implicitly.
- Hybrid planning is a deliberate opt-in, not a fallback.

---

## Cross-backend comparison tolerances

### Purpose

FDM and FEM solutions to the same `ProblemIR` will differ numerically due to discretization
differences. Comparisons must be under **physical** tolerances, not bitwise equality.

### Default tolerances

| Metric | Default tolerance | Notes |
|--------|-------------------|-------|
| Exchange energy (relative) | 1% | For meshes refined enough that discretization error is small |
| Effective field L2 norm | 5% | On matched/projected grids; dominated by boundary representation |
| Magnetization L2 norm | 1% | After sufficient relaxation with identical initial conditions |

### Convergence-rate requirement

Tolerance claims require a **convergence-rate study** demonstrating that:

1. The quantity of interest converges with mesh/grid refinement for each backend individually.
2. The FDM and FEM solutions converge to each other as both are refined.
3. The convergence rate is consistent with the expected order of the discretization scheme
   (second-order for FDM 6-point stencil, first- or second-order for FEM depending on element order).

Without a completed convergence study, comparison results are informational only and must not
be used as acceptance criteria.

### Comparison methodology

- **Grid matching**: FDM cell centers must be projected onto FEM nodes (or vice versa) using
  nearest-neighbor or interpolation. The projection scheme must be documented.
- **Boundary handling**: Boundary cells/nodes may be excluded from L2 norms if the geometric
  representation differs significantly between FDM voxels and FEM elements.
- **Time alignment**: Comparisons must be at identical simulation times. If adaptive stepping
  is used, outputs must be interpolated to common time points.
- **Reproducibility**: Comparison scripts must be deterministic and checked into the repository.

## Persistent observation runtime evidence model

### Checkpoint źródłowy 20.10.2026 — terminalne pola dużych domen

To rozszerzenie źródłowe nie promuje poniższych osi kwalifikacji. Terminalne
obserwacje FDM CPU/GPU (single-grid i multilayer) oraz FEM CPU/GPU używają
pojedynczych pól na callback, prywatnego spoolu F64LE, kompletności katalogu
i chunków CAS. Końcowy capture jest niezależny od cadence live. Nadal obowiązuje
lease: jedno pole do `memory_bytes / 16`, spool do `storage_bytes / 4`, publikacja
do połowy storage pozostałego po declared outputs i rezerwie spoolu, z osobną
rezerwą na mały manifest.
Nie jest to solver out-of-core; wybrane pole i końcowy stan M nadal wymagają RAM.
Katalogi i readiness nie hydratyzują wszystkich nowych pól binarnych.

FDM multilayer Airbox pozostaje target-only: H_eff = H_demag + kompletny uniform
Zeeman w A/m. CPU/CUDA współdzielą guardy i serializer; źródła nieprzeniesione
do planu (drives, antenna, current/Oersted itd.) zachowują jawny powód odmowy
H_eff, bez odebrania H_demag. Manifest v2 ma wspólny carrier topologii i osobne
generacje obu pól; czytnik zachowuje v1. FEM zachowuje własne natywne mapy oraz
metody demag; ta kompozycja FDM nie rozszerza capability FEM.

Okresowy Airbox w ścieżce wielowarstwowej FP64 CUDA PG-BB zachowuje pełen
okres w X i Y oraz otwartą oś Z. Wymaga zgodnego kroku siatki i zawarcia
wyrównanych obiektów źródłowych w siatce obserwacyjnej. Obserwacja używa
rozwiązanej liczby obrazów z planu źródłowego. Niezgodna geometria pozostawia
Airbox niedostępny z diagnostyką. Zakres i bramki numeryczne opisuje
[dokument PG-BB](../physics/0501-fdm-multilayer-projected-gradient-bb.md#airbox-observation-on-the-periodic-cell).

Dowód: analiza źródeł, bez buildów/testów/symulacji/browser. Runtime/UI/WebGL,
parytet CPU/GPU i kwalifikacja naukowa: **NOT VERIFIED**. Szczegóły i hashe:
[checkpoint dużych domen](../reports/2026-10-20/mx3-large-domains-airbox-heff.md).

Trwała obserwacja składa się z czterech niezależnie promowanych capability:
`runtime.live_residency`, `runtime.historical_observation`,
`runtime.logical_resume` i `runtime.exact_resume`. Każda ma osobne osie
`source presence`, `executability`, `validation` i
`production qualification` dla kanonicznych lane'ów
`fdm_cpu_reference`, `fdm_gpu_production`, `fem_cpu_public` oraz
`fem_gpu_public`. Obecność kodu, kompilacja, cache albo materialization nigdy
nie promują wyższej osi ani sąsiedniej capability.

| Capability | Zakres trybu | Lane | source presence | executability | validation | production qualification | Receipts |
|---|---|---|---|---|---|---|---|
| `runtime.live_residency` | strict, extended, future hybrid | `fdm_cpu_reference` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.live_residency` | strict, extended, future hybrid | `fdm_gpu_production` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.live_residency` | strict, extended, future hybrid | `fem_cpu_public` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.live_residency` | strict, extended, future hybrid | `fem_gpu_public` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.historical_observation` | strict, extended, future hybrid | `fdm_cpu_reference` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.historical_observation` | strict, extended, future hybrid | `fdm_gpu_production` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.historical_observation` | strict, extended, future hybrid | `fem_cpu_public` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.historical_observation` | strict, extended, future hybrid | `fem_gpu_public` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.logical_resume` | strict, extended, future hybrid | `fdm_cpu_reference` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.logical_resume` | strict, extended, future hybrid | `fdm_gpu_production` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.logical_resume` | strict, extended, future hybrid | `fem_cpu_public` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.logical_resume` | strict, extended, future hybrid | `fem_gpu_public` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.exact_resume` | strict, extended, future hybrid | `fdm_cpu_reference` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.exact_resume` | strict, extended, future hybrid | `fdm_gpu_production` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.exact_resume` | strict, extended, future hybrid | `fem_cpu_public` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |
| `runtime.exact_resume` | strict, extended, future hybrid | `fem_gpu_public` | `source_visible` | `unsupported` | `unsupported` | `unsupported` | brak |

Wartości osi pochodzą wyłącznie z `status_vocabulary`; szczegółowe tablice
receipts znajdują się w czterech odpowiadających wpisach `features[]` JSON.
Brak receipt oznacza brak wykonywalności i kwalifikacji, nie dowód negatywny o
możliwościach docelowej architektury. Wymuszony backend/device nie ma silent
fallbacku, a brak primary carriera jest typed unsupported. Task 0 jest
wyłącznie kontraktem źródłowym/dokumentacyjnym i nie promuje żadnej z czterech
capability.

### FDM: admission anizotropii materiałowej bez globalnych energii

Poprawka `crates/fullmag-plan/src/fdm.rs::has_referenced_material_anisotropy`
uzupełnia warunek obecności fizyki w single-grid i multilayer FDM o istniejącą
realizację skalarnej anizotropii materiałowej. Uwzględnia wyłącznie materiały
przypisane do magnesów, skończone i niezerowe współczynniki oraz poprawne osie.
Uniaxial wymaga jawnego Ku1; Ku2 bez Ku1 nie uzyskuje nowej wykonywalności.
Brak osi zachowuje domyślne Z dla uniaxial i X/Y dla cubic. Nie zmienia to
definicji energii, żądanego backendu/device, precision ani polityki fallbacku.
Kontrakty fizyczne: `docs/physics/0402-uniaxial-anisotropy.md` oraz
`docs/physics/0403-cubic-anisotropy.md`.

Zakres dowodów tej poprawki opisuje
`docs/plans/active/refactor_runtime/final/p8/53bf-fdm-material-anisotropy-admission.md`:
managed build, dziesięć produkcyjnych przypadków plannera i single-grid CPU Grid
PASS. Rust regression source nie były kompilowane. Multilayer/GPU runtime
i końcowe Compute po restore pozostają NOT VERIFIED.
Nie promuje to FDM CPU/GPU ani FEM CPU/GPU do `validated`; kwalifikacja
naukowa i pozostałe bramki lane'ów zachowują dotychczasowy status.


### Imported STL authoring (ADR 0081)

`ImportedGeometry` with a local `.stl` source, explicit positive SI scale and
`volume="full"` is an authored FEM input for the shared mesher in both strict
and extended modes. FEM CPU/GPU consume the resulting conforming MeshIR;
preprocessing does not select a solver device. FDM execution and imported CSG
children remain unsupported. Open surfaces may be displayed, but do not pass
volume meshing; touching, intersecting, open or ambiguous shells fail before
fallback. Preview topology never qualifies as a solver mesh.

The geometry capability is `Preview` (`fem=true`, `fdm=false`, `dsl=true`,
`boolean=false`). This records implemented authoring support, not production
or scientific qualification. Managed runtime, GPU execution and mesh/airbox
convergence remain separate gates. Requested GPU intent must fail explicitly
when unavailable and must never fall back to CPU. Source byte identity, units,
scale and asset ownership survive archive round-trip under ADR 0081; the
scientific domain partition is defined in physics note 0100 section 8.3.

### Multi-domain magnetoelasticity & coupled magnon-phonon (`G1`–`G8` Qualification)

The finite-strain elasticity gate G13.3 does not qualify magnetostriction
with Green–Lagrange kinematics. Both FEM devices reject this combination
until the energy, force and consistent tangent use the same deformation
measure. Small-strain magnetostriction and purely elastic finite-strain
models retain their existing gates. For finite-strain field output,
`pk1_stress` and `pk2_stress` describe the elastic contribution in both
discretizations (see [physics note 0700](../physics/0700-shared-magnetoelastic-semantics.md)).

The coupled frequency-response rows below apply to the native study runner.
The accepted FEM worker publishes magnetic matrix-free FMR bundles. An attempt
to submit a mechanical spectrum to that worker returns
`accepted_coupled_driven_artifacts_unsupported` during preflight.

Qualified in FP64 (`double`) across all 4 execution lanes (`fdm_cpu_reference`,
`fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu`) and
4-rank MPI batch execution. Full measured metrics, analytical oracles, `.zarr`
SHA-256 archive hashes, `resolved_execution_lane` / `execution_receipt`
summaries, and conscious v1/v2 physics scope boundaries (External Audit #2
§§7–8) are recorded in
`docs/reports/2026-11-26-magnetoelastic-phonon-qualification-report.md`.
Physics contracts: `docs/physics/0700-shared-magnetoelastic-semantics.md`,
`docs/physics/0710-fdm-magnetoelastic-small-strain.md`,
`docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md`, and
`docs/physics/0725-coupled-magnon-polaron-frequency-domain.md`.

| Capability ID | Lanes / Precision | Status | Qualification Gates & Verified Scope |
|---|---|---|---|
| `magnetoelastic_prescribed_strain` | `fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` (FP64, strict) | `validated` | `G1` (Mode 1 vs Mode 2 hydrostatic offset $-\frac{1}{3}B_1\operatorname{tr}\boldsymbol{\varepsilon}$ to `2.27e-16`), `G4` (frozen-lattice Turov–Shavrov gap across all 4 lanes `< 2.27e-8` + 50 ns TD FMR `1.99e-6`), `docs/reports/2026-11-26-magnetoelastic-phonon-qualification-report.md`. |
| `magnetoelastic_quasistatic_single_body` | `fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` (FP64, strict) | `validated` | `G1` (20/20 variational FD models across cubic, hexagonal $B_1..B_4$ with isolated $B_4$, trigonal $3m$ $C_{14}\neq 0$, Bond $SO(3)$, Melcher $\mathcal{O}(\omega^2)$ `< 5.91e-10`; free cube $\varepsilon_{xx}=+\lambda_{100}$ excess `< 8.92e-30 << 1e-26`), `G4` (`stress_free` `36.040`/`17.704 A/m`, `clamped` `8.535`/`36.040 A/m`, live 5-lane 1× $\Delta K_{c1}^{\text{ms}}$ `< 1.14e-12`). |
| `magnetoelastic_quasistatic_multidomain_fm_nm` | `fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` (FP64, strict; conforming $\Omega_{\text{FM}}\cup\Omega_{\text{NM}}$ without $\Omega_{\text{air}}$) | `validated` | `G1` (two-body RBM `12`/`6` modes), `G2` (Flauger 1D $\text{Ni}(250\,\text{nm})/\text{Al}(100\,\text{nm})$ bilayer $\partial_x u_x = -4.48228\times 10^{-6}$, $\sigma^{\text{tot}}=(0,+0.443746,-2.971754)\,\text{MPa}$ `< 9.10e-14` across all 4 lanes incl. direct Zarr `eps`/`sigma`; $\text{CoFeB}/\text{SiO}_2$ $L/t=33$ cantilever $p_u=2$ `0.807% < 1%` & `Prism6 MITC6/ANS+EAS-1` `0.850% < 5%`, rank `12`), `G8` (converged YIG/GGG FDM↔FEM `6.57e-14`). |
| `magnetoelastic_elastodynamics_time_domain` | `fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` + MPI `N=1,2,4` (FP64, strict) | `validated` | `G3` (IDT Rayleigh SAW $\text{YZ-LiNbO}_3$ `0.466%`, Thomsen bipolar pulse `0.301%`, `ADE-CFS-PML` `1.62e-5` & `ABL` `5.08e-4` across $0^\circ,30^\circ,60^\circ$, FEM CPU `5.45e-4`, FEM GPU CD `4.45e-4` & Gen-$\alpha$ `2.41e-4` `< 1e-3`), `G5` (48 PPW TD FFT `112.33 vs 112.62 MHz`, `0.251%`), `G6` (passive YIG/GGG Fresnel `0.028%`, $R_P+T_P=0.999996$; active FMR directional pump $u_\pm$ in GGG & active YIG $|\sigma^{\text{mel}}|/|\sigma^{\text{el}}|=0.718$), `G7` (Thm 5.1 $\mathcal{O}(\Delta t^2)$ ratios `4.13, 4.04` with active drive + Gilbert, linearized $\mathbf{L}_{\text{lat}}+\mathbf{S}_{\text{spin}}$ `3.29e-4`), `G8` (FDM 3-way `5.51e-16`, FEM CPU↔GPU `4.04e-15`/`6.15e-16`, MPI FDM `1.79e-16`, FEM MUMPS BLR `2.54e-14` + 4-rank batch). |
| `magnetoelastic_thermal_langevin_fdt` | `fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` (FP64, classical $k_B T \gg \hbar\omega$) | `validated` | `G8` Part (a): autonomous potential $\mathcal{H}_0 = T + E_{\text{pot},0}$ after $t_{\text{eq}}\ge 5/\Gamma_{\min}$, excluding $6 N_{\text{free\_comp}}$ RBMs; FDM GPU `kin=1.0038`, `pot=1.0274`, `tot=1.0156 k_B T` (`tau_int=5.19`, `SE=0.0138 < 3%`), FDM CPU `(0.9994, 1.0188)`, quadrature-sampled consistent FEM mass covariance error `1.10e-2` (CPU) / `2.10e-2` (GPU) (`< 3%` strict across all 4 lanes). Cryogenic quantum noise ($T \ll hf/k_B$) remains outside v2.0 scope. |
| `magnetoelastic_coupled_modal_eigen` | `fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` (FP64, strict; certified `u0`) | `validated` | `G3` (Rayleigh SAW $\text{SiO}_2$ `0.131%`, $\text{YZ-LiNbO}_3$ `0.013%`), `G5` (YIG 5 GHz 1-TA `79.6312 MHz` & 3D doublet `112.6155 MHz` + dark mode `5.000 GHz` `< 0.003%` across all 4 lanes; $|\chi_{\text{ph}}-0.5|=1.41\times 10^{-3}$; LA $\sin(2\varphi)$ & SH $\cos(2\varphi)$), `G6` (HBAR Mason roots `0.161%`/`0.043%`, FEM GPU Sylvester inertia `9/9`, `NPIVOTS=0`, `4.45e-15`), `G7` (Melcher birefringence ratio `1.55e-6` + exact $B_2=K_{u1}$ cancellation `0.00978 MHz < 0.01` vs `29.59 MHz > 10`), `G8` (FDM↔FEM $\omega_n(k)$ `3.69e-5`). |
| `magnetoelastic_coupled_frequency_response` | `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` (FP64, strict; certified `u0`) | `validated` | `G6` Part (b4) (active FMR-pumped YIG/GGG HBAR harmonic response sweep on `fdm_cpu_native_hpc` MKL PARDISO `mtype=13` & `fdm_cuda` cuDSS `CUDSS_C_64F` with `NPIVOTS == 0`: `f_peak=1.1343 GHz` matching Mason `0.000%`, `34.7×` resonance, CPU↔GPU `1.91e-12`) + Task 13/14/15b FEM/FDM harmonic response parity (`< 1e-14` CPU↔GPU); `Float32`, uncertified `u0`, DMI, `Lebedev4Grid`, and `PlaneStress2D` remain fail-closed. |
| `elastic_only` (pure-phonon 0-magnet mode) | `fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` (FP64, strict; `Eigenmodes`, `FrequencyResponse`, `Quasistatic`, `Elastodynamics`) | `validated` | Task 15b (`examples/validation/test_task15b_pure_phonon_elastic_only.py`, 6/6 groups) + `G3` (`SiO2`/`YZ-LiNbO3` SAW & Thomsen): Bulk LA/TA (4 lanes, FEM `< 9.77e-14`), Lamb $S_0/A_0/S_1/A_1$ (`0.004%–0.434%`), Rayleigh (`0.013%–0.131%`), Love $L_0/L_1$ (`0.022%–0.561%`), Sezawa $M_{11}/M_{21}$ (`0.026%–0.819%`), plus fail-closed DSL/IR/API v2/Zarr/`FMVP v5` gates (`docs/reports/2026-11-26-magnetoelastic-phonon-qualification-report.md`). |
| `include_barnett_gyromagnetic` | All backends / devices | `deferred` (fail-closed) | Planner rejects with `barnett_gyromagnetic_deferred_to_v2_1`; consciously deferred beyond v2.0. |
| `include_shape_rotation` | All backends / devices | `deferred` (fail-closed) | Moving surface demag charge $\delta\mathbf{n}$ rejected with `shape_rotation_deferred_to_v2_1`; consciously deferred beyond v2.0. |
| `incompressible_taylor_hood` ($\nu_{\text{eff}} \ge 0.499$) | FEM CPU / GPU | `deferred` (fail-closed) | `Tet4` blocked for $\nu_{\text{eff}}\ge 0.48$, `Tet10` $\bar{\mathbf{B}}$ SRI covers $0.45 < \nu_{\text{eff}} < 0.499$, $\nu_{\text{eff}}\ge 0.499$ rejects with `incompressible_taylor_hood_deferred_to_v2_1`. |
| Hybrid backend & `Float32` spectral/FEM mechanics | Hybrid; `Float32` coupled/spectral/FEM | `unsupported` / `planned` (fail-closed) | Hybrid mechanics remains `planned`; `Float32` coupled elastodynamics, spectral eigen/FR, and FEM mechanics fail closed; forced `device="gpu"` without GPU fails closed (`forced_gpu_unavailable_no_cpu_fallback`). |

### Multilayer FDM MTJ dynamics, transport, circuit, and observables (Milestone 1)

Milestone 1 adds three separate FP64 multilayer FDM capability rows in
`docs/specs/capability-matrix-v0.json` without modifying the existing
`fdm_multilayer_fixed_explicit_rk` row:

| Capability ID | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Validation state | Scope and fail-closed rules |
|---|---|---|---|---|---|---|
| `mtj.multilayer_interfaces.fdm_m1.v1` | `reference_executable` | `production_executable` | `unsupported` | `unsupported` | `physics_validated` | Variable-dz multilayer FDM FP64 IEC (`J1`/`J2`), static unidirectional `ExchangeBiasInterface` (EB-1), and `InterfacialAnisotropy` (iPMA + live VCMA); FEM, single-grid FDM, FP32, Mauri/granular AF, and Voronoi fields fail closed. |
| `mtj.tunnel_transport_and_circuit.fdm_m1.v1` | `reference_executable` | `production_executable` | `unsupported` | `unsupported` | `physics_validated` | Multilayer FDM FP64 3D FVM charge transport with sharp MgO Robin tunnel barrier (linear and nonlinear BDR), `InterfaceCppSTT`, stage-coupled `ExternalCircuit` DAE (`four_terminal`, `two_terminal_with_field_line`, `series_rectenna`, finite/ideal bias-tee), dynamic pillar/field-line Oersted superposition, and dielectric breakdown abort/rollback. Forced GPU fails closed without CPU fallback; `Relaxation` rejects non-conservative STT and nonzero bias. |
| `mtj.observables_and_sweeps.fdm_m1.v1` | `reference_executable` | `production_executable` | `unsupported` | `unsupported` | `physics_validated` | Multilayer FDM FP64 online electrical/spin-diode/vortex observables (13 canonical `QuantityId` entries), electrical `R(H)` hysteresis (nonzero `dc_bias_current` requires damped LLG settle and rejects conservative minimizers), `IvSweep`, `BiasCurrentSweep`, `RfFrequencySweep`, and offline Python spatial-FFT/core-energy helpers. |

Clean-tree RTX 3080 (`sm_86`, `FULLMAG_REQUIRE_CUDA_TESTS=1`) qualification receipts on commit
`c3c8642eb27c4ca3cfc7e0bf9094ce562afbe9e1` (`MTJ-EV-M1-1-SAF-B1` 5/5, `MTJ-EV-M1-2-TRANSPORT-CIRCUIT` 6/6,
`B2-RH` 2/2, `B3-MODES` 3/3, `B4-CHIRALITY` 3/3, `B6-IV-RECTENNA` 4/4) pass with zero warm-step full-vector
H2D/D2H transfers and zero silent fallback (`just verify-mtj-qualification`; see
[`docs/validation/mtj-qualification-matrix.md`](../validation/mtj-qualification-matrix.md)).

### Swept-prism FEM MTJ interfaces, broken-H1 transport, circuit, eigenmodes, and sweeps (Milestone 2)

Milestone 2 adds three FP64 swept-prism FEM MTJ capability rows in
`docs/specs/capability-matrix-v0.json` without altering the Milestone 1 FDM rows:

| Capability ID | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Validation state | Scope and fail-closed rules |
|---|---|---|---|---|---|---|
| `mtj.multilayer_interfaces_and_eigenmodes.fem_m2.v1` | `unsupported` | `unsupported` | `production_executable` | `production_executable` | `physics_validated` | Conforming swept-prism (`mixed_certificate_v3`, cylinder and tapered `Cone` frusta) FEM FP64 RKKY (`J1`/`J2`), static unidirectional `ExchangeBiasInterface` (EB-1), `InterfacialAnisotropy` (iPMA + live VCMA), and linearized `Full2x2` eigenmodes (CPU & CUDA cuDSS Hermitian/general); `Relaxation` rejects non-conservative STT and `BrokenH1Robin`, FP32 and Voronoi fields fail closed. |
| `mtj.broken_h1_transport_circuit_demag.fem_m2.v1` | `unsupported` | `unsupported` | `production_executable` | `production_executable` | `physics_validated` | Swept-prism FEM FP64 broken-$H^1$ Robin tunnel transport (`fem_charge_tunnel_broken_h1_robin.v1`, linear and nonlinear BDR), `InterfaceCppSTT` (FL + optional RL reaction), stage-coupled `ExternalCircuit` DAE (`four_terminal`, `two_terminal_with_field_line`, `series_rectenna`, finite/ideal bias-tee), dynamic pillar/`AnalyticStrip` Oersted superposition, and split-interface airbox demag (`matched_facet_pair`); `SolvedAntennaDrive` (`0950`), `VolumetricEffectiveSigma`, `Relaxation` with active STT/circuit, and FP32 fail closed, and forced GPU fails closed without CPU fallback. |
| `mtj.observables_and_sweeps.fem_m2.v1` | `unsupported` | `unsupported` | `production_executable` | `production_executable` | `physics_validated` | Swept-prism FEM FP64 persistent `PersistentFemMtjSession` electrical `R(H)` hysteresis (`hysteresis.zarr`, implicit 4T probe + DC-biased settle, `per_layer_m_avg`), `IvSweep` (breakdown guardrail), `BiasCurrentSweep`, `RfFrequencySweep` (lock-in + Zarr node snapshots), and volume-weighted polarity-agnostic `compute_fem_vortex_core`. |

Clean-tree RTX 3080 (`c3c8642eb27c`) qualification receipts (`MTJ-EV-M2-1-B1-FEM-SAF` 4/4, `M2-1-B3-FEM-EIGEN`
10/10, `M2-2A` 3/3, `M2-2C` 4/4, `M2-2D` 4/4, `M2-2D2` 7/7, `M2-2E-FEM-GPU-PARITY` 6/6) promote `fem_cpu_public`
and `fem_gpu_public` to `production_executable` (`physics_validated`) with zero silent GPU fallback.

### Tier-2 coupled charge-spin transport, volumetric MgO reference, and solved-antenna circuit drive (Milestone 3.1)

Milestone 3.1 appends three FP64 capability rows in
`docs/specs/capability-matrix-v0.json` without modifying Milestone 1 or
Milestone 2 rows:

| Capability ID | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Validation state | Scope and fail-closed rules |
|---|---|---|---|---|---|---|
| `mtj.tier2_valet_fert_transport.m3_1.v1` | `reference_executable` | `partial_production_executable` | `partial_production_executable` | `partial_production_executable` | `physics_validated` | 3D coupled $(\Phi,\boldsymbol{\mu}_s)$ Valet–Fert drift-diffusion (`fdm_charge_spin_multilayer_fv.v1`, `fem_charge_spin_broken_h1_mortar.v1`) with reciprocal SHE/ISHE, AMR/AHE, Onsager-symmetric `MixingConductance`, `SpinMemoryLossReservoir`, optional MgO `TunnelBarrier` (`BrokenH1Robin`), and self-consistent Gilbert torque $\mathbf{T}_G$ on variable-`dz` multilayer FDM (CPU & CUDA `cuDSS`, zero warm H2D/D2H) and swept-prism FEM (CPU & CUDA `cuDSS`); `Relaxation` with STT, FP32, and forced GPU without GPU fail closed. |
| `mtj.tunnel_barrier.volumetric_ref.fem_m3_1.v1` | `unsupported` | `unsupported` | `partial_production_executable` | `partial_production_executable` | `physics_validated` | Swept-prism FEM FP64 Formulation 2B explicit meshed MgO spacer volumetric reference (`fem_charge_tunnel_volumetric_sigma_eff.v1`) verifying convergence against Formulation 2A (`BrokenH1Robin`) on CPU and GPU; FDM, FP32, and `Relaxation` fail closed. |
| `mtj.external_circuit.solved_antenna_drive.m3_1.v1` | `unsupported` | `unsupported` | `partial_production_executable` | `partial_production_executable` | `physics_validated` | Coupling of solved `0950` antenna drive (`mtj_solved_antenna_drive_0950.v1`) into swept-prism FEM FP64 `ExternalCircuit` DAE (`series_rectenna`, `two_terminal_with_field_line`) on FEM CPU and GPU; FDM, FP32, and missing antenna stage fail closed. |

Clean-tree RTX 3080 (`c3c8642eb27c`) receipts (`MTJ-EV-M3-1A-SOLVED-ANTENNA` 5/5, `M3-1B-VOLUMETRIC-2B` 4/4,
`M3-1C-VALET-FERT-FEM` 4/4, `M3-1D-MULTILAYER-FDM` 4/4) promote these bounded Milestone 3.1 workloads to
`partial_production_executable` (`physics_validated`) with CPU↔CUDA `<= 1e-10` and FDM↔FEM `< 1%`.

### Granular Voronoi fields, Sampled materials, and moving-aperture vortex core energy (Milestone 3.2)

Milestone 3.2 appends one FP64 capability row in
`docs/specs/capability-matrix-v0.json` without modifying Milestone 1,
Milestone 2, or Milestone 3.1 rows:

| Capability ID | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Validation state | Scope and fail-closed rules |
|---|---|---|---|---|---|---|
| `mtj.voronoi_granular_and_vortex_energy.m3_2.v1` | `reference_executable` | `production_executable` | `production_executable` | `production_executable` | `physics_validated` | `voronoi_granular_field.v1` (`Ms`, `Ku1`, `axis_distribution`, `gb_exchange_scale`) and inline `Sampled` `Ku1`/`AnisotropyAxis` material fields plus online polarity-agnostic `VortexCoreState` and moving-aperture `VortexCoreLocalEnergy` ($r_{\mathrm{ap}} = 16\;\mathrm{nm}$, superseding M2 FEM `0.0` placeholder at $T=0$ & $300\;\mathrm{K}$) across standalone, multilayer, `TimeEvolution`, `Relaxation`, `Hysteresis`, and FEM sweeps on FP64 FDM/FEM CPU/GPU; FP32 spatial fields and forced GPU without GPU fail closed. |

Clean-tree RTX 3080 (`c3c8642eb27c`) receipts (`MTJ-EV-M3-2A-VORONOI-FEM` 2/2, `M3-2B-VORONOI-FDM` 3/3,
`M3-2C-B5-VORTEX-ENERGY` 4/4) qualify all four lanes (`production_executable`, `physics_validated`).

### Four-lane thermal Brown sLLG and B5 300 K parity (Milestone 3.3)

Milestone 3.3 appends one FP64 capability row in
`docs/specs/capability-matrix-v0.json` without modifying Milestone 1,
Milestone 2, Milestone 3.1, or Milestone 3.2 rows:

| Capability ID | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Validation state | Scope and fail-closed rules |
|---|---|---|---|---|---|---|
| `mtj.thermal_sllg_four_lane.m3_3.v1` | `reference_executable` | `production_executable` | `production_executable` | `production_executable` | `physics_validated` | FP64 fixed-step Stratonovich Heun thermal Brown sLLG across variable-$\Delta z_l$ multilayer FDM (CPU & CUDA Philox with SplitMix64 layer/step keys and per-cell `ms_field`/`alpha_field`, zero warm-step H2D/D2H) and swept-prism/Tet4 FEM (CPU `mt19937_64` & CUDA `splitmix64` `CAP-THERM-GPU-001` using variational DG0 $W_i = \sum_e M_{s,e}\int_e N_i\,\mathrm dV$ on Tet4 and `mixed_certificate_v3` Prism6 MTJ stacks), preserving `SystemEntropy` resolved nonzero seed provenance and zero silent CPU fallback; multilayer `FP32`/`RK4`/`ABM3`/adaptive, FEM GPU `FP32`/adaptive, and `Relaxation`/`Eigenmodes` fail closed. |

Clean-tree RTX 3080 (`c3c8642eb27c`) receipts (`MTJ-EV-M3-3B-FDM-THERMAL` 3/3,
`MTJ-EV-M3-3C-FOUR-LANE-THERMAL` 3/3) qualify Boltzmann equipartition FDT and B5 `300 K` Voronoi/Prism6
MTJ parity across all four lanes (`production_executable`, `physics_validated`).

### Control Room API v2, Parameter Parity, and UI Overlays (Milestone 3.4)

| Capability ID | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Validation state | Scope and fail-closed rules |
|---|---|---|---|---|---|---|
| `mtj.control_room_authoring_and_analysis.m3_4.v1` | `implemented` | `implemented` | `implemented` | `implemented` | `unvalidated` | OpenAPI v2 CRUD + clone-only `/model/mtj-validation`, 4-layer parameter parity (`docs/specs/mtj-authoring-parameter-parity-v1.json`), `Unsupported(_)` / `granular_thermal_af` / deferred circuit fail-closed UI locking, electrical hysteresis / I-V / bias / spin-diode charts, and shared 3D/2D vortex-core & spatial-FFT overlays. |

Clean-tree (`c3c8642eb27c`) receipts `MTJ-EV-M3-4-API-V2` (5/5), `MTJ-EV-M3-4-AUTHORING-PARITY` (5/5 across all
4 layers with zero skipped layers), and `MTJ-EV-M3-4-CONTROL-ROOM-UI` (22/22 across 6 Vitest files) PASS;
`validation_state` remains honestly `unvalidated` pending Stage 2 CI live headless Chromium `smoke:mtj-authoring-ui`.

### Finite-Layer Open-Airbox P1/P2 Eigensolve, Nodal-LLG Operator, Fourier v2 Projection, and Localized RF Response (Audit Stages 1–6 + Astra Review Remediation)

| Capability ID | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Validation state | Scope and fail-closed rules |
|---|---|---|---|---|---|---|
| `fem.open_airbox_p1_p2_eigen_and_fourier_v2.v1` | `not_applicable` | `not_applicable` | `implemented` | `implemented` | `unvalidated` | Separated $V_m$ (H1 P1) / $V_\phi$ (H1 P2 on non-pyramid open meshes, P1 on `Pyramid5`) shared-domain Poisson airbox assembly (`FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2`/`_P1` + `FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG` exact nodal LLG linearization matching time-domain LLG Jacobian to $O(\epsilon^2)$), unified `local_dipole` Robin BC (`robin_beta_mode=4`) across relaxation and eigensolve, stationary transverse-torque certificate gate (`torque_tol` fail-closed with finite check & worst node/XYZ diagnostics preserved on error), volume-averaged demag fields from the full native H1(P2) coefficient vector on tet4, prism6 and hex8 (`fullmag_fem_p2_volume_average_gradient_workspace_evaluate_v1`), with separately identified vertex traces, `potential_order`/`magnetization_order`/`phi_dof_count`/`sample_count` provenance across CPU Schur and GPU cuDSS/PETSc certificates, incremental cuDSS VRAM budget check, planner canonicalization/rejection of periodic `KPath`/nonzero $k$ on `open_airbox_k0`, backward-compatible `eigen/fourier_spectrum.v1.json` + exact lumped tet4 volume-mean normalized `eigen/fourier_spectrum.v2.json` (`delta_m`/`delta_M`, `region_id` masking, `>= 3` thin-film window axis guard, `line`/`explicit`/`plane`), equilibrated-SVD Gram-metric cluster subspace weight $aG^{+}a^{\mathsf H}$ with honest fallback labeling, generation-pinned `/fourier-query` API (with off-grid exact-from-saved-field evaluation and dominant-component `phase_component`), and Control Room finite-sample / single-$k$ / true opposite-$\pm k$ / cluster / generation-pinned spatial viewer UI. |
| `fem.localized_rf_response_and_time_comparison.v1` | `not_applicable` | `not_applicable` | `implemented` | `implemented` | `unvalidated` | Typed `SpatialRfProfileIR` / `fm.SpatialRfProfile` (`uniform`, `gaussian_spot` with `center_m`, `sigma_m`, `k_src_rad_per_m`, `region_id`, strict non-bool validation, and `B_rf / mu0` unit conversion) on `FrequencyResponse`, per-node spatial RF drive assembly in `frequency_response.rs` with fail-closed `region_id` masking, production gyromagnetic LLG tangent RHS $b = -\gamma_0 T^{\mathsf T}(\mathbf m_0\times\mathbf h_\omega)$ on both CPU and GPU paths, accepted Control Room worker admission for explicit FEM GPU / `cuDSS` (`gpu_sparse_direct`) / `schur_reduced` / `RelaxedInitialState` / periodic & Floquet slices (with strict no-CPU-fallback and real resolved lane/UUID provenance), automated `FD18` reference-operator physics validation gates (`tests/physics_validation/frequency_domain.rs`: Kittel DC & resonance, uniaxial anisotropy, exchange standing spin waves, $\alpha \le 10^{-3}$ sharp resonance, textured tangent orthogonality & modal-expansion parity), modal-expansion driven response, and reproducible CoFeB qualification scripts (`examples/cofeb_finite_layer_qualification/cofeb_finite_layer_qualification.py`, `examples/cofeb_2300x700_p2_dense_dispersion/cofeb_2300x700_p2_dense_dispersion.py`). Managed GPU runtime qualification remains `NOT VERIFIED`. |

The following receipts describe the earlier build on port 13007 and its associated source checks. The revised nodal demag weighting, full P2 recovery and generation-bound Fourier projection require qualification against the revised source.
- **Host-verified (PASS):** Scientific docs contracts (`0830`/`0831` + `.source-map.json` + `scripts/check_physics_docs_gate.py`), Python IR / script-export / verifier / provenance-replay / CoFeB-qualification `pytest` suites (265 + 48 tests passing), and Control Room `typecheck`, `check:api-hygiene`, `eslint --max-warnings=0`, and `vitest` (`FourierDispersionSpectrumCard.test.tsx` 4/4 PASS).
- **Docker DEV + RTX 4080 SUPER (`sm_89`) verified (PASS):**
  - Rebuilt `13007` stack (`just docker-dev-codegen`, `libfullmag_fem.so` + Rust backend + Control Room frontend) with all 19 Astra technical review remediations (`C1`, `C2`, `H1–H9`, `M1–M6`, `L1–L2`).
  - Native C++ MFEM + `libfullmag_fem.so` (`poisson_airbox_shared_domain_test.cpp`): **13/13 PASS**, including `finite_airbox_p2_lumped_nodal_llg_matches_vector_fd_jacobian` (`err_1e-4=4.378e-09`, `err_1e-5=4.405e-11`, $99.4\times$ quadratic $O(\epsilon^2)$ convergence against vector finite-difference LLG Jacobian) and `audit_h2_p2_edge_interior_demag_average` (`max_rel_err=1.417e-14` vs degree-2 MFEM Gauss quadrature).
  - Native Rust `cargo +nightly test --locked --offline`: `fullmag-plan` (3/3), `fullmag-runner` (5/5 including `production_rf_payload_matches_macrospin_gyromagnetic_susceptibility`, `tet4_p2_edge_bubble_and_linear_produce_exact_volume_averaged_negative_gradient`, `finite_fourier_preserves_signed_k_and_cluster_weight`, and `localized_rf_matches_linear_time_response`), `fullmag-api` (18/18 including `/fourier-query` off-grid exact-from-saved-fields, `phase_component`, and `subspace_weight_kind`).
  - Live GPU P1/P2 + `LUMPED_NODAL_LLG` + Fourier v2 end-to-end run on **full CoFeB `2300 × 700 × 1.7 nm`** (`Ms=521 kA/m, Aex=15 pJ/m, Ku1=164.814 kJ/m^3, B_ext=25 mT @ 88 deg, h=14 nm, air_hmax=450 nm, poisson_robin`, run `run-live-34a032b2...` on `13007`):
    - Equilibrium relaxation converged in 125 steps; `static_demag_p1_max_transverse_torque_a_per_m = 0.7841 A/m` (`< 0.796 A/m`).
    - `solver_model = k0_poisson_airbox_gpu_augmented_cudss`, `algebraic_form = full_coupled_descriptor`, `magnetization_order = 1`, `potential_order = 2`, `q_dof_count = 39032`, `phi_dof_count = 174670`, `negative_at_origin = 174670` (zero unstable modes), `267` Sylvester-certified modes in `[0.25, 3.25]` GHz, `160` returned certified modes in `[0.5758, 2.2189]` GHz (`eps_full ~ 1.1e-11..3.4e-11`, `eps_phi ~ 5.5e-16..4.4e-15`, `32` saved 3D mode fields).
    - `fourier_spectrum.v2.json`: `321` $k_x$-points in `[-40, +40] rad/µm`, `total_weight_m3 = 2.737000e-21 m^3` (`V_ratio = 1.000000` vs exact $2300\times 700\times 1.7\ \text{nm}^3$), bulk fundamental Mode 28 at `0.9536 GHz` vs Kalinikos–Slavin $n_y=0$ `0.9602 GHz` (`0.68%`), plus edge-localized branch (`0.58–0.95 GHz`) and discrete Fabry–Pérot / transverse subbands.
    - Full end-to-end `scripts/verify_fem_frequency_domain_eigen_artifacts.py <ANALYSIS_ROOT> --require-finite-layer-p2-fourier-v2` **PASS (exit 0, `immutable_verified`)**, including `equilibrium_content_sha256` producer-provenance replay, Sylvester `window_certificate` validation, P2 potential/demag manifest, and Fourier v1/v2 gates; live HTTP `/fourier-spectrum.v2` and `/fourier-query` return `200 OK` with `source_schema_version = eigen_fourier_spectrum.v2`, `phase_component`, and honest `subspace_weight_kind`.
- **Remaining `NOT VERIFIED` qualification items (`validation_state` remains `unvalidated`):**
  - Identical-problem CPU ↔ GPU numerical parity comparison on CoFeB.
  - Multi-resolution mesh convergence sweep (`h = 14 / 10 / 7 nm` and `z_layers = 1 / 2`) passing `verify_fem_open_airbox_k0_convergence.py`.
  - Live full-FEM localized-RF frequency-response vs linear time-domain LLG comparison on CoFeB (interior + edge spots).
  - Pre-existing `checkNarrowViewport` inspector failure in `just docker-dev-browser-qa` (unrelated to Analyze/Eigensolve).

### Curvilinear Geometries: Surface-Normal PMA, Curvilinear Interfacial DMI, and Cut-Cell T0+

| Capability ID | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Validation state | Scope and fail-closed rules |
|---|---|---|---|---|---|---|
| `curvilinear.surface_normal_pma_and_idmi.v1` | `implemented` | `implemented` | `implemented` | `implemented` | `unvalidated` | Geometry-driven `fm.fields.surface_normal(polarity, source)` (4-tier planner pipeline: `analytic_sdf` → `cad_brep` → `mesh_harmonic` → explicit `sampled`/`vector_function`) and 3-component `fm.fields.vector_function((fx, fy, fz), frame)` (`field_expr.v1`) across `Material(anisU=...)`, `InterfacialDMI(D, interface_normal=...)`, `ProblemIR` (`dmi_interface_normal`, `interface_normal_field`, `dmi_vector_field`, `dmi_normal_field`), and Control Room Material / Physics / Region Inspectors. FDM CPU and FDM GPU (FP64) implement the conservative arithmetic-averaged Bond-Moriya operator with vacuum-masked SDF cut-cell apertures (`T0+` across `Cylinder`, `Sphere`, `Ellipsoid`, `Cone`, `Torus`, curved waveguides, and CSG shells); FEM CPU and FEM GPU (FP64) assemble spatially varying P1 $\mathbf d_e(q)$ at quadrature (`order=2` on `tet4`, `order=3` on `prism6`/`pyramid5`/`hex8`) into the existing skew-symmetric CSR DMI operator (`0` changes to GPU SpMV kernels). Singular normals (`degenerate_normal_field`), FP32 curvilinear/non-$+\hat{\mathbf z}$ FDM GPU (`spatial_material_requires_fp64`), scalar-to-vector field mismatches, and forced GPU without GPU fail closed without silent CPU fallback. See [note 1060](../physics/1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md). |

- **Source & unit verification (PASS):**
  - Scientific docs contract: `validate_scientific_docs.py` on `docs/physics/1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.source-map.json` + 63/63 validator self-tests; `scripts/test_curvilinear_geometries_physics_analytics.py` (14/14 SymPy/NumPy/SciPy analytical & convergence checks).
  - Python DSL, OpenAPI & script round-trip: `test_curvilinear_fields_and_dmi.py` (4/4), material/script-builder suites (121/121), live-client suites (66/66), public API docs (11/11), `generate_python_api_models.py --check`.
  - Rust workspace inside managed Docker DEV group (`backend-1`): `fullmag-expr`, `fullmag-ir`, `fullmag-authoring`, `fullmag-engine` lib (448/448 including Bond-Moriya legacy parity & cut-cell variational checks), `fullmag-plan` lib (764/764 including hollow spherical shell `surface_normal`, `degenerate_normal_field`, FP32 `spatial_material_requires_fp64`, and `vector_function`), `fullmag-fdm-sys` (41/41), `fullmag-fem-sys` (61/61), `fullmag-runner` FDM CPU & CUDA DMI tests (74 passed), `fullmag-api` DMI (25/25), `material_field` (8/8), and OpenAPI contract suites.
  - Control Room UI inside managed Docker DEV group (`frontend-1`): OpenAPI v2 codegen (`just docker-dev-codegen`), `check:api-hygiene`, `check:architecture-hygiene`, `typecheck`, `eslint --max-warnings=0`, and full Inspector Vitest suite (234/234 files, 2233/2233 tests including `curvilinearNormalField.test.ts` and `inspectorArchitectureGuard.test.ts`).
- **Native CPU & GPU runtime verification on `NVIDIA GeForce RTX 4080 SUPER` (PASS):**
  - `backends/fdm/tests/curvilinear_dmi_cuda_runtime.cpp`: `PASS: fdm_curvilinear_dmi_cuda_runtime` + `compute-sanitizer --tool memcheck --error-exitcode=1` (`ERROR SUMMARY: 0 errors`), verifying `FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1`, FP32 fail-closed, legacy $+\hat{\mathbf z}$ vs Bond-Moriya parity ($<10^{-13}$), `EDEN_DMI` sum vs `dmi_energy_joules` ($<10^{-13}$), and GPU variational derivative.
  - `backends/fem/tests/curvilinear_dmi_contract.cpp` + `cuda_csr_dmi_prism_contract.cpp`: `PASS: fem_curvilinear_dmi_contract` + `compute-sanitizer --tool memcheck --error-exitcode=1` (`ERROR SUMMARY: 0 errors`) + `FEM cuda_csr_dmi_prism_contract PASS`, verifying `degenerate_normal_field`, CSR skew-symmetry, variational derivative ($<10^{-12}$), 964-node `prism6` spherical shell hedgehog ($8\pi R h D$ within $<3\%$), and CPU↔GPU parity ($<10^{-12}$).
- **Live Browser QA (`http://127.0.0.1:3293`, PASS):**
  - Visible 3D WebGL viewport rendering (`568×321` canvas, `0` console errors); verified **Object Material** `Surface normal` (`Analytic SDF`) → `body.anisU = fm.fields.surface_normal(source="analytic_sdf")` and **Interfacial DMI** `Surface normal` (FDM FP64 notice) + `Vector fn` (`x`, `y`, `0`) → `body.dmi_interface_normal = fm.fields.vector_function(("x", "y", "0"))` with stable Inspector state.
- **Deferred / `NOT VERIFIED` (`validation_state` remains `unvalidated`):**
  - Full multi-resolution managed qualification receipts for curved shells across all 4 lanes, `InterfacialAnisotropy` (`1010`) curved geometric normal extraction, and higher-order P2 isoparametric curved FEM geometry elements.

### Parametric Study Loops, Multi-Dimensional Mode Tracking, and PCSS MicroLab DAG Orchestration (ADR 0093)

| Capability ID | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Validation state | Scope and fail-closed rules |
|---|---|---|---|---|---|---|
| `study.parametric_loops_and_mode_tracking.v1` | `planned` (`source_visible` foundations only) | `planned` (`source_visible` foundations only) | `planned` (`source_visible` foundations only) | `planned` (`source_visible` foundations only) | `unvalidated` (NOT `production_qualified`, `validated_workloads=[]`) | Declarative `study_pipeline.v3` `StudyPipelineNode::Sweep(SweepLoopNode)` (`with study.sweep(...)`, `SweepAxis`, `FieldRetention`, extended `ModeTracking`), 3-level `SweepInvalidationScope` (`spectral_only`, `equilibrium_fixed_mesh`, `geometry_and_mesh`), 3-variant `SweepStatePolicy` (`independent`, `continuation` with `effective_max_parallelism=1` for pure chains, `pipelined_continuation` via SHA-256 `m_final.json` checkpoints), minimal-rotation $\mathrm{SO}(3)$ parallel-transport modal overlap with `SwitchingBoundary` antiparallel guard ($\Delta m_{\mathrm{switch}}=0.35$, $\varepsilon_{\mathrm{rot}}=10^{-6}$) and 2D $(B,\mathbf{k})$ MCST + plaquette holonomy, self-contained host-WSL `<stem>.zarr/parametric_cube`, `FMPC01` binary tensor + scoped `FMVP` slices, OpenAPI v2 routes (`/v2/platform/microlab/study-sweeps/*`, `/v2/sessions/current/analysis/parametric-cubes/*`, and sessionless saved-run `/v2/analysis/runs/{run_id}/parametric-cubes/*`), Control Room GUI sweep creation (`study.add-sweep-loop-stage` in Explorer/Ribbon/Stages Inspector) / loop rail / 8-slot Loop Inspector / `Parametric Mode Workbench` (live session + Analyze Studio saved runs), and `AdaptiveBisectionPolicy`. Legal target modes: `strict`, `extended` (`hybrid` remains `unsupported`). Requested `auto` and explicit GPU intent are preserved separately from resolved execution; forced GPU and PCSS MicroLab `proxima` runs fail closed with zero silent GPU→CPU fallback (`fallback_used=false`, verified `GPU-<uuid>`). Omitted 3D mode fields fail closed with HTTP `409 mode_field_omitted_by_retention`; mismatched mesh identities fail closed with HTTP `409 stale_eigen_mode_mesh`. Pre-existing `source_visible` foundations (`StudyPipelineDocument` with `study_pipeline.v1` default / `StudyDocumentV2` alias, `StudyPlan` `study_plan.v1`–`v4`, $K_0$-only `BiasFieldSweepIR`, fixed-$\mathbf{m}_0$ $\mathbf{k}$-path `tracking.rs`/`tracking_mass.rs`, `pools.rs` warm workers, imperative `fm.sweep()`) do **not** promote any lane to `production_executable` or `validated`. See [ADR 0093](../adr/0093-parametric-study-loops-and-pcss-dag-orchestration.md), [Parametric Study Loops v1](parametric-study-loops-v1.md), and [note 0835](../physics/0835-parametric-field-mode-transport-and-switching-boundaries.md). |

### Monitor tekstur magnetycznych (`OutputIR::TextureMonitor`) i zintegrowany pakiet analizy `Magnetic Textures` (`1080`–`1083`)

Normatywne kontrakty fizyczne: [1080](../physics/1080-topological-spin-texture-excitation-spectroscopy.md), [1081](../physics/1081-magnetic-texture-detection-and-tracking.md), [1082](../physics/1082-magnetic-texture-lattices.md) oraz [1083](../physics/1083-waveguide-texture-transport-and-scattering.md). Kontrakt UI/API v2/PPTX: [specyfikacja 35](frontend-v2/35-topological-excitation-analysis-and-pptx-export.md) i [specyfikacja 32](frontend-v2/32-results-analysis-feature-modules.md). Macierz dowodów: [`docs/validation/magnetic-textures/README.md`](../validation/magnetic-textures/README.md).

Wykonanie solvera źródłowego (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) oraz urządzenie przetwarzania tekstur (`analysis_device: "cpu" | "gpu" | "auto"`) stanowią dwa niezależne wymiary provenance. W wersji v1 silnik pomiarowy wykonuje detekcję, śledzenie, analizę sieci, rozpraszanie falowodowe, klasyfikację modów i generację raportów `.pptx` na CPU w podwójnej precyzji (`FP64`): żądanie `analysis_device = "auto"` zachowuje w provenance `requested = "auto"` i rozwiązuje się do `resolved = "cpu"`, natomiast jawne wymuszenie `analysis_device = "gpu"` kończy planowanie oraz żądania API v2 odmową fail-closed (`forced_gpu_analysis_unsupported_no_cpu_fallback`) bez cichego przejścia na CPU.

| Capability ID | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Validation state | Zakres i reguły fail-closed |
|---|---|---|---|---|---|---|
| `sampling.output.texture_monitor.v1` (`OutputIR::TextureMonitor`) | `implemented` (źródło FDM CPU + postprocesor CPU FP64) | `implemented` (źródło CUDA FDM + transport przekroju do postprocesora CPU FP64; kwalifikacja runtime GPU `NOT VERIFIED`) | `implemented` (źródło FEM P1 `Tet4` + barycentryczne cięcie CPU FP64; kwalifikacja zarządzanego runtime `NOT VERIFIED`) | `implemented` (źródło CUDA FEM P1 `Tet4` + transport przekroju do postprocesora CPU FP64; kwalifikacja runtime GPU `NOT VERIFIED`) | `unvalidated` | Autoryzacja w Python DSL `study.monitors.add_textures(...)` obniżana do `OutputIR::TextureMonitor(TextureMonitorIR)` w `SamplingIR.outputs`, z chirurgiczną synchronizacją round-trip w `crates/fullmag-script-cst`, walidacją w `crates/fullmag-plan` i obserwatorem zaakceptowanych kroków w `crates/fullmag-runner` odseparowanym od `LiveFieldCadence`. Obsługuje trzy polityki przepływu (`preview`, `tracks`, `replayable`), maskowanie po `object_id` (4-narożnikowa własność płytki w FDM oraz dokładne zorientowane przecięcie czworościanów `Tet4` P1 zgodne z `compute_oriented_charge` w FEM). Brak obiektu docelowego, `every_s <= 0`, nieobsługiwane rzędy elementów FEM (`P2`, niezwalidowane `Pyramid5`/`Hex8`) oraz wymuszone `analysis_device = "gpu"` kończą się odmową fail-closed. Stare badania bez `TextureMonitor` zachowują identyczną serializację. |
| `analysis.magnetic_textures.postprocess.v1` (`Core`, `Lattice`, `Waveguide`, `Modes`, `Report`) | `implemented` | `implemented` (konsumpcja artefaktów GPU; kwalifikacja runtime GPU `NOT VERIFIED`) | `implemented` | `implemented` (konsumpcja artefaktów GPU; kwalifikacja runtime GPU `NOT VERIFIED`) | `unvalidated` | Publiczny pakiet `fullmag.analysis` (`textures/*`, `topological_modes`, `textures_driven`, `thiele`, `nonlinear_spectroscopy`, `pptx_report`), trasy OpenAPI v2 (`/v2/sessions/current/analysis/textures`, `/v2/sessions/current/analysis/textures/subscriptions` — nigdy `.../previews` — inwalidacja WebSocket `GET /v2/sessions/current/events/ws` bez pętli `poll`, `/v2/analysis/textures/jobs`, `/v2/analysis/reports/pptx`), nakładki Live (`TextureTracksLayer` w `viewport-3d` i `fieldOverlayContent` w `field-map`) oraz ósmy moduł core `analysis.magnetic-textures` (`order: 58`) w `Analyze Studio` delegujący całą inspekcję klatek i nakładek 2D/3D offline do `SpatialModeViewerPane` (`StandalonePlanarFieldViewer` + `StandaloneFieldViewport3D`, zero odwołań do wycofanego `SavedResultsPlaybackViewport`, najwyżej jeden kontekst WebGL). Raporty 16:9 `.pptx` są generowane w standardzie ECMA-376 OOXML czystą biblioteką standardową Pythona (`zipfile` + `xml.etree.ElementTree` + `matplotlib` + `Pillow`) bez zależności od `lxml` i Windows COM. Oś czasu `assumed_1ps` przy żądaniu prędkości w $\mathrm{m/s}$ lub widma w $\mathrm{Hz}$, nierównomierny krok czasowy (jitter $> 10^{-6}\Delta t_s$), pojedyncze wymuszenie liniowe dla $\mathcal{D}_{\mathrm{CD}}$ oraz ścieżki z `..` kończą się jawnym błędem walidacji. Zarządzane uruchomienia Docker DEV, pomiary transferu GPU i testy przeglądarkowe Chromium pozostają `NOT VERIFIED`. |
