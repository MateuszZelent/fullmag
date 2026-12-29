# Masterplan Backendu Fullmag

- Status: szkic resetu backends-first
- Właściciele: Fullmag core
- Ostatnia aktualizacja: 2026-08-11
- Zakres: własność backendów solverów, natywna implementacja kompilowana,
  orkiestracja Rust runnera, bramki walidacyjne i kolejność migracji po
  resecie układu źródeł z 2026-06-03.

## 1. Cel

Ten dokument zastępuje poprzedni kierunek backendowego masterplanu. Główna
korekta jest prosta:

`/home/kkingstoun/git/fullmag/fullmag/backends` jest kompilowanym rdzeniem
obliczeniowym Fullmag.

Drzewo backendów nie jest legacy i nie jest tymczasowym
drzewem źródeł do późniejszego przepisania. To poprawny kręgosłup
implementacyjny:

- `backends/fem` jest kanonicznym silnikiem FEM opartym o
  MFEM/hypre/libCEED.
- `backends/fdm` jest kanonicznym kompilowanym natywnym backendem FDM.
- Crate'y Rust, Python DSL, API i control room są budowane wokół tego
  natywnego rdzenia.

Katalog `native` pozostaje technicznym rootem CMake, wspólnych nagłówków i
pakowania, ale nie jest już rootem implementacji solverów. Poprzednia ścieżka
`native/backends/*` była poprawnym kodem produkcyjnym, lecz nazwa rootu była
myląca. Relokacja do `backends/*` jest rename/move tej samej implementacji, nie
zgodą na budowę drugiego solvera w innym miejscu.

## 2. Decyzja Resetu

Podejście do source-layout z 2026-06-03 wymieszało trzy różne cele:

1. podział przerośniętych plików Rust runnera,
2. doprecyzowanie własności źródeł natywnych backendów,
3. przedefiniowanie architektury solverów.

W efekcie powstało za dużo churnu i błędny sygnał architektoniczny: wyglądało
to tak, jakby produkcyjny FEM miał przejść do ścieżek Rust runnera
`solvers/fem/*`. Resetujemy ten kierunek.

Aktywna reguła po resecie:

- zmiany z błędnego kierunku Rust/source-layout/dokumentacji są traktowane jako
  materiał do selektywnego odzysku, a nie jako automatyczny kierunek migracji,
- zostają tylko jasno użyteczne zmiany testowe lub wspierające natywne backendy,
- plan odbudowujemy wokół `backends/*` jako źródła prawdy dla implementacji,
- stare zmiany wracają tylko wtedy, gdy wspierają ten plan backends-first.

## 3. Profesjonalna Organizacja Katalogów

Nie przenosimy kompilowanego kodu C++/CUDA/MFEM do `crates`.

`crates` oznacza pakiety Rust. Tam żyją runner, sys bindings, IR, API i
orkiestracja. Gdyby produkcyjny FEM/FDM trafił do `crates`, repozytorium
zaczęłoby sugerować, że kompilowany backend jest częścią implementacji Rust
albo że Rust runner jest właścicielem solvera. To jest dokładnie pomyłka, którą
resetujemy.

Profesjonalna organizacja zaczęła się od uporządkowania nazwy rootu backendów:
`native/backends` zostało relokowane do top-level `backends`. Ten rename jest
pierwszym porządkowym krokiem przed większymi refaktorami wewnątrz FEM/FDM,
żeby nie poprawiać tych samych ścieżek dwa razy.

Aktualny stan organizacyjny:

```text
backends/
  fdm/
  fem/
```

Ta relokacja ma być rename/move istniejącego drzewa `native/backends`, nie
przepisanie i nie druga implementacja. Semantycznie kod spod poprzedniej
ścieżki `native/backends` był już głównym backendem; po relokacji ta sama
implementacja żyje pod `backends`.

Odpowiedzialności wyglądają tak:

| Obszar | Poprzednia Ścieżka | Aktualna Ścieżka | Odpowiedzialność |
|---|---|---|---|
| Kompilowany FDM | `native/backends/fdm/*` | `backends/fdm/*` | produkcyjny natywny backend FDM, CUDA runtime, ABI, testy natywne |
| Kompilowany FEM | `native/backends/fem/*` | `backends/fem/*` | produkcyjny backend MFEM/hypre/libCEED CPU/GPU, ABI, testy natywne |
| Rust runner | `crates/fullmag-runner/*` | bez zmiany | orkiestracja, availability, wywołania natywne, artefakty, preview, proweniencja |
| Sys bindings | `crates/fullmag-fdm-sys/*`, `crates/fullmag-fem-sys/*` | bez zmiany | bindy do C ABI kompilowanych backendów |
| Rust reference | `crates/fullmag-engine/*` i wybrane moduły runnera | bez zmiany | walidacja, debug, jawne ścieżki referencyjne |

W aktualnej realizacji Rust FDM CPU/reference moduł
`crates/fullmag-engine/src/fdm/cpu/fields/demag.rs` jest właścicielem
obliczania pola demagnetyzacji: wariantów allocating, workspace, add-into
AoS i add-into SoA przez `FdmFftBackend`. Rozróżnienie maskowanego pola
solvera i niemaskowanego pola obserwacyjnego pozostaje w tym module.
FFT/workspace zachowuje dotychczasowego właściciela; energie i obserwable
pozostają konsumentami tej realizacji. Ta ekstrakcja nie zmienia dispatchu
`CpuReference` i nie kwalifikuje natywnego backendu CPU/GPU.

`fields/direct_torques.rs` skupia realizacje Zhang–Li, Slonczewski i SOT,
ich warianty allocating/add-into AoS/SoA oraz dispatcher momentów.
`fields.rs` zachowuje orkiestrację RHS i reeksport dwóch helperów konfiguracji
używanych przez FEM reference. Współdzielenie lokalnej algebry nie oznacza
wspólnego stanu runtime ani zmiany właściciela produkcyjnego FEM.

Profesjonalne kryteria organizacji:

1. Top-level albo pseudo-top-level root backendów ma oznaczać kompilowany kod
   produkcyjny, nie język Rust.
2. `crates` pozostaje przestrzenią pakietów Rust.
3. `fdm` i `fem` są osobnymi domenami fizyczno-numerycznymi.
4. `cpu` i `gpu/cuda` są osobnymi realizacjami runtime.
5. `core`, `include`, `src`, `runtime`, `interactions`, `integrators`,
   `observables`, `transfer`, `state`, `tests` oznaczają odpowiedzialności, a
   nie przypadkowe kosze na pliki.
6. Testy source-layout i kontrakty muszą chronić tę strukturę przed powrotem do
   monolitów.
7. Nazwa katalogu nie może sugerować, że runner jest właścicielem produkcyjnych
   solverów.

Kolejność relokacji:

1. Ustabilizować dokumenty i testy, że poprzednie `native/backends` było
   poprawnym źródłem prawdy, a nie legacy.
2. Przygotować CMake, sys crates, skrypty runtime i dokumentację na ścieżki
   `backends/fdm` i `backends/fem`.
3. Przenieść katalogi przez jeden kontrolowany rename/move:
   `native/backends/fdm -> backends/fdm` i
   `native/backends/fem -> backends/fem`.
4. Zostawić krótki okres kompatybilności tylko tam, gdzie wymagają tego buildy
   albo zewnętrzne skrypty.
5. Usunąć stare aliasy `native/backends/*`, gdy build, runtime smoke i testy
   source-layout przejdą na nowych ścieżkach.

Po tej relokacji w dokumentach trzeba pisać:

- obecny backend: `backends/fem` albo `backends/fdm`,
- poprzednia ścieżka: `native/backends/fem` albo `native/backends/fdm`,
- nigdy: produkcyjny backend FEM/FDM pod `crates/fullmag-runner/src/solvers/*`.

## 4. Reguły Nienegocjowalne

1. `backends/fem` jest głównym drzewem implementacji FEM.
2. `backends/fdm` jest głównym drzewem kompilowanej implementacji FDM.
3. Rust runner nie jest właścicielem produkcyjnych operatorów FEM, weak forms,
   solve'ów Poissona, realizacji BEM/FMM, kerneli libCEED, polityki hypre,
   rezydencji CUDA ani hot loopów.
4. Rust runner jest właścicielem orkiestracji: przekazania obniżonego problemu,
   wyboru silnika, sprawdzania dostępności, wywołań natywnego ABI, zapisu
   artefaktów, routingu preview/resource, mapowania telemetrii i proweniencji.
5. Numeryka referencyjna w Rust jest ścieżką walidacyjną, debugową albo jawnie
   referencyjną CPU. Nie może po cichu stać się produkcyjnym natywnym backendem.
6. Funkcja backendu jest produkcyjna dopiero po przejściu właściwego poziomu
   walidacji: kontraktu źródeł/layoutu, dowodu kompilacji/unit, runtime smoke i
   walidacji fizyki.
7. Wymuszony GPU ma jasno failować, gdy brakuje wymagań GPU. Cichy fallback na
   CPU jest dozwolony tylko w jawnych trybach auto/niewymuszonych i musi być
   zapisany w proweniencji.
   Dla FEM performance crossover działa wyłącznie dla requested `auto`, na
   podstawie kwalifikowanego profilu z ADR 0021; nie może zmienić explicit
   `cpu` ani `gpu`.
8. Publiczna semantyka żyje ponad natywnym rdzeniem. Natywne backendy wykonują
   semantykę, ale widoczne dla użytkownika wielkości, jednostki,
   requested/resolved strategy i status walidacji muszą być reprezentowane w
   IR, proweniencji runnera, zasobach API i powierzchniach UI.
9. Duże pliki dzielimy tylko po stabilnych granicach własności. Unikamy
   szerokich migracji drzewa źródeł, które zmieniają nazwy odpowiedzialności
   przed udowodnieniem zachowania runtime.
10. Słowo `legacy` nie może być używane wobec `backends/fem`, `backends/fdm`
    ani wobec poprzedniej ścieżki `native/backends/*` w kontekście
    architektury solverów. Historyczne aliasy można nazywać przejściowymi, ale
    natywne drzewa backendów są aktualnym kodem produkcyjnym.

## 5. Mapa Własności Backendu

Docelowy kierunek zależności:

```text
Python DSL / examples
  -> ProblemIR i planowanie
  -> orkiestracja Rust runnera
  -> kompilowana implementacja backends/*
  -> artefakty, telemetria, proweniencja
  -> zasoby API
  -> klienty i widoki control room
```

| Warstwa | Główne Ścieżki | Odpowiedzialność |
|---|---|---|
| Publiczne authoring API | `packages/fullmag-py/src/fullmag/*`, `examples/*` | opis problemu, studies, mesh hints, solver hints |
| IR i planowanie | `crates/fullmag-ir/*`, `crates/fullmag-plan/*` | typowana semantyka backend-neutral i planowanie capability |
| Orkiestracja runnera | `crates/fullmag-runner/src/*` | materializacja decyzji kanonicznego plannera, natywne wywołania, artefakty, preview, proweniencja, wykrywanie managed runtime |
| Numeryka referencyjna Rust | `crates/fullmag-engine/src/*`, wybrane moduły referencyjne runnera | wyłącznie walidacja albo jawne wykonanie referencyjne |
| Natywny kompilowany rdzeń | `backends/fdm/*`, `backends/fem/*` | produkcyjne kernele, solvery, integracja, natywny stan, runtime CPU/GPU |
| Poprzednia ścieżka backendów | `native/backends/fdm/*`, `native/backends/fem/*` | historyczna ścieżka sprzed kontrolowanego rename/move, nie osobny backend |
| Sys crates | `crates/fullmag-fdm-sys/*`, `crates/fullmag-fem-sys/*` | bindy C ABI do natywnych backendów |
| Pakowanie runtime | `docker/*`, `scripts/export_fem_gpu_runtime.sh`, `.fullmag/runtimes/*`, `just ensure-managed-fem-runtime` | reprodukowalne paczki natywnego runtime |
| API/sesja | `crates/fullmag-api/*`, generowane OpenAPI, ręczne klienty | kontrakty zasobów, stan sesji, dostęp do artefaktów |
| Control room | `apps/control-room/*` | konsumpcja zasobów, wizualizacja, smoke validation |

