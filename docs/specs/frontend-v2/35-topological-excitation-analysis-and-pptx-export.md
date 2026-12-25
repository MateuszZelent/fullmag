# 35 — Analiza wzbudzeń topologicznych (vorteksy i skyrmiony) oraz eksport PPTX w Analyze Studio

- **Status:** Planowany kontrakt — dokumentacja do zatwierdzenia przed implementacją
- **Data:** 2026-12-25
- **Specyfikacja nadrzędna:** [Projekt narzędzi analizy wzbudzeń vorteksów i skyrmionów](../../superpowers/specs/2026-12-25-vortex-skyrmion-excitation-analysis-design.md)
- **Nota fizyczna:** [1080 — Spektroskopia wzbudzeń topologicznych tekstur spinowych](../../physics/1080-topological-spin-texture-excitation-spectroscopy.md)
- **Powiązane:** [32 — Moduły analizy wyników (Hybryda A+B)](32-results-analysis-feature-modules.md), [01 — Architektura jądra modułów](01-module-kernel-architecture.md), [09 — CSS Design System](09-css-design-system.md), [16 — Charts/Analysis](16-charts-analysis-module.md), [resource-first-control-room-api-v2.md](../resource-first-control-room-api-v2.md)

---

(spec35-analyze-plugin-manifest)=
## 1. Kontrakt modułu-wtyczki `analysis.topological-modes`

Moduł mieści się w katalogu `apps/control-room/src/modules/analysis-topological-modes/` i jest rejestrowany wyłącznie deklaratywnie (leniwy `load()`) w `ANALYZE_MODULE_REGISTRY`. Nie importuje żadnego innego modułu `modules/analysis-*` ani `modules/analysis-plots`.

> **Uwaga architektoniczna (`analyzeModuleRegistry.architecture.test.ts`):** W repozytorium `analysis.time-tables` zajmuje już `order: 55`, a test architektoniczny wymusza dokładną listę 7 modułów core (`CoreAnalyzeModuleId`, `CORE_ANALYZE_MODULE_MANIFESTS`, `CORE_PLUGIN_DIRS`). Dlatego niniejszy manifest używa `order: 58`, a wybór `core: false` (slot `+`, bez zmiany listy 7 modułów core) vs `core: true` (aktualizacja ww. 3 list oraz asercji testu architektonicznego) jest otwartą decyzją użytkownika przed Fazą 2.

### 1.1. Manifest modułu

```ts
export const TOPOLOGICAL_MODES_MANIFEST: AnalyzeModuleManifest = {
  id: "analysis.topological-modes",
  label: "Topological Modes",
  icon: Orbit, // lucide-react
  order: 58, // unikalny porzadek miedzy analysis.time-tables (55) i analysis.postprocess (60)
  core: false, // domyslnie slot "+" (zero zmian w liscie 7 modulow core); opcjonalnie core: true po decyzji uzytkownika
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "eigen_spectrum",
    "fmr_spectrum",
    "time_trajectory",
    "core_trajectory",
    "stft_spectrogram",
    "folder_sweep_map",
  ],
  // Uwaga: obsluga artefaktow Floqueta wymaga rozszerzenia unii AnalysisDatasetKind
  // o wariant "floquet_spectrum" oraz odpowiednich adapterow w M3 (decyzja uzytkownika).
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: true,
    defaultSplitMode: "split-2d",
  },
  load: () => import("@/modules/analysis-topological-modes/public"),
};
```

### 1.2. Panele i komendy rejestru poleceń

| Slot / Zakres | Komponent / ID | Odpowiedzialność |
|---|---|---|
| `LeftPanel` | `TopologicalModesLeftPanel` | Wybór źródła i stanu równowagi, pasek inwariantów $(Q, P, C, W, \gamma_{\mathrm{hel}})$, filtr liczb kwantowych $(n_r, m, n_z)$, próg czystości $\Pi_{\min}$ oraz wybór par dubletów $+|m| / -|m|$. |
| `CenterWorkspace` | `TopologicalModesCenterWorkspace` | Pasek 3 reżimów (`Eigensolve` \| `Frequency-Driven & FRC` \| `Nonlinear, Thiele & 3MS`), karta multipletów $f(n_r, m)$, mapa rozwinięcia biegunowego $(r, \varphi)$, profil radialny $c_m(r)$ + widmo wag $w_m$, tabela klasyfikacji modów. |
| `RightToolPanels[0]` | `classifier` (`Mode Classifier`) | Konfiguracja centrum $\mathbf{R}_0$, $R_{\min}, R_{\max}$, $M_{\max}$, rzutowania stycznego ($\tilde{\psi}$ vs $\tilde{m}_z$), progu $\Pi_{\min}$ i kryterium rotacji `Standing`. |
| `RightToolPanels[1]` | `dynamics` (`Thiele & 3MS`) | Parametry dopasowania Savitzky–Golay dla równania Thielego, okno Hilberta, parametry segmentacji bikoherencji Welcha $b^2(f_1, f_2)$ oraz wybór sektorów Floqueta. |
| `RightToolPanels[2]` | `spatial` (`2D/3D Overlay`) | Sterowanie nakładkami na wspólnym `SpatialModeViewerPane` (orbita rdzenia $\mathbf{R}_c(\tau)$, kontur $m_z(\mathbf{r}, \tau)=0$, linie węzłowe, tryb `Mode A vs B`). |
| `RightToolPanels[3]` | `export` (`PPTX & Python`) | Uruchamianie dialogu `Export Presentation (.pptx)`, kopiowanie odtwarzalnego skryptu Python (`fullmag.analysis`) oraz podgląd provenance `requested` vs `resolved`. |

