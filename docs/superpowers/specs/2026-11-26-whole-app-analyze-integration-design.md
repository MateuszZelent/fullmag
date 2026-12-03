# Architektura integracji Analyze Studio z całym Control Room (Hybryda A+B)

- **Status:** Zatwierdzony przez użytkownika (w realizacji wg planu `docs/superpowers/plans/2026-11-26-whole-app-analyze-integration.md`; zintegrowane decyzje **1B** i **2B** oraz poprawki po niezależnym przeglądzie wykonalności)
- **Data:** 2026-11-26
- **Kierunek projektowy:** **Hybryda A+B** — żywe łącza w stylu COMSOL w `Model Builder` / `Stage Inspectors` / `Ribbon` (część B) + modularne, wtyczkowe **`Analyze Studio`** w kolorze domenowym Mauve z kontekstowymi listwami bocznymi (część A), z **rygorystyczną modułowością jako zasadą inżynierską nr 1**.
- **Dokumenty powiązane i wiążące:** `.agents/instructions/frontend.md` (§1–§14), `docs/specs/frontend-v2/{01,04,05,10,11,12,13,16,32}`, `docs/superpowers/specs/2026-11-15-viewport-comsol-ui-design.md`, ADR 0011, ADR 0013, ADR 0016, ADR 0022, ADR 0029. **Zastępuje (supersedes):** ADR 0054 (`kernel/analysis-modules/`).

---

## 1. Cel, intencja i zasady nadrzędne

Celem przebudowy jest organiczne wpięcie przeglądania wyników, analizy magnonicznej i postprocessingu czasowego `.zarr` / `.h5` w główny kręgosłup Control Room (`Model Builder → Study / Stages → Execution → Results → Viewports → Inspector`) przy jednoczesnym zachowaniu 100% czystości powierzchni symulacji na żywo oraz umożliwieniu **uruchamiania Fullmag z pustą sesją bezpośrednio w trybie `Analyze`**, otwierania dowolnego konkretnego folderu symulacji (FDM lub FEM, zapisany bieg, bieg projektu lub samodzielny folder) ORAZ całego katalogu symulacji (sweepu/batcha) z pełnym postprocessingiem.

### 1.1 Docelowa codzienna pętla badawcza (Daily Loop)

1. **Budowa i uruchomienie (`Live Spine`):** Badacz konstruuje model w `Model Builder`, definiuje etapy w `Study` (`relax`, `run`, `hysteresis`, `eigenmodes`, `frequency_response`, `fft_response`, `antenna_field_solve`, `autosave`) i obserwuje żywą symulację w 100% niezależnych zakładkach Live: **`3D View`** (Blue), **`2D View`** (Teal) i **`Live Charts`** (Green).
2. **Żywy skok do analizy (w trakcie lub po biegu):** Bezpośrednio przy etapie w `Model Builder` (badge `StageResultLink`), w lekkiej gałęzi skrótowej `Results` u dołu drzewa `Session Model`, w `StageLiveTelemetryPanel` lub w inspektorze etapu badacz klika jedno łącze (`"Open in Analyze → <Module>"`) — działające także **w trakcie biegu**, gdy opublikowano już częściowe klatki, piki lub mody — i ląduje w odpowiednim module **`Analyze Studio`** (Mauve) z automatycznie powiązanym źródłem i bez utraty kontekstu żywego modelu.
3. **Praca bezsesyjna (`empty-session`), analiza folderów symulacji i plików `.zarr` / `.h5` (Decyzja 1B):** Badacz może uruchomić Control Room **bez aktywnej sesji symulacyjnej bezpośrednio w trybie `Analyze`**, przeglądać katalogi serwera/hosta (przeglądarkowy picker `GET /v2/workspace/browse`, wklejenie ścieżki bezwzględnej, ostatnie foldery z `workspace.db` lub natywny dialog Tauri), otworzyć dowolny konkretny katalog symulacji **FEM lub FDM** (z pełnym wczytaniem binarnych pól `FMVP v5`, siatek powierzchniowych `FMMT v2` i szczegółów histerezy) albo **cały folder symulacji / sweepu parametrycznego** lub pojedynczy plik `.zarr` (v2/v3, `.zarr.zip`) / `.h5` (HDF5), uruchomić przepisy postprocessingu (FFT, $S(k, f)$, 3D $S(k_z, k_y, f)$, STFT, śledzenie rdzenia/$Q(t)$, agregacja folderowa $P(\text{param}, f)$), zapisać przepisy/przypięcia przez `AnalysisPersistenceAdapter` i przekazać wyniki pochodne do modułów `Dispersion`, `FMR`, `Eigensolve`, `Analyze 2D`/`Analyze 3D` i `Compare`.
4. **Automatyczne warstwy analityczne z parametrów materiału (Decyzja 2B):** Jeszcze przed policzeniem pełnej siatki 2D $(k_z, k_y)$ lub widma (przed biegiem, w trakcie biegu albo na biegu 1D), jeśli znane są parametry materiałowo-geometryczne ($M_s, A_{\text{ex}}, D, d, H_0, \theta_H, \alpha, \gamma$), `Dispersion` i `FMR` automatycznie rysują analityczne powierzchnie/krzywe (Kalinikos–Slavin + DMI, Kittel, Gilbert) — **zawsze jawnie oznaczone plakietką `ANALYTIC MODEL`** i rzutują na nie dostępne punkty symulacji 1D.

### 1.2 Zasady nadrzędne

- **Zasada nr 1 — Ścisła modułowość (Plugin-First):** Każdy obszar analizy (`Runs & Sweeps`, `Dispersion`, `FMR`, `Eigensolve`, `Hysteresis`, `Postprocess` oraz przyszłe wtyczki ze slotu `+`) jest samodzielnym, leniwie ładowanym modułem-wtyczką implementującym jeden kontrakt `AnalyzeModulePlugin` w nowym `kernel/analysis/` (zastępującym ADR 0054). Poszczególne moduły można stroić, podmieniać i dodawać bez modyfikowania hosta `AnalyzeStudioHost`, listew bocznych `WorkspaceSideRail` ani `InspectorModule`.
- **Zasada nr 2 — Twardy rozdział Live vs Analyze i jeden system splitu na strefę:** `3D View` (`viewport-3d`), `2D View` (`field-map`) i `Live Charts` (`live-charts`) pozostają w 100% czysto Live — nigdy nie są przejmowane przez postprocessing, zapisane biegi ani pliki `.zarr`/`.h5`. `ViewportTabHost` obsługuje wyłącznie podziały między zakładkami Live, natomiast `AnalyzeStudioHost` posiada własny, wyłączny podział Master–Detail (`[Solo | + 2D | + 3D | A vs B]`) z własnymi widokami `Analyze 2D` / `Analyze 3D` na Canvas2D.
- **Zasada nr 3 — Jeden kanoniczny kontekst źródeł i łańcuch danych pochodnych:** Zamiast 11 nieskoordynowanych magazynów stanu istnieje jeden `AnalysisContextStore` z wymiennymi adapterami źródeł (`AnalysisSourceAdapter`), bezsesyjnym `AnalysisPersistenceAdapter` oraz `DerivedDatasetRegistry` łączącym wynik postprocessingu z każdym kolejnym modułem analizy.
- **Zasada nr 4 — Uczciwość naukowa i ukrycie topologii składowania:** Użytkownik nawiguje po bytach fizycznych (*Bieg / Sweep / Folder → Moduł fizyczny → Mod / Klatka z jednostkami SI*), nigdy po warstwach magazynowych (`SolutionSet → rev → Member → Artifact → Projection → Sample → Item`; trafiają do zwijanej sekcji `Provenance`). Dane analityczne, przybliżenia klienckie i braki danych noszą zawsze jawne oznaczenia (`ANALYTIC MODEL`, `APPROXIMATE (Client)`, `unsupported`) i nigdy nie udają wyniku solvera.

---

## 2. Cele, Non-Goals i Anti-Goals

### 2.1 Cele (Goals)

- Skrócenie ścieżki *zakończony lub trwający etap → wykres + podgląd przestrzenny modu 2D/3D* z dzisiejszych 10–15 kliknięć i ślepych zaułków do **1–2 kliknięć** bez niszczenia układu split.
- Pełna równoważność trybu bezsesyjnego (**Decyzja 1B**): uruchamianie Control Room z pustą sesją w `Analyze`, przeglądanie i otwieranie dowolnego folderu symulacji (FDM/FEM) lub folderu sweepu, odczyt binarnych pól `FMVP v5` / siatek `FMMT v2` i pełnej histerezy bez aktywnej sesji, oraz zapisywanie przepisów/przypięć.
- Zastąpienie 11 rozbitych właścicieli stanu wyników i wycofanego ADR 0054 (`kernel/analysis-modules/`) jednym `AnalysisContextStore`, `AnalysisPersistenceAdapter` i `DerivedDatasetRegistry`.
- Organizacja całej analizy w **6 niezależnych modułów-wtyczek** (`analysis-runs`, `analysis-dispersion`, `analysis-resonance`, `analysis-eigensolve`, `analysis-hysteresis`, `analysis-postprocess`) + rozszerzalny slot `+`.
- Automatyczne, jawnie oznaczane warstwy **`ANALYTIC MODEL`** z parametrów materiałowych (**Decyzja 2B**) w `analysis-dispersion` i `analysis-resonance`.
- Pełna obsługa **pojedynczych trajektorii `.zarr`/`.h5` ORAZ całych folderów symulacji (batch recipes)** generujących zarówno zagregowane mapy 2D $P(\text{param}, f)$, jak i wielobiegowe nakładki krzywych, z dwukierunkowym szczotkowaniem ROI (`roi_box`).
- Unifikacja powłok `SavedResultsWorkspaceShell` i `ProjectWorkspaceShell` w jeden parametryzowany `WorkspaceShell` obsługujący `live-session`, `empty-session`, `project-readonly` i `standalone-folder`.
- Zachowanie 100% istniejących niezmienników (`liveChartsOwnershipArchitecture.test.ts`, `inspectorDesignSystemContract.test.ts`, budżet 1 kontekstu WebGL, `frontend.md` §1–§14) i pełna zgodność z Modern Web Guidance.

### 2.2 Non-Goals

- Brak zmian w `ProblemIR`, algorytmach fizycznych solverów FDM/FEM, doborze CPU/GPU ani kontrakcie live `GET /v2/sessions/current/status`.
- Brak w tym etapie rozszerzeń macierzowych solvera FEM (`KSamplingIR::Grid2D` w eigensolverze FEM, dokładne tłumione zagadnienie własne $\Gamma_\nu$, serwerowy rozkład sztywności per-oddziaływanie) oraz współdzielonego kontekstu R3F `<View>` (scissor-test) — pozostają osobnym etapem rozszerzeń solverowo-renderujących, dla którego ta architektura przygotowuje stabilne kontrakty wtyczek.
- Brak rozdzielania Control Room na dwie osobne aplikacje webowe ani tworzenia osobnych drzew UI dla FDM i FEM (`frontend.md` §2).
- Brak ekstrakcji nowych paneli `2D Layers` / `2D View` z `FieldMapModule`/`PlanarToolbar` (istniejący `PlanarToolbar` z Fazy 1 pozostaje nienaruszony).
- Brak ręcznej edycji wygenerowanych plików klienta OpenAPI oraz brak importowania lub modyfikowania `apps/legacy_web`.

### 2.3 Anti-Goals (Jawne zakazy architektoniczne)

1. **Zakaz mieszania powierzchni Live z postprocessingiem i podwójnego splitu:** Żadna akcja analizy ani odtwarzania zapisanego biegu nie może porywać `viewport-3d` (całkowite wycofanie `SavedResultsPlaybackViewport` i nakładek postprocessingu na `3D View`), nadpisywać `2D View` ani dopinać kontrolek `Follow/Pause` lub ogona żywej tabeli do `Analyze`. `ViewportTabHost` nie zawiera par `Analyze + 3D` ani `Analyze + 2D` — jedynym właścicielem podziału Master–Detail w `Analyze` jest `AnalyzeStudioHost`.
2. **Zakaz dalszego rozrostu monolitu `modules/analysis-plots`:** Zabronione jest dopisywanie nowych gałęzi `switch/case` dla domen fizycznych w `AnalysisPlotsView.tsx` oraz utrzymywanie konfliktu dual-stack (`AnalysisResultProjectionSurface` renderowany jednocześnie nad starym panelem legacy).
3. **Zakaz czyszczenia drzewa wyników przy przełączeniu na zapisany bieg:** Zabrania się utrzymywania bramki `resultContextIsCurrent` (`ExplorerModule.tsx:807-828`) kasującej zasoby analityczne dla zapisanych biegów oraz bezwarunkowych węzłów błędów `contract gap` (`resultsExplorerNodes.ts:1346-1354,1402-1407`).
4. **Zakaz utraty draftów, scrolla i fokusu `Selection` Inspectora:** Przełączanie zakładek głównych (`3D View ↔ Analyze`) lub kontekstów prawej listwy nie może odmontowywać `SelectionInspectorOutlet` ani gubić niezatwierdzonych edycji obiektu (`forceMount` + `hidden` + `inert` jak w `2026-11-15-viewport-comsol-ui-design.md`).
5. **Zakaz naruszania budżetu 1 kontekstu WebGL:** W całym obszarze roboczym istnieje co najwyżej **jeden** aktywny kontekst WebGL (`isWebGlViewportModule` wyłącznie dla `viewport-3d`; `countActiveWebGlViewports <= 1`). Zabronione jest tworzenie drugiego `<Canvas>` WebGL dla `Dispersion 3D`, `Analyze 3D` lub `Mode A vs B`.
6. **Zakaz ślepych powłok `SavedResultsWorkspaceShell` i `ProjectWorkspaceShell`:** Zabrania się pozostawiania ekranu *"Field preview is not available yet"* (`WorkspaceDockLayout.tsx:76-82`) oraz okrojonego trybu playbacku `m_x/m_y/m_z`-only bez pełnego `Analyze Studio`.
7. **Zakaz ukrywania modelu analitycznego jako wyniku solvera i naruszeń wizualnych:** Zero nieoznaczonych krzywych analitycznych lub zmyślonych słupków sztywności (zawsze jawny badge `ANALYTIC MODEL`, `APPROXIMATE (Client)` lub stan `unsupported`), zero neonowego `shadowBlur`/`shadowColor`, zero ciężkich zewnętrznych `box-shadow` na kartach wykresów, zero surowych hex/rgb poza `theme.css`, zero selektorów `[data-state="active"]`, zero `"unknown"` w UI i zero `Math.min/max(...arr)` na dużych tablicach.