## 6. Kanoniczne Drzewo Natywnych Backendów

To jest kręgosłup implementacji, który trzeba zachować i dopracowywać.

```text
backends/
  fdm/
    api/
    include/
    gpu/
    tests/

  fem/
    include/
    src/
    core/
    cpu/
    gpu/
    tests/
    examples/
```

Reguły dla tego drzewa:

- Nowa produkcyjna fizyka FEM trafia do `backends/fem`.
- Nowa produkcyjna fizyka CUDA/natywnego FDM trafia do `backends/fdm`.
- Wspólne natywne pojęcia FEM, takie jak deskryptory mesha, deskryptory
  materiałów, field buffers, własność stanu i natywne kontrakty backend-neutral,
  żyją w `backends/fem/core` albo `backends/fem/include`.
- Realizacja FEM CPU MFEM żyje pod `backends/fem/cpu/mfem`.
- Zimny eksport actual MFEM node/cell projection należy do
  `backends/fem/cpu/mfem/runtime/indexed_geometry.*`. Fasada C ABI waliduje
  caller buffers i przekazuje błędy; runner haszuje bounded chunki,
  porównuje accepted MeshIR i publikuje mały receipt. Nie przenosi to
  własności numeryki do Rust ani nie kwalifikuje CPU/GPU przez sam digest.
- Workflow steady charge/spin transportu FEM CPU należy do
  `backends/fem/cpu/mfem/transport`. Runner może walidować deskryptor,
  wywołać wersjonowane ABI oraz opublikować quantity/provenance, ale nie może
  scalać dwóch polityk solvera w ukrytą trzecią. ABI v1 z jedną polityką
  liniową wymaga dokładnie zgodnych polityk charge/spin i zachowuje osobne
  resolved engine IDs `cg` oraz `gmres`.
- Realizacja FEM GPU CUDA/libCEED/hypre-device żyje pod
  `backends/fem/gpu/cuda`.
- Testy natywne żyją przy kompilowanym backendzie, który chronią.
- Jeśli plik źródłowy jest za duży, dzielimy go wewnątrz tego samego natywnego
  właściciela backendu, zanim przeniesiemy odpowiedzialność do innego języka
  albo warstwy.
- **Własność podsystemów wielowarstwowego MTJ (ADR 0088, ADR 0089, `mtj-dynamics-runtime-contract-v1.md`):**
  - Produkcja wielowarstwowego FDM (interlayer exchange $J_1/J_2$, exchange bias, iPMA/VCMA, FVM transport tunelowy ze zmiennym $dz$, interfejsowe STT z dynamicznym $\mathbf{m}_{\mathrm{RL}}$, superpozycja Oersteda) żyje w `backends/fdm/{cpu,gpu/cuda}/{interactions,transport,observables}/`; `crates/fullmag-engine/` pozostaje wyłącznie wyrocznią referencyjną CPU.
  - Produkcja FEM CPU dla bariery MgO (broken-$H^1$ subdomain-$P_1$ Robin jump, `Formulation 2A`) oraz sprzężeń interfejsowych żyje w `backends/fem/cpu/mfem/{interactions,transport,mesh,observables}/`; produkcja FEM GPU otrzymuje dedykowane drzewo `backends/fem/gpu/cuda/transport/` oraz moduły w `backends/fem/gpu/cuda/{interactions,mesh,observables}/` z zakazem cichego fallbacku CPU.
  - Natywny solver obwodu zewnętrznego DAE (4T, 2T+FL, series rectenna, bias tee) wywoływany w każdym etapie RK żyje w `backends/fdm/core/circuit_network.*` oraz `backends/fem/core/circuit_network.*` ze wspólnym C11 ABI (`fullmag_mtj_circuit_desc_v1`); `crates/fullmag-runner/` zachowuje wyłącznie orkiestrację, walidację ABI, artefakty i provenance.
  - `backends/fem/include/context.hpp::Context` przyjmuje wyłącznie typowane uchwyty stanów podsystemów (`InterlayerExchangeRuntimeState`, `ExchangeBiasRuntimeState`, `InterfacialAnisotropyRuntimeState`, `TunnelTransportRuntimeState`, `ExternalCircuitRuntimeState`); `backends/fem/src/mfem_bridge.cpp` pozostaje pustą/cienką fasadą bez fizyki.

## 7. Architektura FEM

FEM oznacza integrację MFEM/hypre/libCEED z lane'ami wykonania CPU i GPU.

Produkcyjny stos FEM:

```text
Fullmag public problem
  -> semantyka IR/planner
  -> orkiestracja FEM runnera i natywne deskryptory ABI
  -> backends/fem
     -> ścieżka CPU MFEM/hypre
     -> ścieżka GPU MFEM/hypre/libCEED/CUDA
  -> artifacts/provenance/API/UI
```

Runner może zawierać:

- materializację pojedynczej decyzji kanonicznego plannera i mapowanie
  kompatybilności ABI, ale nie ponowny wybór algorytmu numerycznego,
- rekordy requested/resolved mode,
- sprawdzanie dostępności natywnego runtime,
- budowanie deskryptorów ABI,
- nazewnictwo ścieżek i artefaktów,
- mapowanie progress/status,
- routing preview i resource,
- fixtures testowe dowodzące, że orkiestracja nie omija natywnych właścicieli.

Runner nie może zawierać:

- produkcyjnej assembly MFEM,
- produkcyjnych weak forms FEM,
- produkcyjnej implementacji demag Poisson/BEM/FMM,
- produkcyjnych integratorów czasu FEM,
- produkcyjnych kerneli libCEED albo hypre-device,
- zdublowanych GPU-resident state machines.

### Pole magnetyzacji drugiego rzędu na Tet4

[ADR 0094](../adr/0094-fem-magnetization-order.md) rozdziela topologię Tet4
i przestrzeń współczynników. `fullmag-plan/src/fem/p2.rs` kontroluje
legalność, natywne FEM CPU przez MFEM numeruje stopnie swobody, składa
formy i weryfikuje układ. `fullmag-runner/src/native_fem/p2_magnetization.rs`
wiąże mapę z maską i odciskiem. Relaksacja PG-BB oraz wymuszona
odpowiedź używają tej samej numeracji. Adapter API sprawdza dowody
przygotowania, przekazanie stanu i rozmiar, a liniowy viewport otrzymuje
ślad w wierzchołkach. Zmiana dotyczy FEM CPU double. Zakres GPU i FDM
pozostaje bez zmian. Niezależne bramki opisuje [nota 0700](../physics/0700-frequency-domain-linearized-llg.md).

### Accepted FEM GPU w Workspace

[ADR 0060](../adr/0060-accepted-fem-gpu-docker-workspace.md) rozszerza
orkiestrację accepted FEM o osobny GPU state producer. Adapter
`accepted_fem_study_worker` zachowuje wspólny lifecycle workera i wywołuje
natywnego runnera; nie przejmuje integratora ani operatorów MFEM. CPU i GPU
mają oddzielne wersjonowane accepted-state carriers. GPU wiąże native values,
node map, indexed geometry oraz typed native execution receipt z rzeczywistym
UUID host allocation. Requested `auto` pozostaje authored intent, a resolved
device wynika ze zweryfikowanego lease; GPU nie ma fallbacku CPU.

Wdrożenie Docker wymaga natywnego probe, aktualnego inventory/topology,
wspólnego ledgeru hosta i terminalnego release. Source implementation oraz
obraz z CUDA nie kwalifikują wykonania przez Workspace. Pierwszy zakres to
H1/P1 double strict time evolution i LLG-overdamped relaxation z typed
`final_state` oraz opcjonalnym `total_energy`. Inne workloady zachowują
kanoniczne ograniczenia plannera. Managed GPU/API, browser i kwalifikacja
naukowa są oddzielnymi bramkami; bieżący etap pozostaje **NOT VERIFIED**
runtime do uzyskania związanych ze źródłami receipts.

### LLG time-domain workflow ownership

Contracts: `LLG-TD-POLICY-V1`, `LLG-TD-ATTEMPT-V1`, `LLG-TD-STIFF-V1`,
`LLG-TD-ATOMIC-V1`.

Public fixed, adaptive, and stiff policies lower through one ProblemIR and
planner vocabulary. The runner owns typed requested/resolved provenance and
ABI orchestration, while `backends/fdm` and `backends/fem` own integration.
Each backend realization owns an attempted-step transaction so candidate
magnetization, fields, time, caches, controller state, and telemetry commit
together or roll back together.

CPU and GPU realizations share backend-neutral equations, scalar controller
semantics, decision reasons, and immutable golden vectors. They do not share a
mutable hot-loop implementation. Unsupported lane, device, precision, guard,
or demag semantics fail before execution. There is no hidden explicit-to-stiff fallback
and no hidden GPU-to-CPU fallback.

Dla FEM GPU plan nie jest dowodem wykonania. `GpuRkPlan` wyznacza wyłącznie
required/resolved operator masks; faktyczne wykonanie publikuje append-only
`FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1` po zaakceptowanej próbie.
`gpu_execution_receipt_commit_attempt` jest granicą atomic publication:
reject/failure/cancel nie zastępuje ostatnich `executed_*_operator_mask`
częściową próbą. Strict `device_resident` wymaga pełnej równości required,
resolved-device i executed-device, pustych masek host/unknown, zera fallbacków
oraz zera compute H2D/D2H/host-sync. `hybrid_cpu_poisson` zachowuje osobną
klasę execution i nie może być prezentowany jako strict.

Kwalifikacja CPU/GPU musi wiązać receipt z identycznym
`source_snapshot_sha256`. Source contracts potwierdzają implementację, lecz
bez świeżego managed GPU artefaktu status pozostaje
`implemented/unvalidated`; nie przyznaje to `production_executable` ani
`validated`.

Trwały artefakt receipt używa dokładnego schematu
`fullmag.fem_gpu_execution_receipt.native_projection.v1` oraz projekcji Rust
`FemGpuExecutionReceipt.v1`. Przenosi bezstratnie handshake ABI v1, jawne
`requested`/`resolved`/`executed`, maski, liczniki accepted/rejected/failed,
compute transfer/sync counters, `accounting_valid` i operator IDs. Pole
brakujące, nieznane albo zniekształcone jest błędem kwalifikacji; plan nie może
uzupełniać brakującego dowodu wykonania.

`crates/fullmag-runner/src/native_fem.rs` i powiązane moduły runnera są
fasadami ABI i orkiestracji. Można je dzielić dla utrzymania kodu, ale ich nazwy
i dokumentacja muszą nadal mówić, że implementacja natywnego FEM żyje w
`backends/fem`.