Zarejestrowane komendy (jeden rejestr poleceń dla ribbonu, menu, skrótów i palety `Ctrl+K`):

- `topological-modes.classify-all` — klasyfikuje wszystkie mody aktywnego zbioru danych względem wykrytego lub wskazanego środka tekstury $\mathbf{R}_0$.
- `topological-modes.compare-doublet` — otwiera wybraną parę $+|m| / -|m|$ (lub dwa zaznaczone mody) w trybie `Mode A vs B` współdzielonego `SpatialModeViewerPane`.
- `topological-modes.fit-thiele` — uruchamia dopasowanie odwrotne masywnego równania Thielego na wybranej trajektorii rdzenia.
- `topological-modes.compute-bicoherence` — wylicza znormalizowaną bikoherencję trójmagnonową $b^2(f_1, f_2)$ i listę kandydatów na kanały rozpadu $(n_0, 0) \to (n_1, +m) + (n_2, -m)$.
- `topological-modes.export-pptx` — otwiera dialog i wykonuje zweryfikowany eksport raportu `.pptx`.

### 1.3. Zależności i zakaz importów krzyżowych

- Dozwolone importy: `@/kernel/analysis`, `@/kernel/api/*` (fasada i resource hooks), `@/shared/domain/analysis/*`, `@/shared/charts/*`, `@/shared/export-3d`, `@/shared/ui/*`.
- Zabronione importy: wszelkie bezpośrednie importy z `modules/analysis-eigensolve`, `modules/analysis-resonance`, `modules/analysis-postprocess`, `modules/analysis-dispersion`, `modules/analysis-hysteresis`, `modules/analysis-plots`.
- Nowy wspólny model czysty (bez Reacta i bez WebGL): `apps/control-room/src/shared/domain/analysis/topologicalModes.ts` (przeliczanie projekcji biegunowej $(r, \varphi)$ w czasie rzeczywistym dla już załadowanego bufora `FMVP v5`).

---

(spec35-polar-and-multiplet-visualizations)=
## 2. Wizualizacje modów i trzy karty reżimów analizy

Wszystkie wizualizacje używają wyłącznie tokenów `--fm-*` (Catppuccin Mocha dla trybu ciemnego i Latte dla jasnego), cyfr tabelarycznych (`tabular-nums`), kursywy szeryfowej dla symboli fizycznych oraz czcionki monospace wyłącznie dla identyfikatorów i ścieżek. **Zero nowych kontekstów WebGL** — całość renderuje się przez Canvas2D, ECharts oraz współdzielony `SpatialModeViewerPane` (jedyny kontekst WebGL w aplikacji pozostaje przypisany do `viewport-3d`).

### 2.1. Pasek inwariantów tekstury równowagi

Stale widoczny na górze panelu i w nagłówku slajdu nr 2 raportu `.pptx`. Prezentuje wyłącznie zweryfikowane wielkości z jawną pigułką stanu (`Qualified` / `Diagnostic` / `Unavailable` — nigdy „unknown”):

- ładunek topologiczny $Q$ wraz ze statusem `TopologicalChargeTrust` (`0940`),
- polaryzacja rdzenia $P \in \{-1, 0, +1\}$,
- skrętność / cyrkulacja $C \in \{-1, 0, +1\}$ i wirowość $W \in \mathbb{Z}$,
- helikalność $\gamma_{\mathrm{hel}} \in [-\pi, \pi)$ (automatyczna etykieta klasy: `Vortex`, `Néel Skyrmion`, `Bloch Skyrmion`, `Antiskyrmion`, `Bimeron`, `Skyrmionium`, `Multi-Core / Hybrid`),
- środek rdzenia $\mathbf{R}_0 = (X_0, Y_0)$ [nm], promień rdzenia $r_{\mathrm{core}}$ [nm] oraz opcjonalnie lokalna energia rdzenia $E_{\mathrm{core}}$ [aJ].

