# Macierz weryfikacji i kwalifikacji `Magnetic Textures` (`1080`–`1083`)

## Jak czytać wyniki z 29 grudnia 2026

[Lista regresji po PR #970](regressions.md) łączy uwagi z konkretnymi testami.
Wersję odniesienia określa commit `2b833fbe960431b266c999a7c2458287df30b684`.
Do porównania pomiarów służą osobne zestawy danych i stron. Każda strona podaje
warunki wykonania oraz granice wniosków.

- [Dwa rdzenie podczas Solve i po odczycie Zarr](two-cores.md) obejmują
  pełne pola z FDM CPU, osobną sesję z projektu i zapis do przenośnego ZIP.
- [Ruch skyrmionu przez granicę okresową, sieci i wiry](arrays-and-replay.md)
  pokazują zgodność 373 wspólnych pomiarów i koszt opóźnienia przy zapisie torów.
- [Zbieżność dla pary rdzeni](convergence.md) porównuje cztery przebiegi
  z różnymi rozmiarami komórek i krokami czasu.
- [Cztery realizacje solvera](solver-lanes.md) zawierają pomiary monitorów
  na FDM i FEM, porównanie pól z CPU i GPU oraz próbę przekrojów przez grubość.
- [Odtworzenie w osobnym profilu](portable-profile.md) obejmuje zmianę lokalizacji,
  wznowienie pomiaru i kontrolę wykrywania zmiany danych w zapisie.
- [Przenoszenie źródła i wyniku](portable-analysis.md) opisuje dostęp do ZIP.
- [Diagnostyka ruchu dwóch rdzeni](real-two-cores-domain-check.md) porównuje
  pracę na współrzędnych obu obiektów i ich środka.
- [Zbieżność i skalowanie obliczeń](numerics.md) obejmują syntetyczne pola,
  siatki FDM i FEM oraz koszt analizy 1, 2, 100 i 1000 rdzeni.
- [Falowód i ruch rdzenia w seriach W0–W5](waveguide-series-comparison.md) obejmują
  obie strony wzbudzenia, trzy zestawy o różnych częstotliwościach lub amplitudach
  i przykłady odrzucenia wyniku po zaniku tekstury albo nieudanej kalibracji.
- [Pomiary spektroskopowe](real-mode-inputs.md) obejmują profil 7,5 GHz w W4,
  porównanie całej macierzy bikoherencji i sześć symulacji do wyznaczenia
  odpowiedzi na impulsy 1 mT i 0,5 mT w dwóch kierunkach.
- [Podgląd i odtwarzanie w przeglądarce](browser.md) obejmują zmianę toru,
  powrót do sceny, znaczniki 2D i 3D oraz pomiar pamięci po zmianie widoku.
- [Kontrola prezentacji w PowerPoint](reports.md) obejmuje również przypadki,
  w których poprawny ZIP nie otwierał się w programie do prezentacji.
- [Pomiar kosztu monitora](live-performance.md) porównuje osobne uruchomienia
  bez monitora, z podglądem oraz z zapisem torów.
- [Parametry zadań](../../guides/magnetic-texture-worker-parameters.md)
  opisują wybór źródła, pomiar sieci i porównania falowodów.
- [Przewodnik po interfejsie](../../../public_docs/site/tutorials/track-magnetic-textures.md)
  zawiera projekt bez wyników, skrypt symulacji i skrypt odczytu.

Poniższa macierz zachowuje zakres i stan historyczny PR #970 z 25 grudnia.
Nowe pomiary dotyczą konkretnych wykonań. Zgodność pól na jednej siatce
nie przesądza o zbieżności solvera, a wynik dla FDM nie kwalifikuje FEM.

- **Normatywne noty fizyczne:**
  - [1080 — Spektroskopia wzbudzeń vorteksów, skyrmionów i tekstur topologicznych](../../physics/1080-topological-spin-texture-excitation-spectroscopy.md)
  - [1081 — Detekcja, morfologia, przekroje FEM/FDM, śledzenie wielordzeniowe i dziennik zdarzeń](../../physics/1081-magnetic-texture-detection-and-tracking.md)
  - [1082 — Sieci skyrmionów, macierze vorteksów, defekty topologiczne sieci i dynamika kolektywna](../../physics/1082-magnetic-texture-lattices.md)
  - [1083 — Transport tekstur w falowodach krzywoliniowych, rozpraszanie fal spinowych i sprzężenie zwrotne](../../physics/1083-waveguide-texture-transport-and-scattering.md)
- **Powiązane specyfikacje:** [Plan implementacji](../../superpowers/plans/2026-12-25-magnetic-textures-plan.md), [35 — Magnetic Textures, API v2 i eksport PPTX](../../specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md), [32 — Moduły analizy wyników](../../specs/frontend-v2/32-results-analysis-feature-modules.md), [capability-matrix-v0.md](../../specs/capability-matrix-v0.md)

---

## 1. Zasady rozdziału osi dowodowych

Zgodnie z regułami repozytorium Fullmag (`AGENTS.md` oraz `capability-matrix-v0.md`) obecność kodu, testy jednostkowe na syntetycznych polach i strukturalna walidacja dokumentacji **nie zastępują** dowodów z zarządzanego środowiska wykonawczego Docker DEV, pomiarów transferu GPU ani kwalifikacji przeglądarkowej WebGL.

| Etykieta stanu | Definicja i wymagany dowód |
|---|---|
| `CONTRACT_VERIFIED` | Nota fizyczna i `.source-map.json` przechodzą `validate_scientific_docs.py` oraz testy jednostkowe kontraktu z kodem wyjścia `0`. |
| `SOURCE_TESTED` | Pokryte wykonywalnym testem jednostkowym / integracyjnym (`pytest`, `cargo test`, `vitest` / skrypty higieny UI) na danych syntetycznych lub utrwalonym artefakcie referencyjnym (np. `fig3_5.skyrmion.json`). |
| `RUNTIME_VERIFIED` | Wykonane w zarządzanej grupie Docker Compose wybranego worktree (`fullmag-worktree-<id>`) z zapisanym pełnym SHA commita, identyfikatorem sprzętu (`GPU-<uuid>`), sumą SHA-256 artefaktów Zarr/PPTX i zerowym licznikiem cichego fallbacku. |
| `BROWSER_VERIFIED` | Potwierdzone w żywej przeglądarce Chromium (`just docker-dev-browser-qa`): widoczny canvas, `gl.isContextLost() === false`, dodatni rozmiar bufora rysowania, najwyżej `1` kontekst WebGL, brak odwołań do wycofanego `SavedResultsPlaybackViewport`, motywy Mocha i Latte w trzech rozdzielczościach. |
| `NOT VERIFIED` | Ścieżka nieuruchomiona jeszcze na docelowym sprzęcie / w zarządzanym kontenerze Docker / w przeglądarce; żaden wiersz `NOT VERIFIED` nie może być opisywany jako `production_executable` ani `validated`. |
| `FAIL_CLOSED_REFUSED` | Kombinacja świadomie nieobsługiwana (np. wymuszone `analysis_device="gpu"` w v1, oś czasu `assumed_1ps` dla prędkości w $\mathrm{m/s}$, pojedyncze wymuszenie liniowe dla $\mathcal{D}_{\mathrm{CD}}$, elementy FEM `P2`), dla której wymagany jest test jawnej odmowy bez cichego przybliżenia. |

---

## 2. Macierz weryfikacji: Funkcja × Typ wejścia × Tor realizacji × Tryb pracy

W wersji v1 urządzenie solvera źródłowego (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) oraz urządzenie postprocesora (`analysis_device = "cpu"`) są rejestrowane rozdzielnie. Wiersze dotyczące natywnego wykonania solverów w zarządzanym kontenerze Docker oraz sesji przeglądarkowej są uczciwie oznaczone jako **`NOT VERIFIED`**.

| Funkcja (Zadania) | Typ wejścia | Tor źródła | Tryb (`Live` / `Offline` / `Batch` / `CLI`) | Pakiet testów źródłowych | Status źródłowy / kontraktowy | Status runtime / GPU / Browser |
|---|---|---|---|---|---|---|
| **01, 03 · Detekcja pojedynczego rdzenia, znaki $(Q, W, P, C, \gamma_{\mathrm{hel}})$ i morfologia** (`1081`) | Syntetyczne pola 2D/3D w pamięci, Zarr v2/v3, Zarr ZIP, HDF5 | FDM CPU | Offline / CLI | `test_texture_sources.py`, `test_texture_detection.py` | `CONTRACT_VERIFIED` / `SOURCE_TESTED` (zbieżność $2\times/4\times$: środek $< 0.5\,h$, promień $< 2\%$) | Managed Docker runtime: `NOT VERIFIED` |
| **01, 03 · Detekcja i morfologia na artefaktach GPU** (`1081`) | Zapisane klatki Zarr z przebiegu CUDA FDM | FDM GPU | Offline / Replay | `test_texture_sources.py`, `test_texture_detection.py` | `CONTRACT_VERIFIED` (wspólny format pola SI) | Wykonanie `CudaFdm` + pomiar na klatkach GPU: `NOT VERIFIED` |
| **02, 06 · Planowany monitor `OutputIR::TextureMonitor` (`preview`, `tracks`, `replayable`)** (`1081`) | Strumień zaakceptowanych kroków `TimeEvolution` + CST round-trip | FDM CPU | Live + Replay | `test_texture_monitor_roundtrip.py`, `fullmag-plan --test texture_monitor`, `fullmag-runner --test texture_monitor_stream` | `CONTRACT_VERIFIED` / `SOURCE_TESTED` (odrzucenie kroków niezaakceptowanych, izolacja od `LiveFieldCadence`) | Pełny przebieg Docker `accepted_study_worker`: `NOT VERIFIED` |
| **02, 06 · Strumień `OutputIR::TextureMonitor` ze źródła GPU** (`1081`) | Aktywny przebieg CUDA FDM / MFEM CUDA | FDM GPU, FEM GPU | Live | `fullmag-plan --test texture_monitor` (odmowa `analysis_device="gpu"`: `FAIL_CLOSED_REFUSED`) | `CONTRACT_VERIFIED` (`requested="auto" -> resolved="cpu"`) | Pomiar transferu D2H przekroju i opóźnienia p95 na fizycznym GPU: `NOT VERIFIED` |
| **04 · Segmentacja *watershed* i śledzenie wielordzeniowe 1-do-1** (`1081`) | Dwa przeciwbieżne skyrmiony ($x_1: 50\to 70\,\mathrm{nm}$, $x_2: 150\to 130\,\mathrm{nm}$) | FDM CPU | Live / Offline | `test_texture_tracking.py` (`+10` i `-10 m/s`, niezmienniczość permutacji, pusta prędkość po luce) | `CONTRACT_VERIFIED` / `SOURCE_TESTED` | Pokaz przeglądarkowy dwóch rdzeni E2E: `NOT VERIFIED` |
| **05, 08 · Zgodność wsteczna FeGe `fullmag.skyrmion.v1` i strumień blokowy** (`1081`) | `fig3_5.skyrmion.json` (151 próbek, warstwa 15) oraz Zarr/HDF5 | FDM CPU, FDM GPU | Offline / Analyze Studio | `test_texture_sources.py`, `test_texture_result_io.py`, `test_skyrmion_tracking.py` | `CONTRACT_VERIFIED` / `SOURCE_TESTED` ($x(5\,\mathrm{ns}) \approx 463.7005\,\mathrm{nm}$, $x(15\,\mathrm{ns}) \approx 431.7653\,\mathrm{nm}$) | Porównanie nowego biegu `examples/skyrmion_fege.py` live vs offline na GPU: `NOT VERIFIED` |
| **09 · Przekroje barycentryczne FEM `Tet4` P1 i tuby grubościowe 3D** (`1081`) | Siatka czworościenna P1 (wiele `object_id`, otwory, stos przekrojów $z$) | FEM CPU, FEM GPU | Offline / Live | `test_texture_fem_sections.py`, `fullmag-runner --test texture_support` (`P2`: `FAIL_CLOSED_REFUSED`) | `CONTRACT_VERIFIED` / `SOURCE_TESTED` (zgodność $Q$ z `compute_oriented_charge`) | Natywny bieg MFEM CPU/GPU dla `examples/magnetic_textures/fem_tube.py`: `NOT VERIFIED` |
| **10 · Szycie szwów PBC i dziennik zdarzeń `V–AV`** (`1081`) | Trajektorie przekraczające szwy $x, xy$, kreacja/anihilacja par, zanik | FDM CPU, FEM CPU | Live / Offline | `test_texture_pbc_events.py` | `CONTRACT_VERIFIED` / `SOURCE_TESTED` (`wrapped_m`, `unwrapped_m`, `image_shift`, brak skoku na szwie) | Kwalifikacja na pełnym biegu LLG przełączania rdzenia: `NOT VERIFIED` |
| **11 · Struktura sieci ($\psi_6, \psi_4, g(r), S_R(\mathbf{k})$) i defekty 5–7 / Burgers** (`1082`) | Sieć trójkątna, kwadratowa, łańcuch 1D, macierz dysków vorteksowych | FDM CPU/GPU, FEM CPU/GPU | Offline / Batch | `test_texture_lattice.py` (wyłączenie brzegu, filtr przekątnych kwadratu $\eta_{\mathrm{sq}}=1.22$) | `CONTRACT_VERIFIED` / `SOURCE_TESTED` | Kwalifikacja relaksacji SkX i macierzy dysków w Docker GPU: `NOT VERIFIED` |
| **12 · Separacja ruchu afinicznego, MSD i widma kolektywne** (`1082`) | Sztywna translacja, obrót, ścinanie, fala fononowa, orbity przeciwfazowe | FDM CPU/GPU, FEM CPU/GPU | Offline / Batch | `test_texture_collective.py` ($\mathrm{MSD}_{\mathrm{com}} \approx 0$ przy sztywnym dryfie, bramka dyfuzji) | `CONTRACT_VERIFIED` / `SOURCE_TESTED` | Kwalifikacja widm kolektywnych na długich przebiegach Zarr: `NOT VERIFIED` |
| **13 · Transport falowodowy $(s, u)$, kąt Halla GLS i odwrotny Thiele** (`1080`, `1083`) | Tor prosty, łuk kołowy, przewężenie, syntetyczna orbita masywnego Thielego | FDM CPU/GPU, FEM CPU/GPU | Offline / Batch | `test_texture_transport.py`, `test_texture_thiele.py` (błąd $< 10^{-3}$; brak skali siły $\to$ `normalized_ratios_only`) | `CONTRACT_VERIFIED` / `SOURCE_TESTED` | Kwalifikacja na biegu `fdm_gpu_solved_current_skyrmion_racetrack.py`: `NOT VERIFIED` |
| **14 · Wielopłaszczyznowe rozpraszanie fal spinowych $T_{ba}(\omega), R_{ba}(\omega)$** (`1083`) | Wielogałęziowe fale $\pm k_a$, dyspersja wsteczna, pusty tor odniesienia `W1` | FDM CPU/GPU, FEM CPU/GPU | Offline / Batch | `test_texture_waveguide.py` (kierunek po strumieniu energii $v_{g,a}$, maska uwarunkowania Vandermonde'a) | `CONTRACT_VERIFIED` / `SOURCE_TESTED` | Kwalifikacja na pełnym falowodzie FDM/FEM (`fem_antidot_waveguide_time_domain_finite_k.py`): `NOT VERIFIED` |
| **15 · Sprzężenie zwrotne magnon–tekstura (`W0`–`W5`) w układzie współporuszającym się** (`1083`) | Seria kontrolna `W0`–`W5`, sztywna translacja rdzenia, kolizja z sondą | FDM CPU/GPU, FEM CPU/GPU | Offline / Batch | `test_texture_backaction.py` (brak pozornego *breathing* przy sztywnym ruchu, pasma boczne) | `CONTRACT_VERIFIED` / `SOURCE_TESTED` | Pełna seria 6 symulacji `examples/magnetic_textures/waveguide_controls.py` na GPU: `NOT VERIFIED` |
| **16, 17 · Klasyfikacja modów $(n_r, m, n_z)$, dublet żyroskopowy i dychroizm $\mathcal{D}_{\mathrm{CD}}$** (`1080`) | Mody Bessela FDM i `FMMT v2`+`FMVP v5` FEM, para wymuszeń $(h_x, h_y)$ | FDM CPU/GPU, FEM CPU/GPU | Offline / Analyze Studio | `test_topological_modes.py`, `test_texture_driven.py` ($\Pi_m > 0.99$, maska biegunów $\theta_0 \in \{0,\pi\}$, pojedynczy napęd: `FAIL_CLOSED_REFUSED`) | `CONTRACT_VERIFIED` / `SOURCE_TESTED` | Pełny bieg `Full2x2` + para `FrequencyResponse` cuDSS w Docker GPU: `NOT VERIFIED` |
| **18 · Spektroskopia nieliniowa: Hilbert, Driven-FRC, Floquet i bikoherencja 3MS** (`1080`) | Sygnały ring-down, gałęzie `0843`, mnożniki `0844`/`0853`, trójki 3MS | FDM CPU/GPU, FEM CPU/GPU | Offline / Analyze Studio | `test_nonlinear_spectroscopy.py` ($b^2 > 0.90$ dla trójki, $b^2 < 0.15$ szum, strażnik wspólnego napędu RF) | `CONTRACT_VERIFIED` / `SOURCE_TESTED` | Kwalifikacja rozpadu 3MS galerii szeptów na długiej trajektorii dysku vorteksowego: `NOT VERIFIED` |
| **19 · Generator prezentacji ECMA-376 OOXML `.pptx` i serie porównawcze** (`1080`, `35`) | Manifest `TextureResultV1`, obrazy `data_render` i opcjonalne `ui_capture` | Niezależny od platformy (stdlib OOXML) | CLI / API v2 / Analyze Studio | `test_texture_report_pptx.py`, testy routera `crates/fullmag-api` (`/v2/analysis/reports/pptx`) | `CONTRACT_VERIFIED` / `SOURCE_TESTED` (ZIP/XML/rels/notes/PNG/SHA-256 bez `lxml` i bez Windows COM) | Wizualny odbiór wyrenderowanego decku z pełnego biegu produkcyjnego: `NOT VERIFIED` |
| **07, 08 · Nakładki Live 2D/3D oraz moduł core `analysis.magnetic-textures` (`order: 58`)** (`32`, `35`) | Subskrypcje `/subscriptions` + WebSocket `/events/ws` + `SpatialModeViewerPane` | Control Room UI + API v2 | Live + Analyze Studio | `check-api-hygiene.mjs`, `check-architecture-hygiene.mjs`, `textureResources.test.ts`, `topologicalModes.test.ts`, `TextureTracksLayer.test.ts` | `CONTRACT_VERIFIED` / `SOURCE_TESTED` (8 modułów core, zero `poll`, zero `.../previews`, zero `SavedResultsPlaybackViewport`) | Live Headless Chromium (`just docker-dev-browser-qa`, `<= 1` WebGL, Mocha/Latte, 3 rozdzielczości): `NOT VERIFIED` |

---

## 3. Scenariusze referencyjne i wymagany protokół dowodowy (Receipt)

Przed promocją któregokolwiek wiersza z `NOT VERIFIED` do `RUNTIME_VERIFIED` lub `BROWSER_VERIFIED` należy wykonać w zarządzanej grupie Docker Compose (`fullmag-worktree-<worktree_id>`) poniższe scenariusze referencyjne i dołączyć protokół zawierający:

1. **Tożsamość źródeł i środowiska:** pełny 40-znakowy commit SHA, stan `git status --short` (czyste drzewo), digest obrazu kontenera `backend`, model procesora, pełny `GPU-<uuid>` oraz wersję sterownika NVIDIA.
2. **Tożsamość wejścia i konfiguracji:** ścieżkę skryptu (`examples/magnetic_textures/{two_cores,vortex_array,skyrmion_lattice,pbc_crossing,waveguide_controls,fem_tube}.py`, `examples/skyrmion_fege.py`, `examples/vortex_mtj_inl_vpw34_workflow.py` z `execution="iec_v1"`, `examples/fdm_gpu_solved_current_skyrmion_racetrack.py` lub `examples/fem_antidot_waveguide_time_domain_finite_k.py`), parametry siatki/kroku, sumę SHA-256 wejściowego archiwum `.zarr` oraz jawny blok `execution.requested` vs `execution.resolved` zarówno dla solvera, jak i dla postprocesora (`analysis_device`).
3. **Metryki ilościowe i wydajnościowe:** błąd względem rozwiązania analitycznego lub zbieżności siatki, zgodność pomiaru `Live` vs `Offline Replay` na tych samych zaakceptowanych próbkach (tolerancja FP64 na tej samej platformie: $\lvert\Delta Q\rvert \le 10^{-10}$, $\lVert\Delta\mathbf{R}\rVert \le 10^{-6} h$), narzut czasu ściennego monitora, latencję p50/p95, objętość transferu D2H oraz licznik utraconych lub przerwanych segmentów.
4. **Dowody przeglądarkowe i archiwalne:** zrzuty w motywach Catppuccin Mocha i Latte (`1440×900`, `1280×800`, `900×800`), odczyt `gl.isContextLost() === false`, potwierdzenie jednego aktywnego kontekstu WebGL, poprawne odtworzenie archiwum na odłączonej sesji oraz zweryfikowany plik `.pptx` ze zgodnymi sumami SHA-256 osadzonych obrazów.