### 7.0.1 Docelowa topologia mieszana P1

Kanoniczny kontrakt dla dokładnej warstwy cienkiej folii definiują
`docs/physics/0106-fem-mixed-prism-pyramid-shared-domain.md` i ADR 0021.
Docelowy wspólny mesh solvera używa `prism6` wyłącznie w magnetycznym Boxie,
`pyramid5` w przejściu powietrznym, `tet4` w dalekim airboxie oraz
`tri3 | quad4` na fasetach. Ograniczony kontrakt relaksacji akceptuje dokładne
`layers in {1,2,3}` przy requested = realized = `L` i dokładnie `L+1`
magnetycznych płaszczyznach węzłów. `layers=1` oznacza więc dokładnie dwie
płaszczyzny i nadal jest pełnym trójwymiarowym P1, nie modelem 2.5D.

Własność pozostaje backends-first:

- typowany import topologii, bazisy, kwadratura, Jacobiany, exchange, Poisson,
  recovery, energia, relaksacja i finalny preflight wykonawczy należą do
  `backends/fem`; zaimplementowane językowo
  neutralne silniki rekalkulacji i walidacji certyfikatu należą do
  `crates/fullmag-ir/src/mixed_certificate.rs` oraz
  `crates/fullmag-ir/src/mixed_certificate_v2.rs` i nie przejmują generowania
  mesha, MFEM ani solvera; istniejąca kwalifikacja hostowa i bridge PyO3
  dotyczą v1 i nie kwalifikują v2. V2 ma dowód source/contract only; produkcyjny caller,
  integracja provenance z oracle Python, artifact receipt i użycie w managed
  FEM runtime pozostają niezweryfikowane;
- runner posiada wyłącznie walidację planu przed startem, lowering typowanego
  ABI, requested/resolved provenance, artefakty i wywołanie backendu;
- CPU MFEM/hypre i GPU MFEM/libCEED/CUDA realizują jeden kontrakt znaków,
  jednostek, markerów i ciągłości, ale mają osobne wykonania runtime;
- strict nigdy nie wywołuje splittera prism-to-tet, nie zmienia mixed P1 na
  free-tetrahedral i nie wykonuje ukrytego fallbacku GPU->CPU.

Pierwszy cel implementacyjny to jeden osiowy Box, P1, conforming shared-domain
airbox, jednorodne `Ms/Aex`, exchange, jednorodny Zeeman, Poisson
Robin/Dirichlet, double oraz PG-BB/NCG/overdamped LLG. W tym celu FEM CPU
przyjmuje uniform/nodal-P1 uniaxial i cubic anisotropy oraz interfacial/bulk
DMI ze statusem `implemented` i wyłącznie dowodem source/contract. FEM GPU przyjmuje uniform/nodal-P1
uniaxial i cubic anisotropy, ale DMI odrzuca fail-closed z tokenem
`gpu_dmi_kernel_not_mixed_p1`. Ten status dotyczy źródeł i kontraktów, bez
twierdzenia o kwalifikacji runtime. FEM/BEM, PBC/Floquet, STT/thermal/
magnetoelastic, regional projections, eigen/frequency-domain, DG0/material
interfaces, order>1, arbitrary OCC, multi-body i multilayer pozostają
fail-closed w bieżącym certyfikacie v1. Implementowany source-contract v2
obejmuje wyłącznie rozłączne ciała z dodatnią szczeliną: swept `prism6` dla
warstwy oraz `tet4` dla odłączonego ciała, z body-owned nodal `Ms/Aex/alpha`
i osobnymi markerami materiału. Demag pozostaje globalnym operatorem
shared-domain, a exchange jest sumą operatorów body-local i nie przekracza
szczeliny. Stykające lub nakładające się materiały oraz jawne interlayer
exchange nadal pozostają fail-closed do czasu zdefiniowania operatora
interfejsu. Managed runtime, operator execution, CPU/GPU parity i physics
qualification v2 pozostają **NOT VERIFIED**.

Obecny stan topologii, operatorów i rozszerzenia lokalnych interakcji jest
`implemented`; dostępny dowód pozostaje wyłącznie source/contract. CPU obejmuje uniform/nodal
uniaxial i cubic anisotropy oraz DMI, GPU obejmuje uniform/nodal uniaxial i
cubic anisotropy, a GPU DMI pozostaje odrzucone przez
`gpu_dmi_kernel_not_mixed_p1`. Zakres wspólny to jawny FEM CPU lub GPU/strict/
double P1, jeden osiowy Box i certyfikowana liczba warstw z dokładnego zbioru
`{1,2,3}`, z exchange, opcjonalnym jednorodnym Zeemanem, Poisson
Robin/Dirichlet oraz PG-BB/NCG/overdamped LLG.
Source i operator contract tests nie są dowodem publicznego managed runtime,
więc `production_executable` i `validated` pozostają nieprzyznane do czasu
świeżego publicznego uruchomienia SP4 z immutable reportem. Auto device/backend,
single, extended i wszystkie szersze kontrakty nadal są
odrzucane przed alokacją operatorów bez fallbacku. Strict wymaga pustych
fallbacków zarówno w certyfikacie, jak i nadrzędnym build reporcie oraz
`degraded=false`.
Tetrahedralny FMMT v1 pozostaje wyłącznie readerem kompatybilności i nie może
maskować ani obcinać komórek mieszanych.

### 7.0.2 Multi-material mixed-P1 v2 — implemented source contract, runtime unverified

Dokładny zakres `examples/permalloy_layer_cofeb_rings_relax_300nm.py` jest
obsługiwany przez zaimplementowany source-contract v2, ponieważ certyfikat v1
nadal zakłada jeden magnetic marker i magnetic `prism6`. V2 zachowuje per-body
`object_id`, `material_id`, cell family, exact-sweep record i wynik pomiaru
gap/contact. Stare czytniki v1 odrzucają v2 przed alokacją operatorów.
Regionalne rekordy v2 rozszerzają wspólny proof v1: cell/facet marker counts,
Jacobian i scaled-quality evidence, manifold/interface counters, shared-domain
volume checks oraz topology fingerprint i node-order binding pozostają
wymagane. Nie mogą zostać zastąpione samym skrótem per-body.

W rozłącznym modelu wystarczają unikalne body-owned nodalne pola P1 dla
`Ms`, `Aex`, `alpha`, `Ku1` i osi anisotropii. Interpolacja działa tylko w
`\Omega_b`; nie wolno tworzyć globalnego pola, uśredniać wartości na air gap
ani stosować ukrytego smoothingu. Dla kontaktu wspólny węzeł nie koduje dwóch
granic materiałowych, więc planner i native muszą pozostać fail-closed do
dedykowanego DG0/conforming interface operatora. CPU MFEM/hypre i GPU
MFEM/libCEED/CUDA mają zachować ten sam weak form, markery, kwadraturę, znaki,
jednostki i requested/resolved/executed provenance; forced GPU nie może spaść
na CPU.

Source-contract capability IDs to:

```text
mesh.topology.mixed_p1.v2.disconnected_bodies
fem.cpu.exchange_demag.mixed_p1.disconnected_bodies
fem.gpu.exchange_demag.mixed_p1.disconnected_bodies
```

Są to źródłowe kontrakty `implemented` bez dowodu executable/runtime/physics
validation. Nie są promowane do `production_executable` ani `validated`, a
managed runtime, operator execution, CPU/GPU parity i physics qualification
pozostają **NOT VERIFIED**.

## 7.1 Architektura FEM Frequency-Domain I Eigenmodes

Wariant `lagrange_consistent` dla CPU wiąże relaksację i wymuszenie
przez tożsamość problemu statycznego i stan Lagrange'a V+E.
Oba etapy używają operatorów w `backends/fem/cpu/lagrange_p2`.
Newton i RF korzystają z faktoryzacji sprzężonej macierzy w FP32,
z korektami i kontrolą reszty w FP64. Runner przenosi mapę MFEM
przez wersjonowane ABI i sprawdza dowód przekazania. Nie wywołuje
dla tej opcji PG-BB, operatora Bernsteina ani ścieżki modalnej.
Zakres i kryteria opisuje [nota 0700](../physics/0700-frequency-domain-linearized-llg.md).

Docelowe (planned) FEM frequency-domain obejmuje dwa różne produkty:
`modal_eigen` i `driven_response`. Współdzielą kontrakt operatora z
`docs/physics/0831-fem-dynamic-pencil-modal-response-and-krylov.md`, ale nie
mogą wzajemnie promować swojej dostępności ani walidacji. W szczególności
działający driven GPU nie jest dowodem modal GPU.

Produkcyjne eigenmodes dla dużych obiektów nie mogą opierać się na pełnej dense
diagonalizacji. Dense Cartesian i tangent solvery są małymi oracle CPU/double,
nie produkcyjnym odpowiednikiem solvera wybranego widma. Docelowy publiczny
kontrakt pozostaje zapytaniem:

```text
frequency_min_hz <= f <= frequency_max_hz
count = maksymalna liczba modów do zwrócenia
```

Kontrakt przechodzi przez Python DSL, ProblemIR, planner, runtime, artefakty,
API i control room bez degradacji do `lowest`. Managed runtime używa
`libpetsc-real-dev` oraz `libslepc-real-dev`; CPU i GPU realizują więc ten sam
ADR-017 `real_frequency_rotated` pencil `R(L)y=omega R(i B_alpha)y` z
`tau=omega_target`, który dokładnie reprezentuje `sigma=i*omega_target`.
Realny target na oryginalnym pencilu `lambda=i omega` jest zabroniony.
Wymagana docelowa realizacja CPU użyje MFEM z PETSc/SLEPc: pełny descriptor
albo certyfikowany Schur `MatShell` i Krylov-Schur/Arnoldi. Shifted systems
będą należeć do PETSc/hypre. Wymagana docelowa realizacja GPU użyje tych samych
kontraktów przez PETSc CUDA vectors, device-capable `MatShell`/`MatNest`, hypre
device i SLEPc na urządzeniu.

Aktualny snapshot K0 Poisson-airbox ma publiczny physics-owned
`BiasFieldSweep` w Python/`ProblemIR`/plannerze/runnerze, ABI v18 oraz
natywnego właściciela MFEM `A_qq`:
`backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp::
assemble_native_magnetic_a_qq`. Descriptor ABI celowo nie przenosi
preassembled `A_qq`. Natywny producent obejmuje P1 `tet4|prism6`, jednorodne
skalarne `A_ex` i równoległy static-field restoring block; anisotropy/DMI są
`unavailable`, a dynamiczny demag pozostaje w blokach mieszanych/Schur.
CPU i GPU window certificates są widoczne w źródle, ale oba lane'y produkcyjne
pozostają `source_visible / unvalidated` z null `executable_scope` i
`validated_scope`. Stary managed bundle nie odpowiada dirty ABI-v18 snapshotowi,
więc nie dowodzi wykonania, residency ani fizyki. To stan implementacji
źródłowej, nie produkcyjna kwalifikacja.

ADR 0023 zamraża `BiasFieldSweep` jako physical input, Kittel/FMR jako
postsolve analysis oraz Results jako widok nad artefaktami `modal_eigen` i
`driven_response`, nigdy jako trzeci solver.

### Granica reprezentacji dyspersji nonzero-k (ADR-0031)