### 2.2. Mapa rozwinięcia biegunowego $(r, \varphi)$ (Canvas2D)

Transformuje 2D cięcie zespolonego modu (z siatki regularnej FDM albo z kwadratury/interpolacji powierzchniowej FEM `FMMT v2` + `FMVP v5`) z układu kartezjańskiego $(x, y)$ na współrzędne biegunowe $(r, \varphi) \in [R_{\min}, R_{\max}] \times [-\pi, \pi)$ wokół $\mathbf{R}_0$:

- oś pozioma: promień $r$ [nm] (z pionową przerywaną linią w $r = r_{\mathrm{core}}$ oraz pionowymi znacznikami wykrytych węzłów radialnych $r_1, \dots, r_{n_r}$);
- oś pionowa: kąt azymutalny $\varphi \in [-\pi, \pi)$ [rad];
- przełącznik reprezentacji zsynchronizowany z `SpatialModeViewerPane`:
  - $|\tilde{\mathbf{m}}(r, \varphi)|$ (paleta `inferno`),
  - $\arg(\tilde{\psi}(r, \varphi))$ (cykliczna paleta `twilight` z maskowaniem amplitudy tłumiącym szum fazowy w węzłach),
  - chwilowy fazor $\operatorname{Re}[\tilde{\psi}(r, \varphi)\mathrm{e}^{-\mathrm{i}\tau}]$ (paleta rozbieżna `rdbu`, zsynchronizowana z `AnalysisFieldOverlayPhaseClock`),
  - lokalna helikalność / parametr Stokesa $s_3(r, \varphi)$ (paleta `rdbu`).
- Interakcja: najechanie kursorem wyświetla $(r, \varphi, x, y)$ oraz wartość lokalną; przeciągnięcie poziome aktualizuje okno analizy $[R_{\min}, R_{\max}]$; brak `shadowBlur`/`shadowColor` w pętli rysowania.

### 2.3. Karta profilu radialnego $c_m(r)$ i widma wag azymutalnych $w_m$ (ECharts)

Dwupanelowa karta naukowa bez mieszania jednostek na wspólnej osi Y:

- **Lewy panel:** $\operatorname{Re} c_{m^*}(r)$, $\operatorname{Im} c_{m^*}(r)$ oraz $|c_{m^*}(r)|$ w funkcji $r$ [nm] dla dominującego indeksu $m^*$, ze znacznikami miejsc zerowych ($n_r$) i opcjonalną krzywą referencyjną Bessela oznaczoną jawną plakietką `ANALYTIC MODEL`.
- **Prawy panel:** słupkowe widmo znormalizowanych wag azymutalnych $w_m$ dla $m \in [-M_{\max}, +M_{\max}]$ (oś Y bezwymiarowa $[0, 1]$), z wizualnym wyróżnieniem pary $\pm |m^*|$, wartością czystości $\Pi_{m^*}$ oraz dwubiegunowym wskaźnikiem asymetrii rotacyjnej $\mathcal{A}_{\mathrm{rot}} = (w_{-|m|} - w_{+|m|})/(w_{+|m|} + w_{-|m|}) \in [-1, +1]$ (`CW` dla $m > 0$ $\leftrightarrow$ `Standing` $\leftrightarrow$ `CCW` dla $m < 0$, spójnie z kanoniczną konwencją $\exp(+\mathrm{i}\omega t)$ noty `0700`).

### 2.4. Wykres multipletów i rozszczepienia żyroskopowego $f(n_r, m)$ (ECharts)

- Oś pozioma: liczba kwantowa azymutalna $m \in \mathbb{Z}$ (`..., -3, -2, -1, 0, +1, +2, +3, ...`).
- Oś pionowa: częstotliwość liniowa $f$ [GHz] (dla `modal_eigen` również z opcjonalnym kolorowaniem po $\log_{10} Q$ lub $\eta_{\mathrm{core}}$).
- Serie grupowane gałęziami radialnymi $n_r = 0, 1, 2, \dots$; mody o statusie `hybrid_unclassified` renderowane osobnym symbolem pustego rombu z adnotacją czystości $\Pi_m$ (nie są łączone linią z czystymi gałęziami).
- Nawisy / adnotacje dubletów żyroskopowych: automatyczny pomiar $\Delta f_{n_r, |m|} = |f_{n_r, +|m|} - f_{n_r, -|m|}|$ [MHz / GHz]; kliknięcie linii łączącej dublet wywołuje `topological-modes.compare-doublet` i otwiera parę w `Mode A vs B` w `SpatialModeViewerPane` (z wymuszeniem proporcji `1:1` dla dysków kołowych).