---

## 3. Rozważone podejścia i uzasadnienie wyboru Hybrydy A+B

| Kryterium | Podejście A: Contextual Rails Shell | Podejście B: Czyste pojedyncze drzewo COMSOL | Podejście C: Dwa osobne tryby aplikacji (`Live` vs `Postprocess`) | **Wybrany: Hybryda A+B (COMSOL Living Links + Modularne Mauve Analyze Studio)** |
|---|---|---|---|---|
| **Ciągłość ze spine'em `Model → Study → Stage`** | Słaba (wymaga ręcznego przejścia do `Analyze` i odszukania biegu) | Bardzo wysoka (wszystko pod jednym drzewem) | Niska (twardy przełącznik trybu odcina `Model Builder`) | **Bardzo wysoka:** `StageResultLink` przy etapach + lekka gałąź `Results` w `Model Builder` + CTA w inspektorach etapów dają 1-klikowy skok do właściwego modułu `Analyze` |
| **Praca bezsesyjna (`empty-session`), foldery i `.zarr`/`.h5`** | Bardzo wysoka | Słaba (brak `Session Model` w trybie bezsesyjnym) | Wysoka | **Bardzo wysoka:** `Analyze Studio` startuje czysto z pustą sesją i obsługuje pojedyncze foldery FEM/FDM, całe katalogi sweepów i pliki `.zarr`/`.h5` |
| **Czystość rozdziału Live vs Analyze i przestrzeń pionowa** | Wysoka (1 wiersz górny, osobne `Analyze 2D/3D`, zero poziomego sub-paska) | Niska (konflikt pomiędzy żywym 3D a podglądem wyników) | Wysoka, ale łamie zasadę jednego workspace (`frontend.md` §2) | **Maksymalna:** `3D/2D/Live Charts` są w 100% Live; `Analyze` ma dedykowany kolor Mauve, 1 wiersz górny i własny Master–Detail split |
| **Modułowość i koszt dodania nowej dziedziny fizyki** | Bardzo wysoka (`ANALYZE_MODULE_REGISTRY`) | Średnia (rozrost centralnego buildera drzewa i routera Inspectora) | Średnia | **Maksymalna:** nowy moduł to jedna rejestracja `AnalyzeModulePlugin` (lewy panel + centrum + prawe narzędzia) bez edycji powłoki |

**Uzasadnienie wyboru:** **Hybryda A+B** usuwa jedyną wadę podejścia A (zerwany łącznik między definiowaniem/uruchamianiem etapu w `Model Builder` a jego wynikami) oraz jedyną wadę podejścia B (przeładowanie drzewa modelu wieloma biegami, katalogami `.zarr`/`.h5` i brak naturalnej pracy bezsesyjnej), zachowując jeden spójny workspace zgodny z `frontend.md` §2.

---

## 4. Architektura 5-warstwowa (100% modularna)

```mermaid
flowchart TB
    subgraph L2["Warstwa 2: Zywa nic COMSOL (czesc B)"]
        MB["Model Builder\nStudy Stages (StageResultLink)\n+ lekka galaz skrotow Results"]
        SI["Stage Inspectors + StageLiveTelemetryPanel\nCTA: Open in Analyze -> Module"]
        RB["Ribbon (Results + kontekst Analyze)\n6 przywroconych komend study.open-*"]
    end

    subgraph L1["Warstwa 1: Kernel Analysis Spine (kernel/analysis/, zastepuje ADR 0054)"]
        CMD["Atomowe polecenie\nanalyze.openForSource(...)"]
        CTX["AnalysisContextStore\nactiveSource | comparePins | focus | viewSurface | splitMode"]
        ADP["AnalysisSourceAdapterRegistry\nactive-study | saved-run | folder-batch | standalone-file"]
        PER["AnalysisPersistenceAdapter\nSceneDocument CRUD <-> .fullmag-analysis.json / workspace.db"]
        DDR["DerivedDatasetRegistry\nchaining + LRU cache: Zarr/H5 & Folder Batch -> Disp / FMR / Eigen / 2D-3D"]
        REG["ANALYZE_MODULE_REGISTRY\nmanifesty + leniwe load()"]
    end

    subgraph L3["Warstwa 3: Cienki Host + 6 Modulow-Wtyczek (czesc A)"]
        HOST["AnalyzeStudioHost (modules/analysis-plots)\nbezfizyczny host + wylaczny Master-Detail split [Solo | +2D | +3D | A vs B]\n+ SpatialModeViewerPane (Canvas2D FDM/Zarr + FEM FMMT/FMVP)"]
        M1["analysis-runs"]
        M2["analysis-dispersion"]
        M3["analysis-resonance"]
        M4["analysis-eigensolve"]
        M5["analysis-hysteresis"]
        M6["analysis-postprocess\n(single + Folder Batch + roi_box)"]
        MPLUS["+ przyszle wtyczki"]
    end

    subgraph L4["Warstwa 4: Ujednolicony Shell i Listwy Kontekstowe"]
        TOP["ViewportTabHost (1 wiersz)\nLive (wylacznie live split): 3D Blue | 2D Teal | Live Charts Green || Analyze Mauve"]
        LR["Lewa listwa (3 strefy)\nModel ---- Live (Resources|Live charts|Helper) / Mauve Modules ---- Jobs | Diag | Errors"]
        RR["Prawa listwa (2 strefy)\nSelection + tab:* (hidden/inert) ---- Live (3D View|Export) / Mauve RightToolPanels[]"]
        UNI["Ujednolicony WorkspaceShell\nlive-session | empty-session | project-readonly | standalone-folder"]
    end

    MB --> CMD
    SI --> CMD
    RB --> CMD
    CMD --> CTX
    CTX <--> ADP
    CTX <--> PER
    CTX <--> DDR
    REG --> HOST
    REG --> LR
    HOST --> M1 & M2 & M3 & M4 & M5 & M6 & MPLUS
    M6 -- "publikuje DerivedDataset" --> DDR
    DDR -- "zasila wykresy i mody" --> M2 & M3 & M4 & HOST
    CTX --> TOP & LR & RR & HOST
    UNI --> TOP & LR & RR
```

---

### 4.1 Warstwa 1 — Zunifikowany `AnalysisContextStore`, `AnalysisPersistenceAdapter` i `DerivedDatasetRegistry` (`apps/control-room/src/kernel/analysis/`)

#### Zastąpienie ADR 0054 (`kernel/analysis-modules/`) i konsolidacja 11 rozbitych właścicieli stanu

- **Zastąpienie ADR 0054 (Decyzja inżynierska B):** Nowy katalog `apps/control-room/src/kernel/analysis/` wraz z `ANALYZE_MODULE_REGISTRY` **wprost zastępuje (supersedes) ADR 0054 i `kernel/analysis-modules/`**. Dotychczasowy stub `modules/analysis-time-domain` zostaje zastąpiony przez `modules/analysis-postprocess`, a legacy `resultsExplorerNodes.ts` oraz osierocone `modules/results-navigator` zostają wycofane i wchłonięte przez `modules/analysis-runs` + lekką gałąź skrótów `Model Builder → Results`. Istniejące, zapisane w scenach rekordy `PostprocessingDefinition` (przypięte widoki, eksperymentalne referencje dyspersji) pozostają w 100% obsługiwane i migrowane w locie przez `AnalysisPersistenceAdapter`.
- **Konsolidacja 11 rozbitych właścicieli stanu:** Warstwa 1 zastępuje: (1) `explorerStore.resultContextRunId` (`resultContextIsCurrent`), (2) `analysisWorkspaceStore`, (3) `kernel.savedResultsPlayback` jako przełącznik UI porywający `Viewport3DModule`/`InspectorModule`, (4) jednokierunkowe karmienie `kernel.analysisFieldOverlay.resultRunId` z `ExplorerModule.tsx:905-908`, (5) `observationSourceWorkspaceStore`, (6) `kernel.visualization.savedFieldPresentation`/`artifactFieldSelection`, (7) martwą flagę `kernel.layout.resultsSource`, (8) lokalne `useState`/`useReducer` dla Project Runs i Batch Cases w `ProjectRunsSection`/`ProjectBatchesSection`/`BatchCaseResults`/`SavedResultsBrowser`, (9) blokadę aktywnej sesji w `useAnalysisFrequencyData.ts:180-182,321-323`, (10) dual-stack wyboru w `AnalysisPlotsView.tsx:178-199`, oraz (11) bezpośredni objazd w `StudyResultHistory.tsx:49-50`.
- **Co zachowuje dotychczasowego właściciela:** `kernel.selection` pozostaje globalnym wyborem encji modelu/wykresu, `fm:analysis-view-preferences:v2` zachowuje ograniczone preferencje wyświetlania i read-only ścieżkę migracji (`16-charts-analysis-module.md` §6), a `AnalysisFieldOverlayPhaseClock` pozostaje jedynym zegarem fazy animacji.

#### Kontrakty TypeScript (`kernel/analysis/analysisContextTypes.ts`)

```ts
import type { TrajectoryFormat, TrajectoryPipelineSpec } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export type AnalyzeModuleId =
  | "analysis.runs"
  | "analysis.dispersion"
  | "analysis.resonance"
  | "analysis.eigensolve"
  | "analysis.hysteresis"
  | "analysis.postprocess"
  | `analysis.${string}`;

export type AnalyzeViewSurface = "charts" | "analyze-2d" | "analyze-3d";
export type AnalyzeSplitMode = "solo" | "split-2d" | "split-3d" | "compare-ab";

export type AnalysisSource =
  | {
      readonly kind: "active-study";
      readonly id: string;                  // np. "active-study:<runId>"
      readonly sessionId: string;
      readonly runId: string;
      readonly stageId?: string;
      readonly status: "running" | "partial" | "completed" | "failed";
      readonly label: string;
      readonly discretization?: "fdm" | "fem";
    }
  | {
      /** Pojedynczy zapisany bieg projektu, wynik etapu lub samodzielny folder symulacji (FEM lub FDM). */
      readonly kind: "saved-run";
      readonly id: string;                  // np. "saved-run:<runId|hash(folderPath)>"
      readonly runId: string;
      readonly projectId?: string;
      readonly folderPath?: string;         // kanoniczna sciezka folderu symulacji (tryb bezsesyjny)
      readonly workspaceItemId?: string;    // dla workspace.open-results-folder
      readonly stageResultId?: string;      // dla "Preview last saved result" (openStudyResult)
      readonly label: string;
      readonly discretization?: "fdm" | "fem";
      readonly completedAt?: string;
    }
  | {
      /** Caly katalog wielu symulacji / sweep parametryczny / project batch. */
      readonly kind: "folder-batch";
      readonly id: string;                  // np. "folder-batch:<hash(rootPath)>"
      readonly rootPath: string;
      readonly workspaceItemId?: string;
      readonly projectBatchId?: string;
      readonly label: string;
      readonly memberPaths: readonly string[];
      readonly sweepParameter?: {
        readonly name: string;
        readonly unit: string;
        readonly values: readonly (number | string)[];
      };
      readonly discoveryRevision: number;
    }
  | {
      /** Pojedynczy plik trajektorii .zarr / .zarr.zip / .h5. */
      readonly kind: "standalone-file";
      readonly id: string;                  // np. "standalone-file:<hash(path)>"
      readonly path: string;
      readonly format: TrajectoryFormat;
      readonly arrayName?: string;
      readonly label: string;
    };

export type AnalysisDatasetKind =
  | "dispersion_1d"
  | "dispersion_2d_ifc"
  | "dsf_1d"
  | "dsf_3d"
  | "fmr_spectrum"
  | "fmr_field_map"
  | "eigen_spectrum"
  | "hysteresis_loop"
  | "saved_scalar_trace"
  | "time_trajectory"
  | "stft_spectrogram"
  | "core_trajectory"
  | "folder_sweep_map"
  | "folder_overlay_bundle";

export interface AnalysisSourceCapabilities {
  readonly discretization: "fdm" | "fem" | "mixed" | "trajectory";
  readonly availableDatasets: readonly AnalysisDatasetKind[];
  readonly supportedModules: readonly AnalyzeModuleId[];
  readonly supportsSpatial2D: boolean;
  readonly supportsSpatial3D: boolean;
  readonly supportsComparison: boolean;
  readonly isPartial: boolean;
  readonly hasMaterialParamsForAnalytic: boolean;
}

export interface AnalysisDatasetDescriptor {
  readonly datasetId: string;
  readonly sourceId: string;
  readonly kind: AnalysisDatasetKind;
  readonly label: string;
  readonly stageId?: string;
  readonly revision: string;
  readonly isDerived: boolean;
  readonly derivedDatasetId?: string;
  readonly provenance?: Readonly<Record<string, string | number | boolean>>;
}

export interface AnalysisSourceAdapter<TSource extends AnalysisSource = AnalysisSource> {
  readonly kind: TSource["kind"];
  inspectCapabilities(source: TSource, signal?: AbortSignal): Promise<AnalysisSourceCapabilities>;
  listDatasets(source: TSource, signal?: AbortSignal): Promise<readonly AnalysisDatasetDescriptor[]>;
  dispose?(sourceId: string): void;
}
```