Dyspersja FEM ma dwie odrębne reprezentacje opisane w
`docs/adr/0031-fem-nonzero-k-dispersion-representations.md` oraz w notach
`docs/physics/0828-fem-frequency-domain-floquet-demag.md` i
`docs/physics/0831-fem-dynamic-pencil-modal-response-and-krylov.md`:

- pełna komórka Blocha 3D stosuje zwykłe gradienty do pełnych zespolonych pól,
  a fazę przenosi przez zespolone ograniczenia `C(k)` na parach magnetycznych
  i w airboxie; dynamiczny demag należy do tego samego operatora;
- falowód 2.5D o przekroju niezmiennym wzdłuż osi stosuje operator obwiedni
  `D(k)=grad_perp-i*k*z_hat`, bez podłużnych par fazowych `C(k)`.

Metoda BDMM na siatce FEM korzysta z pierwszej reprezentacji. W
[nocie 0854](../physics/0854-bloch-dynamic-matrix.md) opisano wyznaczanie
sieci odwrotnej z wybranych par, obie realizacje CPU oraz projekcję
harmonicznych na magnetycznych czworościanach P1. Plan wyznacza osobno
silnik Poissona i wariant bez potencjału. Oba zachowują intencję BDMM
w etapie Eigenmodes i korzystają ze wspólnych artefaktów modalnych.

W szeregowym przebiegu FEM CPU z polem dipolowym można zachować w obrębie
jednej ścieżki część magnetyczną przed nałożeniem faz oraz wektory modów.
Kolejny punkt wymaga własnego operatora z fazami Blocha, kontroli liczby
modów oraz sprawdzenia obu równań i szwów na pełnej siatce. Jeśli któryś
test zawiedzie, solver rozwiązuje ten punkt w pełnej przestrzeni. Przy
zerowej fazie nadal obowiązuje osobna ścieżka. Wyniki używają tego samego
formatu bez względu na sposób rozwiązania.

Nie wolno stosować jednocześnie ograniczeń fazowych i przesuniętego gradientu,
ani kierować żądania nonzero-k do operatora K0. Obie reprezentacje współdzielą
modalny pencil, proweniencję i artefakty, ale mają osobne warunki topologii,
normalizacji, zbieżności i granicy `k -> 0`. Stan źródłowy obu ścieżek pozostaje
`source_visible / unvalidated`; niniejsze odwołanie nie podnosi capability matrix.

Runner przekazuje deskryptor okna i pojedynczy wybrany engine, odbiera wyniki,
mapuje progress oraz publikuje artefakty i proweniencję. Nie może wybierać
innego solvera, implementować assembly MFEM ani posiadać PETSc/SLEPc/hypre
state. Control room pokazuje requested/resolved engine, DOF, zakres, count,
scalar representation, spectral transform, shifted-solve telemetry, pełny
residual, residency, converged-mode count i stop reason.

## 7.2 Architektura FEM Frequency-Domain Solver Tree

### 7.2.1 Docelowe silniki i ABI kompatybilności

Każdy zaakceptowany solve kończy planowanie dokładnie jednym engine:

```text
dense_cartesian_reference
dense_tangent_reference
cpu_sparse_direct
cpu_host_krylov
full_coupled_field_split
schur_reduced
modal_reduced
gpu_operator_host_krylov
gpu_device_krylov
gpu_modal_device_krylov
```

`validation`, `production_cpu` i `production_gpu` są obecnymi legacy ABI
lanes, nie nazwami algorytmu. Adapter kompatybilności ogranicza kandydatów
zgodnie z lane'em, po czym canonical planner publikuje jeden engine i
`selection_reason`. `production_gpu` nie dowodzi device residency. Obecny
driven GPU odpowiada `gpu_operator_host_krylov`, dopóki pełny kontrakt nie
udowodni `gpu_device_krylov`. Wąski dense K0 GPU modal validation nie jest
ogólnym `gpu_modal_device_krylov`.

### 7.2.2 Deterministyczny planner legality-before-heuristics

`FrequencySolvePlanner` wykonuje kolejno:

1. walidację fizyki, fazy, equilibrium, BC/gauge i certyfikatów mesha;
2. rozwiązanie jawnie requested device, precision i solver method;
3. odrzucenie niedostępnych strict requests albo zapis legalnego, jawnego
   non-strict fallbacku;
4. zbudowanie kandydatów legalnych dla dokładnego produktu i algebry;
5. filtrowanie przez certyfikaty keyed by problem signature i limit pamięci;
6. heurystyki wydajności wyłącznie wśród legalnych kandydatów;
7. emisję dokładnie jednego engine i jednego powodu wyboru.

Strict device, precision i method są twardymi ograniczeniami. Strict GPU nie
spada na CPU, strict `single` nie staje się `double`, a wymuszony engine nie
staje się `auto`. Non-strict fallback jest legalny tylko dla identycznego
kontraktu fizycznego i musi publikować requested/resolved wartości,
`fallback_used=true` oraz `fallback_reason` przed solve'em.

Niezmienne:

```text
prefer_existing_host_krylov nie zmienia CPU na GPU;
forced GPU nie może zostać wyprzedzony przez CPU sparse-direct;
nonzero-k demag nie wybiera operatora K0;
Schur wymaga certyfikatu keyed by exact problem signature;
modal-reduced wymaga completeness i niezależnych full/direct sample checks;
accepted plan zawiera dokładnie jeden engine i selection reason.
```

### 7.2.3 Kontrakty CPU i GPU

CPU production engines żyją pod `backends/fem/cpu/frequency_domain/`:

- `cpu_sparse_direct`: PETSc AIJ, `KSPPREONLY/PCLU`, pełny true residual;
- `cpu_host_krylov`: host GMRES/FGMRES dla legalnego assembled/matrix-free
  operatora;
- `full_coupled_field_split`: PETSc `MatNest`/`PCFIELDSPLIT` z hypre Poisson;
- `schur_reduced`: PETSc/SLEPc `MatShell` dopiero po certyfikacji i z
  rekonstrukcją pełnego residualu;
- `modal_reduced`: modal/rational/recycling sweep z completeness i sample
  checks;
- wybrane widmo modal: pełny descriptor albo certyfikowany Schur przez SLEPc.

GPU production engines żyją pod
`backends/fem/gpu/cuda/frequency_domain/` i są library-first:

```text
MFEM/libCEED/CUDA operator apply
PETSc CUDA vectors and MatShell/MatNest
hypre device Poisson/shifted preconditioner
PETSc KSP GMRES/FGMRES for driven response
SLEPc Krylov-Schur/Arnoldi for modal spectrum
```

Host orchestration i ograniczone scalar reductions są dozwolone. Claim
device-resident zabrania per-iteration migracji wektorów lub macierzy H2D/D2H
oraz hostowego dot/norm/axpy, Arnoldi/Hessenberg i preconditioner state. Custom
Krylov może powstać dopiero po zapisanym benchmarku/profilerze pokazującym, że
stos PETSc/SLEPc/hypre/libCEED nie spełnia kontraktu.

Dla modalnego $k=0$ w otwartym airboxie Robin pełny rzadki deskryptor
rozwiązuje adapter CUDA cuDSS. Każde przesunięcie ma własną faktoryzację
przechowywaną przez iterację blokową. Graf CUDA wielokrotnie rozwiązuje
układ z tym samym przesunięciem. cuSPARSE stosuje macierz żyrotropową,
cuSOLVER wykonuje faktoryzację QR, a projekcja i kontrola residuów
oryginalnych bloków odbywają się na GPU. Guardy inercji wyznaczają liczność
całego okna przed publikacją profili. Zakres i poświadczenie opisuje
[ADR 0084](../adr/0084-accepted-fem-eigenmodes.md).


`gpu_operator_host_krylov` pozostaje uczciwą osobną nazwą: operator może być
CUDA, ale vectors, Krylov state, orthogonalization, residual control i redukcje
są hostowe. Nie wolno raportować go jako `gpu_device_krylov`.

### 7.2.4 Własność źródeł

Docelowy layout:

```text
backends/fem/include/frequency_domain/
  algebra/
  planner/
  diagnostics/
  certificates/

backends/fem/src/frequency_domain/
  backend-neutral contracts and shared support only

backends/fem/cpu/frequency_domain/
  engines/
  operators/
  preconditioners/
  modal/
  validation/

backends/fem/gpu/cuda/frequency_domain/
  engines/
  operators/
  preconditioners/
  residency/
  modal/
```

Runner jest tylko właścicielem orchestration, ABI, cancellation/progress,
artefaktów i proweniencji. Nie posiada production MFEM assembly, PETSc/SLEPc
setup, CPU solver loops ani GPU Krylov state i nie wykonuje drugiego wyboru po
plannerze.

Stan obecny nie spełnia jeszcze tego targetu. Header planner ma siedem
zgrubnych lane'ów, nie jest jedyną trasą runtime i obecnie może rozważyć CPU
sparse-direct przed GPU intent oraz traktować `prefer_existing_host_krylov`
jako sygnał `requested_gpu`. ABI nadal publikuje trzy legacy lanes. Duży
`backends/fem/src/frequency_domain/driven_response_solver.cpp` nadal miesza
routing i numerykę, a runner nadal wykonuje część method rejection/resolution.
`gpu_device_krylov.hpp` ma kontrakty i probe'y, lecz jawnie raportuje
`production_loop_available=false`. Te fakty są contract gaps, nie dowodem
docelowej architektury. Ich naprawa jest późniejszym behavior-preserving
refaktorem i implementacją, nie częścią tego dokumentacyjnego patcha.

### Nieliniowa odpowiedź wymuszona FEM CPU

Etap `driven_frc` rozwiązuje przestrzenny problem FEM P1 w FP64. Natywny
moduł `backends/fem/cpu/frequency_domain/nonlinear/` wyznacza residuum pełnego
równania Gilberta i wykonuje HBM oraz adaptacyjną kontynuację częstotliwości
PALC. Ewaluator MFEM dostarcza pole dla aktualnej magnetyzacji na każdej
fazie. Pole RF w globalnych osiach definiuje fazę odniesienia i jest
częścią residuum solvera.

Runner zarządza wywołaniem C ABI, przerwaniem i publikacją certyfikowanych
punktów w Zarr. Kolejność punktów jest kolejnością łuku. Częstotliwość
może zawracać. Certyfikat porównuje pełne LLG na niezależnej, gęstszej
siatce fazowej. Równania i zakres podaje
[nota 0843](../physics/0843-driven-nonlinear-frequency-response-frc.md).

### Orbity nieliniowe FEM GPU w FP64

Publiczne HBM-S2 i stabilność Floqueta pozostają etapami tego samego
`ProblemIR`. Planer i rejestr dopuszczają wymuszone GPU według metody,
reżimu, geometrii oraz jawnej precyzji. Wersjonowane punkty ABI rozróżniają
wykonawców CPU i GPU. Każdy zachowuje kontrole wejść i opis orbity źródłowej.
Ścieżka GPU odrzuca uchwyt CPU, niedozwolone pole i brak dowodu wykonania.
Dla `auto` pozostaje dotychczasowy wybór urządzenia.