### 2.5. Nakładki zsynchronizowane w `SpatialModeViewerPane`

Podczas aktywności `analysis.topological-modes`, współdzielony `SpatialModeViewerPane` (`Analyze 2D` / `Analyze 3D`) wyświetla lekkie nakładki wektorowe zsynchronizowane z zegarem fazy `AnalysisFieldOverlayPhaseClock`:

- chwilowa trajektoria / orbita rdzenia $\mathbf{R}_c(\tau)$ wokół $\mathbf{R}_0$,
- dynamiczna izolinia konturu $m_z(\mathbf{r}, \tau) = 0$ (uwidacznia mod oddychający $m = 0$, deformację eliptyczną $|m| = 2$ i trójkątną $|m| = 3$ skyrmionu),
- opcjonalna siatka pierścieni odniesienia $r = r_{\mathrm{core}}$ i $r = R_{\max}$ użytych przez klasyfikator.

*Kontrakt rozszerzenia (M4):* obecny `SpatialModeViewerPaneProps` (`apps/control-room/src/modules/analysis-plots/components/SpatialModeViewerPane.tsx`) nie przyjmuje zewnętrznych nakładek wektorowych. W M4 rozszerzamy publiczny kontrakt `AnalysisContextState` (opcjonalne pole `spatialOverlay?: TopologicalSpatialOverlaySpec | null`) oraz `SpatialModeViewerPaneProps` o opcjonalny prop `overlaySpec`, bez tworzenia importów krzyżowych między wtyczkami.

### 2.6. Trzy karty reżimów analizy

1. **Eigensolve (`modal_eigen`):**
   - integracja wyników `Full2x2` i macierzy symplektycznej Kreina $Q(\tilde{\mathbf{m}}_a, \tilde{\mathbf{m}}_b)$ (`computeSymplecticInnerProduct`),
   - tabela reguł wyboru RF ($\eta_x, \eta_y, \eta_z, \eta_+, \eta_-$) odróżniająca mody żyroskopowe, oddychające ($m=0$, aktywne dla $h_z$), obrotowe (`CW`/`CCW`, aktywne dla $h_\pm$) i kwadrupolowe ($|m|=2$),
   - diagnostyka tłumienia Verby–Körbera ($E_\nu, \alpha_{\mathrm{eff}}, Q, \tau_\nu, V_{\mathrm{eff}}/V$) i śledzenie antyprzecięć $2g$ w sweepie pola/DMI/prądu (wyłącznie z trackingiem, nigdy po surowej kolejności indeksów).
2. **Frequency-Driven & FRC (`driven_response` / `Driven-FRC`):**
   - dekompozycja tensora podatności na składowe helikalne $\chi_+''(f)$ i $\chi_-''(f)$ oraz wykres magnetycznego dychroizmu kołowego $\mathcal{D}_{\mathrm{CD}}(f) \in [-1, +1]$ (Mochizuki 2012),
   - wirtualne filtry sprzężenia anteny (jednorodne pole kołowe $h_\pm$, pole prostopadłe $h_z$, pole liniowe $h_x / h_y$),
   - wizualizacja krzywej rezonansowej z foldoverem Driven-FRC (`0843`): gałąź stabilna linią ciągłą, niestabilna przerywaną (gdy dostępny wynik Floqueta), punkty bifurkacji siodło–węzeł (LP) oraz krzywa grzbietowa Slavina–Tiberkevicha $\omega_{\mathrm{NL}}(p) = \omega_0 + Np$.
