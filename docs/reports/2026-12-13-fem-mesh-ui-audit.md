# Audyt UI i potoku meshowania FEM w Control Room Fullmag (2026-12-13)

**Data audytu bazowego:** 2026-12-13  
**Gałąź / commit bazowy:** `antigravity/fem-mesh-ui-audit-20261213` (bazuje na `origin/master` `d6e09ca985`, plan/specyfikacja `e2e99da904`)  
**Środowisko uruchomieniowe:** Docker DEV (`just docker-dev`, `http://127.0.0.1:3395`, projekt Compose `fullmag-worktree-fem-mesh-ui-audit-20261213-88cfdde9a96d99ef`, GPU NVIDIA GeForce RTX 4080 SUPER)  
**Zakres:** Kompleksowy audyt kodu (Rust / Python / TypeScript) oraz testy klikane end-to-end w prawdziwej przeglądarce przez wszystkie 5 grup parametrów meshowania FEM, analizy jakości i wpływu siatki na solver `relax` (GPU i CPU).

---

## 1. Podsumowanie wykonawcze

Celem audytu była pełna weryfikacja wszystkich zaprogramowanych parametrów siatki FEM w UI Control Room — w tym trybu automatycznego (`AutomaticMeshPreparationControl`), globalnej i obiektowej polityki siatki, zagęszczania w regionach (`RegionMeshSpec` / `object_regions`), wszystkich typów siatek i topologii mieszanych (`free_tetrahedral`, `thin_film_tetrahedral`, `swept_prism`, `swept_hex`), elementów wyższego rzędu (`order = 2`, P2), parametrów airboxa (`AirboxMesh*`), analizy jakości (`MeshQualitySpec`) oraz ich wpływu na relaksację mikromagnetyczną FEM (`projected_gradient_bb`).

### Kluczowe liczby audytu bazowego (przed naprawami)

- **Wykonane przebiegi testowe w UI:** 25 scenariuszy w 5 grupach (`G1-Auto..G1-STL-3`, `G2-Preset..G2-Strat`, `G3-Pad..G3-CurvGap`, `G4`, `G5-1..G5-5` + sonda `5C`).
- **Zebrane dowody wizualne (zrzuty ekranu przed naprawami):** 14 kamieni milowych (`audit_evidence/before/g1_01..g5_02`).
- **Zidentyfikowane i potwierdzone usterki na żywym UI:** **35 defektów** (`B1-1`–`B5-6`), w tym:
  - **12 × P0 (krytyczne / blokery funkcjonalne)**,
  - **15 × P1 (wysokie / błędne wyniki, wyścigi HTTP 409, błędna wizualizacja lub spójność stanu)**,
  - **8 × P2 (polishing UX / układ / komunikaty / zaokrąglenia)**.

### Najważniejsze wnioski

1. **Silnik FEM GPU i fizyka demagnetyzacji działają szybko i wiarygodnie:** przebiegi `G5-1..G5-4` na RTX 4080 SUPER (`fem_native_gpu`, `Fallback: none`, `FEM GPU f64`) zbiegały w 14–21 krokach (2.1–4.0 s), jednoznacznie wykazując fizyczny wpływ rozmiaru airboxa na energię demagnetyzacji (`40 nm Linear`: `2.8614e-17 J`, błąd obcięcia `-2.2%` vs `120 nm Geometric`: `2.9265e-17 J` vs `200 nm Geometric`: `2.9360e-17 J`).
2. **Import STL (`mini_buckyball.stl`) i pętla przebudowy działają end-to-end w Gmsh:** zaimportowana 12-otworowa powłoka (3 888 trójkątów, watertight) przetrwała 3 kolejne przebudowy bez utraty referencji zasobu i bez osieroconych części siatki (`G1-STL-1..3`).
3. **Cztery krytyczne filary FEM w UI wymagają naprawy i dokończenia:**
   - **Zagęszczanie w regionach (`RegionMeshSpec` / `object_regions`)** jest całkowicie przerwane na 8 granicach (nie trafia do payloadu `live_geometry_mesh_build.rs` ani `geometry_mesh_build.py`, lokalny przycisk `Build Mesh` w `RegionMeshSpec` nie przekazuje `resourceData`, region jest niewidoczny w `Mesh → Regions And Mesh Parts`, a status cyklu życia jest na stałe zablokowany na `stale`).
   - **Wszystkie typy siatek i topologie mieszane** są zablokowane w UI (`thin_film_tetrahedral` i `swept_hex` brakuje w dropdownie, `swept_prism` zablokowany przez niezgodność statusu capability `"implemented"` vs `"validated"`, `swept_hex` niezaimplementowany w `_gmsh_swept.py`, a `remesh_cli.py` zeruje `mesh_statistics` dla każdej siatki innej niż czysta `tet4`).
   - **Elementy P2 (`order = 2`)** po cichu cofają się do P1 (`tet4`) bez błędu ani ostrzeżenia, a kodeki FMMT v2 i ekstrakcja Gmsh nie obsługują `tet10`/`tri6`.
   - **Interaktywna niezawodność UI i 3D:** estymacja airboxa (`POST /meshing/estimates/airbox`) zawiesza się >80 s i wycieka semafor `PILOT` (`HTTP 429`); nakładka tekstury magnetyzacji (`AuthoredMagnetizationPersistentSurface` z nieoświetlonym `meshBasicMaterial`) zastępuje perforowaną siatkę CSG/STL oraz heatmapę jakości płaską białą sferą; `PUT /meshing/policies/objects/...` po cichu wycina wszystkie klucze `boundary_layer_*`; globalny `shared_domain_mesh` nadpisuje obiektowe `sizePreset`/`sizeFactor`/`optimize`; zacięte stany `Build observation paused`, `accepted` oraz `Preparation: Failed` potrafią zablokować sesję aż do przeładowania, a przełączenie `Device → CPU` kończy się `HTTP 422 execution_intent_conflict`.

---

## 2. Geometrie referencyjne i metodologia testów

Wszystkie testy wykonano bez ręcznej edycji kodu produktu na instancji `http://127.0.0.1:3395`:

1. **`mini_buckyball_csg` (sesja `mini_buckyball_csg_audit`):** wydrążona sfera ferromagnetyczna w UI (`BooleanOperation: Difference`: `OuterSphere R=80 nm` − `InnerSphere R=62 nm` − 6 przelotowych cylindrów `r=20 nm`, `h=180 nm` wzdłuż osi ±X, ±Y, ±Z oraz przekątnych). Materiał w Grupie 5: `Ms = 400 kA/m`, `Aex = 8 pJ/m`, pole zewnętrzne `Bx = 200 mT`, etap `relax` (`projected_gradient_bb`, tolerancja `0.5 mT`).
2. **`mini_buckyball.stl` (sesja `mini_buckyball_stl_audit`):** wygenerowany poza repozytorium git plik `audit_evidence/mini_buckyball.stl` (średnica `160 nm`, 12 przelotowych otworów, 3 888 trójkątów, wodoszczelna powłoka), zaimportowany przez UI (`StartScreen → Import`, jednostka `nm`, skala `1.0`).
3. **`mini_slab_regions` (sesja `mini_slab_regions_audit`):** prostopadłościan `120 × 80 × 16 nm` z wydzielonym wewnętrznym regionem `inner_core` (`60 × 40 × 8 nm`, centrum `[0, 0, 0]`) do testów `RegionMeshSpec` oraz strategii `thin_film_tetrahedral` / `swept_prism` / `swept_hex`.

---

## 3. Wyniki przebiegów testowych (Grupy 1–5, stan bazowy przed naprawami)

