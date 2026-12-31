# 32 — Moduły analizy wyników (Results analysis feature modules — Hybryda A+B)

- **Status:** Kontrakt historycznej bazy pluginowej (Hybryda A+B) — **zastąpiony w aktywnym UI przez wieloinstancyjne `Analyze Studio` i `Analytical Model Library` ([Specyfikacja 36](36-analyze-studio.md), ADR 0096, Etapy 1A–4 wdrożone)**; monolityczny `analysis.postprocess` wycofany z aktywnego katalogu z zachowaniem odczytu/migracji starszych ID, tras `/v2/analysis/postprocessing/...` i współdzielonego `SpatialModeViewerPane`.
- **Data:** 2026-12-30
- **Specyfikacja nadrzędna:** [2026-11-26-whole-app-analyze-integration-design.md](../../superpowers/specs/2026-11-26-whole-app-analyze-integration-design.md) oraz [ADR 0096](../../adr/0096-modular-analyze-studio-and-analytical-model-library.md)
- **Plan wdrożenia:** [2026-11-26-whole-app-analyze-integration.md](../../superpowers/plans/2026-11-26-whole-app-analyze-integration.md)
- **Powiązane:** [11 — Explorer](11-explorer-view.md), [13 — Inspector](13-inspector-and-property-editing.md), [16 — Charts/Analysis](16-charts-analysis-module.md), [19 — Module lifecycle](19-feature-flags-module-lifecycle.md), ADR 0011, ADR 0013, ADR 0016, ADR 0022, ADR 0029. **Zastępuje:** ADR 0054.