3. **Nonlinear, Thiele & 3MS (`time_trajectory` / `floquet_stability`):**
   - portret fazowy orbity rdzenia $(X_c(t), Y_c(t))$ i parametry dopasowanego masywnego równania Thielego $(G_z, \mathcal{M}, \mathcal{D}, \hat{\boldsymbol{\kappa}}, \theta_{\mathrm{SkHE}})$ z przedziałami ufności (niepewność z macierzy kowariancji),
   - wykres chwilowej częstotliwości Hilberta $f_{\mathrm{inst}}(u)$ i obwiedni $A(t)$ podczas zaniku swobodnego (ring-down) lub rozruchu oscylatora STNO,
   - mapa 2D znormalizowanej bikoherencji trójmagnonowej $b^2(f_1, f_2) \in [0, 1]$ z zaznaczoną linią rezonansu $f_1 + f_2 = f_p$ oraz automatyczną tabelą wykrytych kanałów rozpadu $(n_0, 0) \to (n_1, +m) + (n_2, -m)$ (*whispering gallery magnons*),
   - zsynchronizowany wykres lokalnej energii rdzenia $E_{\mathrm{core}}(t)$ (`1040`) i ładunku $Q(t)$ ze znacznikami dynamicznego przełączania polaryzacji rdzenia ($V\text{–}AV$ pair creation/annihilation),
   - nakładka wiodących wykładników Floqueta $\operatorname{Re}(\lambda_k)$ (`0844`/`0853`) z pasmem rozdzielczości znaku `growth_sign_resolution_per_s`.

---

(spec35-modern-web-guidance-compliance)=
## 3. Zgodność z wytycznymi Modern Web Guidance

Projekt UI w `analysis-topological-modes` jawnie stosuje aktualne wzorce platformy webowej z **Modern Web Guidance**:

1. **Izolacja layoutu i płynność interakcji (`interactions-in-complex-layouts`):**
   - Każda niezależna sekcja/kolumna w `TopologicalModesCenterWorkspace` (pasek inwariantów, karta biegunowa, karta profilu radialnego, wykres multipletów, tabela klasyfikacji, karta reżimu nieliniowego) otrzymuje izolację renderowania:
     ```css
     .fm-topo-region {
       content-visibility: auto;
       contain-intrinsic-size: auto 320px auto 360px;
     }
     @supports not (content-visibility: auto) {
       .fm-topo-region {
         contain: layout style paint;
       }
     }
     ```
   - Dzięki temu animacja suwaka fazy w mapie biegunowej nie wymusza globalnego przeliczania układu tabeli i wykresów ECharts (niskie INP, stabilne 60 FPS).
2. **Dostępna, responsywna tabela klasyfikacji modów (`responsive-table`):**
   - Semantyczny znacznik `<div tabindex="0" role="region" aria-labelledby="fm-topo-modes-caption" className="fm-topo-table-wrap"><table><caption id="fm-topo-modes-caption">...</caption><thead>...<tbody>...</table></div>`.
   - `position: sticky` dla nagłówków kolumn (`thead`, `inset-block-start: 0`) oraz identyfikatora modu w nagłówku wiersza (`tbody th`, `inset-inline-start: 0`, nieprzezroczyste tło z tokenu panelu).
   - Zapytanie kontenerowe `@container (width < 560px)` przekształca tabelę w stos kart z ukrytym `thead` i wstrzykiwanymi etykietami `::before` ze zmiennych CSS (bez używania `@media` opartych na całym oknie przeglądarki).
3. **Semantyczne karty wyboru i brak skoków layoutu (`card`):**
   - Karty podsumowujące mody i predefiniowane układy raportu `.pptx` używają `<article>` / `<label>` z `container-type: inline-size`.
   - Stan zaznaczenia rysowany jest wyłącznie przez `outline`, kolor `border` i cień `sm` z tokenów `--fm-*` — bez modyfikowania `border-width`, `padding` ani `font-weight`, aby sąsiednie elementy nie przeskakiwały.
   - Kolejność elementów w DOM odpowiada kolejności czytania (media $\to$ nagłówek $\to$ metryki $\to$ akcje).
4. **Eksport mediów z Canvas2D/WebGL (uwaga nt. bramki `export-html-media-from-canvas`):**
   - Wytyczna `Modern Web Guidance` dla eksperymentalnego API `canvas-html` jest zablokowana (funkcja niestabilna, pojedynczy silnik przeglądarki). Niniejsza specyfikacja **świadomie nie korzysta z `canvas-html`** i stosuje wyłącznie standardowy, wieloprzeglądarkowy eksport: `HTMLCanvasElement.toBlob("image/png")` dla mapy biegunowej Canvas2D, `echartsInstance.getDataURL({ type: "png", pixelRatio: 2 })` dla wykresów ECharts oraz istniejącą funkcję `captureStandaloneViewport3DPng` dla `SpatialModeViewerPane`.

---

(spec35-openapi-v2-endpoints)=
## 4. Kontrakt OpenAPI v2 i bezsesyjne zasoby backendu

Wszystkie komponenty UI korzystają wyłącznie z typowanego klienta wygenerowanego z `openapi-v2.json` (`pnpm --dir apps/control-room generate:api`). Brak ręcznych `fetch()` i brak konkatenacji ścieżek `"/v2/..."`.