### Grupa 1A–1E: Automesh, globalna polityka FEM (`MeshRootSpec` / `SharedDomainMeshSpec`), optymalizatory i historia (`mini_buckyball_csg_audit`)

| Run ID | Kluczowe parametry | Status / Czas | Węzły / Tety (Total) | FM Węzły / Tety | Airbox Węzły / Tety | SICN p05 | Gamma min | Avg Quality | WebGL / Wizualizacja |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| **G1-Auto** | `AutomaticMeshPreparationControl` (`Estimate airbox size` / `Preview automatic mesh`) | **ZAWIESZONY (>30 s / >80 s)**; Preflight zablokowany (`Airbox setup required`); Cancel → 3× `HTTP 429` | — | — | — | — | — | — | Dialog zawieszony na spinnerze (`g1_02`, `g1_03`) |
| **G1-Coarse** | `hmax=25 nm, hmin=8 nm, g=2.0, κ=0.8, narrow=OFF, opt=OFF` | Zbudowano / **22 s** | 7 103 / 36 127 | 472 / 1 360 | 7 102 / 34 767 | 0.45975 | 0.00491 | 0.79653 | WebGL OK |
| **G1-Fine-Netgen** | `hmax=12 nm, hmin=4 nm, g=1.2, κ=0.2, narrow=ON(3, 1.0), opt=Netgen` | Zbudowano / **170 s** | 48 345 / 251 768 | 4 079 / 13 743 | 47 483 / 238 025 | 0.71131 | 0.16610 | **0.79989** | WebGL OK |
| **G1-Fine-HighOrder** | j.w. + `opt=HighOrder` | Zbudowano / **178 s** | **55 276 / 314 680** | **3 818 / 13 016** | **54 675 / 301 664** | 0.45809 | **0.0006154** | **0.79989** | No-op na P1; `Avg Quality` nieaktualizowane |
| **G1-Fine-Relocate3D** | j.w. + `opt=Relocate3D` | Zbudowano / **180 s** | **55 276 / 314 680** | **3 818 / 13 016** | **54 675 / 301 664** | 0.47834 | **0.0006154** | **0.79989** | **BŁĄD 3D (`g1_04`)**: siatka UV `SphereGeometry` zamiast perforowanego CSG |

### Grupa 1F: Import STL i pętla przebudowy (`mini_buckyball_stl_audit`)

| Run ID | Kluczowe parametry | Status / Czas | Węzły / Tety (Total) | FM Węzły / Tety | Airbox Węzły / Tety | SICN p05 | Gamma min | Avg Quality | WebGL / Wizualizacja |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| **G1-STL-Preview** | `StartScreen → Import` (`mini_buckyball.stl`, 3 888 trójkątów, `nm`, skala `1`) | Zaimportowano | — | — | — | — | — | — | **12-otworowa powłoka renderuje się czysto** (`g1_05`) |
| **G1-STL-1** | `hmax=22 nm, hmin=6 nm, g=1.6, Netgen, airbox_hmax=70 nm, pad=100 nm` | Zbudowano / **27 s** | 4 602 / 24 209 | 3 950 / 12 961 | 3 851 / 11 248 | 0.40975 | 0.06614 | 0.56557 | WebGL OK |
| **G1-STL-2** | `hmax=15 nm, hmin=5 nm`, ten sam airbox | Zbudowano / **33 s** | 5 857 / 30 730 | 5 134 / 16 544 | 4 942 / 14 186 | 0.38056 | 0.05072 | 0.55809 | WebGL OK |
| **G1-STL-3** | `hmax=15 nm, hmin=5 nm, pad=140 nm` | Zbudowano / **35 s** | 6 002 / 31 227 | 5 133 / 16 543 | 5 088 / 14 684 | 0.38413 | 0.05835 | 0.56020 | **BŁĄD 3D (`g1_06`)**: po dodaniu tekstury `Uniform +Z` 12-otworowy STL znika pod płaską białą sferą |

- **Spójność części po 3 przebudowach STL (PASS):** `Mesh → Regions And Mesh Parts` raportuje dokładnie 4 części (`stl-mxlnevit`: 16 543 + `Airbox`: 14 684 = 31 227, `Outer Boundary`, `Air <-> stl-mxlnevit`), 0 osieroconych części, 0 HTTP 404, granice airboxa `[-219.9..219.8, -220..220, -220..220] nm`.

### Grupa 2A: Polityka obiektu (`ObjectMeshSpecPanel`), pola rozmiarów, P2 i warstwy przyścienne (`mini_buckyball_csg_audit`)

| Run ID | Kluczowe parametry | Status / Czas | Węzły / Tety (Total) | FM Węzły / Tety | Obserwacje i efekt |
|---|---|---:|---:|---:|---|
| **G2-Preset-Coarse** | `Policy=Custom`, `sizePreset=Coarse`, `sizeFactor=1.2` | Zbudowano / **7.2 s** | 1 535 / 7 734 | 1 092 / 3 547 | Punkt odniesienia dla polityki niestandardowej |
| **G2-Preset-Fine** | `sizePreset=Fine`, `sizeFactor=0.9`, `sizeFromCurvature=10` | Zbudowano | **1 535 / 7 734** | **1 092 / 3 547** | **ZERO EFEKTU (B3-1)** — identyczna siatka |
| **G2-Algo-HXT** | `2D=6, 3D=10 (HXT), smoothing=3, opt=Relocate 3D, iters=3, per_element_quality=Enabled` | Zbudowano / **8.5 s** | 1 753 / 9 373 | 1 092 / 3 586 | HXT zadziałał (`Gamma min 0.1317 → 0.00928`), ale log pokazał `optimizing mesh (method='Netgen', iters=1)` (**B3-9**); brak listy `worstElements` w zakładce Quality |
| **G2-Order-P2** | `FEM polynomial order = P2 Quadratic (2)` | Zbudowano | **1 753 / 9 373** | **1 092 / 3 586** | **CICHY FALLBACK DO P1 (`tet4`) (B3-8)**, zero ostrzeżeń |
| **G2-BL-Empty / Selector** | `boundaryLayerCount/Thickness/Stretching` (puste oraz jawne `nearest_surface_to_point`) | `PUT 200` wyciął klucze | — | — | **CICHE USUNIĘCIE (B3-4)** wszystkich `boundary_layer_*` i wyczyszczenie pól UI |
| **G2-CoreRelax** | `ObjectCoreRelaxation` (`Geometry name = mini_buckyball_csg`) | Zbudowano | 1 936 / 9 852 | — | Nieobsłużone odrzucenie Promise przy pustym `Surface sampling` (**B3-5**); Gmsh pominął przez rozjazd `name` vs `object.id` |
| **G2-ManualBox** | `Manual Box Size Field` (`VIn=6 nm, VOut=20 nm, -40..40 nm`) | Zbudowano / **26 s** | **7 933 / 39 202** | **1 680 / 5 427** | Wyraźne lokalne zagęszczenie (`g2_01`), ale **`Realized Size Fields = 0` (B3-6)** |
| **G2-EdgeCorner** | `Interface=8/10, Edge=7/8, Corner=6/10 nm` | Zbudowano / **40 s** | **11 778 / 61 916** | **3 365 / 11 228** | Silne zagęszczenie krawędzi/naroży, ale **`Realized Size Fields = 0` (B3-6)** |

### Grupa 2B: Zagęszczanie w regionach (`RegionMeshSpec`) i strategie siatek (`mini_slab_regions_audit`)