#### Kontrakt bezsesyjnej trwałości `AnalysisPersistenceAdapter` (Decyzja 1B.d)

```ts
export type AnalysisPersistenceScope = "live-scene" | "folder-sidecar" | "workspace-local";

export interface SavedAnalysisRecord {
  readonly recordId: string;
  readonly kind: "postprocess-recipe" | "pinned-view" | "reference-overlay";
  readonly sourceId: string;
  readonly moduleId: AnalyzeModuleId;
  readonly label: string;
  readonly schemaVersion: string;
  readonly payload: Readonly<Record<string, unknown>>;
  readonly updatedAtIso: string;
}

export interface AnalysisPersistenceAdapter {
  readonly scope: AnalysisPersistenceScope;
  listRecords(source: AnalysisSource, signal?: AbortSignal): Promise<readonly SavedAnalysisRecord[]>;
  saveRecord(source: AnalysisSource, record: SavedAnalysisRecord): Promise<SavedAnalysisRecord>;
  deleteRecord(source: AnalysisSource, recordId: string): Promise<void>;
}
```

- Gdy otwarty jest dokument żywej sceny (`live-session`), `AnalysisPersistenceAdapter` deleguje do istniejącego CRUD `PostprocessingDefinition` (`crates/fullmag-api/src/router_v2/handlers/analysis/postprocessing.rs`), zachowując 100% kompatybilności z istniejącymi przypiętymi widokami i referencjami dyspersji.
- Gdy brak aktywnej sesji (`empty-session`, `standalone-folder`, `project-readonly`), zapisuje przepisy (`Saved Recipes`), przypięcia (`Pinned Views`), nakładki referencyjne oraz flagę `persist_to_results` do lekkiego pliku sidecar **`.fullmag-analysis.json`** w otwartym folderze (przez pomocniczy endpoint backendu) z bezpiecznym fallbackiem do `workspace.db` / `localStorage` dla katalogów tylko-do-odczytu.

#### Kontrakt `DerivedDatasetRegistry` (`kernel/analysis/derivedDatasetRegistry.ts`)

```ts
export interface DerivedDatasetRecipeRef {
  readonly kind: "single-trajectory" | "folder-batch";
  readonly spec: TrajectoryPipelineSpec;  // zawiera opcjonalne roi_box?: [number, number, number, number] | null
  readonly aggregationMode?: "sweep-map" | "curve-overlay";
  readonly sweepParamName?: string;
  readonly sweepParamUnit?: string;
  readonly memberCount?: number;
}

export interface DerivedDataset {
  readonly id: string;                    // deterministyczne "derived:<cacheKey>"
  readonly cacheKey: string;              // SHA-256 z backendu lub hash specyfikacji batcha
  readonly label: string;
  readonly parentSourceId: string;
  readonly parentSourceKind: AnalysisSource["kind"];
  readonly datasetKind: AnalysisDatasetKind;
  readonly compatibleModules: readonly AnalyzeModuleId[];
  readonly recipe: DerivedDatasetRecipeRef;
  readonly hasSpatialModeSlice: boolean;
  readonly persistedArtifactPath?: string;
  readonly createdAtIso: string;
  /** Referencja do lekkiego bufora w zarzadzanym LRU cache (nigdy w stanie React!). */
  readonly payloadLeaseId: string;
}
```

**Granice własności i zarządzanie pamięcią:**
- `AnalysisContextStore` przechowuje wyłącznie **ograniczone tożsamości, selekcje i preferencje UI**: `activeSource`, `pinnedCompareSources` (limit 4 przypięte źródła), `activeModuleId`, `viewSurface`, `splitMode`, `activeDerivedDatasetId`, `activeResultFieldRef`, `secondaryResultFieldRef` (dla `compare-ab`), `focus`, `activeRightToolIdByModule`.
- Ciężkie tablice numeryczne (`Float32Array`/`Float64Array`, mapy `heatmap_2d`, wektory zespolone `FMVP v5`, siatki `FMMT v2`) żyją w zarządzanym `DerivedPayloadCache` (LRU z twardym limitem bajtów i metodą `dispose`) oraz w warstwie `kernel/resources` — nigdy w React `useState` ani w `localStorage` (`frontend.md` §9).
- Adaptery źródeł (`ActiveStudySourceAdapter`, `SavedRunSourceAdapter`, `FolderBatchSourceAdapter`, `StandaloneTrajectorySourceAdapter`) korzystają wyłącznie z centralnego `ControlRoomApi` / `trajectoryPostprocessingApi` (zero bare `fetch()` w komponentach).

#### Kanoniczny stan przestrzenny `ActiveResultField` (FDM/Zarr + FEM `FMMT v2`/`FMVP v5`)

`Analyze 2D`, `Analyze 3D` oraz `Mode A vs B` konsumują jeden kontrakt `ActiveResultFieldRef` w `AnalysisContextStore`:
- obsługuje zarówno regularne siatki **FDM / Zarr** (`TrajectoryModeSlice2D`, regularny sześcian/płytka/dysk), jak i niestrukturalne siatki powierzchniowe **FEM (`FMMT v2` trójkąty + `FMVP v5` 6-składowe wektory zespolone)** ładowane zarówno dla bieżącej sesji, jak i przez nowe bezsesyjne/run-scoped endpointy (§5.2),
- obsługuje klatki czasowe i punkty histerezy zapisanych biegów (całkowicie zastępując `SavedResultsPlaybackViewport`),
- przechowuje reprezentację (`"amplitude" | "phase" | "phasor" | "chirality"`), znaczniki `showNodes` / `showArrows`, płaszczyznę cięcia (`plane`, `sliceFraction`) oraz wiąże się z jednym zegarem fazy `phaseClock` (`phaseRad`, `playing`, `speed`, `phasorConvention`).

---

### 4.2 Warstwa 2 — Żywa nić COMSOL w `Model Builder`, `Stage Inspectors` i `Ribbon` (część B)

Warstwa 2 naprawia wszystkie 9 zerwań żywego łącznika z audytu spine'u modelu i inspektorów:

#### 1. Lekka gałąź skrótowa `Results` w `Model Builder` (`builders/buildModelTree.ts`)

U dołu drzewa `Session Model` (bezpośrednio poniżej `Study`) pojawia się kompaktowa, płaska gałąź **`Results`** (`model:results:shortcuts`) zawierająca wyłącznie **lekkie skróty nawigacyjne** (zero poddrzew `SolutionSet/Member/Projection`, zero duplikowania półki `analysis-runs`):

```text
Session Model
├── Definitions
├── Universe
├── Objects
├── Mesh
├── Study
│   ├── Stages
│   │   ├── Relax · Completed                [Field ↗]
│   │   ├── Eigenmodes · Completed           [12 modes ↗]
│   │   ├── Frequency Response · Running     [Partial FMR ↗]
│   │   └── Run (autosave .zarr) · Completed [512 frames ↗]
│   ├── Execution
│   └── Recovery
└── Results  (lekkie skróty → otwierają Analyze Studio)
    ├── Eigenmodes                           → analyze.openForSource(activeStudy, "analysis.eigensolve")
    ├── Dispersion f(k)                      → analyze.openForSource(activeStudy, "analysis.dispersion")
    ├── FMR / χ(f)                           → analyze.openForSource(activeStudy, "analysis.resonance")
    ├── Hysteresis M(H)                      → analyze.openForSource(activeStudy, "analysis.hysteresis")
    ├── Time-Domain .zarr / .h5              → analyze.openForSource(activeStudy, "analysis.postprocess")
    └── All Runs & Folders…                  → analyze.openForSource(activeStudy, "analysis.runs")
```

Pozycje fizyczne w gałęzi skrótów wyświetlają się tylko wtedy, gdy bieżące badanie zawiera odpowiedni etap, wyprodukowany artefakt (stan `ready` / `partial`) lub znane parametry materiału umożliwiające podgląd `ANALYTIC MODEL`; pozycja `All Runs & Folders…` jest zawsze widoczna jako brama do zapisanych biegów i katalogów.

#### 2. Per-stage `StageResultLink` i CTA w inspektorach etapów

- **Węzły etapów w `Model Builder` (`builders/study/studyExplorerNodes.ts`, `studyStageCommon.ts`):** Każdy etap posiadający wyniki gotowe lub częściowe (w tym trwający `run` z zapisanymi klatkami `.zarr`/`.h5`, trwający `frequency_response` lub `hysteresis` z punktami pośrednimi) eksponuje klikalny badge `StageResultLink` oraz akcję menu kontekstowego `"Open in Analyze → <Module>"`.
- **Mapowanie 1:1 `stageKind → AnalyzeModuleId`:**
  - `eigenmodes` (`calculation_mode === "dispersion_modal"`) → `analysis.dispersion`; w przeciwnym razie → `analysis.eigensolve` (lub `analysis.resonance` dla `field-sweep`).
  - `frequency_response` (`response_map` → `analysis.dispersion`; `fmr_response` → `analysis.resonance`).
  - `fft_response` (`finite_k` → `analysis.dispersion`; `gamma` → `analysis.resonance`).
  - `hysteresis` → `analysis.hysteresis`.
  - `run` / `relax` / `autosave` / `table_autosave` → `analysis.postprocess` (plus osobny CTA `"Open Live Charts"` dla biegu na żywo).
  - `antenna_field_solve` → `analysis.resonance` (zakładka narzędzi `Antenna / μ-BLS`).
- **Przepięcie `"Preview last saved result"` (`openStudyResult`) i `workspace.open-results-folder`:** Akcja podglądu ostatniego zapisanego wyniku na etapie (`StageSharedControls.tsx:867-876`) oraz otwarcie folderu wyników ze Start screenu przestają porywać `viewport-3d` przez `SavedResultsPlaybackViewport`; zamiast tego wywołują `analyze.openForSource` ze źródłem `saved-run` (`stageResultId` / `workspaceItemId` / `folderPath`) i otwierają wynik w `AnalyzeStudioHost → SpatialModeViewerPane` (`Analyze 3D` / `Analyze 2D`).
- **`StageLiveTelemetryPanel` (`StageSharedControls.tsx:956-1096`) i wszystkie inspektory etapów:** Nieklikalny tekst `Artifacts: ...` (`L1089-1093`) zostaje zastąpiony aktywnymi akcjami **`"Open in Analyze → <Module>"`** oraz (dla etapów aktywnych w czasie) **`"Open Live Charts"`**.
- **Wieloetapowa widoczność (usunięcie wąskiego gardła pojedynczego manifestu):** Zamiast opierać `Resonance` i `Dispersion` wyłącznie na jednym zasobie `/analysis/frequency-domain/manifest` (`ExplorerModule.tsx:455`, `resultsExplorerNodes.ts:610`), `ActiveStudySourceAdapter` agreguje pełny katalog `/v2/analysis/runs/{run_id}/datasets` (z aliasem `/v2/sessions/current/...`), `StudyStageResultsResource` oraz trajektorie `.zarr`/`.h5`, dzięki czemu wieloetapowe badanie prezentuje wszystkie etapy jednocześnie.
- **Ujednolicenie `HysteresisStageSpec`:** Zamiast powielać wykresy w osadzonej zakładce `Live & Results` i 22 podwidokach `study.stage.action`, inspektor etapu histerezy zachowuje konfigurację etapu, zwięzły status postępu i jeden klikalny mostek `"Open in Analyze → Hysteresis"` + `"Open Live Charts"`.

#### 3. Atomowe polecenie kernela `analyze.openForSource`

```ts
export interface OpenAnalyzeForSourceInput {
  readonly source: AnalysisSource;
  readonly moduleId?: AnalyzeModuleId;
  readonly derivedDatasetId?: string;
  readonly focus?: {
    readonly stageId?: string;
    readonly datasetId?: string;
    readonly branchId?: string;
    readonly modeId?: string;
    readonly frequencyHz?: number;
    readonly fieldValueT?: number;
    readonly pointIndex?: number;
  };
  readonly viewSurface?: AnalyzeViewSurface;
  readonly splitMode?: AnalyzeSplitMode;
  readonly rightToolId?: string;
}
```

Wykonanie `kernel.commands.execute("analyze.openForSource", input)` realizuje jedną atomową sekwencję:
1. Zapisuje `source`, `derivedDatasetId` i `focus` w `AnalysisContextStore`.
2. Rozwiązuje docelowy `moduleId` (jawny albo wywnioskowany z `capabilities` źródła z fallbackiem do `"analysis.runs"`).
3. Ustawia wewnętrzne `viewSurface` i `splitMode` w `AnalyzeStudioHost` (nie modyfikując preferencji splitu użytkownika, jeśli nie podano inaczej).
4. Aktywuje kartę `"analysis-plots"` (`Analyze`) w `ViewportTabHost` **bez dotykania** stanu `Model Builder` (drzewo i otwarte drafty `Selection` pozostają nietknięte) oraz **bez modyfikacji** stanu żywych widoków `3D View`, `2D View`, `Live Charts` i ich podziałów Live.

#### 4. Re-aktywacja komend `study.open-*` i odbudowa zakładki Ribbon `Results`