| Metoda i trasa (bezsesyjna + alias sesyjny `/v2/sessions/current/...`) | Schemat żądania | Schemat odpowiedzi | Przeznaczenie |
|---|---|---|---|
| `POST /v2/analysis/topological-modes/classify` | `TopologicalModeClassificationRequestV2` | `TopologicalModeClassificationResourceV2` | Klasyfikacja $(n_r, m, n_z)$, inwarianty tekstury, profile $c_m(r)$, wagi $w_m$, dublety $\Delta f_{n_r, |m|}$, opcjonalny dychroizm $\mathcal{D}_{\mathrm{CD}}(f)$. |
| `POST /v2/analysis/topological-modes/thiele-fit` | `ThieleTrajectoryFitRequestV2` | `ThieleTrajectoryFitResourceV2` | Dopasowanie odwrotne masywnego równania Thielego $(G_z, \mathcal{M}, \mathcal{D}, \hat{\boldsymbol{\kappa}}, \theta_{\mathrm{SkHE}})$ z analizą niepewności i reszt. |
| `POST /v2/analysis/topological-modes/bicoherence` | `ThreeMagnonBicoherenceRequestV2` | `ThreeMagnonBicoherenceResourceV2` | Estymacja bikoherencji 3MS $b^2(f_1, f_2)$ oraz lista kandydatów na pary rozpadu $(n_0, 0) \to (n_1, +m) + (n_2, -m)$. |
| `POST /v2/analysis/reports/pptx` | `TopologicalPptxExportRequestV2` | `TopologicalPptxExportReceiptV2` | Walidacja manifestu, atomowe wygenerowanie OOXML `.pptx` (z opcjonalnymi załącznikami `ui_capture_attachments[]` PNG) oraz weryfikacja ZIP/XML/SHA-256 i notatek prezentera. |
| `GET /v2/analysis/reports/pptx/{report_id}` | — | Binarny strumień `application/vnd.openxmlformats-officedocument.presentationml.presentation` | Bezpieczne pobranie wygenerowanego i zweryfikowanego pliku `.pptx` w przeglądarce (`Content-Disposition: attachment`, weryfikacja `sha256`). |

### 4.1. Kluczowe pola schematów

- **`TopologicalModeClassificationRequestV2`**: `run_id` / `folder_path` / `trajectory_path`, `stage_id`, `dataset_id`, opcjonalnie `drive_y_stage_id` / `susceptibility_tensor_dataset_id` (para wymuszeń `h_x`, `h_y` wymagana dla pełnego tensora podatności i $\mathcal{D}_{\mathrm{CD}}$), `phasor_convention` (`"exp_plus_i_omega_t" | "exp_minus_i_omega_t"`, domyślnie `"exp_plus_i_omega_t"`), `center_mode` (`"auto_core" | "manual"`), opcjonalnie `center_xy_m: [f64; 2]`, `r_min_m`, `r_max_m`, `m_max: u16` (domyślnie `8`, zakres `1..=24`), `n_r: u16` (`16..=512`), `n_phi: u16` (`32..=1024`), `projection: "tangent_psi" | "mz"`, `purity_threshold: f64` (`0.0..=1.0`, domyślnie `0.70`), `standing_asymmetry_threshold: f64` (domyślnie `0.20`), `radial_node_noise_rel: f64` (domyślnie `0.05`), `z_mode: "midplane" | "mean" | "profile_nz"`, `include_profiles: bool`.
- **`TopologicalModeClassificationResourceV2`**: `schema_version: "topological_modes.v1"`, `cache_key` (SHA-256), `phasor_convention`, `texture_invariants` (`Q`, `trust`, `P`, `C`, `W`, `helicity_rad`, `texture_class`, `center_xy_m`, `core_radius_m`, `core_local_energy_j`, `multi_core_detected: bool`), `modes[]` (każdy rekord: `mode_id`, `frequency_hz`, `n_r: u16`, `m: i16`, `m_lab_plus: i16`, `m_lab_minus: i16`, `n_z: u16 | null`, `rotary_sense: "ccw" | "cw" | "standing" | "radial" | "hybrid"`, `purity: f64`, `rotary_asymmetry: f64`, `classification_confidence: f64`, `classification_status: "classified" | "hybrid_unclassified" | "under_resolved" | "unsupported"`, `core_localization_eta: f64`, `top_harmonics[]`, `radial_nodes_m[]`, `rf_coupling`, `ellipticity_factor`, `alpha_eff`, `quality_factor`, `veff_ratio`, opcjonalnie `radial_profile`), `doublets[]` (`n_r`, `abs_m`, `mode_plus_id`, `mode_minus_id`, `splitting_hz`), `circular_dichroism` (opcjonalnie, z polami `chi_plus_abs`, `chi_minus_abs`, `d_cd`), `provenance` (`requested_execution`, `resolved_execution`, `discretization`, `field_revision`, `mesh_revision`, `python_script`), `warnings[]`.
- **`ThieleTrajectoryFitResourceV2`**: `schema_version: "thiele_fit.v1"`, `gyromagnetic_z`, `mass_kg`, `dissipation_tensor_2x2`, `spring_tensor_2x2`, `skyrmion_hall_angle_rad`, `std_errors`, `r_squared`, `residual_rms_n`, `fit_regime`, `provenance`.
- **`ThreeMagnonBicoherenceResourceV2`**: `schema_version: "bicoherence_3ms.v1"`, `f_axis_hz`, `bicoherence_sq` (spłaszczona tablica `n_f * n_f`), `segment_count`, `significance_threshold_95`, `detected_channels[]` (`f_pump_hz`, `f_1_hz`, `f_2_hz`, `b2_peak`, `m_pump`, `m_1`, `m_2`, `selection_rule_residual_hz`), `provenance`.
- **`TopologicalPptxExportRequestV2` / `TopologicalPptxExportReceiptV2`**: żądanie przyjmuje `output_filename`, opcjonalny `output_dir`, `theme`, `overwrite: bool`, `include_sections[]` oraz opcjonalną tablicę `ui_capture_attachments[]` (`{ slot_id, png_base64, sha256, label }`, jawnie oznaczanych w decku jako `plot_provenance.kind = "ui_capture"`). Odpowiedź `TopologicalPptxExportReceiptV2` zwraca `schema_version: "fullmag.topological_report_pptx.v1"`, `report_id`, `download_path`, `output_path`, `size_bytes`, `sha256`, `slide_count`, `notes_count`, `embedded_image_count`, `verified_zip_integrity: bool`, `theme`, `plot_provenance_summary`, `warnings[]`.