| Run ID | Kluczowe parametry | Status / Czas | Węzły / Tety (Total) | FM / Region / Airbox Tety | Obserwacje i efekt |
|---|---|---:|---:|---:|---|
| **G2-Slab-Base** | `120×80×16 nm`, `hmax=12 nm, hmin=4 nm, Netgen` | Zbudowano / **3.4 s** | 618 / 2 919 | FM 944 / Airbox 1 975 | Siatka bazowa cienkiej warstwy |
| **G2-Slab-Region-Inherit / Conformal / P2** | `inner_core` (`60×40×8 nm`): `hmax=3 nm, hmin=1.5 nm, dtrans=15 nm` (`Inherit`, `Conformal`, `order=2`) | Zignorowane (wszystkie 3 identyczne) | **618 / 2 919** | FM 944 / Region **98** | Lokalny `Build Mesh` i `Apply & Build Mesh` zablokowane (**B3-7**); `inner_core` niewidoczny w `Mesh → Regions`; status na stałe `stale` (`g2_02`) |
| **G2-Strat** | Dropdown `Mesh strategy` (`mini_slab_regions → Mesh`) | Tylko 3 opcje (`g2_03`) | — | — | Brak `thin_film_tetrahedral` i `swept_hex`; `Layered prism (exact)` wyszarzony (**B3-8**); popup rozlewa się na 90% ekranu (**B3-11**) |

### Grupa 3 i 4: Airbox (`AirboxMesh*`) i analiza jakości (`MeshQualitySpec`) (`mini_buckyball_csg_audit`)

| Run ID | Kluczowe parametry | Status / Czas | Węzły / Tety (Total) | Airbox Tety / Granice (nm) | SICN p05 | Gamma min | Obserwacje |
|---|---|---:|---:|---|---:|---:|---|
| **G3-Pad-Small** | `Auto Padding [40,40,40] nm`, `hmax_air=60 nm` | Zbudowano / **8.7 s** | 1 823 / 9 587 | 4 675 · `[-120..120]` | 0.4259 | 0.1068 | Dokładne granice airboxa |
| **G3-Pad-Large** | `Auto Padding [180,180,180] nm`, `hmax_air=75 nm` | Zbudowano / **9.1 s** | 2 194 / 11 001 | 6 055 · `[-260..260]` | 0.4289 | 0.1617 | Dokładne granice airboxa |
| **G3-Manual-Box** | `Manual Box [420,420,420] nm`, środek `[10,0,0] nm` | Zbudowano / **8.8 s** | 2 047 / 10 402 | 5 459 · `[-200,-210,-210]..[220,210,210]` | — | — | Dokładne przesunięcie środka |
| **G3-Airbox-Fine-Linear** | `Pad [120]`, `hmax_air=35, hmin_air=8, Linear, g=1.25` | Zbudowano / **33 s** | 8 931 / 49 313 | — | 0.6659 | 0.2024 | Wyraźna poprawa jakości |
| **G3-Airbox-Coarse-Geometric** | `Pad [120]`, `hmax_air=90, hmin_air=12, Geometric, g=1.8` | Zbudowano / **15 s** | 3 631 / 20 305 | 13 875 (FM 6 430) | 0.5999 | 0.1666 | Wyraźne rozrzedzenie względem `Linear` |
| **G3-Airbox-CurvGap** | `Pad [120]`, `Auto`, `κ_air=0.35`, `n_gap=2` | Zbudowano / **70 s** | 20 391 / 104 314 | 97 817 (FM 6 497) | 0.7087 | 0.2066 | Silne zagęszczenie airboxa przy krzywiznach (`g3_01`) |

- **Interaktywna jakość (Grupa 4):** najechanie na 3 biny histogramu `Tetra size` dokładnie podświetliło w 3D (`643/643`, `2 567/2 567`, `15 633/15 633`, 0 HTTP 409/404); kliknięcie najgorszego elementu `5870` zaznaczyło go w 3D (`g4_02`); topologia i statystyki airboxa (`20 040` węzłów / `97 817` elementów / `10 566` ścianek w `g3_01`) zgadzały się co do elementu z manifestem. Jednak zakładki `Skewness`/`Aspect` były zepsute (**B4-4**), `Show heatmap` było zasłonięte białą sferą tekstury (**B4-5**), a nagłówek `Mesh → Quality Gates` utknął na `Pending` (**B4-2**).

### Grupa 5: Wpływ siatki i airboxa na solver FEM `relax` (GPU i CPU) oraz odświeżanie 3D po przebudowie (`mini_buckyball_csg_audit`)

Parametry fizyczne: `projected_gradient_bb`, tolerancja `0.5 mT`, `Bx = 200 mT`, `Ms = 400 kA/m`, `Aex = 8 pJ/m`.

| Run ID | Urządzenie i fallback | Konfiguracja siatki / airboxa | Kroki / Czas | `|⟨m⟩|` | `E_tot` (J) | `E_ex` (J) | `E_demag` (J) | `E_zee` (J) |
|---|---|---|---|---:|---:|---:|---:|---:|
| **G5-1 (GPU Baseline)** | `fem/gpu → fem_native_gpu`, `Fallback: none` | `hmax=18 nm`, Airbox `120 nm Geometric` (FM 7 554 / Air 23 258) | 18 / 2.1 s (37 s cmd) | 0.965120 | -6.3310e-17 | 9.1203e-19 | 2.9265e-17 | -9.3486e-17 |
| **G5-2 (GPU Fine FM)** | `fem_native_gpu`, `Fallback: none` | `hmax=12 nm`, Airbox `120 nm Geometric` (FM 10 624 / Air 26 183) | 21 / 2.8 s | 0.965061 | -6.3239e-17 | 9.1223e-19 | 2.9233e-17 | -9.3384e-17 |
| **G5-3 (GPU Mały Airbox)** | `fem_native_gpu`, `Fallback: none` | `hmax=18 nm`, Airbox **`40 nm Linear`** (FM 6 755 / Air 8 083) | 15 / 2.2 s | 0.965455 | -6.3801e-17 | 8.9855e-19 | **2.8614e-17 (-2.2%)** | -9.3314e-17 |
| **G5-4 (GPU Duży Airbox + Relocate3D)** | `fem_native_gpu`, `Fallback: none` | `hmax=18 nm`, Airbox **`200 nm Geometric`** (`Γ_min=0.00159`, FM 7 205 / Air 70 517) | 14 / 4.0 s | 0.965117 (`⟨mx⟩=0.965117, ⟨my⟩=0.000021, ⟨mz⟩=0.000094`) | -6.3218e-17 | 9.1223e-19 | **2.9360e-17** | -9.3490e-17 |
| **G5-5 (CPU Kontrolny)** | **ZABLOKOWANY (`HTTP 422 execution_intent_conflict`)** | Siatka z G5-4 po przełączeniu `Device → CPU` | — | — | — | — | — | — |

- **Sonda 5C (odświeżenie nakładki 3D po przebudowie siatki `77 722 → 77 619` tetów):** kolory żywej magnetyzacji w widoku 3D wyczyściły się poprawnie bez błędów WebGL (`g5_02`), ale metadane UI zostały nieaktualne (`View → Texture: Field status: available r252`, pasek statusu `Mesh rev 98`, `Mesh → Quality Gates` pokazywało stare `77 722` elementów i **indeksy poza zakresem** `Element 77720 / 77721` dla 77 619-elementowej siatki; ponadto sesja pozostała w zatrzaśniętym stanie `Preparation: Failed` i `accepted` — **B5-2, B5-4, B5-5**).

---

## 4. Spis dowodów wizualnych (`audit_evidence/before/`)

Zrzuty ekranu i plik `mini_buckyball.stl` są przechowywane poza repozytorium git w katalogu artefaktów `audit_evidence/` (katalog sesji koordynatora: `/home/kkingstoun/.gemini/antigravity/brain/9e09de4e-acfe-429d-b983-4468f8f65711/audit_evidence/`):