Przygotowanie operatora FEM i map aktywnych węzłów należy do
`backends/fem/gpu/frequency_domain/nonlinear/`. Moduły pod
`backends/fem/gpu/cuda/frequency_domain/nonlinear/` utrzymują na wybranym
urządzeniu partie faz i prawych stron, rozwinięcia Fouriera, wariacje LLG,
residua oraz macierze korektora i Hilla. Gęsty korektor korzysta z LU
cuSOLVER. Niesymetryczny solver `cusolverDnXgeev` korzysta z urządzenia
i pamięci roboczej hosta. Host steruje zbieżnością, weryfikuje powiązania
i publikuje wyniki. Zakres włączenia dla 2A obejmuje skończoną orbitę
z warunkami fazy i działania oraz widmo przy $Q=0$.

Dla 2B CPU i GPU współdzielą kolejność rozruchu, reguły zmiany kroku
PALC i wykrywanie nawrotów. Korektor CUDA wyznacza stan w obu kwadraturach
pompy. Faza wynika z RF. W okresowej komórce pole bazowe obowiązuje
w $\Gamma$. Pole wariacji używa tego samego wektora ze znakiem $Q$ dla
każdej harmonicznej czasowej. Łączność siatki, klasy P1 i P2 oraz złożone
operatory FEM przygotowuje host. Faktoryzacja Poissona, partie prawych
stron i kontrola residuum działają na GPU. Osobny rekord ABI v2 zachowuje
użyte faktoryzacje i maksymalny błąd, także gdy różnią się od statycznej
polityki solvera w planie.

Dla 2C na skończonej siatce HBM-S2 rozwiązuje LLGS przy stałym prądzie
albo kontynuuje gałąź PALC. Dwa rozwiązania przy zadanych prądach muszą
przejść wspólną kontrolę fazy i skal przed publikacją. Osobna siatka
kwadratury służy do sprawdzania pełnego wektorowego LLGS, styczności
momentu i bilansu mocy. Wariacja przy $Q=0$ zachowuje prąd punktu
i różniczkuje przestrzenną zależność pola oraz kątową zależność momentu
CPP albo SOT. Kierunek neutralny związany z fazą musi pozostać oddzielony
od kierunku poprzecznego przy ocenie stabilności.

Szablony wspólne w `backends/fem/shared/frequency_domain/nonlinear/`
obejmują korelację fazy, kontrolę liniowej niezależności replik
i porównywanie podprzestrzeni. Przy kontynuacji wymuszonej i autonomicznej
host zachowuje trwały prefiks zaakceptowanych punktów. Czas publikacji
po stronie Rust ma własny licznik, zawarty w czasie całkowitym HBM.

[Nota 0853](../physics/0853-fem-gpu-nonlinear-orbits-and-floquet.md)
wiąże warunki odmowy, równania, pomiary i mapę źródeł.

### Natywne etapy widmowe orbit i modeli dyspersyjnych

`backends/fem/cpu/frequency_domain/nonlinear/` jest właścicielem
wariacyjnego operatora Floqueta na CPU wokół okresowego rozwiązania pełnego LLG.
Używa operatora pola źródłowego FEM, bazy stycznej i pochodnej bazy po
fazie. Runner weryfikuje powiązanie ze źródłowym etapem i publikuje wykładniki
oraz mnożniki w kolejności punktów źródłowych i żądanych sektorów.
W falowodzie TW 2A przyrost pola przekroju uwzględnia liczby falowe
$Q+h k_0$ harmonicznych kartezjańskich. W okresowej komórce 2B źródłowy HBM
rozwiązuje pełne wymuszone LLG w sektorze Gamma. Wariacyjny operator stosuje
przestrzenną więź Blocha $C(Q)$ do każdej harmonicznej czasowej przy tym
samym $Q$. Skończone orbity HBM 2A/2B/2C korzystają z sektora $Q=0$.

`backends/fem/cpu/frequency_domain/dispersive_nep/` korzysta z istniejących
bloków magnonu-polaronu FEM i weryfikuje pary własne na zespolonym operatorze
Schura po eliminacji elastycznej. Okresowa komórka używa wspólnych szwów
magnetycznych i sprężystych oraz zespolonego gradientu Blocha w obu blokach.
Jeśli w komórce włączono demagnetyzację, ten sam gradient i te same szwy
obowiązują w dynamicznym bloku potencjału z warunkiem Dirichleta na
certyfikowanej zewnętrznej granicy airboxu. Pole statyczne pozostaje w
sektorze Gamma. Planner rozwiązuje jawne żądanie na FEM CPU,
a runner sprawdza certyfikat statycznej równowagi i zapisuje widmo oraz pola
modów. Kontrakty fizyczne zawierają
[nota 0844](../physics/0844-fem-periodic-orbit-floquet-stability.md)
i [nota 0845](../physics/0845-fem-dispersive-nep-omega.md).

### Adaptacyjne próbkowanie dyspersji FEM CPU

Polityka wykonania i granice dopuszczania procesów są opisane w
[ADR 0034](../adr/0034-adaptive-dispersion-process-pool.md).
`crates/fullmag-runner/src/eigen/k_process_pool.rs` jest właścicielem puli
izolowanych procesów oraz cancellation, a `adaptive_resources*.rs` pomiarów
alokacji CPU/RAM. `fem/eigen_k_worker.rs` wiąże żądanie i artefakty z planem,
przyjętą równowagą i indeksem próbki. Numeryka nadal należy do natywnego FEM;
pula nie współdzieli MFEM/PETSc pomiędzy wątkami ani nie zmienia operatorów.

Brak polityki zachowuje wykonanie szeregowe. Tryb adaptacyjny dotyczy
niezależnych k w FEM CPU; GPU oraz continuation pola wymagają odrębnej
kwalifikacji. Cel procentowego obciążenia CPU jest miękką regułą dopuszczania,
a limity OS/cgroup/HPC są nadrzędne. Stan wdrożenia i osobne bramki runtime,
GUI oraz parytetu naukowego podaje
[plan wykonania](../superpowers/plans/2026-10-02-adaptive-dispersion-execution.md).
Sam obecny kod nie dowodzi zaliczenia tych bramek.

## 7.3 Workflow pola anteny mikrofalowej

Kanoniczny kontrakt fizyczny dla anten microstrip/CPW z profilem zmiennym
wzdłuż przepływu prądu definiuje
`docs/physics/0950-quasistatic-microwave-antenna-field-basis-and-k-selective-excitation.md`.

Addytywny wariant inspekcyjny `analytic_rt0_surface` ma rdzeń w
`backends/fem/cpu/mfem/interactions/oersted/surface_rt0.cpp` oraz adapter tego
samego zaakceptowanego prądu w `workflows/antenna_field_solve/accepted_surface_rt0.cpp`.
Runner orkiestruje C ABI, podpisany dowód i artefakt; nie rozwiązuje ponownie
transportu ani nie definiuje odmiennej fizyki. Nowy wariant jest wyłącznie
prepared closed-loop FEM CPU/double/strict, z kompletną jawną polityką bez
liczbowych defaults, osobnym codec i inspection_only. Build/start potwierdzono
w pakiecie4b64b46b6025e2ddb0534135c904f58541a3ee9251b1af2cd93ec22c1b4b9453;
wykonanie pola, publiczny odczyt surface i kwalifikacja pozostają NOT VERIFIED.
Brak realizacji GPU/FDM, FFT/LLG oraz require_qualified dla tej rodziny.
Szczegółowe granice i parametry definiuje nota0950.

Pierwszy produkcyjny `AntennaFieldSolve` jest workflow natywnego FEM CPU:

```text
backends/fem/cpu/mfem/workflows/antenna_field_solve
  -> siatka przewodników i markery terminali
  -> H1: div(sigma grad V) = 0
  -> normalizowane J per 1 A
  -> adaptacyjny trójwymiarowy Biot-Savart
  -> antenna_field_solution.v1
  -> projekcje na targety FDM/FEM
```

Reguły własności:

Stan źródłowy 2026-10-03: powyższy właściciel ma teraz
`charge_trace_workspace.cpp::solve_charge_trace_workspace`, napięciowy
etap H1/P1 na straight tet4 z affine trace, gauge i niezależnym residualem
każdego komponentu oraz owned V i reakcjami oryginalnego K.
`PeriodicChargePotentialSolver::Solve` deleguje do tego etapu.
Nie oznacza to ukończenia workflow: odpowiedź na zadane podpisane prądy
portowe, ograniczenia sum terminalnych w RT0 i wspólny zaakceptowany
snapshot V/J/H nadal wymagają wdrożenia i kwalifikacji runtime.
Stan źródeł i builda nie jest dowodem walidacji fizycznej.
Późniejszy etap źródłowy `charge_current_response.cpp::solve_charge_current_response`
korzysta z owned `ChargeTraceWorkspace`: K powstaje raz dla jednostkowych
i końcowego solve, a odpowiedź dotyczy prądów sprzężonych z voltage controls.
To nie jest jeszcze publiczny adapter physical terminal/closure ani
terminal-current certificate. Źródłowy gate odrzuca authored common-mode
przed solve; numeryczny rząd, signed currents i RT0 wymagają dowodów.
Kolejny źródłowy `charge_control_nullspace_rank.cpp::validate_charge_control_rank`
dodaje dokładną wykonalność i niezależność wszystkich controls modulo stałe
pierwotnych objętości K, przed identyfikacją trace i przed unit CG.
Odmowy bounded arytmetyki są odrębne od zależności; numerical response
conditioning i runtime nadal nie są kwalifikowane.
Następny source-only `charge_terminal_current_constraints.cpp::solve_charge_terminal_current_constraints`
wiąże terminale z rzeczywistymi stable-ID boundary faces i P1 DOF,
sprawdza face closure, referencje i bilans per electrical component oraz
podpisane prądy wszystkich terminali, także reference/requested-zero.
`solve_charge_current_response_prepared` korzysta z tego samego frozen K;
ordered topology i solver policy nie mogą się zmienić. Zero-jump
interfaces są jawne; nonzero cut actuators i trace-aliased electrodes
wymagają oddzielnej realizacji. Ten adapter nie jest jeszcze publiczną
ścieżką closure/RT0, nowym ABI ani kompletnym accepted-source V/J/H.
Kwalifikacja numeryczna i runtime pozostają otwarte.
Kolejny source-only operator transportu `project_terminal_constrained_rt0`
przyjmuje zmierzone H1 outward currents jako aggregate terminal rows;
rozszerza istniejący exact rank i weighted RT0 KKT. Wszystkie elementy,
ściany oraz terminale są mierzone po solve, także omitted rows.
Legacy `Build` nadal używa pustej listy tych rows. Owned numeric
projection nie jest `ConservativeCurrentView` ani accepted V/J/H:
sam operator nie ma typed wspólnego mesh/material/V provenance,
publicznego ABI i kwalifikacji. Nie używać go do promowania capability.
Kolejny numeric source step dodaje optional explicit metal-metal pair
rows do tego samego rank/KKT. Face/vertex maps są authored stable IDs,
geometry exact-coincident z przeciwnymi outward normals, a terminal
overlap i reused faces są odrzucane. Każdy interface flux jest mierzony
po solve. To nie jest source cut ani accepted external-lead closure;
same numeric pairs nie potwierdzają pochodzenia H1/raw J.
Następny source-only workflow
`accepted_terminal_charge_source.cpp::solve_accepted_terminal_charge_source`
łączy terminal H1 z RT0 na jednej owned mesh i frozen elementwise scalar
conductivity. Odtwarza rzeczywiste P1 i mierzy requested→RT0 każdego
terminala. Typed interfaces mają wspólny geometric/topological preflight
przed H1: owner wyprowadza wyłącznie actual P1 zero-jumps z zamrożonych
stable vertex maps i przekazuje te same face pairs do RT0. Nie ma
caller DOF trace passthrough, inferred contacts ani dopisywania leadów
po solve. Shared mesh preflight sprawdza
bezwymiarowy shape przed clone/H1, bez metr-scale minimum ani zmiany
legacy `Build`. Otwarte terminal V/σ/J nie jest domkniętym źródłem
Oersteda; typed closure finalization, source cuts, digest/ABI, publiczny producent i native
numerical/runtime qualification pozostają wymaganiami T05/T06.