*Uwaga dot. krzywych Driven-FRC i wykładników Floqueta:* karta `Frequency-Driven & FRC` oraz nakładka Floqueta konsumują istniejące manifesty artefaktów `0843`/`0844` (poprzez odczyt zapisanego pliku biegu/artefaktu — lub dedykowany read-only endpoint `GET /v2/analysis/runs/{run_id}/nonlinear-branches/{stage_id}` dodany razem z rozszerzeniem `"floquet_spectrum"` w M3 po decyzji użytkownika).

### 4.2. Polityka bezpieczeństwa i błędów

- Ścieżki plików wejściowych i wyjściowych są weryfikowane przez `std::fs::canonicalize`; odrzucane są ścieżki względne z `..`, symlinki wychodzące poza dozwolony root oraz nadpisanie istniejącego `.pptx` bez jawnego flagi `overwrite: true`.
- W Docker DEV zapis wyjściowego `.pptx` domyślnie trafia do zweryfikowanego `FULLMAG_SCRIPT_OUTPUT_DIRECTORY` lub skonfigurowanego storage użytkownika (nigdy do read-only bind mountu źródeł checkoutu).
- Błędy zależności (`python-pptx` nieobecne), brak geometrii FEM lub niejednolity krok czasowy $\Delta t_s$ zwracają jawne kody błędów `400`/`409`/`422`/`501` bez cichej degradacji.

---

(spec35-pptx-presentation-exporter)=
## 5. Kontrakt wieloplatformowego eksportera prezentacji `.pptx`

Eksporter w `packages/fullmag-py/src/fullmag/analysis/pptx_report.py` generuje samowystarczalną prezentację **16:9 (`13.333333" × 7.5"`)** w formacie OOXML (`python-pptx`) bez użycia Microsoft PowerPoint COM — identycznie na Linux/WSL, w kontenerze Docker `backend`, na Windows oraz w zadaniach HPC.

### 5.1. Układ 7 sekcji slajdów