| # | Plik dowodowy (`audit_evidence/before/`) | Zarejestrowany stan i potwierdzone defekty |
|---|---|---|
| 1 | `g1_01_mini_buckyball_csg_geometry.png` | Inspektor `BooleanOperation: Difference` i nieperforowana sfera podglądu w trybie Geometry (`B1-2`, `B1-7`) |
| 2 | `g1_02_airbox_sizing_dialog_hung.png` | Dialog `Airbox & FEM mesh` zawieszony na spinnerze >80 s (`B1-1`) |
| 3 | `g1_03_automesh_on_preflight_blocked.png` | Preflight zablokowany dla Automesh ON + rozjazd komunikatu `Click Apply` vs przycisku `Commit Policy` (`B1-1`, `B1-6`, `B1-7`) |
| 4 | `g1_04_fine_relocate3d_mesh.png` | Siatka UV 32×16 `SphereGeometry` po 4 udanych buildach FEM + ucięta do 0 px konsola `MeshBuildLogConsole` + bursztynowy `Realized Size Fields` (`B1-2`, `B1-7`) |
| 5 | `g1_05_stl_imported_preview.png` | Czysto wyrenderowana, cieniowana 12-otworowa powłoka `mini_buckyball.stl` przed przypisaniem tekstury |
| 6 | `g1_06_stl_rebuilt_mesh.png` | 12-otworowy STL zamieniony w płaską, nieoświetloną białą kulę po dodaniu `Uniform +Z` i zbudowaniu siatki + wpisy `"unspecified"` w Operations (`B2-3`, `B2-4`) |
| 7 | `g2_01_manual_box_size_field.png` | Lokalne zagęszczenie `Manual Box` (39 tys. tetów) — widoczna pod spodem prawdziwa perforowana siatka tetraedryczna + 17-cyfrowe floaty Gamma (`B3-6`, `B3-13`, potwierdzenie `B1-2`) |
| 8 | `g2_02_slab_region_mesh_spec.png` | `RegionMeshSpec` dla `inner_core` z zablokowanym `stale`, wylewającym się hashem `Topology fingerprint` i płaską neonowo-czerwoną płytką (`B3-7`, `B3-12`) |
| 9 | `g2_03_slab_mesh_strategy.png` | Dropdown `Mesh strategy` bez `thin_film_tetrahedral`/`swept_hex`, wyszarzony `Layered prism (exact)` i popup rozlany na 90% szerokości okna (`B3-8`, `B3-11`) |
| 10 | `g3_01_airbox_topology_3d.png` | Topologia airboxa w 3D (20 040 węzłów / 97 817 elementów / 10 566 ścianek) spójna z manifestem |
| 11 | `g4_01_mesh_quality_all_metrics.png` | Zakładka `Skewness` cicho pokazująca `SICN`, `Show heatmap` całkowicie zasłonięte białą sferą tekstury, status `Pending` (`B4-2`, `B4-4`, `B4-5`) |
| 12 | `g4_02_worst_element_3d_highlight.png` | Wszystkie 4 globalne bramki jakości `pass` mimo statusu `Pending` + podświetlenie najgorszego elementu `5870` w 3D (`B4-2`) |
| 13 | `g5_01_relax_gpu_magnetization_3d.png` | Zrelaksowana magnetyzacja FEM GPU na perforowanym buckyballu (`|⟨m⟩|=0.965117`, `FEM GPU f64`, wykres zbieżności `1.482e-4 T`, ale `Solver: —`) (`B5-5`) |
| 14 | `g5_02_post_rebuild_stale_overlay_check.png` | Wyczyszczone pole 3D po przebudowie, ale kręcący się status `accepted` (`"Accepted mesh mesh build"`), aktywny `Cancel build` i zatrzaśnięty stan `Preparation: Failed` (`B5-2`, `B5-4`, `B5-5`, `B5-6`) |

---

## 5. Priorytetyzowany rejestr błędów (P0 / P1 / P2) z przyczynami źródłowymi

Szczegółowy plan wdrożeniowy plik po pliku (wraz z kontraktami JSON/FMMT i listą testów regresyjnych TDD) został przygotowany dla wykonawców w zewnętrznym planie `audit_evidence/remediation_blueprint.md`.

### Priorytet P0 — Krytyczne blokery funkcjonalne (12)