Kolejny prywatny source-only przyrost wiąże ten owned payload przez
`accepted_terminal_charge_source.ordered.v1` SHA-256. Rzeczywisty
ordered mesh/stable IDs/σ/V/reakcje/RT0 face-DOF-sign map, terminale,
interfaces, rank i scalar solver policy trafiają do finite typed
stream po acceptance gates. Preimage ma limit 128 MiB, nie gwarancję
peak RAM. Digest nie jest permutation-invariant geometry identity,
caller field digest ani closure certificate; sam nie promuje ABI,
publicznego producenta lub kwalifikacji.

Append-only ABI `fullmag_fem_solve_accepted_terminal_charge_v1` i prywatny
Rust adapter są kolejnym source-only prerequisite. Publikują/odbierają
wyłącznie dokładny canonical owned record objęty SHA; consumer dekoduje
ten sam stream i porównuje maps/material/controls/policy z request.
Bounded typed CSR/exterior preflight poprzedza import MFEM; skrócony
result prefix nie otrzymuje pełnych zapisów, odmowy nie publikują
acceptance metadata. C/Rust layout jest zamrożony niezależnie od testów.
Nie ma połączenia z publicznym producerem ani nowego domknięcia/H.
Retained caller buffer może kosztować 128 MiB per record, nie jest to
peak-RAM qualification. Source regressions pozostają niekompilowane;
build, numerical/runtime i public artifact evidence są osobne.

Kolejny source-only owner `accepted_external_lead_source.cpp` finalizuje
ten sam immutable charge/RT0 payload dla jawnie partycjonowanej domeny
device+lead z outer current electrodes. Transport zatrzymuje rzeczywiste
terminal face groups i explicit pairs oraz udostępnia niezależny fizyczny
pomiar niezmienionego RT0. Workflow sprawdza exhaustive exterior roles,
actual komponenty, signed H1/RT0 device-port observations i wszystkie
outer terminal currents; nie wykonuje drugiego H1 ani projekcji RT0.
Całkowanie `EvaluateField` jest wyłącznie wkładem skończonej domeny:
fixed scope `external_electrode_truncation`, własne source/field digests,
pusta legacy view identity. Nie ma zależności transport→workflow ani
promocji do pełnego zamkniętego obwodu, public producer lub bazy LLG.
Private bounds order/depth/pair count i field-record preflight ograniczają
wejścia; obecny kernel floor 1 A/m jest jawny w polityce, nie deklaracją
standardowej tolerancji względnej małego pola. Source cuts, sterowanie
device branch currents, dowód braku nakładania objętości, truncation/error
qualification, ABI/public integration i runtime pozostają otwarte.

Source-only ABI `fullmag_fem_solve_accepted_external_lead_field_v1` dodaje
jeden native workflow charge→finalizer→field i canonical bounded bundle
trzech exact retained records. J jest jawnie reprezentowane przez momenty
RT0, nie przez nodalny raw J z niezależnego solve. Workflow sam ustala
accepted charge owner i SHA pin; wspólny importer C nie definiuje nowej
numeryki. Nowy request/result/fingerprint nie zmienia starszych layoutów.
Hash całego pakietu i cross-digests wiążą V/material/RT0, finalizację
i ordered H/targets/options. Łączny preimage ma limit 128 MiB, a failed
ABI nie publikuje acceptance metadata. To granica wewnętrzna; publiczny
producer nadal musi otrzymać jawne actuator→observation maps i usunąć
dwa legacy charge workflow. Build, runtime i physics qualification
pozostają osobnymi wymaganiami, bez promocji truncated scope do pełnej
closure lub bazy LLG.

Finalizer source record v2 dodaje rzeczywisty signed Piola RT0
DOF→canonical-flux weight. Właściwy numeric owner liczy go z owned
`CalcVShape`/orientation, także przy zero current; Rust nie zgaduje
normalizacji bazy i nie zastępuje signed binding porównaniem modułów.
Face ledger musi wiązać element/terminal/interface/insulation aggregates,
a sumowanie uwzględniać silne cancellation bez osłabiania SI gates.
To korekta jawnego private record contract, nie nowy charge solve ani
zmiana starego charge ABI.

Source-only inspection boundary `antenna_external_lead_solution.v1` ma osobnego
właściciela w `crates/fullmag-runner/src/antenna_external_lead_solution.rs`.
Nie zastępuje `antenna_field_solution.v1`: przechowuje jeden exact raw
V/RT0/H bundle oraz zgodne binary pochodne, bez per-ampere rescale. Pure owned
codecs pozostają w istniejących plikach `native_fem/accepted_*`, ale nie zależą
od flag uruchamiających build natywnego solvera. Request binding i packed ABI
pozostają FEM-gated. Adapter zachowuje actual input i jawne native-v1 jump
defaults, natomiast builder wymaga odrębnej requested execution i odrzuca
wymuszone GPU. Bezsolverowy inspection load nie jest realizacją solve w FDM
lub FEM GPU. Atomic publisher/cache mają oddzielny namespace; legacy LLG i
spectrum boundaries zwracają `source_not_qualified` przed projekcją. Public
stage/API, managed runtime i kwalifikacja naukowa nie wynikają z tej granicy.

1. Numeryka przewodnictwa, normalizacji prądu, kwadratury Biota-Savarta i
   projekcji targetu żyje w `backends/fem`, nie w Rust runnerze.
2. `crates/fullmag-runner` orkiestruje ABI, cache, artefakty, progress i
   proweniencję. Obecne przybliżenie w `antenna_fields.rs` jest ścieżką
   kompatybilności `legacy_infinite_strip_biot_savart`, a nie fundamentem
   nowego solvera.
3. Field solve i późniejszy LLG mają osobne requested/resolved execution.
   Precompute FEM CPU dla LLG FDM jest jawnym transferem stanu między
   dyskretyzacjami, nigdy ukrytym hybrydowym wywołaniem.
4. FDM CPU reference jest oracle konsumpcji gotowej mapy, nie właścicielem
   produkcyjnego solve'u geometrii przewodnika.
5. Produkcyjna konsumpcja CUDA FDM żyje pod
   `backends/fdm/gpu/cuda/interactions/antenna_drive`.
6. Konsumpcja FEM CPU/GPU żyje w osobnych właścicielach
   `backends/fem/cpu/mfem/interactions/antenna_drive` i
   `backends/fem/gpu/cuda/interactions/antenna_drive`.
7. Mapa pola per 1 A pozostaje rezydentna podczas LLG; host readback jest
   dozwolony tylko w kadencji output/diagnostics.
8. Harmonic MQS i full-wave Maxwell są osobnymi przyszłymi rodzinami solverów.
   Nie wolno promować Tier 1 na podstawie dostępności częstotliwościowego
   solvera LLG ani odwrotnie.

Minimalna drabina walidacji obejmuje analityczny przewód, bilans terminali CPW,
trzy poziomy zbieżności siatki i kwadratury, położenie peaków widma k,
FDM/FEM transfer oraz parity CPU/GPU w double. Build i runtime proof natywnego
FEM używa container-backed `just`; docelowe skupione recipes to
`verify-fem-antenna-field-runtime` i `verify-fem-antenna-drive-runtime`.

## 7.4 Własność Workflow Relaksacji

Kanoniczny kontrakt równowagi jest zdefiniowany w
`docs/physics/0580-canonical-relaxation-equilibrium-contract.md`. Wszystkie
lane'y publikują dokładny residual zaakceptowanego stanu
`max_torque_Apm = max |m x H_eff|` w `A/m`; `max_torque_T` jest równoważną
reprezentacją w `T`, a `max_rhs_norm_per_s` osobną wielkością dynamiczną w
`1/s`. Runner nie rekonstruuje torque z RHS i nie wnioskuje zakończenia z
próbkowanych artefaktów.

Własność algorytmów pozostaje rozdzielona:

- `llg_overdamped` używa właściwego dla lane'u LLG/RK i jako jedyny posiada
  `dynamics`, `dt` oraz lokalny zegar relaksacji w sekundach;
- PG-BB i NCG FDM mają osobne realizacje CPU/reference i CUDA, ale wspólny
  fizyczny metric `mu0 Ms V`; ich krok line search ma jednostkę `m/A` i nie
  jest czasem;
- PG-BB i NCG FEM są własnością `backends/fem/cpu/mfem/relaxation` oraz
  `backends/fem/gpu/cuda/relaxation`; runner ogranicza się do ABI,
  requested/resolved provenance, telemetrii i artefaktów;
- TPI jest wyłącznie rozwojową realizacją CPU/MFEM. Tryb `strict` i wymuszony
  GPU odrzucają request; `extended` może rozwiązać go do CPU/MFEM z jawną
  diagnostyką. Nie istnieje ukryty fallback GPU->CPU.

Domyślne publiczne parametry to `1e-4 A/m` oraz `50000` kroków. Osiągnięcie
budżetu kroków/czasu kończy stage bez zbieżności; stagnacja numeryczna kończy
go jako failed/non-converged. Status, reason, metric kind/value/unit i próg są
własnością wykonania i muszą przejść bez reinterpretacji przez IR, API i UI.

## 8. Architektura FDM

FDM ma dwa poziomy własności, które muszą pozostać jawne:

- strategiczny kompilowany backend FDM pod `backends/fdm`, który jest miejscem
  produkcyjnego CUDA oraz przyszłych natywnych realizacji CPU;
- bieżąca Rustowa ścieżka `FdmEngine::CpuReference`, używana jako CPU
  execution route i trusted reference oracle.

W repozytorium nie ma jeszcze osobnego, wystawionego przez `FdmEngine`,
kompilowanego native CPU solvera pełnego FDM LLG. Zgodnie z ADR 0032 nie wolno
wyprowadzać jego istnienia z samego katalogu `backends/fdm` ani zastępować
`CpuReference` przez zmianę nazwy wrappera. Bieżące mapowanie zachowuje:

| Requested / resolved lane | Engine | Właściciel bieżącej realizacji |
|---|---|---|
| FDM CPU / `auto -> cpu` | `CpuReference` | Rust reference/current CPU route |
| FDM GPU | `CudaFdm` | `backends/fdm` native CUDA |

`CpuReference` może być używany do wykonania CPU i walidacji, ale jego
provenance musi pozostać jawne. Przyszły native CPU wymaga osobnego engine,
ABI, capability, requested/resolved/executed provenance, parity i
workload-scoped qualification. Nie jest skutkiem tego planu.

Jeśli funkcja jest potrzebna w obu miejscach, najpierw definiujemy wspólny
kontrakt, a potem realizujemy go osobno w backendzie natywnym i lane
referencyjnym. Forced GPU nadal kończy się błędem, gdy CUDA nie jest dostępne;
nie może po cichu użyć `CpuReference`.

### 8.1. Bieżące rozstrzygnięcie FDM CPU (ADR 0032)

