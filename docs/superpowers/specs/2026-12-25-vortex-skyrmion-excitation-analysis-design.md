# Projekt architektury analizy tekstur magnetycznych (`Magnetic Textures`: rdzenie, sieci, falowody, spektroskopia modów i eksport PPTX)

- **Status:** Uzgodniona architektura referencyjna (zintegrowany zakres Live + Analyze Studio + Python DSL + API v2 + OOXML PPTX)
- **Data:** 2026-12-25
- **Właściciel zadania:** `antigravity`
- **Gałąź / Worktree:** `antigravity/vortex-skyrmion-analysis-20261225` (`/home/kkingstoun/git/fullmag/worktrees/vortex-skyrmion-analysis-20261225`)
- **Bazowy commit:** `d86d2f99127aa41e1b15c2b4da4125e72f31288c`
- **Plan wykonawczy:** [2026-12-25-magnetic-textures-plan.md](../plans/2026-12-25-magnetic-textures-plan.md)
- **Noty fizyczne:** [1080 — Spektroskopia wzbudzeń tekstur topologicznych](../../physics/1080-topological-spin-texture-excitation-spectroscopy.md), [1081 — Detekcja i śledzenie tekstur](../../physics/1081-magnetic-texture-detection-and-tracking.md), [1082 — Sieci tekstur i dynamika kolektywna](../../physics/1082-magnetic-texture-lattices.md), [1083 — Transport falowodowy i rozpraszanie fal spinowych](../../physics/1083-waveguide-texture-transport-and-scattering.md)
- **Specyfikacje UI/API/Runtime:** [35 — Magnetic Textures i eksport PPTX](../../specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md), [32 — Moduły analizy wyników (Hybryda A+B)](../../specs/frontend-v2/32-results-analysis-feature-modules.md), [capability-matrix-v0.md](../../specs/capability-matrix-v0.md), [Macierz walidacji](../../validation/magnetic-textures/README.md)

---

## 1. Intencja i uzasadnienie naukowe

Fullmag posiada natywne solvery liniowe (`add_eigenmodes` `Full2x2`), wymuszone (`add_frequency_response`), nieliniowe (`add_nonlinear_frequency_response` HBM-S2, `add_floquet_stability`) oraz czasowe FDM/FEM z podstawowymi obserwablami pojedynczego rdzenia (`VortexCoreState`, `E_core` w `1040`, `track_skyrmion`, ładunek topologiczny Berga–Lüschera w `0940`) i architekturą pluginową `Analyze Studio` (`32`).

Uzgodniona architektura **Magnetic Textures** spina śledzenie na żywo podczas symulacji z pełną analizą po obliczeniach w jednym kanonicznym silniku pomiarowym (`fullmag.analysis`), jednym planowanym wyjściu próbkowania `OutputIR::TextureMonitor`, jednym zestawie zasobów OpenAPI v2 oraz jednym ósmym module core `analysis.magnetic-textures` (`label: "Magnetic Textures"`, `core: true`, `order: 58`) w `Analyze Studio`.

Zakres obejmuje:

1. **Detekcję, morfologię, przekroje FDM/FEM P1, śledzenie wielordzeniowe, PBC i zdarzenia (`1081`)** — odróżnienie `object_id`, `detection_id` i `track_id`, szycie szwów periodycznych przed wyznaczeniem środka, łączenie profili grubościowych tub 3D oraz dziennik zdarzeń (`V–AV`, przełączenia polaryzacji, ucieczka przez brzeg).
2. **Sieci skyrmionów, macierze vorteksów i wzbudzenia kolektywne (`1082`)** — grafy Voronoia/Delaunaya z PBC, parametry porządku $\psi_6, \psi_4$, defekty 5–7 i obwody Burgersa, $g(r)$, $S_R(\mathbf{k})$, usuwanie dryfu/odkształcenia afinicznego oraz widma kolektywne i MSD.
3. **Transport w falowodach prostych i zakrzywionych oraz dwukierunkowe oddziaływanie z falami spinowymi (`1083`)** — współrzędne krzywoliniowe $(s, u)$, kwalifikowany kąt Halla GLS `skyrmion_hall_angle.v1`, rozpraszanie wielopłaszczyznowe $T_{ba}(\omega), R_{ba}(\omega)$ oparte na strumieniu energii oraz protokół sprzężenia zwrotnego `W0`–`W5` w układzie współporuszającym się.
4. **Spektroskopię modów lokalnych, odpowiedź wymuszoną i nieliniowość (`1080`)** — projekcja na harmoniczne cylindryczne $(n_r, m, n_z)$ na ciągłej sferyczno-stereograficznej lokalnej bazie stycznej z maskowaniem osobliwości biegunowych $\theta_0 \in \{0, \pi\}$, rozszczepienie dubletów żyroskopowych, dychroizm kołowy $\mathcal{D}_{\mathrm{CD}}$, odwrotne dopasowanie masywnego równania Thielego z kontrolą identyfikowalności skali siły oraz bikoherencja trójmagnonowa 3MS $b^2(f_1, f_2)$ z ochroną przed fałszywym potwierdzeniem od wspólnego wymuszenia RF.
5. **Wieloplatformowy eksport prezentacji `.pptx` w czystej bibliotece standardowej (ECMA-376 OOXML)** — deterministyczna generacja prezentacji 16:9 przez `zipfile` + `xml.etree.ElementTree` + `matplotlib` + `Pillow` bez wymagania `lxml` ani Windows COM (`PowerPoint.Application`).

---

## 2. Cele, nie-cele i anty-cele

### 2.1. Cele