| ID | Warstwa | Objaw w UI (dowód) | Przyczyna źródłowa (plik : linia) | Zalecana naprawa |
|---|---|---|---|---|
| **B1-1** | Backend (Rust + Python) | `POST /meshing/estimates/airbox` zawiesza się >80 s; Cancel wycieka blokadę i powoduje 3× `HTTP 429` (`g1_02`, `g1_03`). | `crates/fullmag-api/src/router_v2/handlers/meshing/mesh.rs:694-734` przekazuje permit `static PILOT` (`Semaphore(1)`) do `spawn_blocking` (`script.rs:5253-5287`, timeout 180 s, **brak `PythonHelperCancelHandle`**) → przerwanie żądania nie zabija procesu Gmsh. Dodatkowo `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py:74, 682-711, 788-865` używa `airbox_curvature_factor=0.15` i buduje **drugi** pełny 3D pilot dla wnęk (`:848-850`). | Podpiąć `PythonHelperCancelHandle` + strażnika `Drop` zabijającego podproces i zwalniającego `PILOT` natychmiast przy Cancel/timeout (45 s); w trybie `estimate_only=True` ograniczyć pilotowe `hmax >= max(reference_hmax, span/10)`, `curvature >= 0.50` i pominąć podwójną przebudowę pilota. |
| **B3-1** | Backend (Python) | `sizePreset` (`Coarse`/`Fine`), `sizeFactor` i `sizeFromCurvature` w `ObjectMeshSpecPanel` dają zerowy efekt (`1 535 / 7 734` identycznie). | `packages/fullmag-py/src/fullmag/meshing/_size_field_plan.py:1964-1986` (`_mesh_option_value`) sprawdza globalne `raw_mesh_options` **przed** `_single_geometry_value` (`per_geometry`). Ponadto `_gmsh_types.py:890-922` nie skaluje `hmax`/`hmin` przez `size_preset`, a `Mesh.MeshSizeFactor` (`_gmsh_fields.py:211`) jest ignorowane przy jawnych polach tła. | Nadać jawnym nadpisaniom `per_geometry` wyższy priorytet niż globalnym domyślnym, dodać deterministyczne mnożniki `size_preset` i skalować bazowe pole tła przez `size_factor`. |
| **B3-2** | Frontend | Przycisk `Build Object Mesh` w `ObjectMeshSpecPanel` jest cichym no-opem (0 żądań HTTP POST). | `apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx:501-517, 639-651, 1093`: nie wywołuje `acknowledgeCommitted()` po `persistObjectPolicy` (przechwycenie przez `InspectorDirtySelectionGuard.tsx:372-380`), nie przekazuje `MESH_CAPABILITIES_RESOURCE_KEY` ani jawnego `input: { object_id }`, i cicho ignoruje zwrócony `CommandResult`. | Wywołać `acknowledgeCommitted()`, przekazać jawne `object_id` i `MESH_CAPABILITIES_RESOURCE_KEY`, opakować `runMeshBuildCommand` w `try/catch` i wyświetlać powód blokady/błędu w panelu. |
| **B3-3** | Frontend | `"Build observation paused: no new mesh revision was published"` trwale blokuje wszystkie kolejne buildy aż do przeładowania strony; `Resume observation` kręci się w nieskończoność. | `apps/control-room/src/kernel/authoring/geometryLifecycleCommands.ts:224-236` zwraca `status: "pending"` gdy zakończona komenda ma `meshRevision === baseMeshRevision`; `geometryLifecycleCommandContributions.ts:957-958` wywołuje `releaseMeshOperation` tylko dla `status !== "pending"`, na stałe zostawiając zablokowane `currentMeshOperation` (`:1096-1102`). | Traktować terminalne `completed` z niezmienioną rewizją jako `status: "completed"` i natychmiast zwalniać `currentMeshOperation`; w `resumeMeshBuildObservation` zawsze zwalniać blokadę dla stanów terminalnych i dodać akcję resetu zawieszonej obserwacji. |
| **B3-4** | Backend (Rust) | `PUT /meshing/policies/objects/{id}` zwraca `HTTP 200`, ale po cichu usuwa wszystkie klucze `boundary_layer_*` (nawet z poprawnym selektorem `nearest_surface_to_point`) i czyści pola UI. | `crates/fullmag-authoring/src/builder.rs:1076-1194` (`ScriptBuilderPerGeometryMeshState`) **nie posiada żadnego z 7 pól `boundary_layer_*`**! `mesh.rs:2652` deserializuje payload przez Serde bez `deny_unknown_fields`, cicho je odrzucając. | Dodać wszystkie 7 pól `boundary_layer_*` do `ScriptBuilderPerGeometryMeshState`, przekazać przez `scene_per_geometry_mesh_options` do Pythona i walidować brak selektorów/tagów w UI oraz `_gmsh_fields.py:739-744`. |
| **B3-5** | Full-stack | `ObjectCoreRelaxation` rzuca nieobsłużony wyjątek Promise przy pustym `Surface sampling`, nie domyśla `Geometry name` i nie znajduje komponentu w Gmsh. | `ObjectMeshSpecPanel.tsx:557, 1093` rzuca błąd w nieobsłużonym `void runMeshBuildCommand(...)`; `live_geometry_mesh_build.rs:325` nazywa geometrie w Gmsh po `object.id`, gdy użytkownik wpisuje nazwę wyświetlaną `mini_buckyball_csg` (`_gmsh_fields.py:1122-1127`). | Złapać wyjątki walidacji w `ObjectMeshSpecPanel`, domyślnie ustawiać `geometryName = objectId` i `surfaceSampling = 12`, a w `commands.rs:2636-2681` oraz Pythonie mapować nazwy wyświetlane na kanoniczne `object.id`. |
| **B3-6** | Backend (Rust + Python) | `Mesh → Realized Size Fields` zawsze wyświetla `0 fields realized` mimo widocznego zagęszczenia `Manual Box` (39 tys. tetów) i `Edge/Corner` (61 tys. tetów) (`g2_01`). | `crates/fullmag-api/src/router_v2/handlers/meshing/mesh.rs:1625-1638` czyta `mesh_workspace.size_fields_realized` / `shared_domain_report.size_fields_realized`, których `live_geometry_mesh_build.rs:884-919` **nigdy nie zapisuje**; `geometry_mesh_build.py:113-125` zwraca tylko listę nazw `used_size_field_kinds` wewnątrz `mesh_provenance`. | Emitować ustrukturyzowaną tablicę `size_fields_realized` w `asset_pipeline.py` / `geometry_mesh_build.py` i publikować ją w `mesh_workspace` oraz `last_build_summary` w `live_geometry_mesh_build.rs`. |
| **B3-7** | Full-stack | Pełny potok `RegionMeshSpec` / `object_regions` jest nieaktywny: lokalne `Build Mesh` zwraca `"Choose FEM or FDM..."`, zagęszczenie w `inner_core` jest ignorowane (`98` tetów), region znika z `Mesh → Regions`, status na stałe `stale` (`g2_02`). | 8 przerw: `RegionMeshSpec.tsx:244-265` pomija `resourceData` w `createCommandContext`; `live_geometry_mesh_build.rs:321-344` i `geometry_mesh_build.py:91-107` pomijają `object_regions`; `live_geometry_mesh_build.rs:819-823` nie pakuje `object_region_markers`; `regionMeshLifecycle.ts:58-60` sprawdza `"conformal"` zamiast `"realized"`; `MeshRegionsSpec.tsx:108` czyta `reg.id` zamiast `reg.region_id`; `authoring.rs:2261-2272` zawsze emituje ostrzeżenie przebudowy. | Wdrożyć pełny kontrakt `object_regions` przez Rust + Python + `fullmag-plan` + `RegionMeshSpec.tsx` (`resourceData`) + `regionMeshLifecycle.ts` + `MeshRegionsSpec.tsx` + `mesh_region_membership.rs` (obsługa nie-Tet4). |
| **B3-8** | Full-stack | `order = 2` (P2) cicho wraca do P1 (`tet4`); w `Mesh strategy` brakuje `thin_film_tetrahedral` i `swept_hex`, a `swept_prism` jest zablokowany (`g2_03`). | `live_geometry_mesh_build.rs:283, 340` ignoruje `per_geometry.order`; `_gmsh_types.py:380-390` i `_gmsh_extraction.py:194-210` odrzucają `tet10`/`tri6`; `capabilities.rs:1724, 1802` publikuje `"implemented"`, podczas gdy `ObjectMeshPolicyPanelModel.ts:110-113` dopuszcza tylko `"validated"`/`"production_executable"`; `_gmsh_swept.py:9616-9619` nie ma generatora `swept_hex`; `remesh_cli.py:758-765` zeruje `mesh_statistics` dla nie-`tet4`. | Wdrożyć `Tet10`/`Tri6` w IR, FMMT v2, Pythonie i WebGL; odblokować `swept_prism` i dodać `thin_film_tetrahedral` + `swept_hex` w UI oraz `_gmsh_swept.py`; naprawić statystyki jakości i przekroje dla siatek mieszanych i P2; dodać czytelny komunikat solvera dla P2. |
| **A3 / Automesh** | Backend (Rust + Python) | Tryb `study.automatic_mesh` jest pomijany podczas przebudowy `remesh` w środowisku Docker. | `crates/fullmag-api/src/router_v2/handlers/simulation/commands.rs:245-253` kieruje wszystkie komendy `remesh` do `live_geometry_mesh_build.rs` → `geometry_mesh_build.py`, całkowicie omijając `_automatic_mesh.py:realize_automatic_mesh`. | Wykrywać `scene.study.automatic_mesh` w `live_geometry_mesh_build.rs` i przekazywać scenę do `realize_automatic_mesh` w `geometry_mesh_build.py` (wzorzec z `airbox_estimate.py:68-125`). |
| **B5-1** | Full-stack | Przełączenie `Study → Execution → Device` na `CPU` rozbija przygotowanie błędem `HTTP 422 execution_intent_conflict` (blokuje przebieg CPU `G5-5`). | `apps/control-room/src/modules/inspector/panels/StudyGlobalAuthoringModel.ts:530-571` ustawia `study.requested_device = "cpu"`, ale **nigdy nie czyści `study.compute_resources.gpu`**, przez co `world.py:8278-8315` zgłasza sprzeczność intencji. | Czyścić `study.compute_resources.gpu` w `StudyGlobalAuthoringModel.ts` przy wyborze `cpu` oraz automatycznie zdejmować nieaktualne `compute_resources.gpu` w `authoring.rs` po stronie backendu. |
| **B5-2** | Backend (Rust) | Zatrzaśnięty, nieodwracalny stan `Preparation: Failed` trwale blokuje `Compute Study` i `Prepare` mimo powrotu na GPU, przebudowy siatki i `Restore Runtime State` (`g5_02`). | `crates/fullmag-api/src/live_accepted_execution.rs:59-81, 630-644` zapisuje metadane `accepted_preparation_failure` w `snapshot.metadata`, których kolejne commity sceny, przebudowy siatki ani `Restore Runtime State` nigdy nie czyszczą. | Czyścić metadane błędu przygotowania przy każdym nowym commicie sceny, przebudowie siatki i `Restore Runtime State` oraz pozwalać na nową próbę `Prepare` dla nowszej `scene_revision`. |

