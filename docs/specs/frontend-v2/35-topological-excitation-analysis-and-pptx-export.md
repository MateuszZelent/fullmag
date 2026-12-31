# 35 — Zintegrowana analiza tekstur magnetycznych (`Magnetic Textures`: rdzenie, sieci, falowody, spektroskopia modów i eksport PPTX) w Analyze Studio

- **Status:** Kontrakt wdrożony i rozdzielony na 6 modułów Etapu 3 według [Specyfikacji 36](36-analyze-studio.md#4-katalog-i-mapa-migracji) (`analysis.core-tracking`, `analysis.topological-charge`, `analysis.texture-lattice`, `analysis.waveguide-transport`, `analysis.topological-modes`, `analysis.report-export`) przy zachowaniu wszystkich kontraktów danych, monitorów, API i raportów `.pptx`
- **Data:** 2026-12-30
- **Specyfikacja nadrzędna:** [Projekt architektury analizy tekstur magnetycznych i eksportu PPTX](../../superpowers/specs/2026-12-25-vortex-skyrmion-excitation-analysis-design.md)
- **Plan wdrożenia:** [Plan implementacji Magnetic Textures](../../superpowers/plans/2026-12-25-magnetic-textures-plan.md)
- **Noty fizyczne:** [1080 — Spektroskopia wzbudzeń topologicznych tekstur spinowych](../../physics/1080-topological-spin-texture-excitation-spectroscopy.md), [1081 — Detekcja i śledzenie tekstur magnetycznych](../../physics/1081-magnetic-texture-detection-and-tracking.md), [1082 — Sieci tekstur magnetycznych i dynamika kolektywna](../../physics/1082-magnetic-texture-lattices.md), [1083 — Transport i rozpraszanie fal spinowych w falowodach](../../physics/1083-waveguide-texture-transport-and-scattering.md)
- **Powiązane:** [32 — Moduły analizy wyników (Hybryda A+B)](32-results-analysis-feature-modules.md), [01 — Architektura jądra modułów](01-module-kernel-architecture.md), [09 — CSS Design System](09-css-design-system.md), [16 — Charts/Analysis](16-charts-analysis-module.md), [resource-first-control-room-api-v2.md](../resource-first-control-room-api-v2.md), [capability-matrix-v0.md](../capability-matrix-v0.md)

---

**Zakres po przebudowie (Etap 3–4, 2026-12-30).** Zgodnie ze [Specyfikacją 36](36-analyze-studio.md#4-katalog-i-mapa-migracji)
pięć kart modułu `analysis.magnetic-textures` zostało rozdzielonych na sześć
niezależnych modułów katalogu: `Core Tracking` (`analysis.core-tracking`),
`Topological Charge` (`analysis.topological-charge`), `Texture Lattice`
(`analysis.texture-lattice`), `Waveguide Transport` (`analysis.waveguide-transport`),
`Topological Modes` (`analysis.topological-modes`) oraz wspólny `Export Report`
(`analysis.report-export`) oparte o współdzieloną domenę
`shared/domain/analysis/magneticTextureInstances.ts`. Nadal obowiązują w pełni
wszystkie kontrakty danych (`fullmag.skyrmion.v1` bez zamiany `null` na `0` i bez
zastępowania wymaganych pól przestrzennych), subskrypcje Live/WebSocket bez
odpytywania, `Fit Thiele`, kryteria sieci/falowodu/modów, trasy API v2 oraz
wymagania ECMA-376 `.pptx` z wiązaniem dokładnych rewizji opisane poniżej.

(spec35-analyze-plugin-manifest)=
## 1. Kontrakt modułu-wtyczki `analysis.magnetic-textures`

Moduł mieści się w katalogu `apps/control-room/src/modules/analysis-magnetic-textures/` i jest rejestrowany deklaratywnie (leniwy `load()`) jako **ósmy moduł core** (`core: true`, `order: 58`) w `ANALYZE_MODULE_REGISTRY` (`CoreAnalyzeModuleId`, `CORE_ANALYZE_MODULE_MANIFESTS`, `CORE_PLUGIN_DIRS`). Łączy w jednym spójnym punkcie wejścia pięć przestrzeni zadaniowych: **`Core`** (detekcja, topologia, śledzenie wielordzeniowe, szwy PBC i zdarzenia), **`Lattice`** (sieci skyrmionów, macierze vorteksów, defekty 5–7 i mody kolektywne), **`Waveguide`** (transport $(s, u)$, kąt Halla GLS, rozpraszanie $T_{ba}/R_{ba}$ i sprzężenie zwrotne `W0`–`W5`), **`Modes`** (spektroskopia cylindryczna `1080`, dychroizm kołowy, odwrotny Thiele, bikoherencja 3MS, Driven-FRC i Floquet) oraz **`Report`** (wieloplatformowy raport ECMA-376 `.pptx` i eksport skryptu Python). Moduł nie importuje żadnego innego modułu `modules/analysis-*` ani `modules/analysis-plots`.

### 1.1. Manifest modułu

```ts
export const MAGNETIC_TEXTURES_MANIFEST: AnalyzeModuleManifest = {
  id: "analysis.magnetic-textures",
  label: "Magnetic Textures",
  icon: Orbit, // lucide-react
  order: 58, // unikalny porzadek miedzy analysis.time-tables (55) i analysis.postprocess (60)
  core: true, // osmy wbudowany modul core w ANALYZE_MODULE_REGISTRY
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "eigen_spectrum",
    "fmr_spectrum",
    "time_trajectory",
    "core_trajectory",
    "stft_spectrogram",
    "folder_sweep_map",
    "folder_overlay_bundle",
  ],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: true,
    defaultSplitMode: "split-2d",
  },
  load: () => import("@/modules/analysis-magnetic-textures/public"),
};
```

### 1.2. Panele, nawigacja kontekstowa i komendy rejestru poleceń

| Slot / Zakres | Komponent / ID | Odpowiedzialność |
|---|---|---|
| `LeftPanel` | `MagneticTexturesLeftPanel` | Wybór źródła i stanu równowagi, przełącznik `Follow live` / `Inspect frame`, pasek inwariantów $(Q, P, C, W, \gamma_{\mathrm{hel}}, r_{\mathrm{core}}, E_{\mathrm{core}})$, filtr `track_id` i liczb kwantowych $(n_r, m, n_z)$, próg czystości $\Pi_{\min}$ oraz wybór par dubletów $+\lvert m\rvert / -\lvert m\rvert$. |
| `CenterWorkspace` | `MagneticTexturesCenterWorkspace` | Pięć kart domenowych (`Core` \| `Lattice` \| `Waveguide` \| `Modes` \| `Report`), z dwukierunkową synchronizacją wykres $\leftrightarrow$ klatka/trajektoria/mod oraz delegacją widoków 2D/3D/A–B do współdzielonego `SpatialModeViewerPane`. |
| `RightToolPanels[0]` | `classifier` (`Detector & Classifier`) | Konfiguracja przekroju `TextureSupportV1`, metody środka $\mathbf{R}_0$, pierścienia $[R_{\min}, R_{\max}]$, $M_{\max}$, lokalnej bazy stycznej ($\tilde{\psi}$ z maskowaniem biegunów $\theta_0 \in \{0, \pi\}$ vs $\tilde{m}_z$), progu $\Pi_{\min}$ i kryterium `Standing`. |
| `RightToolPanels[1]` | `dynamics` (`Dynamics, Thiele & 3MS`) | Ustawienia śledzenia i bramkowania PBC, okna Savitzky–Golay i identyfikowalności równania Thielego, okno Hilberta, parametry segmentacji bikoherencji Welcha $b^2(f_1, f_2)$ z ochroną przed wspólnym napędem RF oraz wybór sektorów Floqueta. |
| `RightToolPanels[2]` | `spatial` (`2D/3D Overlay`) | Sterowanie nakładkami `TextureOverlaySpec` na wspólnym `SpatialModeViewerPane` (`StandalonePlanarFieldViewer` + `StandaloneFieldViewport3D`): ślady `track_id`, strzałki prędkości, orbita rdzenia $\mathbf{R}_c(\tau)$, dynamiczna izolinia $m_z(\mathbf{r}, \tau)=0$, pierścienie $r_{\mathrm{core}}/R_{\max}$, tryb `Mode A vs B`. |
| `RightToolPanels[3]` | `export` (`PPTX & Python`) | Uruchamianie dialogu `Export Presentation (.pptx)` (`publication_light` / `presentation_dark`), eksport CSV/JSON/Zarr, kopiowanie odtwarzalnego skryptu Python (`fm.study(...)` + `fullmag.analysis`) oraz podgląd provenance `requested` vs `resolved`. |

Zarejestrowane komendy w jądrze (jeden rejestr poleceń dla ribbonu, menu, skrótów i palety `Ctrl+K`):

- `magnetic-textures.toggle-live-tracks` (`Show texture tracks`) — włącza lub ukrywa nakładkę `TextureTracksLayer` w żywym `3D View` oraz warstwę `fieldOverlayContent` w żywym `2D View` (`FieldMapModule`), bez zmiany harmonogramu solvera.
- `magnetic-textures.classify-modes` — klasyfikuje mody aktywnego zbioru danych względem wykrytego lub wskazanego środka tekstury $\mathbf{R}_0$.
- `magnetic-textures.compare-doublet` — otwiera wybraną parę $+|m| / -|m|$ (lub dwie interpretacje A/B) w trybie `Mode A vs B` współdzielonego `SpatialModeViewerPane`.
- `magnetic-textures.fit-thiele` — uruchamia dopasowanie odwrotne równania Thielego z kontrolą skali siły ($G_z(Q)$ lub skalibrowane $\mathbf{F}_{\mathrm{ext}}$) i macierzy uwarunkowania.
- `magnetic-textures.compute-bicoherence` — wylicza znormalizowaną bikoherencję trójmagnonową $b^2(f_1, f_2)$ z testem wykluczającym pozorne sprzężenie od wspólnego wymuszenia RF.
- `magnetic-textures.export-pptx` — otwiera dialog i wykonuje zweryfikowany eksport raportu `.pptx`.

### 1.3. Zależności, zakaz importów krzyżowych i zakaz `SavedResultsPlaybackViewport`

- Dozwolone importy: `@/kernel/analysis`, `@/kernel/api/*`, `@/kernel/resources/*`, `@/shared/domain/analysis/*`, `@/shared/charts/*`, `@/shared/export-3d`, `@/shared/ui/*`.
- Zabronione importy: wszelkie bezpośrednie importy z `modules/analysis-eigensolve`, `modules/analysis-resonance`, `modules/analysis-postprocess`, `modules/analysis-dispersion`, `modules/analysis-hysteresis`, `modules/analysis-time-tables`, `modules/analysis-runs`, `modules/analysis-plots`.
- **Bezwzględny zakaz używania wycofanego `SavedResultsPlaybackViewport`:** cała inspekcja zapisanych klatek, przekrojów, śladów i modów 2D/3D offline w `Analyze Studio` odbywa się wyłącznie przez `SpatialModeViewerPane` (`StandalonePlanarFieldViewer` dla `Analyze 2D` oraz `StandaloneFieldViewport3D` dla `Analyze 3D` i `Mode A vs B`), sterowany przez `ActiveResultFieldRef` + `TextureOverlaySpec`. Żywe widoki `Viewport3DModule` i `FieldMapModule` pozostają wyłącznie Live.
- Czyste modele domenowe (bez Reacta i bez WebGL): `apps/control-room/src/shared/domain/analysis/topologicalModes.ts` (projekcja biegunowa $(r, \varphi)$, klasyfikacja lokalna i adapter zgodności `fullmag.skyrmion.v1`) oraz `apps/control-room/src/shared/domain/analysis/textureOverlay.ts` (transformacje przekrój $\leftrightarrow$ świat 3D/2D z przerwami na szwach PBC).

---

(spec35-polar-and-multiplet-visualizations)=
## 2. Pięć przestrzeni roboczych i wizualizacje naukowe

Wszystkie wizualizacje używają wyłącznie tokenów `--fm-*` (Catppuccin Mocha dla trybu ciemnego i Latte dla jasnego), cyfr tabelarycznych (`tabular-nums`), kursywy szeryfowej dla symboli fizycznych oraz czcionki monospace wyłącznie dla identyfikatorów i ścieżek. **Zero dodatkowych kontekstów WebGL** (`isWebGlViewportModule` pozostaje prawdą wyłącznie dla `"viewport-3d"`).

### 2.1. Pasek inwariantów i pięć kart domenowych (`Core`, `Lattice`, `Waveguide`, `Modes`, `Report`)

Stale widoczny nagłówek prezentuje zweryfikowane wielkości z pigułką stanu (`Qualified` / `Diagnostic` / `Unavailable`): ładunek $Q$ z poziomem zaufania `TopologicalChargeTrust` (`0940`), polaryzację $P$, cyrkulację $C$, wirowość $W$, helikalność $\gamma_{\mathrm{hel}}$, klasę tekstury (`Vortex`, `Antivortex`, `Néel Skyrmion`, `Bloch Skyrmion`, `Antiskyrmion`, `Bimeron`, `Skyrmionium`, `Multi-Core / Lattice`), środek $\mathbf{R}_0$, promień $r_{\mathrm{core}}$ i energię lokalną $E_{\mathrm{core}}$.

1. **`Core` (`1081`):** podwidoki `Overview`, `Topology`, `Tracking & Events`, `Morphology`, `Dynamics` — trajektorie wielordzeniowe $\mathbf{R}_i(t)$ (zwinięte i rozwinięte PBC), prędkości $\mathbf{v}_i(t)$, profile grubościowe $Q(z)$ i pochylenie tub 3D, dziennik zdarzeń (`pair_creation`, `pair_annihilation`, `polarity_switch`, `edge_escape`) z audytowalną korektą powiązań oraz bezstratne odtwarzanie archiwów `fullmag.skyrmion.v1` (w tym benchmarku FeGe, 151 próbek warstwy 15).
2. **`Lattice` (`1082`):** mapa Canvas2D komórek Voronoia i triangulacji Delaunaya z oznaczeniem par dysklinacji 5–7 i wyłączeniem brzegu, metryki porządku $\lvert\langle\psi_6\rangle\rvert$, $\langle\lvert\psi_6\rvert\rangle$, $\lvert\langle\psi_4\rangle\rvert$, korelacja par $g(r)$, czynnik struktury $S_R(\mathbf{k})$, separacja dryfu/obrotu/odkształcenia afinicznego oraz widma kolektywne i MSD.
3. **`Waveguide` (`1083`):** mapa czasoprzestrzenna $x\text{–}t$, trajektoria krzywoliniowa $(s(t), u(t))$ z prześwitem do krawędzi $d_{\mathrm{edge}}(t)$, plakietka kwalifikowanego kąta Halla GLS `skyrmion_hall_angle.v1`, widma transmisji i odbicia $T_{ba}(f), R_{ba}(f)$ z kontrolą uwarunkowania rozkładu wielopłaszczyznowego oraz zsynchronizowany kursor protokołu sprzężenia zwrotnego `W0`–`W5`.
4. **`Modes` (`1080`):** mapa rozwinięcia biegunowego $(r, \varphi)$, profil radialny $|c_m(r)|$ i widmo wag $w_m$, parabola multipletów $f(n_r, m)$ oraz trzy podkarty reżimów (`Eigensolve` \| `Frequency-Driven & Circular Dichroism` \| `Nonlinear, Thiele, 3MS Bicoherence & Floquet`).
5. **`Report`:** konfigurator 7-sekcyjnej prezentacji 16:9 `.pptx`, eksport CSV/JSON/Zarr, porównanie serii wieloparametrowych i generator kompletnego, wykonywalnego skryptu Pythona.

### 2.2. Mapa rozwinięcia biegunowego $(r, \varphi)$ (Canvas2D)

Transformuje 2D cięcie zespolonego modu (z siatki regularnej FDM albo z kwadratury powierzchniowej FEM `FMMT v2` + `FMVP v5`) na współrzędne biegunowe $(r, \varphi) \in [R_{\min}, R_{\max}] \times [-\pi, \pi)$ wokół $\mathbf{R}_0$ na ciągłej lokalnej bazie stycznej z maskowaniem osobliwości biegunowych $\theta_0 \in \{0, \pi\}$:

- oś pozioma: promień $r$ [nm] (z linią $r = r_{\mathrm{core}}$ oraz znacznikami węzłów radialnych $r_1, \dots, r_{n_r}$);
- oś pionowa: kąt azymutalny $\varphi \in [-\pi, \pi)$ [rad];
- przełącznik reprezentacji zsynchronizowany z `SpatialModeViewerPane`: $|\tilde{\mathbf{m}}(r, \varphi)|$ (`inferno`), $\arg(\tilde{\psi}(r, \varphi))$ (`twilight` z maskowaniem małych amplitud), chwilowy fazor $\operatorname{Re}[\tilde{\psi}(r, \varphi)\mathrm{e}^{+\mathrm{i}\tau}]$ (`rdbu`, zsynchronizowany z `AnalysisFieldOverlayPhaseClock`) oraz parametr Stokesa $s_3(r, \varphi)$ (`rdbu`).
- Interakcja: odczyt $(r, \varphi, x, y)$ pod kursorem, przeciąganie okna $[R_{\min}, R_{\max}]$, zero `shadowBlur`/`shadowColor`.

### 2.3. Karta profilu radialnego $c_m(r)$ i widma wag azymutalnych $w_m$ (ECharts)

- **Lewy panel:** $\operatorname{Re} c_{m^*}(r)$, $\operatorname{Im} c_{m^*}(r)$ oraz $|c_{m^*}(r)|$ w funkcji $r$ [nm] ze znacznikami węzłów radialnych ($n_r$) i opcjonalną referencją Bessela oznaczoną plakietką `ANALYTIC MODEL`.
- **Prawy panel:** słupkowe widmo wag $w_m$ dla $m \in [-M_{\max}, +M_{\max}]$, czystość $\Pi_{m^*}$ oraz asymetria rotacyjna $\mathcal{A}_{\mathrm{rot}} = (w_{-|m|} - w_{+|m|})/(w_{+|m|} + w_{-|m|}) \in [-1, +1]$ (`CW` dla $m > 0$ $\leftrightarrow$ `Standing` $\leftrightarrow$ `CCW` dla $m < 0$ w kanonicznej konwencji $\exp(+\mathrm{i}\omega t)$ noty `0700`).

### 2.4. Wykres multipletów i rozszczepienia żyroskopowego $f(n_r, m)$ (ECharts)

- Oś pozioma: liczba azymutalna $m \in \mathbb{Z}$; oś pionowa: częstotliwość $f$ [GHz].
- Gałęzie grupowane po $n_r = 0, 1, 2, \dots$; mody `hybrid_unclassified` ($\Pi_m < 0.70$) oznaczane pustym rombem bez łączenia linią z czystymi gałęziami.
- Kliknięcie klamry rozszczepienia dubletu $\Delta f_{n_r, |m|} = |f_{n_r, +|m|} - f_{n_r, -|m|}|$ wywołuje `magnetic-textures.compare-doublet` i otwiera parę w `Mode A vs B` w `SpatialModeViewerPane` (z proporcją `1:1` dla dysków kołowych).

(spec35-spatial-overlay-and-offline-viewer)=
### 2.5. Nakładki zsynchronizowane w `SpatialModeViewerPane` i w widokach Live

- **Offline / `Analyze Studio`:** `AnalyzeStudioHost` przekazuje `TextureOverlaySpec` do `SpatialModeViewerPane` (`StandalonePlanarFieldViewer` dla `Analyze 2D` oraz `StandaloneFieldViewport3D` dla `Analyze 3D` i `Mode A vs B`), renderując ślady `track_id` z przerwami na szwach PBC, wektory prędkości, chwilową orbitę rdzenia $\mathbf{R}_c(\tau)$, dynamiczną izolinię $m_z(\mathbf{r}, \tau) = 0$ oraz pierścienie $r_{\mathrm{core}}$ i $R_{\max}$ bez tworzenia jakiegokolwiek importu wycofanego `SavedResultsPlaybackViewport`.
- **Live (`3D View` i `2D View`):** `Viewport3DScene` renderuje `TextureTracksLayer` (instancjonowane znaczniki i przyrostowe bufory linii z pełnym `dispose()`), a `FieldMapModule` przekazuje warstwę wektorową przez `fieldOverlayContent` z trafieniem kursora w tolerancji 1 px CSS bez przejmowania gestów kamery.

### 2.6. Trzy podkarty reżimów w zakładce `Modes`

1. **Eigensolve (`modal_eigen`):** iloczyn symplektyczny Kreina, reguły wyboru RF ($\eta_x, \eta_y, \eta_z, \eta_+, \eta_-$), diagnostyka tłumienia Verby–Körbera ($E_\nu, \alpha_{\mathrm{eff}}, Q_{\mathrm{factor}}, \tau_\nu, V_{\mathrm{eff}}/V$ — z jawnym rozdzieleniem $Q_{\mathrm{top}}$ od dobroci rezonansowej $Q_{\mathrm{factor}}$) i śledzenie antyprzecięć $2g$ w podprzestrzeni przekryć niezależnie od permutacji indeksów.
2. **Frequency-Driven & Circular Dichroism (`driven_response` / `Driven-FRC`):** składowe helikalne $\chi_+''(f), \chi_-''(f)$ i dychroizm kołowy $\mathcal{D}_{\mathrm{CD}}(f)$ z pary wymuszeń $(h_x, h_y)$ lub pełnego tensora $2\times 2$, filtry antenowe oraz gałęzie foldoveru Driven-FRC (`0843`) z krzywą grzbietową Slavina–Tiberkevicha $\omega_{\mathrm{NL}}(p) = \omega_0 + Np$.
3. **Nonlinear, Thiele, 3MS Bicoherence & Floquet (`time_trajectory` / `floquet_stability`):** orbita $(X_c(t), Y_c(t))$ i dopasowanie równania Thielego z kontrolą identyfikowalności skali siły, chwilowa częstotliwość Hilberta $f_{\mathrm{inst}}(t)$, mapa bikoherencji $b^2(f_1, f_2)$ z ochroną przed wspólnym wymuszeniem RF, korelacja $E_{\mathrm{core}}(t)$ z przełączaniem $V\text{–}AV$ oraz wykładniki Floqueta $\operatorname{Re}(\lambda_k)$ (`0844`/`0853`).

---

(spec35-modern-web-guidance-compliance)=
## 3. Zgodność z wytycznymi Modern Web Guidance

1. **Izolacja layoutu (`interactions-in-complex-layouts`):** niezależne sekcje `MagneticTexturesCenterWorkspace` stosują `content-visibility: auto; contain-intrinsic-size: auto 320px auto 360px;` z fallbackiem `@supports not (content-visibility: auto) { contain: layout style paint; }`.
2. **Responsywne tabele semantyczne (`responsive-table`):** tabele śladów, zdarzeń i klasyfikacji modów używają `<div tabIndex={0} role="region" aria-labelledby="..."><table><caption id="...">...<thead>...<tbody>...` z `position: sticky` na nagłówkach kolumn i wierszy oraz zapytaniem kontenerowym `@container (width < 560px)` przechodzącym w układ kart.
3. **Karty wyboru bez przesunięć layoutu (`card`):** karty wyboru obiektów, modów i układów `.pptx` (`<article>` / `<label>`) sygnalizują zaznaczenie przez `outline`, kolor `border` i cień z tokenów `--fm-*` bez zmiany `border-width`, `padding` ani `font-weight`.
4. **Standardowy eksport obrazów Canvas2D/ECharts:** wyłącznie wieloprzeglądarkowe `HTMLCanvasElement.toBlob("image/png")`, `echartsInstance.getDataURL({ type: "png", pixelRatio: 2 })` oraz `captureStandaloneViewport3DPng` (bez niestabilnego `canvas-html`).

---

(spec35-openapi-v2-endpoints)=
## 4. Kontrakt OpenAPI v2, subskrypcje Live i inwalidacja WebSocket

Wszystkie komponenty UI korzystają wyłącznie z typowanej fasady `ControlRoomApi` i warstwy `textureResources.ts` wygenerowanych z `openapi-v2.json`. Obowiązuje **zero surowych `fetch()`, zero ręcznych ścieżek `"/v2/..."` poza `src/kernel/api/**`, zero tras `.../previews` oraz zero klienckich pętli odpytywania (`poll`)** — synchronizacja zmian stanu i zakończenia zadań odbywa się przez zdarzenia rewizji na kanale WebSocket `GET /v2/sessions/current/events/ws` oraz odtworzenie migawki HTTP po ponownym połączeniu (`check-api-hygiene.mjs`).

| Metoda i trasa OpenAPI v2 | Schemat żądania / parametry | Schemat odpowiedzi | Przeznaczenie |
|---|---|---|---|
| `GET /v2/sessions/current/analysis/textures` | — | `LiveTexturesAnalysisResourceV2` | Lista aktywnych monitorów `OutputIR::TextureMonitor`, bieżąca rewizja, opóźnienie, liczniki pominięć/luk i możliwości. |
| `POST /v2/sessions/current/analysis/textures/subscriptions` | `CreateTextureSubscriptionRequestV2` | `LiveTextureSubscriptionResourceV2` | Rejestracja subskrypcji strumienia detekcji na istniejącym polu sesji bez modyfikacji harmonogramu solvera (**nigdy** `.../previews`). |
| `DELETE /v2/sessions/current/analysis/textures/subscriptions/{subscription_id}` | `subscription_id` | `DeleteTextureSubscriptionResponseV2` | Zwolnienie subskrypcji strumienia tekstur w bieżącej sesji. |
| `GET /v2/sessions/current/analysis/textures/{monitor_id}/frames/{frame_id}` | `monitor_id, frame_id` | `LiveTextureFrameResourceV2` | Metadane zgodnej pary klatki pola i detekcji z odnośnikami do bloków binarnych nakładki. |
| `GET /v2/sessions/current/events/ws` | WebSocket upgrade | Zdarzenia rewizji i ukończenia zadań | Reaktywna inwalidacja zasobów `textureResources` po zmianie rewizji monitora lub ukończeniu `job_id` (zero pętli odpytywania w UI). |
| `POST /v2/analysis/textures/jobs` | `CreateTextureAnalysisJobRequestV2` | `TextureAnalysisJobResourceV2` (`202 Accepted`) | Asynchroniczne zadanie analizy (`detect`, `track`, `lattice`, `collective`, `waveguide`, `classify_modes`, `thiele_fit`, `bicoherence_3ms`) w nadzorowanym procesie Pythona z kluczem cache SHA-256. |
| `GET /v2/analysis/textures/jobs/{job_id}` | `job_id` | `TextureAnalysisJobResourceV2` | Odczyt stanu zadania, diagnostyki i identyfikatora opublikowanego wyniku `result_id`. |
| `POST /v2/analysis/textures/jobs/{job_id}/cancel` | `job_id` | `TextureAnalysisJobResourceV2` | Bezpieczne anulowanie wyłącznie zadania analizy bez ingerencji w solver. |
| `GET /v2/analysis/textures/results/{result_id}` | `result_id` | `TextureAnalysisResultManifestV2` | Manifest `TextureResultV1`, wersje algorytmów, kompletność, osie, ostrzeżenia, wyniki sieci/falowodu/modów i provenance. |
| `GET /v2/analysis/textures/results/{result_id}/tracks` | stronicowanie / filtr `track_id` | `TextureTracksPageResourceV2` | Stronicowane indeksy i podsumowania trajektorii wielordzeniowych. |
| `GET /v2/analysis/textures/results/{result_id}/events` | filtr zakresu czasu / rodzaju | `TextureEventsPageResourceV2` | Stronicowany dziennik zdarzeń topologicznych (`TextureEventV1`). |
| `GET /v2/analysis/textures/results/{result_id}/blocks/{block_id}` | `result_id, block_id` | Strumień `application/octet-stream` (`FMTB.v1` + SHA-256) | Ciężkie tablice pozycji, konturów, map Voronoia, rozwinięć $(r, \varphi)$, profili $c_m(r)$ i macierzy bikoherencji $b^2(f_1, f_2)$. |
| `POST /v2/analysis/reports/pptx` | `TopologicalPptxExportRequestV2` | `TopologicalPptxExportReceiptV2` | Walidacja manifestu, atomowa generacja ECMA-376 OOXML `.pptx` oraz weryfikacja ZIP/XML/PNG/SHA-256 i notatek prezentera. |
| `GET /v2/analysis/reports/pptx/{report_id}` | `report_id` | Strumień `application/vnd.openxmlformats-officedocument.presentationml.presentation` | Bezpieczne pobranie zweryfikowanego pliku `.pptx` (`Content-Disposition: attachment`). |

Zasób `LiveTextureFrameResourceV2` może zawierać dwa odczyty zegara hosta.
`handoff_unix_ms` odpowiada przyjęciu pola przez monitor przed zapisem
bufora, a `published_at_unix_ms` wstawieniu pomiaru do zasobu subskrypcji.
Nieobecność pola oznacza brak pomiaru. Do obliczeń dynamiki i identyfikacji
próbki służą wyłącznie czas fizyczny, krok, próba i identyfikator klatki.
Porównanie z widokiem wymaga zgodnych zegarów oraz tego samego identyfikatora
nakładki. Luki i ujemne odstępy wykluczają próbkę z pomiaru opóźnienia.

### 4.1. Polityka bezpieczeństwa, urządzeń i błędów

- Ścieżki plików wejściowych i wyjściowych są kanonizowane przez `std::fs::canonicalize`; odrzucane są `..`, symlinki uciekające poza dozwolony korzeń oraz niejawne nadpisanie istniejącego `.pptx` bez `overwrite: true`.
- W Docker DEV zapis `.pptx` oraz sąsiednich artefaktów analizy trafia wyłącznie do zatwierdzonego `FULLMAG_SCRIPT_OUTPUT_DIRECTORY` lub skonfigurowanego storage użytkownika (nigdy do read-only bind mountu źródeł checkoutu).
- Wymuszenie `analysis_device: "gpu"` w v1 kończy się jawną odmową `422` (`forced_gpu_analysis_unsupported_no_cpu_fallback`) bez cichego przejścia na CPU; żądanie `"auto"` zachowuje `requested = "auto"` i `resolved = "cpu"` w provenance.
- Niejednolity krok czasowy $\Delta t_s$ (jitter $> 10^{-6}\Delta t_s$), oś czasu `assumed_1ps` przy żądaniu prędkości w $\mathrm{m/s}$ lub widma w $\mathrm{Hz}$, brak siatki FEM dla `FMVP v5` albo niezgodna rewizja właściciela zwracają typowane kody `400`/`409`/`422`.

---

(spec35-pptx-presentation-exporter)=
## 5. Kontrakt bez-zależnościowego eksportera prezentacji OOXML `.pptx` (ECMA-376)

Eksporter w `packages/fullmag-py/src/fullmag/analysis/pptx_report.py` generuje samowystarczalną prezentację **16:9 (`13.333333" × 7.5"`)** bezpośrednio w standardzie **ECMA-376 PresentationML OOXML** przy użyciu czystej biblioteki standardowej Pythona (`zipfile` + `xml.etree.ElementTree`) oraz rendererów `matplotlib` i `Pillow`. Dzięki temu działa deterministycznie na hoście Linux/WSL, w kontenerze Docker `backend`, na Windows i na klastrach HPC **bez wymagania natywnego `lxml`, bez wymagania Microsoft PowerPoint COM i bez zewnętrznych binariów** (przy zachowaniu opcjonalnych grup `textures = ["scipy>=1.10,<2"]` oraz `reports = ["python-pptx>=1.0,<2", "Pillow>=10,<13", "matplotlib>=3.7,<4"]` w `packages/fullmag-py/pyproject.toml`).

### 5.1. Układ 7 sekcji slajdów

| Nr slajdu | Tytuł / Sekcja | Zawartość wizualna i dane |
|---|---|---|
| **1** | Badanie, konfiguracja i provenance | Nazwa badania, rodzina tekstur, materiał ($M_s, A_{\mathrm{ex}}, K_u, D, \alpha$), geometria, jawny blok wykonania solvera i analizy `requested` vs `resolved` (`backend`, `device`, `precision`, `mode`), commit SHA, znacznik czasu i ID źródła. |
| **2** | Stan równowagi, topologia i detekcja (`Core`) | Mapa 2D $\mathbf{m}_0$ z konturami i numerami `track_id`, profil przekroju $m_z(r)$ lub profil grubościowy $Q(z)$, tabela inwariantów $(Q, \text{trust}, P, C, W, \gamma_{\mathrm{hel}}, \mathbf{R}_0, r_{\mathrm{core}}, E_{\mathrm{core}})$. |
| **3** | Widmo wzbudzeń, multiplety lub struktura (`Modes` / `Lattice`) | Widmo FMR / PSD / $\chi_\pm''(f)$ z dychroizmem kołowym i parabolą multipletów $f(n_r, m)$ oraz opcjonalne zestawienie $g(r)$, $S_R(\mathbf{k})$ i porządku $\psi_6/\psi_4$ dla sieci. |
| **4** | Tabela klasyfikacji modów lub trajektorii | Zbiorcza tabela $(f, n_r, m, n_z, \text{rotacja}, \Pi_m, \mathcal{A}_{\mathrm{rot}}, \eta_{\mathrm{core}}, E_\nu, \alpha_{\mathrm{eff}}, Q_{\mathrm{factor}}, V_{\mathrm{eff}}/V)$ z oznaczeniem `hybrid_unclassified` — automatyczna paginacja po maksymalnie 14 wierszy na slajd. |
| **5+** | Karty głębokiej analizy wybranych modów lub rdzeni (2×2) | Układ 2×2 obejmuje (a) amplitudę $\lvert\tilde{\mathbf{m}}\rvert$ lub mapę Voronoia/toru, (b) fazę `twilight` z maską amplitudy, (c) mapę rozwinięcia biegunowego $(r, \varphi)$ lub profil $(s, u)$, (d) profil radialny $\lvert c_m(r)\rvert$ i widmo wag $w_m$ (oraz opcjonalny kadr `ui_capture`). |
| **N-1** | Dynamika, transport falowodowy, Thiele i 3MS | Trajektorie wielordzeniowe / falowodowe $(X_c, Y_c)$ i $(s, u)$, dopasowanie Thielego $(G_z, \mathcal{M}, \mathcal{D}, \theta_{\mathrm{SkHE}})$, transmisja/odbicie $T_{ba}(f), R_{ba}(f)$, protokół `W0`–`W5`, foldover Driven-FRC, bikoherencja $b^2(f_1, f_2)$ oraz wykładniki Floqueta. |
| **N** | Zakres ważności, ograniczenia i bibliografia | Jawne zestawienie modeli analitycznych (`ANALYTIC MODEL`), estymacji (`APPROXIMATE`), niezweryfikowanych ścieżek (`NOT VERIFIED`), tolerancji siatki/czasu, pustych sekcji pominiętych z powodem oraz bibliografii z DOI. |

### 5.2. Bramki jakości, integralności OOXML i provenance

1. **Atomowa publikacja i weryfikacja ECMA-376:** plik powstaje jako `<output>.staging.<pid>.pptx`, przechodzi wbudowany walidator pakietu OOXML (`[Content_Types].xml`, `_rels/.rels`, `ppt/presentation.xml`, arkusze slajdów `ppt/slides/slide*.xml`, relacje `slide*.xml.rels`, strony notatek `ppt/notesSlides/notesSlide*.xml`, nagłówki wymiarów PNG oraz sumy SHA-256 każdego osadzonego obrazu), po czym jest atomowo publikowany przez `os.replace`.
2. **Ścisły provenance obrazów (`plot_provenance.kind`):**
   - `"ui_capture"` — podpis: *„zrzut widoku UI”* (wyłącznie dla jawnie przekazanego załącznika z widoku aplikacji);
   - `"data_render"` — podpis: *„render z zapisanych danych”* (wygenerowany deterministycznie z artefaktów danych przez Matplotlib/Pillow; nigdy nie oznaczany jako zrzut ekranu).
3. **Notatki prezentera i odtwarzalność:** każdy slajd zawiera w `notesSlide*.xml` komentarz fizyczny, pełny rekord JSON provenance (`source_id`, `run_id`, `stage_id`, `dataset_revision`, `execution.requested/resolved`, `source_sha256`, `plot_provenance`) oraz wykonywalny fragment skryptu Pythona.
4. **Motywy i serie wieloparametrowe:** obsługiwane są motywy `publication_light` (domyślny, białe tło + Catppuccin Latte) oraz `presentation_dark` (Catppuccin Mocha), a także zbiorcze podsumowania serii biegów po prądzie, polu, DMI, częstotliwości lub szerokości toru z odpornością na błąd pojedynczego przypadku.