> **Stan po Etapie 4 (2026-12-30).** [Specyfikacja 36](36-analyze-studio.md) określa
> bieżący, wdrożony interfejs wieloinstancyjny (`Analyze Tree`, stałe 2 ikony lewej
> listwy, wspólny Inspector, `Target Scope`, `Analytical Model Library`, zapis v2).
> [Plan migracji i macierz dowodów](../../architecture/analyze-studio-masterplan.md)
> dokumentuje wyniki odbioru Etapów 1A–4. Monolityczny moduł `analysis.postprocess`
> został wycofany z aktywnego katalogu i akcji ribbonu przy zachowaniu zgodności
> odczytu historycznych rekordów (`analyzeLegacyMigration.ts`), tras API v2 oraz
> bibliotek współdzielonych. Opis Hybrydy A+B poniżej służy jako dokumentacja
> historycznej architektury wyjściowej.
>
> Dokumenty z 26 listopada wskazane w metryce są dostępne w historii repozytorium
> jako [projekt Hybrydy A+B](https://github.com/MateuszZelent/fullmag/blob/f0319e483bc4b73ec8c436dc4c5884c9b56a7f16/docs/superpowers/specs/2026-11-26-whole-app-analyze-integration-design.md)
> i [pierwotny plan](https://github.com/MateuszZelent/fullmag/blob/f0319e483bc4b73ec8c436dc4c5884c9b56a7f16/docs/superpowers/plans/2026-11-26-whole-app-analyze-integration.md).

Specyfikacja opisuje wdrożony kontrakt pluginowy (`apps/control-room/src/kernel/analysis/`), przez który każdy samodzielny moduł analizy dokłada do **`Analyze Studio`** swój lewy panel (`LeftPanel`), widok centralny (`CenterWorkspace`), kontekstowe narzędzia prawej listwy (`RightToolPanels[]`), możliwości przestrzenne oraz komendy — z twardym zakazem krzyżowych importów między wtyczkami i bez mieszania z żywymi widokami `3D View` / `2D View` / `Live Charts`.

## 1. Pojęcia i zastąpienie ADR 0054

| Pojęcie | Znaczenie we wdrożonej architekturze Hybryda A+B |
|---|---|
| Źródło analizy (`AnalysisSource`) | Kanoniczna unia w `AnalysisContextStore`: `active-study` (bieżące badanie, także w trakcie / partial), `saved-run` (zapisany bieg projektu, wynik etapu `stageResultId`, lub konkretny folder symulacji FEM/FDM `folderPath` / `workspaceItemId`), `folder-batch` (cały katalog sweepu / wielu symulacji), `standalone-file` (`.zarr` v2/v3, `.zarr.zip`, `.h5`). |
| Dane pochodne (`DerivedDataset`) | Wynik transformacji `.zarr`/`.h5` lub Folder Batch zarejestrowany w `DerivedDatasetRegistry` (z LRU cache dzierżaw `DerivedPayloadCache`, domyślnie `256 MB`), natychmiast konsumowany przez `Dispersion`, `FMR`, `Eigensolve` i `SpatialModeViewerPane`. |
| Moduł analizy (`AnalyzeModulePlugin`) | Samodzielna, leniwie ładowana wtyczka zarejestrowana w `ANALYZE_MODULE_REGISTRY` (8 modułów core + rozszerzalny slot `+`). **Zastępuje ADR 0054 (`kernel/analysis-modules/`)**: `analysis-postprocess` zastępuje `analysis-time-domain`, `analysis-magnetic-textures` unifikuje detekcję/śledzenie rdzeni, sieci, falowody, spektroskopię modów i raporty `.pptx`, a `analysis-runs` wchłania `results-navigator` i wycofuje legacy `resultsExplorerNodes.ts`. |
| Cienki host (`AnalyzeStudioHost`) | Bezfizyczny gospodarz w `modules/analysis-plots` odpowiedzialny wyłącznie za leniwe ładowanie aktywnego pluginu, izolację `ErrorBoundary`, wspólne sterowanie górnego paska i wyłączny podział Master–Detail (`[Solo \| + 2D \| + 3D \| A vs B]`). |
| Żywe łącza COMSOL | Lekka gałąź skrótów `Model Builder → Results` (`model:results:shortcuts`), per-etapowe `StageResultLink` oraz przyciski `"Open in Analyze → <Module>"` wywołujące atomowe polecenie `analyze.openForSource(...)`. |
| Adapter trwałości (`AnalysisPersistenceAdapter`) | Jednolita warstwa dla zapisanych przepisów, przypiętych widoków i nakładek referencyjnych: w żywej sesji korzysta z istniejącego CRUD `PostprocessingDefinition` (pełna zgodność ze starszymi scenami), a bez sesji (`empty-session` / `standalone-folder` / `project-readonly`) ze sidecar **`.fullmag-analysis.json`** i fallbackiem `workspace.db` / `localStorage`. |

## 2. Manifest modułu (metadane ładowane przy starcie)

Plik `apps/control-room/src/kernel/analysis/analyzeModuleRegistry.ts` nie importuje statycznie kodu żadnego pluginu (`analyzeModuleRegistry.architecture.test.ts` egzekwuje zero statycznych importów `modules/analysis-*`). Kod wtyczki ładuje się leniwie przez `load()`.

```ts
export type CoreAnalyzeModuleId =
  | "analysis.runs"
  | "analysis.dispersion"
  | "analysis.resonance"
  | "analysis.eigensolve"
  | "analysis.hysteresis"
  | "analysis.time-tables"
  | "analysis.magnetic-textures"
  | "analysis.postprocess";

export type AnalyzeModuleId = CoreAnalyzeModuleId | `analysis.${string}`;

export interface AnalyzeSpatialCapabilities {
  readonly supports2D: boolean;
  readonly supports3D: boolean;
  readonly supportsCompareAB: boolean;
  readonly supportsRoiBrushing: boolean;
  readonly defaultSplitMode: "solo" | "split-2d" | "split-3d" | "compare-ab";
}

export interface AnalyzeModuleManifest {
  readonly id: AnalyzeModuleId;
  readonly label: string;
  readonly icon: LucideIcon;
  readonly order: number;
  readonly core: boolean;             // true = 8 wbudowanych; false = opcjonalne w slocie "+"
  readonly acceptsSources: readonly AnalysisSource["kind"][];
  readonly acceptsDatasetKinds: readonly AnalysisDatasetKind[];
  readonly supportsBatchFolder: boolean;
  readonly spatialCapabilities: AnalyzeSpatialCapabilities;
  readonly load: () => Promise<{ readonly default: AnalyzeModulePlugin }>;
}
```

## 3. Kod modułu-wtyczki (`AnalyzeModulePlugin`)

```ts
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
```

### 8 wbudowanych modułów core + rozszerzalny slot `+`

| Moduł (`modules/analysis-*`) | ID (`order`) | Zakres i kluczowe instrumenty | Prawe narzędzia (`RightToolPanels[]`) |
|---|---|---|---|
| `modules/analysis-runs` | `analysis.runs` (`10`) | Wchłania `results-navigator`; jednolita płaska półka Current + Saved + Project Runs + Folder Batches + `.zarr`/`.h5`, `DirectoryBrowserDialog` (`GET /v2/workspace/browse` + ścieżka bezwzględna + ostatnie foldery + Tauri), `[+ Compare]` (max 4), zwijane `Provenance`. | `Run Summary` \| `Compare & Refs` \| `Saved Recipes` \| `Export & Provenance` |
| `modules/analysis-dispersion` | `analysis.dispersion` (`20`) | Obrotowa powierzchnia 3D $f(k_z, k_y)$ na Z-sorted Canvas2D (`0` WebGL) + rzut IFC + ROI + $f_0$ + 3 reżimy + PSSW $n=1$ + gizmo; sprzężony 2D IFC + $\mathbf{v}_g$ (ciągłe w $k=0$) + automatyczny detektor kaustyk $\kappa_{\text{IFC}}=0$ + DMI $f(-\mathbf{k})$; przekrój 1D + $S(k,f)$; automatyczna warstwa **`ANALYTIC MODEL`** Kalinikos–Slavin z rzutem punktów 1D (Decyzja 2B). | `Dispersion & KS` \| `IFC & Caustics` \| `2D/3D Mode` \| `Export & Python` |
| `modules/analysis-resonance` | `analysis.resonance` (`30`) | Rozdzielone $\chi''(f)$ i $\chi'(f)$ + $P_{\text{abs}}$ + $\arg\chi$; wirtualna antena TetraX / $\mu$-BLS (`Uniform \| Microstrip \| CPW \| μ-BLS`); inline A/B fit Lorentz/Dyson; mapa 2D $P(H_0,f)$ / lock-in $dP/dH$ + Kittel (`ANALYTIC MODEL`); $\Delta f(f)$ Gilbert $\alpha$ + TMS. | `FMR & Fits` \| `Antenna / μ-BLS` \| `2D/3D Mode` \| `Export & Python` |
| `modules/analysis-eigensolve` | `analysis.eigensolve` (`40`) | Sortowalny Visual Mode Thumbnail Strip (`f \| η_ν \| V_eff/V \| α_eff`); rozbieżny znakowy wykres sztywności $\Delta E_{\nu,I}$ (`unsupported` lub **`APPROXIMATE (Client)`** bez fałszywych słupków 0–100%); klikalna macierz przekrycia $N\times N$ → `Mode A vs B` ($2g$); ograniczone LRU masowe ładowanie `FMVP v5` z paskiem postępu (Call E); $\mathcal{E}_\nu, V_{\text{eff}}/V, \tau_\nu, L_{\text{dec}}$. | `Mode & Stiffness` \| `Overlap & A/B` \| `2D/3D Mode` \| `Export & Python` |
| `modules/analysis-hysteresis` | `analysis.hysteresis` (`50`) | Bezsesyjna histereza $M(H)$ (`loops`, `branches`, `minor-loops`, $H_c^\pm, M_r^\pm, H_{\text{sat}}$) + nienażywo archiwalne przebiegi skalarne $E(t)/\langle\mathbf{m}(t)\rangle$; wiązanie wprost z `AnalysisContextStore` (usunięcie błędu `SelectionRef`); klik punktu $H_i$ aktualizuje stan domenowy w `Analyze 2D`/`Analyze 3D`. | `Loop & Branches` \| `Field State 2D/3D` \| `Compare Runs` \| `Export & Python` |
| `modules/analysis-time-tables` | `analysis.time-tables` (`55`) | Przebiegi czasowe i tabele skalarne z zapisanych etapów, serii folderowych oraz aktywnego badania (`saved_scalar_trace`, `time_trajectory`, `hysteresis_loop`), filtrowanie kolumn, synchronizacja kursora czasu i eksport CSV/Python bez mieszania z żywym `Live Charts`. | `Series & Columns` \| `Cursor & Window` \| `Compare Runs` \| `Export & Python` |
| `modules/analysis-magnetic-textures` | `analysis.magnetic-textures` (`58`) | Zintegrowany moduł tekstur magnetycznych (`label: "Magnetic Textures"`, `core: true`, `order: 58`, noty `1080`–`1083`, specyfikacja `35`) łączący 5 kontekstowych przestrzeni: **`Core`** (inwarianty $Q, P, C, W, \gamma_{\text{hel}}$, śledzenie wielordzeniowe, szwy PBC, zdarzenia $V\text{–}AV$, odtworzenie `fullmag.skyrmion.v1`), **`Lattice`** (Voronoi/Delaunay, $\psi_6/\psi_4$, defekty 5–7, $g(r)$, $S_R(\mathbf{k})$, widma kolektywne), **`Waveguide`** (współrzędne $(s, u)$, kąt Halla GLS, rozpraszanie $T_{ba}/R_{ba}$, protokół `W0`–`W5`), **`Modes`** (mapa biegunowa $(r, \varphi)$, harmoniczne $(n_r, m, n_z)$, dychroizm kołowy $\mathcal{D}_{\text{CD}}$, odwrotny Thiele, bikoherencja 3MS, Driven-FRC/Floquet) i **`Report`** (eksport ECMA-376 16:9 `.pptx` bez `lxml`/COM, skrypt Python). Cała inspekcja klatek i nakładek 2D/3D offline deleguje wyłącznie do `SpatialModeViewerPane` (`StandalonePlanarFieldViewer` + `StandaloneFieldViewport3D`). | `Detector & Classifier` \| `Dynamics, Thiele & 3MS` \| `2D/3D Overlay` \| `PPTX & Python` |
| `modules/analysis-postprocess` | `analysis.postprocess` (`60`) | Zastępuje `analysis-time-domain`; pojedynczy `.zarr`/`.h5` (`< 50 ms` inspect, `[t₀, t₁]`, baseline, absorber + `roi_box`, okno, zero-pad, 5 transformacji `rustfft`, klikalny pik → `TrajectoryModeSlice2D`, 1-klik handoff do `Dispersion`/`FMR`, eksport Python `zarr`/`h5py`) + **Folder Batch Recipe Runner** (`P(param, f)` sweep map i `Multi-Run Curve Overlay` z `concurrency = 2..4`, `AbortController`, cache SHA-256 i odpornością na częściowe błędy). | `Pipeline & Window` \| `Transform & Batch` \| `2D/3D Mode` \| `Export & Python (zarr/h5py)` |
| Slot `+` (`OPTIONAL_ANALYZE_MANIFESTS`) | `analysis.transmission`, `analysis.magnon-optics`, `analysis.nonlinear-sto` | Opcjonalne wtyczki włączane dynamicznie w popoverze `+` na lewej listwie Mauve (`toggleOptionalModule`), bez żadnych zmian w powłoce. | Deklarowane przez wtyczkę |

## 4. Cykl życia i bezsesyjne uruchamianie (Decyzja 1B)

1. **Start powłoki:** `ANALYZE_MODULE_REGISTRY` rejestruje lekkie manifesty 8 modułów core oraz `OPTIONAL_ANALYZE_MANIFESTS` (`core: false`, wyłączone domyślnie). Kod wtyczek nie jest ładowany.
2. **4 spójne tryby `WorkspaceShell` (`workspaceSessionMode`):** `live-session`, `empty-session` (uruchomienie Fullmag bez sesji wprost w `Analyze`!), `project-readonly`, `standalone-folder`. Zlikwidowano ślepe powłoki `SavedResultsWorkspaceShell` i `ProjectWorkspaceShell` (*„Field preview is not available yet”*).
3. **Skok do analizy:** Kliknięcie `StageResultLink` / skrótu `Model Builder → Results` / otwarcie folderu ze Start screenu wywołuje atomowe `analyze.openForSource(...)`, które wiąże `AnalysisContextStore`, aktywuje zakładkę `Analyze` i zawiesza ewentualny Live split bez utraty draftów `Selection`.
4. **Leniwe ładowanie i izolacja błędów:** `AnalyzeStudioHost` oraz `AnalyzeLeftPanelHost` / `AnalyzeRightToolOutlet` wywołują `ANALYZE_MODULE_REGISTRY.loadPlugin(activeModuleId)` (pojedynczy lot w pamięci podręcznej) w niezależnych granicach `ErrorBoundary`.
5. **Zwolnienie zasobów:** Przełączenie modułu zwalnia instancje ECharts odmontowanego widoku; bufory `DerivedPayloadCache` podlegają limitowi LRU `dispose`; jedyny kontekst WebGL (`viewport-3d`) nigdy nie jest duplikowany.

## 5. Główny obszar, pojedynczy system splitu i izolacja 2D/3D (Call A)

- `viewport-main` (`ViewportTabHost`) prezentuje jednowierszowo widoczne etykiety: **`3D View` (Blue) | `2D View` (Teal) | `Live Charts` (Green) | `Analyze` (Mauve)**.
- **`ViewportTabHost` obsługuje wyłącznie podziały Live:** `CURATED_SPLIT_PRESETS` zawiera tylko pary `3D + 2D`, `3D + Live Charts`, `2D + Live Charts`. Wybór zakładki będącej aktualnym companionem zamienia miejscami `primary ↔ companion` (`LayoutController.validCompanion`), a przejście na `Analyze` zawiesza companion w `suspendedViewportCompanion` i przywraca go po powrocie na kartę Live.
- **`viewport-3d` i `field-map` są w 100% czysto Live:** Wycofano `SavedResultsPlaybackViewport` i wszelkie przejmowanie `3D View` przez postprocessing (ponowne podpinanie `SavedResultsPlaybackViewport` w `Viewport3DModule` lub w modułach analizy jest zabronione); naprawiono reaktywność `FieldMapModule` w trybie companion (z zachowaniem nietkniętego `PlanarToolbar`).
- **`AnalyzeStudioHost` jest wyłącznym właścicielem podziału Master–Detail (`[Solo | + 2D | + 3D | A vs B]`):** Po prawej stronie pojedynczego paska górnego (tylko w `Analyze`) montuje `AnalyzeTopBarControls` (`[Charts | Analyze 2D | Analyze 3D]` + `[Solo | + 2D | + 3D | A vs B]`).
- **`SpatialModeViewerPane` (`StandalonePlanarFieldViewer` + `StandaloneFieldViewport3D`, zero dodatkowych kontekstów WebGL poza wspólnym budżetem):** Stanowi jedyną powierzchnię inspekcji klatek, przekrojów i nakładek 2D/3D offline w `Analyze Studio` (w tym śladów rdzeni, izolinii $m_z = 0$ oraz orbit modów przez `TextureOverlaySpec`). Renderuje `ActiveResultFieldRef` dla regularnych siatek **FDM / Zarr** oraz niestrukturalnych siatek powierzchniowych **FEM (`FMMT v2` + `FMVP v5`)** w trybach `Analyze 2D` (cięcie + linie węzłowe `marchingSquares` + cięciwa 1D + pędzel `roi_box`), `Analyze 3D` (projektor napędzany `AnalysisFieldOverlayPhaseClock`) oraz `Mode A vs B` (ścisła proporcja `1:1` dla dysków).

## 6. Słownik stanów i etykiety pochodzenia (Spec §7 + Decyzja 2B)

Wspólny komponent `AnalyzeStateNotice` (`modules/analysis-plots/components/AnalyzeStateNotice.tsx`) obsługuje:

| Stan / Plakietka | Źródło | Zachowanie |
|---|---|---|
| `loading` | Ładowanie zasobu lub wtyczki | Cel ładowania w treści; poprzednie dane nie udają bieżących |
| `partial` | Trwający etap (`active-study` running) lub częściowy wynik batcha | Baner `Partial`; serie nie są opisywane jako pełne pasma |
| `stale` | Rewizja modelu ≠ rewizja wyniku | Dane widoczne z akcją ponownego przeliczenia |
| `missing` | Brak pliku/pola dla punktu | Jawny komunikat braku (nigdy zero ani sfałszowany wykres) |
| `incompatible` | Niezgodna siatka lub tożsamość | Jawne wskazanie niezgodności |
| `unsupported` | Brak wsparcia solvera (np. sztywność per-oddziaływanie) | Stan nieaktywny/informacyjny z powodem |
| `error` | Błąd zasobu lub granicy wtyczki | Jedno zdanie w panelu + ponowienie; reszta modułów działa dalej |
| **`ANALYTIC MODEL`** | Automatyczne powierzchnie/krzywe z parametrów materiału (Kalinikos–Slavin + DMI, Kittel, Gilbert) | Zawsze jawna plakietka + przełącznik warstwy + komunikat przy kliknięciu punktu bez pola modu |
| **`APPROXIMATE (Client)`** | Opcjonalna przybliżona estymacja kliencka (np. gęstość energii modu) | Zawsze oddzielona od wyników solvera |

## 7. Bezsesyjne zasoby backendu i trwałość (Decyzja 1B + Call C)

Po stronie `crates/fullmag-api` wdrożono pełny zestaw bezsesyjnych tras (obok kompatybilnościowych aliasów `/v2/sessions/current/...`):

```text
GET      /v2/workspace/browse?path=...
GET      /v2/analysis/postprocessing/trajectories/list
POST     /v2/analysis/postprocessing/trajectories/inspect
POST     /v2/analysis/postprocessing/trajectories/run          (z opcjonalnym roi_box: [x0, x1, y0, y1])
POST     /v2/analysis/postprocessing/trajectories/fem-mode     (binarny mod FEM przy wybranej częstotliwości)
POST     /v2/analysis/postprocessing/trajectories/scan-folder  (< 150 ms, auto-wykrywanie sweepu)
GET      /v2/analysis/runs/{run_id}/datasets                   (?folder_path=...&project_id=...)
GET      /v2/analysis/runs/{run_id}/fields/{quantity_id}/samples/vector  (FMVP v5, walidacja wobec siatki biegu)
GET      /v2/analysis/runs/{run_id}/fields/{quantity_id}/mesh            (FMMT v2)
GET      /v2/analysis/runs/{run_id}/hysteresis/{stage_id}/{points,metrics,branches,minor-loops,steps/{point_id}}
GET/PUT  /v2/analysis/persistence/sidecar?folder_path=...      (.fullmag-analysis.json)
POST     /v2/analysis/textures/jobs                            (202 Accepted: detect, track, lattice, collective, waveguide, classify_modes, thiele_fit, bicoherence_3ms)
GET      /v2/analysis/textures/jobs/{job_id}                   (stan zadania; inwalidacja przez GET /v2/sessions/current/events/ws, zero pętli odpytywania w UI)
POST     /v2/analysis/textures/jobs/{job_id}/cancel
GET      /v2/analysis/textures/results/{result_id}             (oraz /tracks, /events, /blocks/{block_id})
POST     /v2/analysis/reports/pptx                             (atomowy eksport ECMA-376 OOXML 16:9 bez lxml/COM)
GET      /v2/analysis/reports/pptx/{report_id}                 (binarne pobranie zweryfikowanego pliku .pptx)
GET      /v2/sessions/current/analysis/textures                (aktywne monitory OutputIR::TextureMonitor, rewizje i luki)
POST/DEL /v2/sessions/current/analysis/textures/subscriptions  (subskrypcja strumienia live; trasy .../previews są zabronione)
GET      /v2/sessions/current/analysis/textures/{monitor_id}/frames/{frame_id}
```

Dla etapowych trajektorii Zarr Postprocess używa rzeczywistych czasów klatek.
Czyta oś pola, indeks próbek lub kolumnę czasu tabeli tego samego etapu, jeśli
liczba wierszy zgadza się z liczbą klatek. W dalszej kolejności używa zadeklarowanego
odstępu. Odpowiedź oznacza brak fizycznego czasu jako `assumed_1ps`.

`fem-mode` odpowiada binarnie. Pierwsze cztery bajty to długość FMMT v2
jako `u32` little-endian. Za topologią znajduje się FMVP v5 z jawnymi
indeksami magnetycznych węzłów i sześcioma wartościami
`Re(mx), Im(mx), Re(my), Im(my), Re(mz), Im(mz)` na węzeł.
Identyfikator topologii wiąże wartości z kolejnością siatki. Nowe zapisy FEM
zawierają siatkę w katalogu etapu Zarr. Starsze zapisane wyniki mogą użyć siatki
z metadanych przypiętej próby, jeśli odcisk topologii jest zgodny. Archiwum bez
odpowiadającej siatki nadal obsługuje widmo czasowe. Zasób modu zwraca wtedy
konflikt z informacją o brakującej geometrii.


- **Polityka ścieżek (Call C):** Akceptowane są jawne, zkanonizowane ścieżki bezwzględne na hoście (`std::fs::canonicalize`, spójnie z `workspace_items.rs`); względne `..`, zerwane dowiązania symboliczne oraz nieczytelne lub błędne typy ścieżek są odrzucane (`400`/`403`).
- **Mostkowanie projektów:** `results.rs::load_result_indices_for_run` obsługuje również `/v2/persistence/projects/{project_id}/runs/{run_id}` (`study-results`, `solution-sets`) z `capabilities.comparison = true` przy >1 biegu.
- **Trwałość (`AnalysisPersistenceAdapter`):** W sesji live używa `/v2/sessions/current/analysis/postprocessing/definitions`; poza sesją zapisuje `SavedAnalysisRecord` w `.fullmag-analysis.json` (z fallbackiem `workspace.db` / `localStorage`).

## 8. Reguły dla autorów modułów-wtyczek

- **Zero krzyżowych importów:** Moduł `modules/analysis-<x>` importuje wyłącznie z `@/kernel/analysis`, `@/shared/domain/analysis/*`, `@/shared/charts/*`, `@/shared/ui/*` — nigdy z innego `modules/analysis-*` ani z `modules/analysis-plots`.
- **Tylko typowany transport:** Zero `fetch()` i zero ręcznych ścieżek `"/v2/"` (`scripts/check-api-hygiene.mjs` musi przejść bez ostrzeżeń).
- **Zero dodatkowych kontekstów WebGL:** Powierzchnie 3D w modułach analizy używają Canvas2D (`isWebGlViewportModule` wyłącznie dla `"viewport-3d"`).
- **Tylko tokeny `--fm-*`:** Zero surowych wartości hex/rgb, zero `shadowBlur`/`shadowColor`, zero `[data-state="active"]`, zero `Math.min/max(...arr)`.
- **Uczciwość danych:** Referencje analityczne zawsze oznaczone `ANALYTIC MODEL`; brak wsparcia solvera oznaczony `unsupported` lub `APPROXIMATE (Client)`; przypisanie modów do gałęzi zawsze z trackingu, nigdy po surowej kolejności indeksów.

## 9. Historyczne bramki odbioru Hybrydy A+B

- `analyzeModuleRegistry.architecture.test.ts`: brak importów pluginów w `AnalyzeStudioHost`, brak krzyżowych importów między 8 pluginami core (`CORE_ANALYZE_MODULE_MANIFESTS`, `CoreAnalyzeModuleId`, `CORE_PLUGIN_DIRS`), brak statycznych importów w `analyzeModuleRegistry.ts`, Live-only `CURATED_SPLIT_PRESETS` i `isWebGlViewportModule("viewport-3d")`, brak odwołań do wycofanego `SavedResultsPlaybackViewport`, dynamiczna rejestracja/leniwe ładowanie opcjonalnego pluginu bez zmian w powłoce.
- `liveChartsOwnershipArchitecture.test.ts` oraz `inspectorDesignSystemContract.test.ts`: 100% PASS.
- `node scripts/check-api-hygiene.mjs`: 0 naruszeń.
- Backend Rust (`cargo check` + `cargo test`): `trajectory_postprocessing`, `sessionless_data` i `router_v2::handlers::analysis::results::` 100% PASS.
- Kwalifikacja przeglądarkowa (Docker DEV): 1 kontekst WebGL (`<= 1`), niezerowy drawing buffer po wielokrotnym przełączaniu `3D View ↔ Analyze ↔ 2D View ↔ Live Charts`, brak remountu/utraty draftów `Selection` i pod-zakładek `tab:*`, 0 px overflow dla `1440×900`, `1280×800`, `900×800` w Catppuccin Mocha i Latte.

## 10. Kontrakt 2-strefowej Prawej Listwy i Stylu Inspectora

Prawa listwa ikon (`WorkspaceSideRail side="right"`) ma stałą anatomię 2 stref rozdzielonych `<hr class="fm-rail-sep" />` (z `role="toolbar" aria-orientation="vertical"`, `useToolbarRovingFocus` i ortogonalnymi tooltipami):

1. **Strefa 1 (Globalna, zawsze obecna):** `Selection` (wraz z dynamicznymi pod-zakładkami obiektu `tab:*`) pozostaje zawsze zamontowane w `InspectorContexts.tsx` przez `forceMount` + `hidden` + `inert` (zachowanie draftów, scrolla i fokusu).
2. **Strefa 2 (Kontekstowa):**
   - Na zakładkach Live (`3D View` / `2D View` / `Live Charts`) zachowuje istniejące `3D View` i `Export` (Call D).
   - Wyłącznie w `Analyze` przełącza się na zestaw Mauve `RightToolPanels[]` aktywnego modułu (`AnalyzeRightToolOutlet`).

Wszystkie panele Inspectora (w tym `ModeVisualizationOverviewPanel`, oparty na `VisualizationTargetInspectorPanel` i `InspectorOverviewFrame`, sterujący teraz `AnalysisContextStore.activeResultFieldRef`) zachowują spójny styl systemu projektowego: kompaktowe `InspectorGroup`, brak `InspectorSection`, brak surowych `<select>`/`<input>`, i weryfikację przez `inspectorDesignSystemContract.test.ts`. Wycofano ściśnięte 190–220 px mini-wykresy z legacy `results.*` Inspectorów (zastąpione kartą podsumowania ≤ 4 fakty + CTA `"Open in Analyze → <Module>"`), lokalną pętlę `rAF` `ModeHarmonicPhaseControls` oraz 14-wierszowy `FrequencyDomainModeDisplayControls`.