### Priorytet P1 — Wysokie usterki funkcjonalne, wizualne i spójności (15)

| ID | Warstwa | Objaw w UI (dowód) | Przyczyna źródłowa (plik : linia) | Zalecana naprawa |
|---|---|---|---|---|
| **B1-2 / B2-3 / B4-5** | Frontend (3D) | Po przypisaniu tekstury `Uniform +Z` i zbudowaniu siatki FEM: (a) `mini_buckyball_csg` renderuje siatkę UV `SphereGeometry` zamiast perforowanego CSG (`g1_04`), (b) 12-otworowy STL zamienia się w płaską białą kulę (`g1_06`), (c) `Show heatmap` w `MeshQualitySpec` jest całkowicie zasłonięte białą sferą (`g4_01`). | `TextureTransformGizmo.tsx:2959-2980` (`isPersistentAuthoredTextureSurfaceEligible`) ustępuje `fdmSurfaceObjectIds` i `liveFieldCoveredObjectIds`, ale **ignoruje `femSurfaceObjectIds` oraz `meshQualityOverlayVisible`**, a ponadto używa nieoświetlonego `<meshBasicMaterial toneMapped={false} vertexColors />` (`:3629, 3653, 3682`). Następnie `TopologyMeshLayer.tsx:126-138` wymusza `shaderVisible: false` na `MeshPartLayer` nawet podczas heatmapy jakości, zerując `onGeometryReady` (`MeshPartLayer.tsx:852-859`). | Ustępować w `TextureTransformGizmo.tsx` przed `femSurfaceObjectIds` i `meshQualityOverlayVisible`; zamienić nieoświetlony `meshBasicMaterial` na oświetlony `meshStandardMaterial vertexColors`; nigdy nie wyłączać `MeshPartLayer.shaderVisible` przy aktywnej heatmapie jakości. |
| **B1-3** | Frontend | `BooleanNodeSection` rzuca 3× `HTTP 409 Conflict` (`scene revision mismatch`) przy szybkim dodawaniu operandów po edycji pola. | `BooleanNodeSection.tsx:242-262` wykonuje `await onFlushDraft()` (podbija `scene_revision` `N → N+1`), po czym wywołuje `commitGeometryStackTransaction` ze starym domknięciem `baseRevision = N`. | Czytać świeżą rewizję z `kernel.resources` po `onFlushDraft()` i serializować operacje boolowskie per-obiektową kolejką. |
| **B1-4** | Frontend | `SharedDomainMeshSpec`: brak walidacji `hmax >= hmin`, brak kontrolek `enableNarrowRegionRefinement`/`elementsAcrossThickness`, oraz górny przycisk `Apply Inspector` pozostaje wyłączony gdy stopka `Apply` jest aktywna. | `sharedDomainMeshPolicyDraft.ts:139-152` nie sprawdza `hmax >= hmin` ani `optimizeMethod`; `SharedDomainMeshSpec.tsx:297-363` pomija kontrolki narrow-region; `AppMenuBar.tsx:694-744` (`SessionAppMenuBar`) **nigdy nie subskrybuje `kernel.commands`** mimo `KernelProvider.tsx:266`. | Dodać subskrypcję `kernel.commands` w `AppMenuBar.tsx`, walidację `hmax >= hmin` i `optimizeMethod` w dirty-checku oraz brakujące kontrolki narrow-region w `SharedDomainMeshSpec.tsx`. |
| **B1-5** | Backend (Python) | `Avg Quality = 0.79989` identyczne dla `Netgen`, `HighOrder` i `Relocate3D`; `HighOrder` na P1 daje brak efektu (`Gamma min = 0.0006154`). | `packages/fullmag-py/src/fullmag/meshing/_gmsh_extraction.py:2150` czyta `gmsh.option.getNumber("Mesh.AvgQuality")`, którego Gmsh nie aktualizuje po `optimize(...)` (linia `1875` liczy już poprawnie `np.mean(sicn)`). `HighOrder` na P1 jest no-opem Gmsh. | Zastąpić linię `2150` przez `float(np.mean(sicn))`; oznaczyć/zablokować `HighOrder` dla P1 w UI i dodać czytelną notatkę w raporcie builda. |
| **B2-1** | Frontend | Po imporcie STL (`ImportedGeometry`) zakładka `Geometry` spada do `Box Geometry (100×100×10 nm)`. | `apps/control-room/src/modules/inspector/inspectors/objects/geometry/geometryShared.ts:285-290` (`normalizePrimitiveKind`) pomija `"importedgeometry"` → `default: "Box"`. `geometrySerialization.ts:177-186` nadpisuje `geometry_kind: "ImportedMesh"`. | Dodać `"importedgeometry"` / `"importedsurface"` w `normalizePrimitiveKind` i zachować oryginalny `geometry_kind` oraz `surface_asset_id`/`asset_path` podczas serializacji. |
| **B2-2** | Frontend | Przejściowe `HTTP 409` na `PUT /meshing/policies/universe` (pierwsze kliknięcie `Apply Policy`) i `POST /model/script/patch`. | `mesh.rs:832-842` porównuje `expected_revision` z globalnym `mesh_revision`, lecz `SharedDomainMeshSpec.tsx:588-603` nie unieważnia `MESH_UNIVERSE_POLICY_RESOURCE_KEY`. `ScriptAuthoringSessionBridge.tsx:522-578` wysyła `/script/patch` bez debouncingu. | Unieważniać `MESH_UNIVERSE_POLICY_RESOURCE_KEY` przy każdej zmianie polityki/przebudowie siatki; dodać 150 ms coalescing i cichy resync po 409 w `ScriptAuthoringSessionBridge`. |
| **B3-9** | Backend (Python + Rust) | Obiektowy `optimize=Relocate 3D, iters=3` ignorowany (`method='Netgen', iters=1`), a zakładka Quality obiektu pokazuje `"No per-element worst list published"`. | `_size_field_plan.py:1964-1986` nadpisuje obiektowy optymalizator globalnym; `_gmsh_types.py:9080-9145` rankuje tylko jedną globalną listę najgorszych elementów (często w 100% Airbox marker 99), którą `mesh.rs:3505-3559` filtruje dla obiektu do `[]`. | Uszanować obiektowy optymalizator w `_size_field_plan.py`; generować `worst_elements` osobno dla każdego `scope` (z obsługą `tet10`/`hex8`). |
| **B3-10** | Frontend | Jednorazowy wpis `GET .../data/domain/topology -> HTTP 200 binary decode failed` w szufladzie Errors. | `ControlRoomApi.ts:6418-6437` łapie `AbortError` i `requireApiInstanceCurrent()` w bloku `try` dekodera binarnego i loguje jako błąd dekodowania. | Nie logować anulowanych/przestarzałych żądań (`AbortError`) jako `"binary decode failed"`; dla prawdziwych błędów logować przyczynę i rozmiar bufora. |
| **B4-1** | Frontend | Rozjazd statusów `stale` między Explorerem a Inspektorami po edycji Airbox Padding bez przebudowy. | `meshExplorerNodes.ts:20-27, 105-128` nie przekazuje `freshness` do węzła rodzica `model:mesh`; `SharedDomainMeshSpec.tsx:206-209` nie sprawdza `resolveMeshBuildFreshness` (fałszywie pokazuje `Realized`); `objectExplorerNodes.ts` nie propaguje nieaktualności shared-domain. | Ujednolicić użycie `resolveMeshBuildFreshness` w `meshExplorerNodes`, `SharedDomainMeshSpec` i `ObjectMeshSpecPanel`. |
| **B4-2** | Frontend | `Mesh → Quality Gates` na czystych siatkach `Tet4` na stałe wyświetla `Pending` mimo 4/4 zdanych bramek jakości (`g4_01`, `g4_02`). | `MeshQualitySpec.tsx:345-350` wymaga `mixedCertificate.status === "valid"` do statusu `Qualified`, ignorując zdane globalne `checks` na siatkach bez warstw mieszanych. | Dla czystych siatek tetraedrycznych wyliczać `statePill` z globalnych `checks` (`Passed`/`Warning`/`Rejected`), a sekcję `Mixed-P1` oznaczać jako niedotyczącą. |
| **B4-3** | Full-stack | Za mały `Manual Box [100,100,100] nm` (dla sfery `160 nm`) przechodzi bez walidacji, zostawia nieaktualne diagnostics (`rev 30 vs 44`) i nie blokuje `Accept & Build`. | `airboxSpecShared.tsx:556-590` nie unieważnia `GEOMETRY_VALIDATION_RESOURCE_KEY` ani `MODEL_READINESS_RESOURCE_KEY`; `meshPreflightChecks.ts:25-45` sprawdza jedynie dodatniość wymiarów (bez zawierania obiektów ani `GEOMETRY_OBJECT_OUTSIDE_UNIVERSE` z `geometry.rs:807`). | Unieważniać `GEOMETRY_VALIDATION_RESOURCE_KEY` i `MODEL_READINESS_RESOURCE_KEY` po zapisie polityki; dodać kontrolę zawierania obiektów i blokadę `GEOMETRY_OBJECT_OUTSIDE_UNIVERSE` w `AirboxMeshSizingSpecs`, `meshPreflightChecks` i `commands.rs`. |
| **B4-4** | Full-stack | Zakładki `Skewness` i `Aspect` w `MeshQualitySpec` nie działają i cicho wyświetlają `SICN + Gamma` (`g4_01`). | `qualityStatistics.ts:13, 232-235` normalizuje tylko `sicn` i `gamma`; `MeshQualityAndHistorySpecViews.tsx:325-331` cicho wraca do wszystkich metryk przy pustym filtrze; Python nie emituje `skewness` i `aspect_ratio`. | Wyliczać `skewness` i `aspect_ratio` (histogramy + min/p05/mean/max) w Pythonie, znormalizować wszystkie 4 metryki w `qualityStatistics.ts` i usunąć cichy fallback w `MeshQualityAndHistorySpecViews.tsx`. |
| **B5-3** | Backend (Rust) | Zmiana samego `Device` (`GPU → CPU`) oznacza aktualną siatkę jako `Mesh stale` i wymusza zbędną przebudowę przed `study.run`. | `mesh.rs:2396` nie ustawia `validated_for_scene_revision = Some(scene.revision)` gdy `bound_geometry_mesh_is_current` (`live_geometry_mesh_build.rs:366-389`) potwierdza identyczny `input_sha256`. | Zwracać `validated_for_scene_revision: Some(scene.revision)` zawsze gdy `bound_geometry_mesh_is_current == Some(true)` i uznawać to w `artifactAssessment.ts`. |
| **B5-4** | Frontend | Po ukończeniu przebudowy `Operations → Mesh builds` pozostaje zawieszone na `accepted` z aktywnym `Cancel build` (`HTTP 409`) i blokuje `Compute Study` (`"A mesh command is already active."`) (`g5_02`). | `meshJobsModel.ts:238-243` opiera się na starym cache `SIMULATION_COMMANDS_PATH`, którego `invalidateMeshBuildStatus` (`geometryLifecycleCommandContributions.ts:767-771`) **nie unieważnia** po zakończeniu builda. | Dodać unieważnianie `SIMULATION_COMMANDS_PATH` przy zakończeniu builda i ignorować w `meshJobsModel.ts` wpis `accepted` dla komendy obecnej już w `last_build_summary` jako `completed`. |
| **B5-5** | Full-stack | Po przebudowie siatki (`77 722 → 77 619`): `View → Texture` pokazuje stare `available r252`, pasek statusu stare `Mesh rev 98`, `Mesh → Quality Gates` stare `77 722` i **nieistniejące indeksy `Element 77720/77721`**, a Telemetry pokazuje `Solver: —` (`g5_01`, `g5_02`). | Brak zbiorczego unieważniania zasobów jakości/statusu/pól po przebudowie (`geometryLifecycleCommandContributions.ts:767-771`); backend `session.rs:2595-2608` zachowuje w `latest_fields` wpisy z `artifact_field_locator.is_some()` po zmianie siatki; `FooterTelemetry.presentation.tsx:369-376` pokazuje `"—"` / `"Unknown"` po zakończeniu przebiegu. | Dodać kanoniczną funkcję `invalidateAllMeshRebuildResources(...)`, wycofywać wszystkie pola poprzedniej generacji siatki w `session.rs:2595-2608` oraz wyświetlać ostatni zrealizowany solver (`projected_gradient_bb · fem_native_gpu`) w `FooterTelemetry`. |