- **Jeden silnik pomiarowy Live + Offline:** identyczna operacja `step` i struktury `TextureFrameV1` $\to$ `TextureDetectionV1` $\to$ `TextureTrackSampleV1` $\to$ `TextureEventV1` $\to$ `TextureResultV1` dla zaakceptowanych kroków runnera oraz dla zapisanych plików `.zarr` v2/v3, `.zarr.zip`, `.h5` i archiwów `fullmag.skyrmion.v1`.
- **Jednolita semantyka SI dla 4 torów (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`):** osobna ewidencja urządzenia solvera oraz urządzenia analizy (`analysis_device: "cpu" | "gpu" | "auto"`), z zachowaniem `requested = "auto"` vs `resolved = "cpu"` i odmową fail-closed dla wymuszonego nieobsługiwanego `analysis_device = "gpu"`.
- **Deterministyczna klasyfikacja bez czarnej skrzynki:** jawna czystość azymutalna $\Pi_m \in [0, 1]$, status `hybrid_unclassified` z top-3 harmonicznymi dla $\Pi_m < \Pi_{\min}$, ścisła kontrola identyfikowalności równania Thielego oraz ochrona estymatora 3MS przed pozorną koherencją wspólnego napędu.
- **Spójny interfejs Control Room:** nakładki Live w `3D View` (`TextureTracksLayer`) i `2D View` (`FieldMapModule` `fieldOverlayContent`) oraz ósmy moduł core `analysis.magnetic-textures` w `Analyze Studio` delegujący wszystkie przekroje, klatki i nakładki 2D/3D offline wyłącznie do `SpatialModeViewerPane` (`StandalonePlanarFieldViewer` + `StandaloneFieldViewport3D`).

### 2.2. Nie-cele

- Zmiana równań LLG, operatorów wymiany/demagnetyzacji lub kroków czasowych solvera przez samo włączenie analizy lub podglądu.
- Zastępowanie modułów `analysis.eigensolve`, `analysis.resonance`, `analysis.dispersion` czy `analysis.postprocess` — `analysis.magnetic-textures` integruje analizę zorientowaną na tekstury topologiczne i współdzieli `AnalysisContextStore` oraz `DerivedDatasetRegistry`.

### 2.3. Anty-cele (rozwiązania zabronione)

- **Użycie wycofanego `SavedResultsPlaybackViewport`:** ponowne podłączanie `SavedResultsPlaybackViewport` w `Viewport3DModule` lub w `Analyze Studio` jest zabronione (`WorkspaceSideRail.zones.test.ts`); cała inspekcja 2D/3D offline musi korzystać ze `SpatialModeViewerPane`.
- **Trasy `.../previews` lub pętle odpytywania (`poll`) w kliencie:** zasób subskrypcji live musi nosić nazwę `/v2/sessions/current/analysis/textures/subscriptions`, a odświeżanie stanu opiera się na WebSocket `GET /v2/sessions/current/events/ws` + odtworzeniu migawki HTTP po reconnectcie (`check-api-hygiene.mjs`).
- **Drugi kontekst WebGL lub importy krzyżowe między wtyczkami `modules/analysis-*`.**
- **Wymaganie `lxml` lub Windows COM do generacji `.pptx` albo zacieranie różnicy między `ui_capture` a `data_render`.**

---

## 3. Uzgodnione rozstrzygnięcia architektoniczne

Wszystkie otwarte pytania projektowe z etapu wstępnego zostały rozstrzygnięte i zharmonizowane między planem, specyfikacjami `32` i `35` oraz matrycą możliwości:

1. **Jeden moduł core `analysis.magnetic-textures`:** etykieta `"Magnetic Textures"`, `core: true`, `order: 58`, ósmy moduł core w `ANALYZE_MODULE_REGISTRY` (po `analysis.time-tables` na pozycji `55` i przed `analysis.postprocess` na pozycji `60`), łączący pięć kart kontekstowych `Core`, `Lattice`, `Waveguide`, `Modes` i `Report`.
2. **Planowane próbkowanie `OutputIR::TextureMonitor` z synchronizacją CST:** Python `study.monitors.add_textures(...)` obniża się do `OutputIR::TextureMonitor(TextureMonitorIR)` w `crates/fullmag-ir`, walidowanego w `crates/fullmag-plan`, z chirurgiczną synchronizacją round-trip w `crates/fullmag-script-cst` oraz obserwatorem zaakceptowanych kroków w `crates/fullmag-runner` odseparowanym od `LiveFieldCadence`.
3. **API v2 i komunikacja czasu rzeczywistego:** subskrypcje strumienia sesji pod `/v2/sessions/current/analysis/textures/subscriptions`, zadania wsadowe i spektroskopowe pod `/v2/analysis/textures/jobs` (`202 Accepted`), binarne bloki wyników pod `/v2/analysis/textures/results/{result_id}/blocks/{block_id}`, raporty pod `/v2/analysis/reports/pptx`, oraz inwalidacja zdarzeniami przez `GET /v2/sessions/current/events/ws`.
4. **Generator ECMA-376 OOXML `.pptx` oparty na stdlib:** `packages/fullmag-py/src/fullmag/analysis/pptx_report.py` buduje i weryfikuje strukturę ZIP/XML/rels/notes/PNG/SHA-256 przy użyciu `zipfile` + `xml.etree.ElementTree` + `matplotlib` + `Pillow` (domyślny motyw `publication_light`, przełączalny na `presentation_dark`), bez zależności od `lxml` lub COM, z zachowaniem deklaracji grup opcjonalnych `textures` i `reports` w `pyproject.toml`.

---

## 4. Architektura warstwowa rozwiązania

```mermaid
flowchart TD
  subgraph Inputs["Źródła fizyczne i artefakty"]
    LIVE["Zaakceptowane kroki runnera (OutputIR::TextureMonitor)"]
    ZARR["Archiwa czasowe (.zarr / .h5 / fullmag.skyrmion.v1)"]
    SPEC["Mody własne Full2x2 (FMVP v5 + FMMT v2), Driven-FRC (0843), Floquet (0844/0853)"]
  end

  subgraph Engine["Warstwa kanoniczna Python + Rust"]
    IR["fullmag-ir + fullmag-plan + fullmag-script-cst (TextureMonitorIR)"]
    RUN["fullmag-runner::texture_monitor (preview | tracks | replayable)"]
    PY_CORE["fullmag.analysis.textures (models, topology, detectors, tracking, support, depth, periodic, events)"]
    PY_LAT["fullmag.analysis.textures (lattice, collective, transport, probes, scattering, backaction)"]
    PY_MOD["fullmag.analysis (topological_modes, textures_driven, thiele, nonlinear_spectroscopy)"]
    PY_PPTX["fullmag.analysis.pptx_report (pure-stdlib ECMA-376 OOXML)"]
    API["fullmag-api (/v2/sessions/current/analysis/textures/subscriptions, /events/ws, /v2/analysis/textures/jobs, /reports/pptx)"]
  end

  subgraph CR["Control Room (Live + Analyze Studio)"]
    LIVE_UI["Live Overlays: TextureTracksLayer (3D) + FieldMapModule (2D)"]
    DOM["shared/domain/analysis/{topologicalModes,textureOverlay}.ts + kernel/resources/textureResources.ts"]
    PLUG["modules/analysis-magnetic-textures (core: true, order: 58 — Core | Lattice | Waveguide | Modes | Report)"]
    PANE["SpatialModeViewerPane (StandalonePlanarFieldViewer + StandaloneFieldViewport3D)"]
  end

  IR --> RUN
  LIVE --> RUN --> PY_CORE
  ZARR --> PY_CORE
  PY_CORE --> PY_LAT
  SPEC --> PY_MOD
  PY_CORE --> PY_MOD
  PY_CORE --> API
  PY_LAT --> API
  PY_MOD --> API
  PY_PPTX --> API
  API --> DOM
  DOM --> LIVE_UI
  DOM --> PLUG
  PLUG --> PANE
  PLUG -->|"POST /v2/analysis/reports/pptx"| API
```

---

## 5. Granice odpowiedzialności pakietów

- **`packages/fullmag-py/src/fullmag/model/texture_monitor.py` + `outputs_monitors.py`:** autoryzacja `study.monitors.add_textures(...)` i bezstratny eksport skryptu Pythona.
- **`packages/fullmag-py/src/fullmag/analysis/textures/`:** wspólny model `TextureSourceV1`–`TextureResultV1`, czytniki Zarr/HDF5/`fullmag.skyrmion.v1`, topologia Berga–Lüschera, detekcja i morfologia, segmentacja watershed + śledzenie 1-do-1, cięcie `Tet4` P1 i łączenie tub 3D, szycie PBC i dziennik zdarzeń, sieci Voronoia/Delaunaya i widma kolektywne, falowody krzywoliniowe $(s, u)$, wielopłaszczyznowe rozpraszanie fal spinowych $T_{ba}/R_{ba}$, sprzężenie zwrotne `W0`–`W5` oraz trwały worker strumieniowy `run_texture_worker_stdio`.
- **`packages/fullmag-py/src/fullmag/analysis/{topological_modes,textures_driven,thiele,nonlinear_spectroscopy,pptx_report}.py`:** klasyfikator harmonicznych cylindrycznych $(n_r, m, n_z)$ na ciągłej bazie sferyczno-stereograficznej, dychroizm kołowy i śledzenie gałęzi, odwrotny model Thielego, transformata Hilberta / krzywa Slavina–Tiberkevicha / bikoherencja 3MS / przekroczenia Floqueta oraz eksporter ECMA-376 `.pptx`.
- **`crates/{fullmag-ir,fullmag-plan,fullmag-script-cst,fullmag-runner,fullmag-api}`:** kontrakt `OutputIR::TextureMonitor`, planowanie i odmowa wymuszonego GPU dla analizy v1, strumieniowanie zaakceptowanych kroków, nadzór procesów roboczych Pythona, kanonizacja ścieżek i trasy OpenAPI v2.
- **`apps/control-room/src/modules/analysis-magnetic-textures/` + nakładki Live:** ósmy moduł core w `Analyze Studio`, synchronizacja przez `GET /v2/sessions/current/events/ws` bez pętli `poll`, podgląd 2D/3D offline wyłącznie w `SpatialModeViewerPane` oraz zgodność z systemem tokenów `--fm-*` i wytycznymi Modern Web Guidance.