- **6 wyłączonych komend z `studyRuntimeCommandContributions.ts:3548-3606`:** `study.open-dynamics-workbench`, `study.plot-selected-mode`, `study.plot-selected-response-field`, `study.animate-phase`, `study.compare-selected-peak` oraz `study.export-selected-metadata` zostają odblokowane (usunięcie `isEnabled: () => false`) i podpięte pod `analyze.openForSource` + `AnalysisContextStore` z rzetelnymi bramkami `capabilities`.
- **Odbudowa zakładki Ribbon `Results` (`ribbonContributions.tsx:798-870`):** Usunięcie flag `preview: true` z wycinanych grup i zastąpienie realnymi grupami modularnymi:
  - `Analyze`: `Open in Analyze`, `Postprocess .zarr / .h5`, `Open Folder / Batch`,
  - `Compare`: `Compare Runs`, `Mode A vs B`,
  - `Layout`: `Charts`, `Analyze 2D`, `Analyze 3D`, `Split +2D`, `Split +3D`,
  - `Export`: `Publication Figure`, `Copy Python`, `Export Data`.
  - Komendy wyboru żywej wielkości 3D (`M`, `H_eff`, `H_demag`, `Torque`, `Energy`) należą do kontekstu Live (`View` / `Live 3D`), dzięki czemu Ribbon `Results` nie miesza sterowania żywym viewportem z postprocessingiem. Gdy aktywna jest zakładka `Analyze`, Ribbon automatycznie podświetla kontekstowe akcje aktywnego modułu z `AnalyzeModulePlugin.commands`.

---

### 4.3 Warstwa 3 — System pluginów `ANALYZE_MODULE_REGISTRY` i cienki host `AnalyzeStudioHost` (część A)

#### Deklaratywny kontrakt `AnalyzeModuleManifest` i `AnalyzeModulePlugin` (`kernel/analysis/analyzeModuleRegistry.ts`)

Rejestr przy starcie importuje **wyłącznie lekkie manifesty metadanych** (zero kodu wykresów i renderowania), a właściwy kod wtyczki ładowany jest leniwie przez `load()`:

```ts
import type { ComponentType } from "react";
import type { LucideIcon } from "lucide-react";
import type { CommandContribution } from "@/kernel/commands/commandTypes";
import type {
  AnalysisDatasetKind,
  AnalysisSource,
  AnalyzeModuleId,
  AnalyzeSplitMode,
  AnalyzeViewSurface,
} from "./analysisContextTypes";

export interface AnalyzeModulePanelProps {
  readonly moduleId: AnalyzeModuleId;
}

export interface AnalyzeModuleWorkspaceProps {
  readonly moduleId: AnalyzeModuleId;
  readonly viewSurface: AnalyzeViewSurface;
  readonly splitMode: AnalyzeSplitMode;
}

export interface AnalyzeRightToolPanelDescriptor {
  readonly id: string;
  readonly label: string;
  readonly icon: LucideIcon;
  readonly Component: ComponentType<AnalyzeModulePanelProps>;
  readonly availableWhen?: (ctx: {
    readonly source: AnalysisSource | null;
    readonly datasetKinds: readonly AnalysisDatasetKind[];
  }) => boolean;
}

export interface AnalyzeSpatialCapabilities {
  readonly supports2D: boolean;
  readonly supports3D: boolean;
  readonly supportsCompareAB: boolean;
  readonly supportsRoiBrushing: boolean;
  readonly defaultSplitMode: AnalyzeSplitMode;
}

export interface AnalyzeModulePlugin {
  readonly id: AnalyzeModuleId;
  readonly label: string;
  readonly icon: LucideIcon;
  readonly order: number;
  readonly acceptsSources: readonly AnalysisSource["kind"][];
  readonly acceptsDatasetKinds: readonly AnalysisDatasetKind[];
  readonly supportsBatchFolder: boolean;
  readonly LeftPanel: ComponentType<AnalyzeModulePanelProps>;
  readonly CenterWorkspace: ComponentType<AnalyzeModuleWorkspaceProps>;
  readonly RightToolPanels: readonly AnalyzeRightToolPanelDescriptor[];
  readonly spatialCapabilities: AnalyzeSpatialCapabilities;
  readonly commands: readonly CommandContribution[];
}

export interface AnalyzeModuleManifest {
  readonly id: AnalyzeModuleId;
  readonly label: string;
  readonly icon: LucideIcon;
  readonly order: number;
  readonly core: boolean;             // true = 6 wbudowanych; false = opcjonalne w slocie "+"
  readonly acceptsSources: readonly AnalysisSource["kind"][];
  readonly acceptsDatasetKinds: readonly AnalysisDatasetKind[];
  readonly supportsBatchFolder: boolean;
  readonly spatialCapabilities: AnalyzeSpatialCapabilities;
  readonly load: () => Promise<{ readonly default: AnalyzeModulePlugin }>;
}
```

#### Cienki, bezfizyczny host `AnalyzeStudioHost` (`modules/analysis-plots/`)

Moduł `modules/analysis-plots` zachowuje identyfikator `"analysis-plots"` w `ViewportTabHost` (ciągłość z ADR 0016, ADR 0022 i `liveChartsOwnershipArchitecture.test.ts`), lecz zostaje odchudzony do cienkiego hosta `AnalyzeStudioHost`:
- **Zero fizyki i zero `switch/case` per domena:** host pobiera manifest z `ANALYZE_MODULE_REGISTRY` i leniwie ładuje `AnalyzeModulePlugin` dla `AnalysisContextStore.activeModuleId` (z izolowanym `ErrorBoundary` i stanem `loading` — awaria jednej wtyczki nie blokuje pozostałych).
- **Eliminacja dual-stacka:** usunięcie nakładania `AnalysisResultProjectionSurface` nad legacy panelami i usunięcie zablokowanego `AnalysisSurfaceHeader`.
- **Wyłączny właściciel podziału Master–Detail w `Analyze`:** zarządza wewnętrznym `ResizablePanelGroup` pomiędzy `plugin.CenterWorkspace` (Master) a współdzielonym `SpatialModeViewerPane` (Detail: `Analyze 2D`, `Analyze 3D` lub `Mode A vs B`) sterowanym pigułką `[Solo | + 2D | + 3D | A vs B]`. Realizuje niedestruktywne dwukierunkowe szczotkowanie `Plot ↔ Space ROI` (w tym przesyłanie `roi_box` do `analysis-postprocess`).
- **Wspólny słownik stanów (Spec 32 §7):** spójny komponent stanu dla `loading`, `partial`, `stale`, `missing`, `incompatible`, `unsupported`, `error`, uzupełniony o jawne plakietki **`ANALYTIC MODEL`** i **`APPROXIMATE (Client)`** (Decyzja 2B).

#### Zasada uczciwości naukowej warstw analitycznych i estymacji klienckich (Decyzja 2B + Decyzja inżynierska E)

- **Automatyczny `ANALYTIC MODEL` w `analysis-dispersion` i `analysis-resonance`:** Gdy siatka 2D $(k_z, k_y)$ lub widma symulacyjne nie zostały jeszcze policzone (przed biegiem, w trakcie biegu lub na biegu dyspersji 1D), lecz parametry materiałowe i geometryczne ($M_s, A_{\text{ex}}, D, d, H_0, \theta_H, \alpha, \gamma$) są znane z aktywnego `ProblemIR`, zapisanego `manifest.json` albo edycji w prawym panelu narzędzi:
  - `analysis-dispersion` automatycznie renderuje analityczną powierzchnię 3D **Kalinikos–Slavin + DMI**, rzutowane bazowe kontury IFC, panel 2D IFC oraz detektor kaustyk $\kappa_{\text{IFC}}=0$, i rzutuje na tę powierzchnię wszystkie dostępne punkty 1D z symulacji;
  - `analysis-resonance` automatycznie renderuje analityczne krzywe odniesienia **Kittela $f_r(H_0)$** oraz **Gilberta $\Delta f(f)$** obok (lub przed pojawieniem się) widm symulacyjnych;
  - każda warstwa analityczna nosi **wyraźną plakietkę `ANALYTIC MODEL`**, posiada jawny przełącznik widoczności warstwy, a kliknięcie punktu bez policzonego przestrzennego pola modu wyświetla jawny komunikat (*„Brak policzonego pola modu dla tego punktu — wyświetlono model analityczny”*) zamiast pustego lub sfałszowanego pola.
- **Znakowa sztywność dynamiczna $\Delta E_{\nu, I}$ w `analysis-eigensolve`:** Gdy backend nie publikuje per-oddziaływaniowej sztywności modalnej, UI pokazuje jawny stan **`unsupported`** (nigdy nie generuje sztucznych liczb!) LUB — jeśli załadowano wektor modu zespolonego wraz z parametrami materiałowymi pozwalającymi na jawną przybliżoną estymację gęstości energii — oznacza wynik twardą plakietką **`APPROXIMATE (Client)`**, nigdy nie udając dokładnego rozkładu z solvera.
- **Ograniczone masowe ładowanie modów (Decyzja inżynierska E):** Wirtualne re-ważenie antenowe $\eta_\nu$ oraz macierz przekrycia $N \times N$ $|\langle \tilde{\mathbf{m}}_i | \tilde{\mathbf{m}}_j \rangle|$ działają po stronie klienta na wektorach `FMVP v5` buforowanych w LRU z **jawnym, konfigurowalnym limitem pamięci i liczby modów** (np. domyślnie ≤ `256 MB` / ≤ `32` mody), leniwym strumieniowym pobieraniem i paskiem postępu + `Cancel`.

#### 6 głównych, samodzielnych modułów-wtyczek + rozszerzalny slot `+`

| # | Katalog modułu / ID | Obsługiwane źródła i dane | Kluczowe możliwości `CenterWorkspace` + `LeftPanel` | Prawe narzędzia (`RightToolPanels[]`) |
|---|---|---|---|---|
| **1** | `modules/analysis-runs`<br/>`analysis.runs` | Wszystkie 4 (`active-study`, `saved-run`, `folder-batch`, `standalone-file`) | **Wchłania `results-navigator`**, `ResultDatasetBrowser`, `SavedResultsBrowser`, `StudyResultHistory` i sekcje `ProjectRuns`/`ProjectBatches`. Płaska półka kart z filtrami `All \| FEM \| FDM \| Sweeps \| Zarr/H5`, zwijaniem sweepu do 1 karty + Parameter Scrubber, dostępem do `/v2/persistence/projects/{id}/runs`, przyciskami `[Open .zarr / .h5]`, `[Open Folder / Batch]` (przeglądarkowy `GET /v2/workspace/browse` + wklejenie ścieżki + ostatnie foldery z `workspace.db` + dialog Tauri), `[+ Compare]` oraz zwijaną stopką `Provenance`. Zero `resultContextIsCurrent` i zero węzłów `contract gap`. | `Run Summary` \| `Compare & Refs` \| `Saved Recipes` \| `Export & Provenance` |
| **2** | `modules/analysis-dispersion`<br/>`analysis.dispersion` | `active-study`, `saved-run`, `folder-batch`, `DerivedDataset` (`dispersion_1d`, `dispersion_2d_ifc`, `dsf_1d`, `dsf_3d`) + auto `ANALYTIC MODEL` | **Dyspersja 3D/2D & IFC** (wzorzec figury referencyjnej): obrotowa powierzchnia 3D $f(k_z, k_y)$ na Z-sorted Canvas2D (0 WebGL!) z rzutowanymi IFC na płaszczyźnie bazowej, przerywaną ramką ROI, przesuwalną płaszczyzną $f_0$, 3 reżimami (`Dipolar DE/BV`, `Exchange Wide`, `OOP FVMSW`), podpasmem PSSW $n=1$ i 3D insetem próbki/$\mathbf{H}_0$; sprzężony panel 2D IFC z $\mathbf{v}_g$ (jednostronna pochodna w $k=0$), **detektorem kaustyk $\kappa_{\text{IFC}}=0$** ($\pm\theta_c$, wzmocnienie, kąt walk-off $\psi$) oraz nierecypokalnością DMI $\Delta f(\mathbf{k})$ / $f(-\mathbf{k})$; dolny przekrój 1D $f(k)$ + twin $v_g(k)$ + $S(k,f)$ (`DE ⊥ H \| BV ∥ H \| θ_k \| Γ→X→M→Γ`) + automatyczna warstwa **`ANALYTIC MODEL`** Kalinikos–Slavin z rzutem punktów 1D. | `Dispersion & KS` \| `IFC & Caustics` \| `2D/3D Mode` \| `Export & Python` |
| **3** | `modules/analysis-resonance`<br/>`analysis.resonance` | `active-study`, `saved-run`, `folder-batch`, `DerivedDataset` (`fmr_spectrum`, `fmr_field_map`, `folder_sweep_map`, `folder_overlay_bundle`) + auto `ANALYTIC MODEL` | **FMR ($k=0$) i spektroskopia:** rozdzielone $\chi''(f)$ i $\chi'(f)$ + $P_{\text{abs}}(f)$ + $\arg\chi(f)$, wirtualny emulator anteny TetraX / $\mu$-BLS (`Uniform \| Microstrip \| CPW \| μ-BLS`, ograniczone klienckie re-ważenie $\eta_\nu$), kursory A/B + niemodalny inline fit **Lorentzian / Dyson** ($f_r, \Delta f, Q, \phi$ + rezydua), klikalna mapa 2D $P(H_0, f)$ / lock-in $dP/dH$ z dopasowaniem i automatyczną nakładką **`ANALYTIC MODEL`** **Kittela** ($M_{\text{eff}}, H_k, \gamma/g$), oraz $\Delta f(f)$ z dopasowaniem/nakładką **Gilberta $\alpha$ + TMS**. | `FMR & Fits` \| `Antenna / μ-BLS` \| `2D/3D Mode` \| `Export & Python` |
| **4** | `modules/analysis-eigensolve`<br/>`analysis.eigensolve` | `active-study`, `saved-run`, `DerivedDataset` (`eigen_spectrum`, wyekstrahowane mody FFT) | **Eigensolve i analiza modów:** sortowalny (`f \| η_ν \| V_eff/V \| α_eff`) **Visual Mode Thumbnail Strip**, zgodny z `frontend.md` §9 **znakowy rozbieżny wykres sztywności dynamicznej** $\Delta E_{\nu,I}$ [GHz/mT] (jawny stan `unsupported` lub `APPROXIMATE (Client)` gdy brak danych solvera — zakaz słupków 0–100%!), klikalna macierz przekrycia $N\times N$ $|\langle \tilde{\mathbf{m}}_i|\tilde{\mathbf{m}}_j\rangle|$ (ograniczone LRU ładowanie `FMVP v5`) otwierająca `Mode A vs B` z odczytem $2g$ i $C$, metryki Verba–Körber $\mathcal{E}_\nu$, $V_{\text{eff}}/V$, $\alpha_{\text{eff}}$, $\tau_\nu$ i $L_{\text{dec}}$. | `Mode & Stiffness` \| `Overlap & A/B` \| `2D/3D Mode` \| `Export & Python` |
| **5** | `modules/analysis-hysteresis`<br/>`analysis.hysteresis` | `active-study`, `saved-run`, `folder-batch` (`hysteresis_loop`, `saved_scalar_trace`, `folder_overlay_bundle`) | **Histereza $M(H)$ i archiwalne wykresy zapisanego biegu (nienażywo):** pętla $M(H)$ na `EChartsCanvasSurface` (gałęzie pełne/dziewicze/mniejsze, $H_c^\pm, M_r^\pm, H_{\text{sat}}$, `mT`/`kA/m`) — zasilana również bezsesyjnie przez run-scoped `handlers/analysis/hysteresis.rs`! — oraz archiwalne przebiegi $E(t), \langle\mathbf{m}(t)\rangle$ zapisanego biegu (rozdzielone od `Live Charts`). Klik punktu $H_i$ aktualizuje stan domenowy w `Analyze 2D`/`Analyze 3D`. Naprawia niezgodność `SelectionRef` (`analysis-result` vs `study-stage`) poprzez wiązanie wprost z `AnalysisContextStore`. | `Loop & Branches` \| `Field State 2D/3D` \| `Compare Runs` \| `Export & Python` |
| **6** | `modules/analysis-postprocess`<br/>`analysis.postprocess` | `standalone-file`, `folder-batch`, `active-study`, `saved-run` (`time_trajectory`, `stft_spectrogram`, `core_trajectory`, `folder_sweep_map`, `folder_overlay_bundle`) | **Silnik `.zarr` / `.h5` (pojedynczy plik + Folder Batch Recipes; zastępuje `analysis-time-domain`):** inspekcja metadata-first `< 50 ms` (`shape`, $\Delta t$, $f_{\text{Nyq}}$, $k_{\max}$), interaktywne `[t₀, t₁]` na podglądzie $\langle m_z(t)\rangle$, baseline (`initial \| mean \| raw`), `Absorber ROI Crop` + jawny **`roi_box`** z pędzla 2D (`Space → Plot`), okno (`Hann \| Blackman-Harris \| Kaiser \| Rect`), zero-pad (`1× \| 2× \| 4×`), **5 transformacji** (`Temporal FFT` + 2D/3D mapa modu, `2D S(k, f)`, `3D S(k_z, k_y, f)` + 1-klik `"Open in Dispersion"`, `STFT P(t, f)`, `Core / Skyrmion Q(t)`), **Folder Batch Recipe Runner** (tryb mapy sweepu `P(param, f)` + tryb wielobiegowej nakładki krzywych), `Run → Add to Results` (`DerivedDataset` + `AnalysisPersistenceAdapter`) i eksport Python (`zarr`/`h5py`). | `Pipeline & Window` \| `Transform & Batch` \| `2D/3D Mode` \| `Export & Python (zarr/h5py)` |
| **`+`** | Slot rozszerzeń `ANALYZE_MODULE_REGISTRY` | Zdefiniowane przez manifest wtyczki | Natywny popover rejestru wtyczek opcjonalnych (np. `Transmission S₂₁(f)`, `Magnon Optics / Ray Tracing`, `Nonlinear STO`) dynamicznie montujący aktywowane kategorie na lewej listwie Mauve bez zmian w powłoce. | Deklarowane przez wtyczkę |