### Priorytet P2 — Usterki UX, układu i komunikatów (8)

| ID | Warstwa | Objaw w UI (dowód) | Przyczyna źródłowa (plik : linia) | Zalecana naprawa |
|---|---|---|---|---|
| **B1-6** | Frontend | `MeshBuildHistorySpec` Restore przywraca tylko Airbox (ignoruje `shared_domain`), a baner każe kliknąć `"Apply"` mimo przycisku `"Commit Policy"` (`g1_03`). | `meshBuildHistoryRestore.ts:10-23` pomija `snapshot.shared_domain`; `AirboxMeshSizingSpecs.tsx:142` vs `:579-583`. | Przywracać oba zrzuty (`shared_domain` + `universe`) i ujednolicić treść banera z etykietą przycisku. |
| **B1-7a** | Frontend | HUD widoku 3D drukuje surowy tekst `"topology freshness unknown"` (`g1_01`, `g1_03`, `g1_05`) — niezgodne z `.agents/instructions/frontend.md` §5. | `viewport3dTopologyStaleness.ts:77`. | Zastąpić przez `"Mesh not built"` / `"Mesh syncing"`. |
| **B1-7b** | Frontend | `MeshBuildLogConsole` w dolnym docku `Operations` przycina wiersze logów do 0 px wysokości (`g1_04`). | `MeshJobsPanel.tsx:539-541` + `footer-run-progress.css:1168-1187` (`overflow: hidden` w karcie o stałej wysokości ~135 px). | Zapewnić `min-height: 72px; overflow-y: auto` dla ciała tabeli logów. |
| **B1-7c** | Frontend | Węzeł `Realized Size Fields` w Explorerze pozostaje bursztynowy (`stale`) po udanych buildach bez własnych pól (`g1_04`, `g1_06`). | `meshExplorerNodes.ts:165` (`sizeFieldCount > 0 ? "ready" : "stale"`). | Zwracać `"ready"` / neutralny status przy `0` niestandardowych polach na aktualnej siatce. |
| **B2-4** | Full-stack | Aktywność `Operations → Run` drukuje surowy napis `"unspecified"` pod `Command mesh_build completed` (`g1_06`, `g3_01`, `g4_01`). | `crates/fullmag-api/src/router_v2/handlers/simulation/commands.rs:4773` wpisuje domyślny literał `"unspecified"`. | Przekazywać opisowy powód z UI i nie wyświetlać literału `"unspecified"`. |
| **B3-11** | Frontend | Otwarty dropdown `Mesh strategy` rozlewa się poziomo na ~90% szerokości całego okna (`g2_03`). | `primitives.css:1153-1161` (`.fm-select-content` bez `max-width` i zawijania długiego tekstu `DisabledReason`). | Ograniczyć `max-width` `.fm-select-content` i zawijać podtytuły opcji. |
| **B3-12** | Frontend | Hash `Topology fingerprint` (`sha256:...`) wylewa się poza prawą krawędź karty w `RegionMeshSpec` (`g2_02`). | `RegionMeshSpec.tsx:629-637` (brak `min-w-0 truncate` + `title`). | Dodać `min-w-0 truncate` oraz `title={lifecycle.topologyFingerprint}`. |
| **B3-13** | Frontend | Statystyki `SICN` / `Gamma` drukują surowe 17-cyfrowe floaty (`0.15026782191829718`) (`g2_01`, `g4_01`). | `MeshResourceView.tsx:39-48` (`formatValue` zwraca surowy `String(value)` dla liczb w `[1e-3, 1e4)`). | Zaokrąglać liczby zmiennoprzecinkowe do 4 cyfr znaczących / 4 miejsc po przecinku. |
| **B5-6** | Frontend | Literówka z powtórzonym słowem `"Accepted mesh mesh build"` w `Operations → Mesh builds` (`g5_02`). | `meshJobsModel.ts:98, 251` (`${activeTarget} mesh build` gdy domyślny `activeTarget === "mesh"`). | Unikać duplikowania słowa `"mesh"` przy składaniu nagłówka aktywnego builda. |