`crates/fullmag-runner/src/solver_runtime/engine.rs::FdmEngine` oraz
`crates/fullmag-runner/src/solvers/fdm/execute.rs::execute_fdm` są źródłem
bieżącego dispatchu, dopóki nie zostanie przyjęta późniejsza decyzja. Runner
publikuje requested, resolved i executed engine oraz fallback reason; `auto`
nie znika z provenance, a jawne `gpu` nie może rozwiązać się do CPU.

Status capability i status physics validation są niezależne. Wpis o
`CpuReference` albo `CudaFdm` nie jest dowodem native CPU ownership, parity ani
production qualification.

Dopracowania natywnego FDM CUDA są dozwolone, ale powinny być wąskie:

- dzielić przerośnięte pliki CUDA runtime po granicach własności runtime,
- utrzymywać kompatybilność ABI widoczną przez testy natywne,
- utrzymywać stabilne artefakty i preview,
- unikać równoległych implementacji hot-loop behavior CUDA w Rust.

### 8.1 Własność polityki precyzji FDM CUDA

Kanoniczna semantyka polityki precyzji żyje w Python DSL, `ProblemIR` i
plannerze, lecz wykonawcza własność storage, compute, FFT, redukcji i
rezydentnych workspace'ów pozostaje w `backends/fdm`. Runner mapuje pełną
politykę do wersjonowanego ABI, porównuje requested/resolved/executed i
publikuje receipt; nie wybiera drugiej polityki ani nie konwertuje hot loop.

Wersja v1 ma dokładnie dwie realizacje single-grid CUDA:
`fullmag.fdm.cuda.precision.full_double.v1` oraz
`fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1`. Druga oznacza
FP32 storage/compute/FFT i FP64 reductions. Każda inna kombinacja wymaga nowego
realization ID oraz osobnej kwalifikacji. Wymuszony GPU, nieznana polityka lub
różnica resolved/executed kończy się błędem bez fallbacku.

Kwalifikacja jest tuple-specific. Source/unit proof nie promuje physics status;
actual-device receipt musi obejmować parity pola/RHS/stage/step, niezależny
oracle, długą trajektorię, energie, normę, hot-loop telemetry, VRAM i
time-to-accuracy. Single-grid nie promuje periodic exchange, subcell boundary
correction, termiki, heterogenicznych pól materiałowych ani multilayer FP32.
Decyzję kontraktową utrwala ADR 0028, a dokładne równania, SI, API i dowody nota
`docs/physics/0300-gpu-fdm-precision-and-calibration.md`.

### 8.2 Własność transportu FDM GPU M1

Pierwszy milestone charge + steady spin/direct-SHE FP64 ma jednego przyszłego
właściciela: `backends/fdm/gpu/cuda/transport/**`. Osobny opaque
`GpuTransportContext` posiada urządzenie, stream/eventy, allocator, niezmienny
descriptor, stany charge/spin, persistent Krylov workspaces, zaakceptowane
generacje snapshotów i transfer audit. Nie wolno dodawać tych pól ani fizyki do
LLG `Context`, `mfem_bridge.cpp`, Rust engine ani runnera.

CPU i GPU współdzielą kontrakt fizyki, znaki, SI, identyfikatory formuł i
operatorów, orientację ścian/interfejsów, obserwable i bilanse. Nie współdzielą
mutable implementation, buforów Kryłowa ani fallback state. GPU konsumuje
niemutowalny device-resident snapshot charge z $V$, jednym globalnie
zorientowanym face $J_c$, dokładnymi density-face BC i dwoma śladami
interfejsowymi. Append-only GPU ABI używa osobnych opaque handles; nie rozszerza
host-pointer ABI CPU. Publiczne context/snapshot handles są typowanymi
generacyjnymi tokenami rejestru, a rekord informacji o snapshotcie ma odrębną
nazwę i wersjonowany prefix. Restart jest pełnym atomowym checkpoint
export/import zaakceptowanych charge/spin arrays i warm startów; sam digest,
host-pointer snapshot lub ponowne rozwiązanie charge nie spełnia kontraktu.
Każdy rekord ABI ma zamrożone offsety, `MIN_SIZE_V1`, maskę feature i exact
numeric enum/ID/flag registry. `FMGPUTR1` ma jeden kanoniczny layout bajtowy,
osobny codec-only golden oraz kompletny restore-valid checkpoint golden; tylko
drugi jest legalnym runtime export/import payloadem. Digest kontynuacji
naukowej jest oddzielony od append-only operation audit, który zachowuje
również nieudane realne transfery.
Oba payloady mają jeden minimalny canonical layout: section/field offsets i
`total_size` są dokładnymi wynikami `align_up`, a dodatkowe zerowe szczeliny
lub końcowe bloki są nielegalne nawet po poprawnym przeliczeniu hashy.

Milestone jest FP64-only i strict-device-resident. W hot loop nie ma CPU solve,
host reconstruction, per-stage vector transfer ani ukrytego fallbacku. Każdy
transfer/synchronizacja ma wersjonowaną telemetrię i proweniencję; naruszenie
kończy run. FP32, M2/M3, SML, periodic i multi-device pozostają fail-closed do
osobnych kontraktów i dowodów.

Pierwszy bounded charge-only slice jest zaimplementowany. Lifecycle i
transaction owner znajduje się w
`backends/fdm/gpu/cuda/transport/context.cu`, operator FV/CG/strength-graph AMG
w `backends/fdm/gpu/cuda/transport/charge/device_solver.cu`, a kanoniczny
checkpoint w `backends/fdm/gpu/cuda/transport/charge/checkpoint_codec.cpp`.
Managed bramka wykonuje uniform, layered, snapshot i boundary-mutation gates na
rzeczywistym GPU oraz raportuje `host_fallback_count=0`. Istnieje także
częściowy, niekwalifikowany natywny slice CUDA/FP64 steady-spin/direct-SHE/
mixing/torque. `backends/fdm/gpu/cuda/transport/spin/**` realizuje operator i
solver, a `context.cu` wraz z `integrators/transport_rhs_fp64.cu` zapewnia
wyłączne, etapowe sprzężenie z Heun/RK4. Stan spinowy etapów jest trial i
przechodzi do accepted dopiero razem z zaakceptowanym krokiem LLG, zawsze z
końcowego zaakceptowanego `m` i niezależnie od trybu statystyk; odrzucony późny
etap odtwarza `m`, czas i liczniki accepted oraz usuwa trialowy sparse cache.
Charge snapshot jest zamrożony przez wszystkie kroki danego wiązania, więc ten
slice obsługuje wyłącznie stały w czasie prąd; $J_c(t)$ pozostaje poza
wykonywalnym zakresem. Torque storage pozostaje przypięty do zakończenia kernela
na strumieniu obliczeniowym LLG; błędy launch/event-record/event-sync wykonują
lokalny drain strumienia i zwalniają pin bez `cudaDeviceSynchronize`. Nie
istnieją jeszcze next-solve Krylov warm-start
continuation ani kompletny publiczny
ProblemIR/planner/runner tej ścieżki.

Dlatego capability FDM GPU M1 pozostaje `semantic_only`, agregat ma
`implementation_state=partial`, `validation_state=unvalidated` i
`validated_workloads=[]`. Actual-device contract proof nie jest publiczną ani
produkcyjną kwalifikacją; awans wymaga zamknięcia pozostałych gate'ów oraz
osobnej decyzji kwalifikacyjnej.

## 9. Strategia Demagnetyzacji

`Demag()` pozostaje publicznym terminem fizycznym. Strategia specyficzna dla
backendu jest realizacją requested/resolved pod tym terminem.

FEM demag musi rozróżniać:

| Oś | Przykłady |
|---|---|
| Model fizyczny | Poisson airbox, FEM/BEM Fredkin-Koehler, BEM, FMM, mapped exterior shell |
| Topologia mesha | shared magnetic+air domain, body-only magnetic mesh, periodic shared-domain unit cell |
| Wariant brzegowy | Dirichlet airbox, Robin airbox, periodic reduced Poisson, open-boundary BEM |
| Realizacja runtime | MFEM/hypre CPU, MFEM/hypre GPU, libCEED/CUDA operators, dense reference BEM, compressed BEM/H2/FMM, explicit debug fallback |

Własność implementacji:

- słownik modeli i proweniencja requested/resolved mogą żyć w Rust runnerze albo
  na poziomie IR planning,
- produkcyjna realizacja FEM demag żyje w `backends/fem`,
- właściciele CPU MFEM demag żyją pod
  `backends/fem/cpu/mfem/interactions`,
- właściciele GPU demag żyją pod `backends/fem/gpu/cuda/demag_poisson`
  albo pod przyszłym jawnym natywnym właścicielem GPU BEM/FMM,
- ścisłe requesty GPU nie mogą po cichu spadać do CPU Poisson.

The explicit FEM GPU Poisson strategy [`cudss_fp32`](../physics/0997-fem-gpu-poisson-direct-cudss.md)
uses an FP32 factor and solves for corrections in FP32. The state, residuals and updates
stay in FP64. The runtime reports `cudss_fp32_refined` only for this path.
Qualification is pending. The default `auto` strategy does not select mixed precision.

Bieżący Fredkin-Koehler/FEM-BEM ma rozpoznawalny wariant w `ProblemIR`,
plannerze i native provenance, a istniejący opis capability `Demag` obejmuje
body-only FK CPU source path. Publiczna capability projection runnera jest
jednak Poisson-focused (`crates/fullmag-runner/src/capabilities.rs`), więc
uzgodnienie planner/runtime/resource reporting pozostaje **NOT VERIFIED** w
P0. Brak FK w tej projekcji nie jest dowodem braku legalnej realizacji i nie
upoważnia do wyłączenia istniejącej ścieżki planner/native; do czasu
reconciliacji zachowuje się bieżące zachowanie i raportuje rozbieżność.

CPU i GPU muszą mieć osobne dowody źródłowe oraz osobne receipts: CPU
`hierarchical_h2`, GPU `device_hypre_fem_bem` (jeżeli dany branch je wybierze).
Żaden z tych sygnałów nie jest sam w sobie parity, physics validation ani
production qualification. Generic BEM/FMM pozostają `unsupported`/deferred
zgodnie z plannerem.

## 10. Polityka Refaktoru Runnera

Runner nadal wymaga sprzątania, zwłaszcza wokół `dispatch.rs`, ale split musi
być backends-first.

Dopuszczalne miejsca docelowe w runnerze:

```text
crates/fullmag-runner/src/
  solver_runtime/        wybór silnika, availability, fallback, proweniencja
  fdm/                   istniejąca fasada orkiestracji FDM, można zawężać
  fem/                   istniejąca fasada orkiestracji FEM, można zawężać
  native_fem/            opcjonalny split fasady ABI/orkiestracji natywnego FEM
  interactive_runtime/   orkiestracja sesji/live, nie kernele solvera
```

Reguły:

- Nie wprowadzamy `solvers/fem/workflows/*` jako produkcyjnych właścicieli
  workflow FEM.
- Jeśli przyszłe nazewnictwo `solvers/*` wróci, musi być udokumentowane jako
  wyłącznie orkiestracja runnera, nigdy jako kompilowana implementacja solvera.
- Preferujemy małe, odwracalne ekstrakcje runnera, które zachowują zachowanie i
  wołają istniejące natywne API.
- Każda ekstrakcja runnera potrzebuje skupionego testu, który dowodzi własności
  bez kodowania błędnej architektury.