---

### 4.4 Warstwa 4 — Shell, Kontekstowe Paski Boczne, Tryb Bezsesyjny / Standalone Folder i Izolacja 2D/3D

#### 1. Jednowierszowy górny pasek zakładek (`ViewportTabHost`) i pojedynczy, spójny system splitu (Decyzja inżynierska A)

- **Widoczne krótkie etykiety (koniec z `sr-only` w `ViewportTabHost.tsx:188-196`):** Po lewej stronie pojedynczego wiersza znajdują się 4 karty: `3D View` (Blue) | `2D View` (Teal) | `Live Charts` (Green) | `Analyze` (Mauve). Na węższych ekranach etykiety adaptują się przez `@container`, a karty nigdy nie zawijają się do drugiego wiersza.
- **Brak poziomego pod-paska soczewek i brak podwójnego systemu splitu:**
  - **W `ViewportTabHost` (Live):** `CURATED_SPLIT_PRESETS` w `ViewportTabHost.model.ts` zawiera **WYŁĄCZNIE pary Live**: `3D View + 2D View`, `3D View + Live Charts` oraz `2D View + Live Charts` (**zero** par `Analyze + 3D` ani `Analyze + 2D` w `ViewportTabHost`!). Naprawa `LayoutController.ts:134-146,192-199` (`validCompanion`): kliknięcie zakładki aktualnie otwartej jako companion **zamienia miejscami `primary ↔ companion`** zamiast po cichu zamykać widok dzielony.
  - **W `AnalyzeStudioHost` (Analyze):** Gdy aktywna jest karta `Analyze`, zewnętrzny split `ViewportTabHost` jest nieaktywny, a po prawej stronie **tego samego pojedynczego wiersza górnego** wyświetlane są wyłącznie wyłączne kontrolki `AnalyzeStudioHost`: pigułka aktywnego modułu, przełącznik głównej powierzchni **`[ Charts | Analyze 2D | Analyze 3D ]`** oraz przełącznik wewnętrznego podziału Master–Detail **`[ Solo | + 2D | + 3D | A vs B ]`** — zero konfliktu dwóch splitów i zero 3-panelowego tłoku.

#### 2. 3-strefowa Lewa Listwa Ikon (`WorkspaceSideRail side="left"`) z zachowaniem istniejących zakładek Live (Decyzja inżynierska D)

```text
┌────────────────────────────────────────────────────────┐
│ [Model]   (zawsze widoczne; w empty/folder info/RO)    │  ← Strefa 1: Globalny Model Builder
├────────────────────────────────────────────────────────┤  ← <hr class="fm-rail-sep" />
│ Kontekst wg aktywnej karty (zmiana tylko w Analyze!):  │  ← Strefa 2: Kontekstowa
│  • Live (3D View / 2D View / Live Charts):             │     Resources | Live charts | Helper
│    (zachowany istniejący zestaw Live i PlanarToolbar!) │
│  • Analyze (Mauve — z ANALYZE_MODULE_REGISTRY):        │     Runs & Sweeps | Dispersion | FMR |
│                                                        │     Eigensolve | Hysteresis | Postprocess | +
├────────────────────────────────────────────────────────┤  ← <hr class="fm-rail-sep" />
│ [Jobs]                                                 │  ← Strefa 3: Globalna stopka (zawsze)
│ [Diagnostics]                                          │
│ [Errors (N)]                                           │
└────────────────────────────────────────────────────────┘
```

- Na zakładkach Live (`3D View | 2D View | Live Charts`) lewa listwa **zachowuje w 100% istniejące zakładki Live** (`Model` | `Resources` | `Live charts` | `Helper` | `Jobs` | `Diagnostics` | `Errors`) bez wyodrębniania sztucznych paneli `2D Layers` z `FieldMapModule`/`PlanarToolbar` (istniejący `PlanarToolbar` z Fazy 1 pozostaje bez zmian).
- **Wyłącznie gdy aktywna jest zakładka `Analyze`**, środkowa strefa przełącza się na ikony Mauve napędzane deklaratywnie przez `ANALYZE_MODULE_REGISTRY`. Wybór ikony Mauve atomowo zmienia `AnalysisContextStore.activeModuleId`, renderuje `plugin.LeftPanel` w lewej szufladzie (zamiast starej 6-widgetowej nakładki w `ExplorerModule.tsx:1081-1191`) i aktualizuje prawą listwę.
- Ikona `Model` pozostaje zawsze osiągalna także z wnętrza `Analyze` bez opuszczania `Analyze` i bez automatycznego wyrywania Explorera z powrotem do `Model` przy wyborze modu (`ExplorerModule.tsx:920-922`).

#### 3. 2-strefowa Prawa Listwa Ikon (`WorkspaceSideRail side="right"`) i porządkowanie Inspectora (Decyzje inżynierskie A i D)

```text
┌──────────────────────────────────────────────────────────┐
│ [Selection (●)]                                          │  ← Strefa 1: Globalny Selection Inspector
│   └─ dynamiczne pod-zakładki obiektu (tab:*) w Live/Sel  │     (zawsze zamontowany: hidden + inert)
├──────────────────────────────────────────────────────────┤  ← <hr class="fm-rail-sep" />
│ Kontekst wg aktywnej karty (zmiana tylko w Analyze!):    │  ← Strefa 2: Kontekstowa
│  • Live (3D View / 2D View / Live Charts):               │     3D View | Export (istniejące Live)
│  • Analyze (Mauve — per aktywny moduł!):                 │     4 ikony z plugin.RightToolPanels[]
└──────────────────────────────────────────────────────────┘
```

- **Zachowanie `Selection` i pod-zakładek `tab:*`:** Strefa 1 prawej listwy zachowuje `Selection` (z `dirtyCount`) oraz **dynamiczne pod-zakładki `tab:*` zaznaczonego obiektu** (jak w `WorkspaceSideRail.tsx:124-133`), a `InspectorContexts.tsx` utrzymuje wzorzec `forceMount` + `hidden` + `inert` z `2026-11-15-viewport-comsol-ui-design.md`, rozszerzony o outlet `AnalyzeRightToolOutlet`. Przełączanie pomiędzy `Selection` a narzędziami Mauve lub między `3D View ↔ Analyze` zachowuje tożsamość DOM, niezatwierdzone pola, fokus i pozycję scrolla.
- **Zachowanie istniejących narzędzi Live:** Na zakładkach Live strefa 2 zachowuje istniejące `3D View` i `Export` (bez tworzenia redundantnego panelu `2D View` dublującego `PlanarToolbar`). **Wyłącznie w `Analyze`** strefa 2 przełącza się na `RightToolPanels[]` aktywnego modułu.
- **Wycofanie długu technicznego w legacy `results.*` Inspectorach:**
  - Ściśnięte mini-wykresy 190–220 px (`DispersionOverviewAndRelationSpecs.tsx`, `DispersionBranchesAndResponseMapSpecs.tsx`, `ResonanceModalFieldSweepSpec.tsx`, `AntennaSpectrumSpec.tsx`) zastępujemy zwartą kartą metryk (≤ 4 fakty) + przyciskiem **`"Open in Analyze → <Module>"`**.
  - Potrójnie rozbite kontrolki fazy modu (`ModeHarmonicPhaseControls` w `resonanceShared.tsx` z lokalnym `rAF` oraz 14-wierszowy `FrequencyDomainModeDisplayControls` w `EigenModeInspectorPanel.tsx`) zostają wycofane; jedynym kanonicznym panelem pozostaje **`ModeVisualizationOverviewPanel`** (zbudowany na `VisualizationTargetInspectorPanel` zgodnie ze Spec 32 §12), który steruje teraz `AnalysisContextStore.activeResultFieldRef` (Canvas2D `Analyze 2D`/`Analyze 3D`), z ewentualną czystą aktualizacją kontraktu `inspectorDesignSystemContract.test.ts`.
  - Usunięcie ukrytego objazdu `Model → Object → Active Analysis Overlay` (`objectExplorerNodes.ts:476-528`), załatanie niezarejestrowanych `object.mode_visualization.{group,field,view}` oraz naprawa przycisków eksportu w `PostprocessingModelInspectorView` (`playbackShared.tsx:92-124`).

#### 4. Czysta izolacja `viewport-3d` / `field-map`, naprawa companion i Canvas2D `Analyze 2D`/`Analyze 3D` (Decyzja inżynierska A)

- **`viewport-3d` (`3D View`) jest w 100% czysto Live:** Całkowite wycofanie `SavedResultsPlaybackViewport` oraz wszelkich ścieżek porywania `3D View` przez postprocessing lub nakładki modów.
- **Naprawa błędu trybu companion w `FieldMapModule.tsx:158`:** Zastąpienie niereaktywnego odczytu `layout.get().activeViewportMainModuleId === "field-map"` reaktywnym selektorem `useLayoutSelector((l) => l.activeViewportMainModuleId === "field-map" || l.viewportCompanion?.moduleId === "field-map")`, dzięki czemu `2D View` działa poprawnie w parach Live `3D + 2D` i `2D + Live Charts` przy zachowaniu nienaruszonego `PlanarToolbar`.
- **`Analyze 2D` i `Analyze 3D` wewnątrz `SpatialModeViewerPane` (0 dodatkowych kontekstów WebGL):**
  - **`Analyze 2D`:** Canvas2D obsługujący przekroje regularnych siatek FDM/Zarr (`sliceComplexMode2D`) i cięcia powierzchni/przekrojów FEM (`FMMT v2` + `FMVP v5`), linie węzłowe (`marchingSquares`), zadokowany przekrój cięciwy 1D (`extractModeChordCut`) oraz prostokątny pędzel ROI generujący `roi_box` (`Space → Plot`).
  - **`Analyze 3D`:** Obrotowy projektor 3D na **Canvas2D z sortowaniem głębokości Z**, obsługujący **zarówno regularne geometrie FDM/Zarr** (płytka, falowód, nanodysk), **jak i niestrukturalne siatki trójkątów powierzchniowych FEM (`FMMT v2` + `FMVP v5`)** — z reliefem amplitudy, stożkami precesji, suwakiem płaszczyzny cięcia `Clip`, 4 reprezentacjami (`|m̃|`, amplitudowo maskowany `twilight` `φ`, animowany fazor `Re[m̃ e^(−iφ)]`, chiralność Stokesa `s₃`) oraz trybem `Mode A vs B` ze ścisłą proporcją `1:1` dla dysków. Zużywa **0 kontekstów WebGL** (`countActiveWebGlViewports <= 1`), całkowicie eliminując ryzyko `THREE.WebGLRenderer: Context Lost`.