| Nr slajdu | Tytuł / Sekcja | Zawartość wizualna i dane |
|---|---|---|
| **1** | Strona tytułowa i provenance | Nazwa badania, klasa tekstury, materiał ($M_s, A_{\mathrm{ex}}, K_u, D, \alpha$), geometria, jawny blok wykonania `requested` vs `resolved` (`backend`, `device`, `precision`, `mode`), commit SHA, znacznik czasu i ID biegu. |
| **2** | Stan równowagi i topologia | Mapa 2D $\mathbf{m}_0$ (wektory + $m_z$), profil przekroju $m_z(r)$, tabela inwariantów $(Q, \text{trust}, P, C, W, \gamma_{\mathrm{hel}}, \mathbf{R}_0, r_{\mathrm{core}}, E_{\mathrm{core}})$. |
| **3** | Widmo wzbudzeń i multiplety | Widmo FMR / PSD / $\chi_\pm''(f)$ z dychroizmem kołowym oraz parabola dyspersji azymutalnej $f(n_r, m)$ z zaznaczonymi dubletami żyroskopowymi $\Delta f_{n_r, |m|}$. |
| **4** | Tabela klasyfikacji modów | Zbiorcza tabela $(f, n_r, m, n_z, \text{rotacja}, \Pi_m, \mathcal{A}_{\mathrm{rot}}, \eta_{\mathrm{core}}, E_\nu, \alpha_{\mathrm{eff}}, Q, V_{\mathrm{eff}}/V)$ z jawnym oznaczeniem `hybrid_unclassified` (paginacja po maks. 14 wierszy na slajd). |
| **5+** | Karty głębokiej analizy wybranych modów (1 slajd / mod) | Układ 2×2: (a) amplituda $|\tilde{\mathbf{m}}|$ + węzły radialne, (b) faza `twilight` z maską amplitudy, (c) mapa rozwinięcia biegunowego $(r, \varphi)$, (d) profil radialny $|c_m(r)|$ + widmo wag $w_m$ (+ opcjonalny kadr 3D `ui_capture`). |
| **N-1** | Dynamika nieliniowa, Thiele i 3MS | Opcjonalnie (dołączane gdy dane istnieją): orbita $(X_c, Y_c)$ + parametry Thielego $(G_z, \mathcal{M}, \mathcal{D}, \theta_{\mathrm{SkHE}})$, foldover Driven-FRC + krzywa grzbietowa $\omega_{\mathrm{NL}}(p)$, bikoherencja $b^2(f_1, f_2)$ z kanałami 3MS, $E_{\mathrm{core}}(t)$ i wykładniki Floqueta. |
| **N** | Zakres ważności i ograniczenia | Jawne zestawienie użytych modeli analitycznych (`ANALYTIC MODEL`), estymacji (`APPROXIMATE`), niezweryfikowanych ścieżek (`NOT VERIFIED`), tolerancji siatki/czasu, liczby harmonicznych i pełnej bibliografii DOI. |

### 5.2. Bramki jakości, integralności i provenance (zgodnie z kontraktem raportowym Fullmag)

1. **Atomowa publikacja:** plik powstaje najpierw jako `<output>.staging.<pid>.pptx`, przechodzi walidator integralności (poprawny ZIP/OOXML, zgodna liczba slajdów i stron notatek, brak brakujących relacji obrazów, weryfikacja wymiarów PNG i sum SHA-256 każdego osadzonego obrazu), a dopiero potem jest atomowo przenoszony (`os.replace`) na ścieżkę docelową.
2. **Jawny provenance każdego obrazu (`plot_provenance.kind`):**
   - `"ui_capture"` — podpis pod obrazem: *„zrzut widoku UI”* (np. opcjonalnie dołączony bieżący kadr z `SpatialModeViewerPane` przez `toBlob` / `captureStandaloneViewport3DPng`).
   - `"data_render"` — podpis pod obrazem: *„render z zapisanych danych”* (wygenerowany deterministycznie z artefaktów `.zarr` / `FMVP v5` przez Matplotlib/Pillow). Render z danych **nigdy** nie jest opisywany jako zrzut ekranu.
3. **Pełna odtwarzalność w notatkach prezentera:** każdy slajd zawiera w notatkach prezentera zwięzły komentarz fizyczny oraz blok JSON z pełnym rekordem provenance (`run_id`, `stage_id`, `dataset_revision`, `execution.requested/resolved`, `source_sha256`, `plot_provenance`) i odtwarzalnym poleceniem Pythona.
4. **Obsługa motywów:** `publication_light` (domyślny, białe tło + Catppuccin Latte, zoptymalizowany pod druk i artykuły) oraz `presentation_dark` (Catppuccin Mocha), z opcjonalnym własnym plikiem szablonu `template_pptx_path` (walidowanym pod kątem bezpieczeństwa ścieżki i zgodnych wymiarów 16:9).
5. **Testy automatyczne (do wdrożenia w M2):** weryfikacja struktury ZIP/OOXML, liczby slajdów i notatek, zgodności sum SHA-256 obrazów, odrzucenie path-traversal (`..`), odrzucenie niekompletnego indeksu wyników oraz odrzucenie mieszania etykiet `ui_capture` / `data_render`.