*(Łącznie: 12 P0 + 15 P1 + 8 pozycji P2 [z rozbiciem B1-7a/b/c], obejmujących wszystkie 35 wpisów `B1-1..B5-6` rejestru live oraz lukę Automesh z pre-audytu kodu.)*

---

## 6. Cztery filary pełnego uzupełnienia możliwości FEM Mesh w UI

Aby spełnić cel końcowy projektu — pełną, przetestowaną w UI obsługę wszystkich zagadnień siatki FEM — faza naprawcza realizuje cztery spójne filary opisane technicznie w `audit_evidence/remediation_blueprint.md`:

1. **Pełny potok regionów (`RegionMeshSpec` / `object_regions`):**
   - Rozszerzenie payloadu `fullmag.geometry_mesh_build.v1` o `object_regions` (`live_geometry_mesh_build.rs` → `geometry_mesh_build.py` → `asset_pipeline.py`), pakowanie `object_region_markers` w `fullmag-plan`, naprawienie `regionMeshLifecycle.ts`, `MeshRegionsSpec.tsx`, `RegionMeshSpec.tsx` (przyciski `Build Mesh` / `Apply & Build Mesh`) oraz endpointu `mesh_region_membership.rs` dla siatek mieszanych i P2.
2. **Wszystkie typy siatek i topologie mieszane (`free_tetrahedral`, `thin_film_tetrahedral`, `swept_prism`, `swept_hex`):**
   - Pełny zestaw strategii i parametrów (`throughThickness*`, `sweepDirection`, `transitionPolicy`, `exactLayerCount`) w `ObjectMeshSpecPanel` i `ObjectMeshPolicyPanelModel.ts`, odblokowanie statusu capability `"implemented"`, implementacja `generate_swept_hex_shared_domain_mesh` w `_gmsh_swept.py`, usunięcie błędnego odrzucania `swept_prism` przy domyślnym `hmin`/`Netgen`, odblokowanie `mesh_statistics`, przekrojów 3D i heatmapy jakości dla siatek mieszanych.
3. **Elementy P2 (`order = 2`):**
   - Przełącznik `order` w `SharedDomainMeshSpec`/`MeshRootSpec` i pełne przekazanie `per_geometry[*].order` oraz `object_regions[*].mesh_policy.order`; obsługa `tet10` (Gmsh typ 11) i `tri6` (Gmsh typ 9) w Pythonie, `fullmag-ir`, FMMT v2 (kody `5` i `3`), `topologyCodec.ts` i 4-podtrójkątowym renderowaniu `tri6` w WebGL; czytelny komunikat błędu dla etapów solvera wymagających P1.
4. **Niezawodność interaktywna, wizualizacja 3D i spójność stanu:**
   - Szybki, anulowalny estymator airboxa bez wycieku semafora `PILOT`; oświetlone renderowanie tekstur magnetyzacji z ustępowaniem przed siatką FEM i heatmapą jakości; pełne unieważnianie zasobów po przebudowie i zapisie polityk; czyste przełączanie `GPU ↔ CPU` bez zatrzaskiwania `Preparation: Failed` ani zbędnego unieważniania siatki.

---

## 7. Weryfikacja po naprawach (Przed / Po)

*Status: oczekuje na wdrożenie poprawek (`fixer-backend`, `fixer-ui`), weryfikację testów (`verifier`), odbudowę kontenerów (`env-builder`) i ponowne przeklikanie w UI (Zadanie 6). Tabela i zrzuty `audit_evidence/after/` zostaną uzupełnione bezpośrednio po zakończeniu retestu.*

| Obszar / Defekt | Stan PRZED (baseline `e2e99da904`) | Stan PO (po naprawach) | Dowód (`audit_evidence/after/`) |
|---|---|---|---|
| **Automesh & Estymator Airboxa (`B1-1`, A3)** | Zawiesza się >80 s; Cancel → `HTTP 429`; `remesh` omija `automatic_mesh` | *Do weryfikacji w Zadaniu 6* | *Oczekuje* |
| **3D CSG / STL / Heatmapa jakości (`B1-2`, `B2-3`, `B4-5`)** | UV-sfera / płaska biała kula zasłania CSG, 12-otworowy STL i heatmapę jakości | *Do weryfikacji w Zadaniu 6* | *Oczekuje* |
| **Regiony i lokalne zagęszczanie (`B3-7`, `B3-12`)** | `inner_core` ignorowane (`98` tetów), przycisk `Build Mesh` zablokowany, status `stale` | *Do weryfikacji w Zadaniu 6* | *Oczekuje* |
| **Wszystkie typy siatek i mieszanie (`B3-8`, `B3-11`)** | Brak `thin_film_tetrahedral`/`swept_hex`, `swept_prism` zablokowany, popup 90% ekranu | *Do weryfikacji w Zadaniu 6* | *Oczekuje* |
| **Siatki P2 (`order = 2`) i jakość (`B3-8`, `B4-4`, `B4-2`, `B3-13`)** | Cichy fallback do P1 (`tet4`), brak `Skewness`/`Aspect`, `Pending` na Tet4, 17-cyfrowe floaty | *Do weryfikacji w Zadaniu 6* | *Oczekuje* |
| **Polityki obiektowe, BL, Size Fields, Realized (`B3-1..B3-6`, `B3-9`)** | `sizePreset` zero efektu, `boundary_layer_*` wycinane, `Realized Size Fields = 0`, zacięta obserwacja | *Do weryfikacji w Zadaniu 6* | *Oczekuje* |
| **Airbox, walidacja Manual Box i spójność `stale` (`B1-4`, `B2-2`, `B4-1`, `B4-3`)** | Brak blokady za małego Manual Box, 409 na `PUT universe`, rozjazd `stale` i `Apply Inspector` | *Do weryfikacji w Zadaniu 6* | *Oczekuje* |
| **Solver GPU + CPU `relax`, odświeżanie 3D i UI (`B5-1..B5-6`)** | `CPU` → `HTTP 422`, zatrzaśnięte `Preparation: Failed` i `accepted`, out-of-bounds `Worst elements`, `Solver: —` | *Do weryfikacji w Zadaniu 6* | *Oczekuje* |