#### 5. Ujednolicony `WorkspaceShell` — pełna obsługa `empty-session`, `project-readonly` i `standalone-folder` (Decyzja 1B)

Zamiast 4 rozłącznych powłok w `WorkspaceShellClient.tsx:117-140` wprowadzamy jeden `WorkspaceShell` sterowany atrybutem `workspaceSessionMode`:

| Tryb powłoki (`workspaceSessionMode`) | Zakładki górne | Lewa listwa (3 strefy) | Prawa listwa (2 strefy) | Centralny obszar |
|---|---|---|---|---|
| **`live-session`** | `3D View`, `2D View`, `Live Charts`, `Analyze` (Live split dla pierwszych 3) | `Model` + strefa kontekstowa (`Resources \| Live charts \| Helper` w Live / `ANALYZE_MODULE_REGISTRY` w Analyze) + `Jobs \| Diag \| Errors` | `Selection` (+ `tab:*`) + strefa kontekstowa (`3D View \| Export` w Live / `RightToolPanels[]` w Analyze) | `ViewportTabHost` + `AnalyzeStudioHost` |
| **`empty-session`** *(uruchomienie Fullmag bez sesji wprost w trybie `Analyze`)* | **`Analyze` aktywne na starcie**; karty Live widoczne jako `aria-disabled="true"` z powodem *"Start or open a simulation session"* (+ CTA *"New Session"*) | `Model` (`aria-disabled="true"` z powodem) + **pełna strefa Mauve `ANALYZE_MODULE_REGISTRY`** (domyślnie `Runs & Sweeps` z akcjami `[Open Simulation Folder]`, `[Open Folder / Batch]`, `[Open .zarr / .h5]`, ostatnie foldery z `workspace.db`) + stopka | `Selection` + **pełna strefa Mauve `RightToolPanels[]`** | **Pełne `AnalyzeStudioHost`** (wszystkie 6 modułów, `Analyze 2D`/`Analyze 3D` dla FEM i FDM, pełna histereza, Folder Batch, zapis przepisów w `.fullmag-analysis.json` / `workspace.db`) |
| **`project-readonly`** *(otwarty projekt bez żywej sesji)* | **`Analyze` aktywne domyślnie**; karty Live `aria-disabled="true"` z powodem | `Model` (read-only info) + **pełna strefa Mauve** (domyślnie `Runs & Sweeps` zasilane z `/v2/persistence/projects/{id}/runs` i `results.rs`) + stopka | `Selection` + **pełna strefa Mauve `RightToolPanels[]`** | **Pełne `AnalyzeStudioHost`** (koniec z *"Field preview is not available yet"*!) |
| **`standalone-folder`** *(otwarty konkretny folder symulacji FEM/FDM, folder sweepu lub `.zarr`/`.h5` ze Start screenu)* | **`Analyze` aktywne domyślnie**; karty Live `aria-disabled="true"` z powodem | `Model` (`aria-disabled="true"` z powodem) + **pełna strefa Mauve** (domyślnie `Postprocess` dla trajektorii/folderu sweepu lub odpowiedni moduł dla zapisanego biegu FEM/FDM) + stopka | `Selection` + **pełna strefa Mauve `RightToolPanels[]`** | **Pełne `AnalyzeStudioHost`** z pełnym odczytem `FMVP v5`/`FMMT v2`, histerezy, 5 transformacji, Folder Batch i eksportem Python |

- Martwe wywołanie `layout.openSavedResults()` (`ArtifactInspectionSource.tsx:68`) zostaje przepięte na `analyze.openForSource({ source, moduleId: "analysis.runs" })`.
- `StatusBarModule` działa we wszystkich 4 trybach, wyświetlając aktywne źródło (`Live Session`, `Analyze (No Session)`, `Project: <name>`, `Folder: <dir> (N runs/trajectories)`, `File: <name>.zarr`) oraz status cache/zadań postprocessingu.

---

### 4.5 Warstwa 5 — Modern Web Guidance i Design System

Implementacja UI musi spełniać konkretne reguły z przewodników Modern Web Guidance oraz `frontend.md` §3–§9:

1. **Zakładki (`tabs`):**
   - Pasek zakładek jest **zawsze jednowierszowy** (`flex-wrap: nowrap`).
   - Przy niedoborze szerokości nadmiarowe zakładki lub akcje przechodzą do menu przepełnienia z pomiarem przez `IntersectionObserver` + `visibility: hidden` lub skracają etykiety przez `@container`.
   - Stan aktywnej zakładki jest oznaczany semantycznie przez **`[aria-selected="true"]`**, a wskaźnik aktywności rysowany jako pseudo-element krawędziowy (`::after`, wysokość `2px`, kolor akcentu domeny) — bez przesunięć layoutu i bez selektora `[data-state="active"]`.
2. **Paski narzędzi i listwy ikon (`toolbar`):**
   - Lewa i prawa listwa ikon używają roli **`role="toolbar"`** z **`aria-orientation="vertical"`**.
   - Nawigacja klawiaturą strzałkami Góra/Dół realizowana jest przez progresywny `focusgroup="toolbar vertical wrap"` z obowiązkowym fallbackiem **`useToolbarRovingFocus`** (spójnie z `2026-11-15-viewport-comsol-ui-design.md`).
   - Aktywne przełączniki narzędzi sygnalizują stan przez **`aria-pressed="true"`**; pozycje chwilowo niedostępne (np. karty Live lub `Model` w trybie `empty-session`/`standalone-folder`) używają **`aria-disabled="true"`** z jawnym powodem w tooltipie, pozostając osiągalne klawiaturą.
   - Tooltipy na listwach są pozycjonowane ortogonalnie poza listwą (**`position-area: inline-end`** dla lewej listwy, **`position-area: inline-start`** dla prawej, z fallbackiem Radix Tooltip), dzięki czemu nigdy nie przykrywają sąsiednich przycisków.
3. **Układ CSS (`css-layout`):**
   - Nazwane kontenery zapytań: `container: workspace-topbar / inline-size`, `container: analyze-stage / inline-size`, `container: inspector / inline-size` z regułami `@container` zapobiegającymi przycinaniu na `1280×800` i `900×800` (auto-zwijanie bocznych szuflad ≤ `1100px`, kompaktowe etykiety paska górnego ≤ `1320px`, układ 2-up + Diff w `Mode A vs B` ≤ `560px`).
   - Wszędzie w kolumnach flex/grid obowiązkowe **`min-inline-size: 0`**.
   - Kontenery z elementami `sticky` lub anchor-positioned stosują **`overflow: clip`** zamiast `overflow: hidden`.
   - Wszystkie przewijane szuflady boczne i panele narzędzi stosują **`scrollbar-gutter: stable`** oraz **`overscroll-behavior: contain`**.
4. **Kontekstowe warianty komponentów (`usage-aware-component-variations`):**
   - Powłoka publikuje właściwość semantyczną **`--fm-workspace-surface: live | analyze`** (oraz `--fm-surface-accent` / `--fm-surface-accent-text`) z bazowym fallbackiem o zerowej specyficzności w `:where(...)`.
   - Wspólne komponenty (`WorkspaceSideRail`, `ViewportTabHost`, `PanelFrame`, `SegmentedControl`) przyjmują akcent Mauve w `Analyze` i Blue/Teal/Green w Live za pomocą **`@container style(--fm-workspace-surface: analyze)`** z lustrzanym fallbackiem atrybutowym `[data-workspace-surface="analyze"]` — bez duplikowania komponentów.