## 11. Drabina Walidacji

Każde twierdzenie o backendzie musi podać poziom walidacji.

| Poziom | Znaczenie | Dowód |
|---|---|---|
| Source/layout contract | własność i granice zależności są chronione | testy source-layout natywne albo Rust |
| Compile/unit proof | kod buduje się i skupione testy zachowania przechodzą | `cargo test`, CMake build, `ctest` |
| Runtime smoke | faktyczny natywny runtime ładuje i wykonuje zamierzony lane | managed FEM runtime smoke, CUDA FDM smoke |
| Physics validation | wynik numeryczny jest sprawdzony względem celu analitycznego, referencyjnego albo zewnętrznego solvera | DMI fixtures, demag convergence, energy/field parity, porównania COMSOL/mumax/BORIS/TetraX gdzie właściwe |
| Product/API proof | wynik backendu dochodzi poprawnie do zasobów widocznych dla użytkownika | testy API resource, generowane OpenAPI/client checks, control-room smoke |

Nie używamy niższego poziomu walidacji do twierdzenia, że wyższy poziom jest
zamknięty.

### 11.1. Bounded validation ledger: FDM Zhang--Li SP5

`zhang_li.mumax3.v1` z `zl_mumax3_central_v1` ma status
`reference_executable` dla FDM CPU oraz `production_executable` dla natywnego
FDM CUDA wyłącznie w workloadzie FP64 strict, fixed-step MuMax3 Standard
Problem 5 z jawną referencją `converged_demag`. Dla `dt=1e-13 s` i `dt/2`
przechodzą: dokładny accepted schedule, full-field CPU--CUDA oraz full-field
próg `1e-4` względem MuMax3 `DemagAccuracy=24`.

Ten wpis nie promuje Rustowego CPU reference do właściciela produkcyjnego FDM.
Produkcyjna realizacja GPU pozostaje w `backends/fdm`; Rustowy CPU jest
niezależnym oraklem. Literalny golden przy domyślnym `DemagAccuracy` pozostaje
raportowanym failure, ponieważ MuMax3 używa zbieżnej kwadratury numerycznej, a
Fullmag analitycznego kernela Newella. Adaptive, FP32, inne siatki,
`zhang_li.fullmag.v1` oraz FEM nie dziedziczą tego statusu. Wykonywalną bramą
jest `just verify-fdm-sp5-converged-demag-artifacts`.

## 12. Natychmiastowy Plan Pracy

### Faza 0: Ustabilizować Drzewo Po Relokacji

- Traktować wcześniejsze zmiany z błędnego kierunku jako materiał do
  selektywnego odzysku, nie jako zaakceptowaną migrację.
- Zostawić split testów `source_facade` natywnego FEM tylko wtedy, gdy kompiluje
  się i nadal pokrywa te same reguły własności źródeł.
- Nie przywracać zmian Rust runnera `solvers/fem/*`, dopóki ten masterplan nie
  ma zgodnych testów własności.
- Usunąć albo przepisać dokumenty, które nazywają `backends/fem`,
  `backends/fdm` albo poprzednią ścieżkę `native/backends/*` legacy.
- Utrzymać patch relokacyjny jako rename/move bez zmian fizyki:
  `native/backends/fdm -> backends/fdm` i
  `native/backends/fem -> backends/fem`.
- Zaktualizować CMake, sys crates, Docker/runtime scripts, dokumentację i testy
  source-layout dla aktualnych ścieżek.
- Uruchomić compile/unit proof dla natywnych testów oraz minimalny runtime smoke
  tam, gdzie relokacja dotyka ścieżek runtime.
- Dopiero po przejściu tych bramek wygasić stare aliasy `native/backends/*`.

### Faza 1: Audyt Rzeczywistości Backendów Po Relokacji

- Artefakt audytu: `docs/architecture/backend-post-relocation-audit-2026-06-03.md`.
- Zinwentaryzować `backends/fem` po subsystemach: `core`, `cpu/mfem`,
  `gpu/cuda`, `src`, `include`, `tests`.
- Zinwentaryzować `backends/fdm` po subsystemach: API, include, CUDA
  runtime, interactions, demag, tests.
- Oznaczyć, które natywne pliki są duże dlatego, że są prawdziwymi fasadami, a
  które dlatego, że mają zbyt dużo odpowiedzialności.
- Napisać kontrakty chroniące obecną poprawną własność przed przenoszeniem kodu.

### Faza 2: Najpierw Wzmocnić Natywny FEM

- Trzymać prace implementacyjne FEM wewnątrz `backends/fem`.
- Dzielić tylko wewnątrz właścicieli natywnego FEM.
- Zachować semantykę CPU/GPU MFEM/hypre/libCEED.
- Dodawać source-layout i physics contracts przed przenoszeniem kodu operatorów.
- Dowodzić zmian runtime ścieżką managed FEM runtime, nie tylko unit testami.

### Faza 3: Ostrożnie Dopracować Natywny FDM

- Refaktorować natywny CUDA FDM tylko wokół istniejących granic runtime.
- Utrzymać stabilne natywne ABI i sys bindings.
- Używać natywnych testów FDM do dowodu własności źródeł i zachowania ABI.
- Trzymać kod Rust FDM CPU/reference jawnie oznaczony jako reference/baseline.

### Faza 4: Wyczyścić Rust Runner Wokół Natywnego ABI

- Zmniejszać `dispatch.rs` przez ekstrakcję orkiestracji, nie implementacji
  solvera.
- Dzielić `native_fem.rs` tylko na ABI, availability, plan lowering i runtime
  call helpers.
- Zachować stabilne publiczne zachowanie runnera.
- Dodać testy sprawdzające, że ścieżki runnera wołają natywnych właścicieli
  zamiast duplikować natywną fizykę.

### Faza 5: Podłączyć Powierzchnie Produktowe

- Upewnić się, że requested/resolved backend strategy dochodzi do artefaktów,
  zasobów sesji, generowanego OpenAPI, ręcznych klientów i widoków control room.
- Trzymać browser smoke i testy API związane z realną semantyką gotowości
  backendu.
- Nie ukrywać przed użytkownikiem natywnego fallbacku ani decyzji o
  niedostępnym runtime.

## 13. Reguły Selektywnego Odzysku

Przy odzyskiwaniu zmian z wcześniejszego błędnego kierunku:

1. Oglądać jedną rodzinę ścieżek naraz.
2. Przywracać tylko zmiany, które czynią architekturę backends-first bardziej
   prawdziwą.
3. Odrzucać zmiany, które przenoszą produkcyjną własność FEM do ścieżek Rust
   runnera.
4. Preferować zmiany testowe/wspierające natywne backendy przed przenoszeniem
   implementacji.
5. Po każdej odzyskanej rodzinie uruchomić najmniejszy właściwy test.
6. Dodać krótką notatkę w tym dokumencie albo ADR, gdy wcześniej odłożona
   zmiana zostaje świadomie przywrócona.

## 14. Kryteria Zamknięcia Tego Masterplanu

Kierunek backendu jest z powrotem poprawny, gdy:

- zaakceptowane dokumenty mówią, że `backends/*` jest kompilowanym rdzeniem
  backendu po pierwszej relokacji bez przepisywania,
- `backends/fem` jest konsekwentnie opisany jako kanoniczna implementacja
  MFEM/hypre/libCEED,
- dokumenty Rust runnera opisują wyłącznie orkiestrację i wywołania ABI,
- żadna zaakceptowana ścieżka docelowa nie sugeruje równoległej implementacji FEM
  poza `backends/fem`,
- żaden zaakceptowany plan nie przenosi kompilowanego kodu FEM/FDM do `crates`,
- testy source-layout chronią natywną własność bez wymuszania błędnych ścieżek
  Rust,
- walidacja runtime pozostaje oddzielona od lokalnej walidacji kontraktów.

## 15. Wspólny kontrakt obserwacyjny FEM/FDM

Materializacja obserwacji jest wspólną odpowiedzialnością katalogu quantity,
runnera i resource-first API, ale właściciel fizyki pozostaje backendowy.
FDM CUDA rozdziela solverowy `h_demag` (maskowany przez `active_mask`) od
pełnodomenowego `h_demag_visual`; ten drugi jest jedynym źródłem Airboxowego
`H_demag` i nie może być używany przez LLG. FEM zachowuje analogiczny podział:
GPU snapshot wybiera odzyskany pełnodomenowy gradient Poissona, a nie pole
maskowane materiałem.

`data/quantities` publikuje capability i plan materializacji niezależnie od
cache. `data/fields` publikuje stan `unmaterialized`, `pending`, `complete`,
`stale_complete` albo `error` oraz provenance generation. Runner nie mapuje
nieznanego quantity do `m`; zwraca stabilny reason code. Scalar `eden_*` jest
transportowany jako `spatial_scalar` z `n_comp=1`, a renderer nie wykonuje
żadnych obliczeń fizycznych.

### 15.1. Trwały runtime i historyczne źródła obserwacji

`LiveRuntime` pozostaje rezydentny do jawnego close, udanego atomowego swapu
albo fatalnego `failed_unusable`. RAM/VRAM przechowuje accepted primary state,
plan, domenę, materiały, backendowe operatory/workspaces oraz wszystkie
quantity policzone dla bieżącego `AcceptedStateRef`. Historia autosave
pozostaje dyskowa; jedna wybrana immutable ramka i jej quantity żyją w osobnym
`ObservationRuntime` bez step/run/publisher API.

Jedno backend-neutralne `ComputeQuantities` materializuje pola i skalary
on-demand. Cache presentation/sampling jest osobny. Brak wymaganego primary
carriera daje typed unsupported, nigdy zero ani rekonstrukcję przybliżoną.
Historical compute nie swapuje i nie mutuje `LiveRuntime`. Autosave frame nie
jest checkpointem `ExactResume`, a `.fms` powstaje wyłącznie jawnie i jest
importowane transakcyjnie.

FDM/FEM oraz CPU/GPU realizują ten sam kontrakt identity, jednostek i błędów,
ale mają osobne backendowe implementacje i działają bez silent fallbacku. Nie
wolno tworzyć nowych ownerów fizyki w `Context`, `mfem_bridge.cpp`,
runnerowym `dispatch.rs` ani ogólnym `execute.rs`. Source presence,
executability, validation i production qualification pozostają czterema
oddzielnymi osiami dowodu.


### CPU Floquet — właściciel certyfikowanego shifted solve (G5)

Odzyskanie po odrzuconym happy breakdown jest częścią natywnego workflow
FEM CPU w `backends/fem/cpu/frequency_domain/modal`, a nie runnera lub UI.
Kontrakt zapisano w `0831-fem-dynamic-pencil-modal-response-and-krylov.md`.
Transport STSINVERT/PREONLY/PCSHELL i wewnętrzny GMRES/PCLU mają osobne
provenance. Inner solver może być przybliżony lub zakończyć cykl BREAKDOWN;
cały owner zwraca sukces tylko po niezależnym true-residual check i zachowaniu
łącznego requested iteration budget. Nie ma cichego wyboru innego backendu,
poluzowania tolerancji ani pominięcia dynamic demag.

Implementacja i hosted dowody tego recovery są w toku; capability pozostaje
source_visible / unvalidated. Solver-ownership nie zmienia publicznego
Python/ProblemIR ani fizycznych definicji residualów. Pierwotne full/mixed,
fault/quarantine i backing-byte guards pozostają obowiązkową bramką.