5. **Język wizualny Pure shadcn/ui Catppuccin Mocha & Latte:**
   - Akcent domenowy `Analyze` Mauve: z istniejących tokenów `theme.css` (`--fm-chart-mauve`: `#cba6f7` Mocha / `#8839ef` Latte; tekstowy WCAG AA `--fm-mauve-text`: `#cba6f7` Mocha / `#7218df` Latte) poprzez semantyczne aliasy `--fm-analyze-accent`, `--fm-analyze-accent-text`, `--fm-analyze-accent-soft` zdefiniowane wyłącznie w `theme.css`.
   - Karty wykresów: płaskie `1px solid var(--fm-border-default)`, `box-shadow: none`, wyłącznie poziome przerywane linie siatki (`vertical: false`), kwadraty legendy `8×8 px` (`border-radius: 2px`), zero `shadowBlur`/`shadowColor`.
   - Typografia naukowa: Inter z `font-variant-numeric: tabular-nums`, prawdziwy znak minus `−` (`U+2212`) i cienka spacja (`U+2009`) przed jednostką SI, kursywa szeryfowa `STIX Two Text` dla symboli fizycznych ($\chi', \chi'', \mathbf{v}_g, \kappa_{\text{IFC}}, \Delta E_{\nu,I}, V_{\text{eff}}/V$), JetBrains Mono wyłącznie dla identyfikatorów i ścieżek.
   - Pełne wsparcie `prefers-reduced-motion` i `prefers-reduced-transparency` w obu motywach (Mocha i Latte).

---

## 5. Istniejące fundamenty gotowe do użycia vs nowy zakres prac

### 5.1 Fundamenty już wdrożone i zweryfikowane (GREEN — do bezpośredniego użycia)

| Warstwa | Zaimplementowane pliki i kontrakty | Stan weryfikacji |
|---|---|---|
| **Rust Backend — Postprocessing `.zarr`/`.h5`** | `crates/fullmag-api/src/schemas/trajectory_postprocessing.rs`, `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing.rs`, `crates/fullmag-api/src/router_v2/mod.rs`:<br/>• `GET /v2/sessions/current/analysis/postprocessing/trajectories/list`<br/>• `POST /v2/sessions/current/analysis/postprocessing/trajectories/inspect` (`< 50 ms`, Zarr v2/v3, `.zarr.zip`, HDF5 pod `stage-autosave-hdf5`)<br/>• `POST /v2/sessions/current/analysis/postprocessing/trajectories/run` (out-of-core chunk reader, 5 transformacji `rustfft`: `temporal_fft`, `dispersion_1d`, `dispersion_3d`, `stft`, `core_tracking`, cache SHA-256, eksport skryptu Python `zarr`/`h5py`) | `cargo check`: 0 błędów, 0 ostrzeżeń;<br/>**9/9 testów PASS** (`trajectory_postprocessing`) |
| **Rust Backend — Wielobiegowe `results.rs`** | `crates/fullmag-api/src/router_v2/handlers/analysis/results.rs`:<br/>• `load_result_indices_for_run` odblokowujące zapisane biegi w `runs/`, `results/`, `output/`, `outputs/`, `submit_store_root` z fallbackiem na aktywną sesję<br/>• `capabilities.comparison = true`, gdy dostępny jest więcej niż 1 bieg | **46/46 testów PASS** (`router_v2::handlers::analysis::results::`) |
| **TS Silnik fizyki, fittingu, modów i API** | `apps/control-room/src/shared/domain/analysis/`:<br/>• `magnonicsPhysics.ts` (Kalinikos–Slavin 3 reżimy + PSSW + DMI, `evalDispersionGradAndVg` bez artefaktu w $k=0$, Marching Squares IFC, `detectCaustics` $\kappa_{\text{IFC}}=0$, non-reciprocity, 1D path extractor)<br/>• `spectroscopyFitting.ts` (`extractComplexSusceptibility`, Lorentz/Dyson, Kittel, Gilbert $\alpha$ + TMS, `computeAntennaCouplingWeights` Uniform/Microstrip/CPW/$\mu$-BLS)<br/>• `modeDiagnostics.ts` (`computeModeScalarField` `|m̃|`/`φ`/phasor/`s₃`/`ε`, Verba–Körber $\mathcal{E}_\nu$, IPR/$V_{\text{eff}}/V$, `buildSignedStiffnessBreakdown`, `computeModeOverlapMatrix`, `sliceComplexMode2D`, `extractModeChordCut`, `extractModeNodalLines`)<br/>• `trajectoryPostprocessingApi.ts` (1:1 z kontraktem Rust przez `createOpenApiV2Transport` + `runLocalTrajectoryTransform` + `generateTrajectoryPythonScript`)<br/>• `frequencyDomainChartModels.ts` (rozdzielone `susceptibilityValues()`, odblokowane `response_map` i `spectrum_v3_path`) | **130/130 testów PASS**;<br/>`check-api-hygiene.mjs`: **PASS** (0 `fetch(`, 0 ręcznych URL `/v2/`, 0 `Math.min/max(...arr)`) |
| **Istniejące prymitywy Control Room** | `ScientificEChart`, `marchingSquares.ts`, `HysteresisChart.tsx`, `SpinWaveGammaView.tsx`, `DynamicStructureFactorView.tsx`, `InspectorContexts.tsx` (`hidden`/`inert`), `useToolbarRovingFocus`, `AnalysisFieldOverlayPhaseClock`, `PlanarToolbar`, CRUD `PostprocessingDefinition` (`/analysis/postprocessing/definitions`) | Gotowe do reużycia bez przepisywania |

### 5.2 Nowy zakres prac do zaplanowania i wdrożenia

1. **Strumień 1 — Kernel Analysis Spine (`kernel/analysis/`, zastępuje ADR 0054):** `AnalysisContextStore`, 4 adaptery `AnalysisSourceAdapter`, `AnalysisPersistenceAdapter` (live `PostprocessingDefinition` + bezsesyjny sidecar `.fullmag-analysis.json` / `workspace.db`), `DerivedDatasetRegistry` z LRU cache dzierżaw payloadów, `ANALYZE_MODULE_REGISTRY` oraz atomowe polecenie `analyze.openForSource`.
2. **Strumień 2 — Pełny bezsesyjny / run-scoped Rust Data-Plane + Discovery + OpenAPI (Decyzja 1B):**
   - **(a) Run-scoped / bezsesyjne binarne pola i siatki:** Rozszerzenie `handlers/data/fields.rs` i `handlers/analysis/results.rs` o bezsesyjne/run-scoped endpointy (np. `GET /v2/analysis/runs/{run_id}/fields/{quantity_id}/samples/vector`, `GET /v2/analysis/runs/{run_id}/fields/{quantity_id}/mesh` lub wariant parametryzowany `folder_path`), tak aby wektory zespolone **`FMVP v5`** (mody własne / odpowiedź wymuszona) oraz siatki powierzchniowe **`FMMT v2`** ładowały się bez aktywnej sesji i walidowały tożsamość siatki wobec **siatki danego biegu** (nigdy wobec siatki aktywnej sesji).
   - **(b) Bezsesyjne szczegóły histerezy:** Rozszerzenie `handlers/analysis/hysteresis.rs` (run/folder-scoped `/v2/analysis/runs/{run_id}/hysteresis/...`) zwracające pełne pętle, gałęzie, pętle mniejsze, metryki $H_c / M_r / H_{\text{sat}}$ i snapshoty punktów bez wywoływania `require_current_live_artifact_dir`.
   - **(c) Mostkowanie biegów `persistence/projects` w `results.rs`:** Rozszerzenie `load_result_indices_for_run` i zunifikowanego odkrywania źródeł o rozwiązywanie biegów projektów spod `/v2/persistence/projects/{project_id}/runs/{run_id}/...` (`solution-sets`, `study-results`) z 100% parytetem obok `runs/`/`results/`/`submit_store_root`.
   - **(d) Pomocnik backendowy trwałości bezsesyjnej (`AnalysisPersistenceAdapter`):** Odczyt/zapis lekkiego pliku sidecar **`.fullmag-analysis.json`** w otwartym folderze (np. `GET/PUT /v2/analysis/persistence/sidecar?folder_path=...`) z fallbackiem `workspace.db` / `localStorage`, obsługujący `Saved Recipes`, `Pinned Views`, `Reference Overlays` i `persist_to_results` bez aktywnej sesji.
   - **(e) Serwerowe przeglądanie katalogów i bezsesyjne skanowanie folderu:** `GET /v2/workspace/browse?path=...` (dla wyboru katalogu w czystej przeglądarce bez Tauri, obok wklejania ścieżki bezwzględnej, ostatnich folderów w `workspace.db` i natywnego dialogu Tauri) + bezsesyjna rodzina tras `/v2/analysis/postprocessing/trajectories/{list,inspect,run,scan-folder}` (równolegle z kompatybilnościowym montażem pod `/v2/sessions/current/...`), gdzie `POST .../scan-folder` zwraca posortowaną listę `.zarr`/`.zarr.zip`/`.h5`/zapisanych folderów symulacji + auto-wykryty parametr sweepu w `< 150 ms`.
   - **(f) Opcjonalne `roi_box` w `TrajectoryPipelineSpec`:** Dodanie `roi_box: Option<[usize; 4]>` (`[x0, x1, y0, y1]`) do `schemas/trajectory_postprocessing.rs`, `handlers/analysis/trajectory_postprocessing.rs` (włączonego do klucza SHA-256) oraz `trajectoryPostprocessingApi.ts`, aby dwukierunkowe szczotkowanie `Space → Plot` w `Analyze 2D` wykonywało dokładne serwerowe FFT/dyspersję na wybranym obszarze z natywnym cache'owaniem.
   - Regeneracja OpenAPI/TS przez `just docker-dev-codegen` (zero ręcznych zmian w `generated`).
3. **Strumień 3 — Cienki host `AnalyzeStudioHost`, `SpatialModeViewerPane` i 6 modułów-wtyczek:** Odchudzenie `modules/analysis-plots` do bezfizycznego hosta z wyłącznym Master–Detail splitem `[Solo | + 2D | + 3D | A vs B]`, implementacja `SpatialModeViewerPane` (Canvas2D `Analyze 2D` / `Analyze 3D` dla FDM/Zarr i FEM `FMMT v2`/`FMVP v5` + `Mode A vs B`), implementacja 6 modułów (`analysis-runs`, `analysis-dispersion` z auto `ANALYTIC MODEL`, `analysis-resonance` z auto `ANALYTIC MODEL`, `analysis-eigensolve` z jawnym `unsupported`/`APPROXIMATE (Client)` i ograniczonym LRU ładowaniem `FMVP v5`, `analysis-hysteresis`, `analysis-postprocess` z `FolderBatchOrchestrator` i `roi_box`) + slot `+`, wycofanie `results-navigator` i `analysis-time-domain`.
4. **Strumień 4 — Żywa nić COMSOL (`Model Builder`, `Stage Inspectors`, `Ribbon`):** Lekka gałąź skrótów `Results` w `buildModelTree.ts`, per-stage `StageResultLink` badge, CTA w `StageLiveTelemetryPanel` i inspektorach etapów, przepięcie `openStudyResult` i `workspace.open-results-folder` na `analyze.openForSource`, re-aktywacja 6 komend `study.open-*`, odbudowa zakładki Ribbon `Results`, usunięcie `resultContextIsCurrent` i trwałych `contract gap`.
5. **Strumień 5 — Shell, Listwy Kontekstowe, Unifikacja Powłok i Porządki Live/Inspector:** 3-strefowa lewa (zachowująca `Resources | Live charts | Helper` w Live) i 2-strefowa prawa `WorkspaceSideRail` (zachowująca `Selection` + `tab:*` i `3D View | Export` w Live; przełączająca się na Mauve wyłącznie w `Analyze`), jednowierszowy `ViewportTabHost` z widocznymi etykietami i splitem wyłącznie Live + naprawa `LayoutController.validCompanion` (`primary ↔ companion` swap), naprawa companion-mode w `FieldMapModule.tsx:158` (bez ruszania `PlanarToolbar`), unifikacja `WorkspaceShell` (`live-session | empty-session | project-readonly | standalone-folder`), wycofanie `SavedResultsPlaybackViewport`, wycofanie mini-wykresów i potrójnych kontrolek fazy w `Inspector` (kanoniczny `ModeVisualizationOverviewPanel` sterujący `ActiveResultFieldRef`), tokeny `--fm-workspace-surface` i `--fm-analyze-accent*` w `theme.css`.
6. **Strumień 6 — Synchronizacja dokumentacji kontraktowej:** Aktualizacja `docs/specs/frontend-v2/{11-explorer-view,16-charts-analysis-module,32-results-analysis-feature-modules}.md` z 100% poszanowaniem niezmienników `liveChartsOwnershipArchitecture.test.ts` i `inspectorDesignSystemContract.test.ts` oraz z jawnym odnotowaniem zastąpienia ADR 0054.

### 5.3 Decyzja inżynierska: polityka ścieżek hosta (Call C) i `Folder Batch Recipe Runner`

#### Polityka bezpieczeństwa ścieżek (Decyzja inżynierska C)
Spójnie z `workspace_items.rs` oraz istniejącym `trajectory_postprocessing.rs:339-348`:
- **Dozwolone:** jawne, zkanonizowane ścieżki bezwzględne na hoście (`std::fs::canonicalize`), dzięki czemu badacze mogą otwierać katalogi z zewnętrznych dysków, macierzy RAID lub zamontowanych udziałów klastra HPC bez kopiowania dziesiątek gigabajtów danych do katalogu projektu.
- **Odrzucane (`400` / `403`):** niezkanonizowane sekwencje trawersowania `..` w ścieżkach względnych, zerwane dowiązania symboliczne (`broken symlinks`), ścieżki nieczytelne oraz cele niebędące katalogiem (dla `browse` / `scan-folder`) lub obsługiwanym plikiem/katalogiem trajektorii.

#### Architektura wykonania przepisów na całym folderze (`Folder Batch Recipe Runner`)
Rozważono dwa skrajne modele: (a) ciężki synchroniczny endpoint `POST .../run-batch` przetwarzający wszystkie pliki w jednym żądaniu HTTP (timeouty przy 30–100 plikach po 1–5 GB, brak wyników pośrednich) oraz (b) czysto klienckie podawanie ścieżek bez wsparcia katalogowego.

**Wybrana architektura (lekki discovery na backendzie + ograniczona równoległa orkiestracja kliencka):**
1. **Bezsesyjne lekkie odkrywanie folderu (`POST /v2/analysis/postprocessing/trajectories/scan-folder`, `< 150 ms`, metadata-first):** Zwraca posortowaną listę wykrytych plików `.zarr`/`.zarr.zip`/`.h5` oraz zapisanych katalogów symulacji FEM/FDM, **automatycznie wykryty parametr sweepu** (z `.zattrs` / HDF5 attrs / `manifest.json` / wzorca nazwy pliku z jawną możliwością edycji nazwy i jednostki w UI) oraz ostrzeżenia o nieczytelnych pozycjach — bez wczytywania bloków danych.
2. **Orkiestracja `FolderBatchOrchestrator` nad bezsesyjnym `POST /v2/analysis/postprocessing/trajectories/run`:**
   - Użytkownik buduje i weryfikuje jeden przepis (wraz z opcjonalnym `roi_box`) na reprezentatywnym pliku z folderu, po czym uruchamia `Run Batch Recipe`.
   - Orkiestrator wywołuje `POST .../trajectories/run` z **ograniczoną współbieżnością (`concurrency = 2..4`)** i wspólnym `AbortController` (natychmiastowe `Cancel`).
   - Wykorzystuje natywnie **serwerowy cache SHA-256** (`cached: true` w `0 ms`), więc przerwany lub skorygowany batch wznawia się bez przeliczania niezmienionych plików.
   - Zapewnia **postęp inkrementalny (`completed / total`)** oraz **odporność na częściowe błędy** (uszkodzony pojedynczy plik trafia do raportu błędów zamiast unieważniać pozostałe punkty sweepu).
   - Publikuje oba tryby wyników w `DerivedDatasetRegistry` (i opcjonalnie utrwala przepis przez `AnalysisPersistenceAdapter`):
     - **`folder_sweep_map`:** macierz 2D $P(\text{param}, f)$ (lub $Q(\text{param}, t)$ / $f_{\text{peak}}(\text{param})$) gotowa do otwarcia w `analysis-resonance` (Kittel / lock-in $dP/dH$) lub `analysis-dispersion`.
     - **`folder_overlay_bundle`:** wielobiegowa nakładka krzywych z wyborem serii, kursorami A/B i eksportem zbiorczego skryptu Python iterującego po folderze.
3. **Ścieżka ewolucji:** Ponieważ UI rozmawia wyłącznie z `FolderBatchOrchestrator`, przyszłe przeniesienie gigantycznych batchy (>200 plików) na asynchroniczny serwerowy `Job` + SSE nie wymaga zmian w komponentach modułów.

---

## 6. Decyzje użytkownika vs Nasze decyzje inżynierskie vs Pozostawione implementatorowi

| Kategoria | Konkretne rozstrzygnięcia |
|---|---|
| **Zatwierdzone decyzje użytkownika (Locked — wymagają zgody przed zmianą)** | • Architektura **Hybryda A+B** (żywe łącza COMSOL w `Model Builder` + modularne Mauve `Analyze Studio`) z **ścisłą modułowością jako zasadą nr 1**.<br/>• **Decyzja 1B — Pełny parytet bezsesyjny / run-scoped:** uruchamianie Fullmag z pustą sesją bezpośrednio w `Analyze`, przeglądanie i otwieranie dowolnego folderu symulacji (FEM lub FDM, zapisany bieg, bieg projektu, samodzielny folder) ORAZ całego folderu symulacji z pełnym postprocessingiem (binarne pola `FMVP v5` / siatki `FMMT v2`, pełna histereza, `persistence/projects`, bezsesyjna trwałość przepisów/przypięć, `GET /v2/workspace/browse`, `roi_box`).<br/>• **Decyzja 2B — Automatyczne warstwy `ANALYTIC MODEL`:** automatyczne renderowanie powierzchni Kalinikos–Slavin + DMI (3D/2D IFC, kaustyki) w `analysis-dispersion` oraz krzywych Kittela/Gilberta w `analysis-resonance` ze znanych parametrów materiału, z rzutowaniem dostępnych punktów symulacji 1D — zawsze jawnie oznaczone **`ANALYTIC MODEL`**; w `analysis-eigensolve` sztywność bez wsparcia solvera oznaczana wyłącznie jako `unsupported` lub **`APPROXIMATE (Client)`**.<br/>• 100% rozdział żywych zakładek (`3D View` Blue, `2D View` Teal, `Live Charts` Green) od `Analyze` (Mauve `#cba6f7`/`#8839ef`), jednowierszowy górny pasek bez poziomego sub-paska soczewek, 3-strefowa lewa i 2-strefowa prawa listwa ikon ze zmiennymi narzędziami per aktywny moduł.<br/>• Pełny postprocessing pojedynczych `.zarr`/`.h5` oraz całych folderów symulacji (zarówno mapa sweepu $P(\text{param}, f)$, jak i nakładka wielobiegowa), wzorzec figury referencyjnej 3D Dispersion + IFC i pure shadcn/ui Catppuccin Mocha & Latte. |
| **Nasze decyzje inżynierskie (Wiążące dla planu implementacji)** | • **Call A — Ścisła izolacja `3D View` i jeden system splitu:** usunięcie `Analyze + 3D` i `Analyze + 2D` z `ViewportTabHost` (`CURATED_SPLIT_PRESETS` wyłącznie Live); `LayoutController.validCompanion` zamienia `primary ↔ companion` zamiast zamykać split; `AnalyzeStudioHost` jest wyłącznym właścicielem wewnętrznego splitu `[Solo \| + 2D \| + 3D \| A vs B]`; wycofanie `SavedResultsPlaybackViewport` i przepięcie `openStudyResult` / `workspace.open-results-folder` na `AnalysisSource`; Canvas2D Z-sorted `Analyze 3D` obsługujący FDM/Zarr i FEM `FMMT v2`/`FMVP v5` (0 WebGL); kanoniczny `ModeVisualizationOverviewPanel` sterujący `ActiveResultFieldRef`.<br/>• **Call B — Zastąpienie ADR 0054 (`kernel/analysis-modules/`):** `kernel/analysis/` + `ANALYZE_MODULE_REGISTRY` zastępuje ADR 0054; `analysis-postprocess` zastępuje `analysis-time-domain`; `resultsExplorerNodes.ts` i `results-navigator` wchłonięte przez `analysis-runs` + lekkie skróty `Model Builder → Results`; zachowanie zapisanych `PostprocessingDefinition` przez `AnalysisPersistenceAdapter`.<br/>• **Call C — Polityka bezpieczeństwa ścieżek:** dozwolone jawne, zkanonizowane ścieżki bezwzględne na hoście (spójnie z `workspace_items.rs` i `trajectory_postprocessing.rs:339-348`); odrzucane względne `..`, zerwane symlinki i cele nieczytelne/niebędące katalogiem.<br/>• **Call D — Zachowanie istniejących listew Live, `PlanarToolbar` i pod-zakładek `Selection`:** brak ekstrakcji paneli `2D Layers` / `2D View` z `FieldMapModule`/`PlanarToolbar`; na kartach Live lewa listwa zachowuje `Model \| Resources \| Live charts \| Helper \| Jobs \| Diagnostics \| Errors`, a prawa zachowuje `Selection` (wraz z dynamicznymi pod-zakładkami `tab:*` w Strefie 1!) `\| 3D View \| Export`; przełączenie na Mauve następuje wyłącznie w `Analyze`.<br/>• **Call E — Ograniczone masowe ładowanie modów:** wirtualne re-ważenie antenowe $\eta_\nu$ i macierz przekrycia $N \times N$ działają po stronie klienta na LRU-buforowanych `FMVP v5` z jawnym limitem pamięci/liczby modów, leniwym strumieniowaniem i paskiem postępu.<br/>• **Architektura danych i folder batch:** `AnalysisContextStore` + 4 adaptery + `DerivedDatasetRegistry` zastępujące 11 rozbitych store'ów; atomowe `analyze.openForSource`; lekki bezsesyjny `scan-folder` + `FolderBatchOrchestrator` (`concurrency = 2..4`, `AbortController`, reuse SHA-256); ujednolicony `WorkspaceShell` (`live-session \| empty-session \| project-readonly \| standalone-folder`); reguły Modern Web Guidance (`tabs`, `toolbar`, `css-layout`, `--fm-workspace-surface`). |
| **Pozostawione implementatorowi (Swoboda w granicach kontraktu)** | • Wewnętrzny podział podkomponentów, hooków i plików pomocniczych wewnątrz każdego z 6 modułów-wtyczek.<br/>• Dokładny limit bajtów LRU w `DerivedPayloadCache`, domyślny próg masowego ładowania modów (np. `256 MB` / `32` mody) i domyślna współbieżność batcha (`2..4`).<br/>• Szczegółowa kolejność i domyślny stan zwinięcia podsekcji w pojedynczych prawych panelach narzędziowych.<br/>• Parametry mikrointerakcji (100–200 ms zgodnie z `frontend.md` §6) i układ pomocniczych pól w popoverze `+`.<br/>• Szczegółowe nazwy pomocniczych helperów testowych i fixtures dla testów jednostkowych. |

---

## 7. Kryteria odbioru i plan weryfikacji

Zmiana zostanie uznana za gotową dopiero po przejściu wszystkich poniższych bramek:

### 7.1 Bramki statyczne, typów i higieny API
- `pnpm --filter control-room typecheck` oraz `lint` z `--max-warnings=0`: **0 błędów, 0 ostrzeżeń**.
- `node scripts/check-api-hygiene.mjs`: **PASS** (0 bare `fetch(`, 0 ręcznie składanych ścieżek `"/v2/"`).
- Skan higieny UI/CSS: `0` wystąpień `shadowBlur`/`shadowColor`, `0` surowych kolorów hex/rgb poza `src/design/styles/theme.css`, `0` selektorów `[data-state="active"]`, `0` spreadów `Math.min(...arr)`/`Math.max(...arr)`, `0` etykiet `"unknown"`.

### 7.2 Bramki architektoniczne i modularności
- `liveChartsOwnershipArchitecture.test.ts`: **PASS** — zachowane 3 niezależne powierzchnie (`Live Charts`, `Analysis`, `Quick Chart`), `explicit selected dataset`, brak mieszania `Analysis` z `Follow/Pause`/`live table`, 1 instancja ECharts na zamontowany wykres (2 dla Comparison), read-only migracja preferencji.
- `inspectorDesignSystemContract.test.ts`: **PASS** — `ModeVisualizationOverviewPanel` oparty na `VisualizationTargetInspectorPanel` (z ewentualną czystą aktualizacją asercji pod `ActiveResultFieldRef`), brak `FrequencyDomainModeDisplayControls`, brak surowych `<select>`, brak `InspectorSection`.
- Nowy test `analyzeModuleRegistry.architecture.test.ts`: **PASS** — weryfikuje, że: (a) `AnalyzeStudioHost` nie importuje kodu fizyki żadnego pluginu, (b) żaden z 6 modułów `analysis-*` nie importuje wewnętrznych plików innego modułu `analysis-*` (wyłącznie `kernel/analysis` i `shared/domain/analysis`), (c) dodanie fikcyjnego pluginu do `ANALYZE_MODULE_REGISTRY` automatycznie pojawia się w lewej listwie Mauve i otwiera własne `RightToolPanels[]` bez edycji kodu powłoki, (d) `ViewportTabHost` nie zawiera par `Analyze + 3D` / `Analyze + 2D`.

### 7.3 Testy jednostkowe Frontend (`vitest`) i Backend (`cargo test`)
- **Frontend:** utrzymanie **130/130** testów silnika `shared/domain/analysis/*` + nowe testy dla:
  - `AnalysisContextStore`, `AnalysisPersistenceAdapter` (tryb `live-scene` vs sidecar `.fullmag-analysis.json` / fallback `workspace-local`), `DerivedDatasetRegistry` (chaining `.zarr` → `Dispersion`/`FMR`),
  - `FolderBatchOrchestrator` (agregacja `P(param, f)`, `curve-overlay`, `roi_box`, `Cancel`, częściowy błąd pliku),
  - `analyze.openForSource` (w tym `openStudyResult` i `workspace.open-results-folder`),
  - `LayoutController` (`primary ↔ companion` swap dla par Live bez zamykania splitu) i `FieldMapModule` (reaktywność w trybie companion, nienaruszony `PlanarToolbar`),
  - `WorkspaceSideRail` (zachowanie `Resources | Live charts | Helper` i `Selection + tab:* | 3D View | Export` w Live; przełączenie strefy środkowej na Mauve wyłącznie w `Analyze`),
  - `WorkspaceShell` w trybie `empty-session` i `standalone-folder` (start w `Analyze` z pustą sesją, `aria-disabled="true"` na kartach Live),
  - automatyczna warstwa `ANALYTIC MODEL` i komunikat przy kliknięciu punktu bez pola modu (Decyzja 2B), `unsupported` / `APPROXIMATE (Client)` dla sztywności, ograniczone masowe ładowanie modów `FMVP v5` (Call E),
  - `buildModelTree` (gałąź skrótów `Results` + `StageResultLink`), brak `resultContextIsCurrent` wipe, brak trwałych `contract gap`, naprawa `Hysteresis` `SelectionRef`, oraz testy renderowania każdego z 6 modułów `analysis-*`.
- **Backend Rust:** utrzymanie **55/55** testów (`trajectory_postprocessing` 9/9 + `analysis::results` 46/46) + nowe testy dla:
  - run-scoped / bezsesyjnych binarnych pól `FMVP v5` i siatek `FMMT v2` (w tym walidacji siatki względem **siatki danego biegu**, nie aktywnej sesji),
  - bezsesyjnych endpointów histerezy (`loops`, `branches`, `minor_loops`, metryki, snapshoty bez `require_current_live_artifact_dir`),
  - mostkowania `/v2/persistence/projects/{project_id}/runs/{run_id}` w `results.rs`,
  - bezsesyjnego odczytu/zapisu sidecar `.fullmag-analysis.json`,
  - `GET /v2/workspace/browse` oraz bezsesyjnego `POST /v2/analysis/postprocessing/trajectories/scan-folder` (`< 150 ms`, wykrywanie parametru sweepu, **Call C**: zkanonizowane ścieżki bezwzględne hosta dozwolone; względne `..`, zerwane symlinki i nieczytelne cele odrzucane),
  - `roi_box` w `TrajectoryPipelineSpec` wraz z rozróżnianiem klucza SHA-256 w cache.
  - Po zmianie schematu HTTP: `just docker-dev-codegen` bez ręcznych poprawek w `generated`.

### 7.4 Bramki Modern Web Guidance, WCAG AA i responsywności
- **`tabs`:** pasek zakładek zawsze w 1 wierszu, `[aria-selected="true"]`, poprawny overflow bez zawijania.
- **`toolbar`:** `role="toolbar"`, `aria-orientation="vertical"`, pełna nawigacja klawiaturą strzałkami (`useToolbarRovingFocus`), `aria-pressed`, `aria-disabled`, niezasłaniające tooltipy ortogonalne.
- **`css-layout`:** `0 px` poziomego overflow i zero przycinania etykiet w rozdzielczościach `1440×900`, `1280×800` oraz `900×800`; zweryfikowane `min-inline-size: 0`, `overflow: clip`, `scrollbar-gutter: stable`, `overscroll-behavior: contain`.
- **WCAG AA:** kontrast tekstu ≥ 4.5:1 i kontrolek ≥ 3:1 w **Catppuccin Mocha** i **Catppuccin Latte** (w tym akcentu Mauve `--fm-mauve-text`), `prefers-reduced-motion` i `prefers-reduced-transparency`.

### 7.5 Bramki przeglądarkowe: 1 kontekst WebGL, stabilność Inspectora i przepływy E2E
- **Budżet 1 kontekstu WebGL (`frontend.md` §11):** `countActiveWebGlViewports <= 1` we wszystkich konfiguracjach (`3D View`, `Live 3D + 2D`, `Live 3D + Live Charts`, `Analyze [Dispersion 3D + Analyze 3D]`, `Analyze [Mode A vs B]`), **0** `THREE.WebGLRenderer: Context Lost`, niezerowy drawing buffer po wielokrotnym cyklu `3D View → Analyze → 2D View → Live Charts → 3D View`, **0** błędów konsoli.
- **Stabilność `Selection` Inspectora (`frontend.md` §10):** otwarcie obiektu w `Model Builder` → edycja pola bez zatwierdzania (dirty draft) i przełączenie pod-zakładki `tab:*` → skok do `Analyze` → zmiana 3 modułów na lewej listwie Mauve → powrót do `Selection` zachowuje draft, aktywną pod-zakładkę `tab:*`, pozycję scrolla, fokus i tożsamość węzła bez remountu.
- **Przepływy E2E (Mocha + Latte):**
  1. **Uruchomienie bezsesyjne (`empty-session`) w trybie `Analyze` (Decyzja 1B):** przeglądanie katalogu przez `GET /v2/workspace/browse` → otwarcie zapisanego folderu symulacji **FEM** (renderowanie modu `FMVP v5` na siatce `FMMT v2` w Canvas2D `Analyze 3D` + pełna pętla histerezy bez aktywnej sesji!) ORAZ otwarcie folderu sweepu (≥ 5 plików `.zarr`) → wygenerowanie mapy $P(H_0, f)$ → 1-klikowe otwarcie w `FMR` z dopasowaniem Kittela i zapisem przepisu w `.fullmag-analysis.json`.
  2. **`Model Builder` → żywe łącze COMSOL:** klik `StageResultLink` na etapie (gotowym i w trakcie) → natychmiastowe otwarcie właściwego modułu `Analyze` z załadowanym źródłem, przy nienaruszonym stanie Live `3D View` / `2D View` / `Live Charts`.
  3. **Warstwa `ANALYTIC MODEL` (Decyzja 2B):** otwarcie `Dispersion` z parametrami materiału bez siatki 2D → automatyczna powierzchnia 3D Kalinikos–Slavin + rzut IFC + 2D IFC + kaustyki $\kappa_{\text{IFC}}=0$ z wyraźnym badgem `ANALYTIC MODEL`, rzutem punktów symulacji 1D i jawnym komunikatem przy kliknięciu punktu bez pola modu.
  4. **Linked Brushing i `Mode A vs B`:** klik punktu dyspersji / FMR aktualizuje wewnętrzny `Analyze 3D`/`Analyze 2D` bez zamykania wykresu; rysowanie prostokąta ROI w `Analyze 2D` przekazuje `roi_box` do `Postprocess`; `Mode A vs B` zachowuje proporcję `1:1` dla dysku; przełączanie kart Live w trybie split zamienia `primary ↔ companion` bez zamykania splitu.
