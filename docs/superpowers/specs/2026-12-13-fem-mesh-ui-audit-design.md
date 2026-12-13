# Projekt: Testy generatorów meshu FEM, automesh, airboxa, regionów, jakości siatki i solvera magnetyzacji w UI Fullmag (Podejście A)

**Data:** 2026-12-13  
**Status:** Zatwierdzony przez użytkownika (po przeglądzie builder-check względem `origin/master` `d6e09ca985` i rozszerzeniu zakresu o pełne wsparcie wszystkich typów meshów, mieszania i zagęszczania w regionach w UI)  
**Docelowa ścieżka w repozytorium (po utworzeniu worktree):** `docs/superpowers/specs/2026-12-13-fem-mesh-ui-audit-design.md`

---

## 1. Intencja i uzasadnienie (Why)

Fullmag (`origin/master` `d6e09ca985`) ma w Control Room rozbudowany zestaw inspektorów zarządzania siatką FEM: główny przełącznik automatycznego przygotowania siatki (`AutomaticMeshPreparationControl` / `study.automatic_mesh` + `AirboxSizingDialog`), globalny `MeshRootSpec`, `SharedDomainMeshSpec`, rozbudowany `ObjectMeshPolicyPanel` (`ObjectMeshSpecPanel`), `RegionMeshSpec`, `MeshSizeFieldSpec`, rodzinę `AirboxMesh*`, `MeshQualitySpec` oraz `MeshBuildHistorySpec`.

Celem zadania jest sprawdzenie **bezpośrednio przez klikanie w żywym UI** (tak jak pracuje użytkownik końcowy), czy:
1. wszystkie zaprogramowane parametry generowania i modyfikacji siatki — w tym **automesh** (`AutomaticMeshPreparationControl` + `AirboxSizingDialog` + `calibrateFor`/`sizePreset`/`Load Effective Defaults`), globalne i obiektowe rozmiary, algorytmy 2D/3D, optymalizatory, krzywizna, narrow-region, boundary layers, size fields, **pełna obsługa polityk meshu na regionach (`RegionMeshSpec` → `object_regions`)** oraz parametry airboxa — faktycznie zmieniają wygenerowaną siatkę po `Apply` → `Rebuild`,
2. zmiany parametrów airboxa, obiektu i regionów przekładają się w przewidywalny i fizycznie sensowny sposób na:
   - geometrię i zagęszczenie siatki w airboxie oraz w ferromagnetyku,
   - wyniki analizy jakości siatki (`MeshQualitySpec`: `SICN`, `Gamma`, `Skewness`, `Aspect Ratio`, histogramy, podświetlanie najgorszych elementów w 3D, quality gates),
   - rozwiązanie solvera FEM (relaksacja magnetyzacji **m** w ferromagnetyku, energia wymiany i demagnetyzacji),
3. w całej pętli (`build` → zmiana parametrów → `rebuild` → `quality` → `relax`) nie ma martwych kontrolek, cichych błędów, zawieszonych draftów, rozjazdów rewizji/cache, błędów WebGL/3D ani błędów backendu/Gmsh.

Wszystkie wykryte usterki trafią do ustrukturyzowanego **audytu**, zostaną **naprawione w kodzie** (w tym **pełne podpięcie obsługi regionów w UI** do żywego potoku budowania siatki!) wraz z testami regresyjnymi, a cały pakiet testów w UI zostanie **powtórzony** po naprawach z dowodami przed/po.

---

## 2. Cele, nie-cele i anty-cele

### Cele
- Zbudowanie i uruchomienie świeżej, izolowanej instancji Fullmaga na bazie `origin/master` (`d6e09ca985`) w osobnym worktree przez `just docker-dev` z dostępem do lokalnego GPU RTX 4080.
- Przetestowanie bezpośrednio w przeglądarce (UI Control Room) wszystkich zaprogramowanych parametrów meshu FEM, `AutomaticMeshPreparationControl` (automesh), airboxa, regionów, analizy jakości siatki oraz wpływu siatki/airboxa na relaksację magnetyzacji w ferromagnetyku.
- **Dodanie pełnej obsługi regionów w UI (`RegionMeshSpec` / `object_regions`)** — w tym rozszerzenie mostka `live_geometry_mesh_build.rs` → `fullmag.geometry_mesh_build.v1` → `packages/fullmag-py/src/fullmag/meshing/geometry_mesh_build.py`, live geometry reuse oraz publikacji przynależności i jakości per-region, tak aby edycja polityki regionu w UI realnie sterowała Gmsh i była widoczna w statystykach oraz 3D viewporcie. *(Decyzja użytkownika #1)*
- Zbudowanie/zaimportowanie złożonej, a zarazem szybkiej w iterowaniu geometrii 3D typu `mini_buckyball` (OCC/CSG + lekki STL) oraz płytki z regionem wewnętrznym (`mini_slab_regions`).
- Sporządzenie kompletnego raportu audytowego po polsku (`docs/reports/2026-12-13-fem-mesh-ui-audit.md`) zawierającego tabelę wykonanych testów, metryki siatki i jakości, wyniki magnetyzacji, linki do dowodów wizualnych oraz rejestr błędów (P0/P1/P2) z przyczyną źródłową w kodzie.
- Naprawienie wykrytych błędów (UI, API/authoring, backend meshing) wraz z testami jednostkowymi/integracyjnymi oraz ponowne przejście procedury testowej w UI potwierdzające poprawki.

### Nie-cele
- Brak pełnej kampanii naukowej konwergencji na pełnoskalowym 5 µm `examples/buckyball/buckyball.stl` (362 516 trójkątów — zbyt ciężki do kilkudziesięciu iteracji interaktywnych w UI).
- Brak testowania ścieżki FDM (poza weryfikacją braku wycieku kontrolek FDM w sesji FEM).
- Brak wdrażania pełnego solvera FEM 2. rzędu (P2) ani niezaimplementowanej w Pythonie strategii `swept_hex`.

### Anty-cele (co oznaczałoby porażkę mimo „zielonych testów”)
- Ominięcie klikania w UI przez wysyłanie samych żądań `curl`/Python API zamiast faktycznej interakcji przez przeglądarkę.
- Cichy fallback wymuszonego GPU na CPU lub ignorowanie błędów konsoli przeglądarki / utraconego kontekstu WebGL.
- Pominięcie parametru tylko dlatego, że „wygląda na działający w kodzie” bez faktycznego przetestowania w żywym UI i zapisania wyniku.
- Naprawianie błędów przez wyłączanie walidacji, ciche usuwanie działających funkcji albo omijanie testów.
- Zabrudzenie głównego checkoutu `/home/kkingstoun/git/fullmag/fullmag` (ma niezapisane zmiany z innej sesji) lub pozostawienie artefaktów binarnych zaśmiecających git / dysk.

---

## 3. Ograniczenia środowiskowe i kontrakt repozytorium

1. **Izolacja worktree (`AGENTS.md`):** główny checkout `/home/kkingstoun/git/fullmag/fullmag` jest dirty i o 557 commitów za `origin/master` — nie wolno go modyfikować. Tworzymy dedykowane worktree `/home/kkingstoun/git/fullmag/worktrees/fem-mesh-ui-audit-20261213` bezpośrednio z `origin/master` na gałęzi `antigravity/fem-mesh-ui-audit-20261213` i rejestrujemy je przez `fullmag_storage.py register`.
2. **Jedyna ścieżka builda i uruchomienia:** `just docker-dev` w grupie Compose `fullmag-worktree-<worktree_id>` (z własnym portem loopback, prywatnym wolumenem Docker i dostępem do GPU). Zabronione jest budowanie na hoście przez `cargo`/`cmake` lub ręczne `docker run`.
3. **Budżet dysku:** ~87 GB wolnego na `/` (80%). Nie tworzymy in-tree `<worktree>/target`, korzystamy z istniejących współdzielonych wolumenów i obrazów Docker (`fullmag/development-*` oraz `fullmag/fem-gpu-toolchain` są już w cache).
4. **Reguły frontendu i dowody WebGL:** zmiany w viewporcie i inspektorach muszą spełniać kontrakt z `.agents/instructions/frontend.md` (widoczny canvas, niezagubiony kontekst WebGL, niezerowy drawing buffer, stabilny panel Inspectora).
5. **Przechowywanie artefaktów binarnych *(moja propozycja — call)*:** zrzuty ekranu (PNG) i wygenerowany `mini_buckyball.stl` przechowujemy poza gitem w trwałym katalogu artefaktów tej konwersacji (`/home/kkingstoun/.gemini/antigravity/brain/9e09de4e-acfe-429d-b983-4468f8f65711/audit_evidence/` oraz w katalogach workerów dla osi czasu Swarm UI), dzięki czemu przeżyją one `just worktree-close` i nie zaśmiecą repozytorium. W PR na `master` commitujemy wyłącznie: dokument projektu (`docs/superpowers/specs/...`), raport audytowy markdown (`docs/reports/2026-12-13-fem-mesh-ui-audit.md`), kod napraw, testy regresyjne oraz lekki skrypt generujący geometrię testową.
6. **Integracja po zakończeniu:** zgodnie z domyślną autoryzacją z `AGENTS.md`, po zweryfikowanych naprawach commitujemy zmiany logicznymi etapami na branchu zadania, otwieramy PR do `master`, a po merge zamykamy worktree przez `just worktree-close`.

---

## 4. Rozważane podejścia i wybór

| Podejście | Opis | Kompromis | Decyzja |
|---|---|---|---|
| **A (Wybrane)** | Pełna kampania klikana bezpośrednio w żywym UI na lekkiej geometrii `mini_buckyball` (+ płytka z regionem) prowadzona przez `/swarm`: testy UI → równoległy audyt kodu → autonomiczne naprawy (w tym pełna obsługa regionów w UI) → pełny retest w UI. | Dłuższy czas interakcji w przeglądarce niż skrypt automatyczny, ale najwyższa wierność wobec realnego UX, 3D WebGL i stanów draftów. | **Wybrane przez użytkownika** |
| **B** | Klikanie głównych ścieżek w UI + skrypt Playwrighta do pełnej macierzy permutacji pól. | Szybszy retest, lecz ryzyko przeoczenia subtelnych błędów wizualnych 3D/inspektorów poza główną ścieżką. | Odrzucone |
| **C** | Jak A, ale z ręczną bramką zatrzymania między audytem a fazą naprawczą. | Dodatkowa runda oczekiwania na akceptację listy błędów przed startem napraw. | Odrzucone |

---

## 5. Rozstrzygnięcia szczegółowe po weryfikacji kodu (`origin/master`)

| Temat | Ustalony kontrakt | Źródło decyzji |
|---|---|---|
| **1. `RegionMeshSpec` / `object_regions` w UI** | **Pełna obsługa w UI (w zakresie napraw):** rozszerzamy mostek Rust↔Python (`live_geometry_mesh_build.rs` → `fullmag.geometry_mesh_build.v1` → `geometry_mesh_build.py`), usuwamy blokadę pomijania regionów przy live mesh build / reuse i weryfikujemy w UI lokalne zagęszczenie oraz jakość per-region. | **Decyzja użytkownika** |
| **2. `AutomaticMeshPreparationControl` (`study.automatic_mesh`)** | **Pełny audyt + naprawy:** testujemy tryb ON i OFF, `AirboxSizingDialog`, tolerancje, poprawne blokowanie pól `"Set by FEM"` oraz wpływ na siatkę airboxa, jakość i magnetyzację. | **Z intencji użytkownika („automesh”)** |
| **3. Elementy P2 (`order = 2`)** | **Pełne wsparcie meshowania i analizy jakości w UI (2b):** odblokowujemy i naprawiamy przekazywanie `order = 2` (P2) w `ObjectMeshSpecPanel`, `RegionMeshSpec` oraz żywym potoku `live_geometry_mesh_build.rs` → `geometry_mesh_build.py`, tak aby można było wygenerować, zwizualizować i przeanalizować jakościowo siatkę P2 bezpośrednio w UI; jeżeli solver FEM nie wspiera P2 dla danego kroku, ma zwracać czytelny komunikat bez cichego przycinania rzędu. | **Decyzja użytkownika (wszystkie typy meshów działające w UI)** |
| **4. Strategie warstwowe i mieszanie (`swept_prism`, `thin_film_tetrahedral`, `swept_hex`, mixed mesh)** | **Pełne wsparcie w UI i backendzie meshowania (3c+):** udostępniamy w UI i naprawiamy pełny przepływ dla wszystkich zaprogramowanych typów siatek i mieszania topologii (`free_tetrahedral`, `thin_film_tetrahedral`, `swept_prism` / mixed prism+pyramid+tet oraz `swept_hex` / `exactLayerCount` / `throughThickness*`), tak aby każdy typ meshu dało się wyklikać, zbudować, zwizualizować i sprawdzić w `MeshQualitySpec` oraz `MixedTopologyProvenance` bezpośrednio w UI. | **Decyzja użytkownika (wszystkie typy meshów i mieszanie działające w UI)** |
| **5. Ścieżka wykonania solvera FEM w Grupie 5** | **FEM GPU jako główna + 1 kontrola FEM CPU (4a):** główna seria relaksacji na RTX 4080 (`gpu`, `projected_gradient_bb`, double precision, z kontrolą braku cichego fallbacku CPU) + 1 przebieg bazowy na `cpu` dla weryfikacji spójności. | **Moja propozycja (call — sprawdź przy akceptacji)** |
| **6. Warstwy przyścienne (`boundaryLayer`)** | `_gmsh_fields.py` wymaga jawnych tagów powierzchni/krzywych Gmsh lub selektorów `nearest_surface_to_point`; testujemy zarówno konfigurację z selektorami, jak i zachowanie UI, gdy selektory są puste (czy UI ostrzega zamiast cicho ignorować). | **Ustalenie z kodu (builder-check)** |

---

## 6. Geometrie testowe i konfiguracja fizyczna FEM

Oryginalny `examples/buckyball/buckyball.stl` ma 362 516 trójkątów i średnicę 5 µm, więc do kilkudziesięciu iteracji interaktywnych w UI przygotowujemy 3 dopasowane modele (budowa siatki rzędu 2–15 s, relaksacja FEM w sekundach):

1. **Model główny 1 — `mini_buckyball_csg` (OCC/CSG budowany bezpośrednio w UI):**
   - Pusta sfera ferromagnetyczna (`Sphere` `R_out = 80 nm` minus `Sphere` `R_in = 55 nm`, grubość ścianki `25 nm`) z **6 symetrycznymi otworami przelotowymi** wyciętymi cylindrami wzdłuż osi głównych X, Y, Z (UI obsługuje `Sphere`, `Cylinder` z `Principal axis` X/Y/Z i Ribbon `Subtract A − B`; `Rotate` jest w UI wyłączone).
   - Zapewnia jednocześnie zakrzywione powierzchnie OCC, ostre krawędzie wycięć, wąskie mostki między otworami (test `narrowRegionRefinement` i `curvatureFactor`), wewnętrzną jamę powietrzną (cavity air) i zewnętrzny airbox.
2. **Model główny 2 — `mini_buckyball.stl` (Import STL bezpośrednio przez UI `StartScreen` → `Import` w aktywnym workspace FEM):**
   - Lekki, poprawny topologicznie (watertight) plik STL pustej klatki buckyball-like (~1 500 – 4 000 trójkątów, skala docelowa ~160 nm), wygenerowany lekkim skryptem pomocniczym do katalogu `audit_evidence/` i wczytany przez dialog `Import STL` w UI.
   - Weryfikuje całą ścieżkę `ImportedGeometry` w UI: upload, jednostki/skalowanie, podgląd STL w 3D, generowanie konformalnej siatki z airboxem i rebuild po zmianie parametrów.
3. **Model uzupełniający 3 — `mini_slab_regions` (cienka płytka `120 × 80 × 16 nm` z wydzielonym regionem wewnętrznym, np. centralny krążek/pas):**
   - Służy do przetestowania **pełnej obsługi `RegionMeshSpec`** (lokalne zagęszczenie na regionie, przynależność elementów, jakość per-region) oraz strategii warstwowych (`thin_film_tetrahedral`, capability-gating `swept_prism` / `throughThicknessElements`).

### Fizyka ferromagnetyka (Grupa 5)
- Materiał wzorowany na `examples/buckyball/params.txt`: $M_s = 400\text{ kA/m}$, $A_{\text{ex}} = 8\text{ pJ/m}$ ($l_{\text{ex}} \approx 8.9\text{ nm}$), włączona wymiana + demagnetyzacja (open airbox).
- Stan początkowy jednorodny + umiarkowane pole bias (dobrane przez wykonawcę np. $B_x = 0.15\text{–}0.25\text{ T}$), tak aby stan równowagi był nietrywialny, wrażliwy na zmianę airboxa i zbiegał w krótkim czasie.
- Solver FEM: etap `relax` (`projected_gradient_bb`, double precision) na **FEM GPU** dla wszystkich wariantów + 1 kontrolny przebieg na **FEM CPU**; rejestrujemy $\langle m_x, m_y, m_z \rangle$, energię całkowitą / demagnetyzacji / wymiany, status device receipt oraz wizualizację wektorów/skalara **m** w 3D viewporcie.

---

## 7. Macierz testów klikanych bezpośrednio w UI

Wszystkie kroki wykonywane są przez klikanie w przeglądarce. Dla każdego przebiegu notujemy: **parametry → status `Apply` i `Build/Rebuild` → czas budowy → liczba elementów i węzłów (ferromagnetyk + airbox + regiony) → metryki jakości (`SICN`, `Gamma`, `Skewness`, `Aspect Ratio`, quality gates) → stan 3D viewportu (canvas/WebGL, airbox, ferromagnetyk) → błędy konsoli/API/UI**.

### Grupa 1: Ścieżka bazowa, `AutomaticMeshPreparationControl` (automesh) i przebudowa (`MeshRootSpec`, `SharedDomainMeshSpec`)
- Nowa sesja FEM (GPU) → zbudowanie `mini_buckyball_csg` w UI (oraz osobny test sesji z `Import STL` dla `mini_buckyball.stl`).
- **Automesh (`AutomaticMeshPreparationControl` / `study.automatic_mesh`):**
  - tryb **ON**: test `AirboxSizingDialog`, zmiana tolerancji/trybu automatycznego, sprawdzenie blokad `"Set by FEM"` w inspektorach Airbox i Object, `Build Shared-Domain Mesh`, ocena jakości i rozmiaru airboxa;
  - przełączenie na **OFF**: sprawdzenie czystego odblokowania pól ręcznych bez utraty/rozjazdu draftów.
- **Globalny `MeshRootSpec` / `SharedDomainMeshSpec`:**
  - `Load Effective Defaults` → `Apply` → `Build Shared-Domain Mesh` (`not built` → `building` → `current`, logi w `MeshJobsPanel` / `MeshBuildLogConsole`);
  - zmiany parametrów + `Apply` → `Rebuild` (`MeshRebuildConfirmDialog`, propagacja `stale`):
    - `hmax` / `hmin` (zgrubny vs gęsty + test walidacji `hmax < hmin`),
    - `growthRate` (np. `1.2` vs `2.0`),
    - `curvatureFactor` (np. `0.2` vs `0.8`),
    - `enableNarrowRegionRefinement` (OFF vs ON, `elementsAcrossThickness`, `narrowRegionResolution`),
    - `optimizeQuality` (OFF vs ON) oraz wszystkie 3 opcje `optimizeMethod`: `Netgen`, `HighOrder`, `Relocate3D`;
  - **`MeshBuildHistorySpec`:** lista buildów i **Restore draft** → `Apply` → `Rebuild`.

### Grupa 2: Polityka obiektu, generatory, pola rozmiaru i regiony (`ObjectMeshPolicyPanel`, `MeshSizeFieldSpec`, `RegionMeshSpec`)
- **Presety i kalibracja:** `calibrateFor`, `sizePreset` (Coarse → Normal → Fine), `sizeFactor`, `sizeFromCurvature`.
- **Algorytmy i opcje meshera:** `algorithm2d`, `algorithm3d`, `smoothingSteps`, `optimize`, `optimizeIterations`, `computeQuality`, `perElementQuality`, weryfikacja obsługi/blokady `order = 2` (P2).
- **Lokalne pola rozmiaru i warstwy:**
  - `manualBoxSizeField` (`VIn` < `VOut` w części `mini_buckyball` + weryfikacja wizualna w 3D i w `MeshSizeFieldSpec`),
  - `coreRelaxation` (`ObjectCoreRelaxation`),
  - `boundaryLayer` (z selektorami `nearest_surface_to_point` / tagami oraz sprawdzenie zachowania przy pustych selektorach) i `edge*` / `corner*` / `interface*`,
  - `MeshSizeFieldSpec`: lista zrealizowanych pól i filtr źródeł.
- **Regiony i strategie warstwowe (na `mini_slab_regions`):**
  - **`RegionMeshSpec`:** utworzenie regionu w UI, włączenie polityki meshu regionu (`maxElementSize`, `minElementSize`, `transitionDistance`), `Build/Rebuild`, weryfikacja lokalnego zagęszczenia, przynależności elementów i metryk jakości per-region (początkowo zidentyfikowane jako luka w mostku live build → naprawiane i w pełni weryfikowane po poprawce!);
  - `meshStrategy`: `free_tetrahedral`, `thin_film_tetrahedral`, weryfikacja `DisabledReason` dla `swept_prism` / `swept_hex`.

### Grupa 3: Airbox / Universe (`AirboxMesh*`) i wpływ na ferromagnetyk
- `extentMode`: **`auto`** (auto-airbox + `Load Effective Defaults`) vs **`manual`** (`manualSize`, `manualCenter`), zmiana `padding` (mały vs duży).
- Rozmiary i gradacja w airboxie: `airbox_hmax`, `airbox_hmin`, `airbox_grading` (`default`, `auto`, `geometric`, `linear`), `airbox_growth_rate`, `curvatureFactor`, `narrowGapResolution`.
- `AirboxMeshTopologySpec`: widoczność airboxa, `wireframeVisible`, `boundsVisible` w 3D viewporcie.
- `AirboxMeshStatisticsSpec` i `AirboxMeshQualityGatesSpec`: spójność statystyk airboxa z manifestem i propagacja `stale` między `Mesh`, `Airbox`, `Object` i `Region`.

### Grupa 4: Analiza jakości siatki (`MeshQualitySpec`)
- Wszystkie metryki: `All`, `SICN`, `Gamma (γ)`, `Skewness`, `Aspect Ratio`.
- Histogramy, wartości min / p05 / mean / max, progi quality gates (pass/warn/fail).
- Interakcja **hover na binach histogramu** + klikanie **najgorszych elementów (`worstElements`)** i podświetlanie w 3D (`MeshSizeHighlightLayer`) bez utraty WebGL.
- Porównanie jakości między: automesh ON, siatką zgrubną bez optymalizacji, `Netgen` / `Relocate3D`, `curvatureFactor`/`narrowRegion` oraz różnymi trybami `airbox_grading`.

### Grupa 5: Wpływ na solver FEM i magnetyzację w ferromagnetyku
- Na `mini_buckyball_csg` uruchamiamy `relax` (`projected_gradient_bb`, **FEM GPU**) bezpośrednio z UI dla min. 4 konfiguracji:
  1. **Baseline (automesh ON / domyślny airbox)**,
  2. **Zagęszczony ferromagnetyk** (mniejsze `hmax`/`hmin` + `curvatureFactor`/`narrowRegion`),
  3. **Zmieniony airbox** (mały vs duży padding oraz `linear` vs `geometric` grading / duży `airbox_hmax`),
  4. **Inny optymalizator / rozkład siatki** (np. `Netgen` vs `Relocate3D` lub `coreRelaxation`),
  + **1 przebieg kontrolny na FEM CPU** (wariant bazowy) do sprawdzenia spójności i braku cichych rozjazdów.
- Weryfikujemy w UI: start i postęp solvera, device receipt (brak cichego fallbacku), wpływ parametrów siatki i airboxa na $\langle m \rangle$ oraz energię demagnetyzacji/wymiany, a także poprawne odświeżenie pola magnetyzacji w 3D po kolejnej przebudowie siatki.

---

## 8. Audyt, naprawy i powtórzenie testów

1. **Raport audytowy (`docs/reports/2026-12-13-fem-mesh-ui-audit.md`):** pełna tabela przebiegów, metryki siatki/jakości/magnetyzacji, odniesienia do dowodów wizualnych w `audit_evidence/` oraz rejestr błędów **P0 / P1 / P2** ze wskazaniem plików i przyczyn źródłowych.
2. **Faza naprawcza:**
   - naprawa wszystkich wykrytych błędów **P0 i P1** (oraz niekontrowersyjnych **P2**),
   - **pełna implementacja obsługi regionów i zagęszczania w regionach w UI (`RegionMeshSpec` / `object_regions`)** w żywym potoku `live_geometry_mesh_build.rs` → `fullmag.geometry_mesh_build.v1` → `geometry_mesh_build.py` (z testami Rust + Python + frontend Vitest),
   - **pełne wsparcie wszystkich typów meshów i mieszania (mixed meshes) w UI i mesherze**: `free_tetrahedral`, `thin_film_tetrahedral`, `swept_prism` (mixed prism/pyramid/tet), `swept_hex`, `throughThickness*` / `exactLayerCount` oraz meshowanie i analiza jakości `order = 2` (P2), z czytelną diagnostyką solvera dla nieobsługiwanych kombinacji fizyki,
   - eskalacja do użytkownika tylko w razie odkrycia problemu wymagającego łamiącej zmiany w publicznym kontrakcie fizyki / `ProblemIR` / Python DSL.
3. **Retest po naprawach:** przebudowa instancji w tym samym worktree (`just docker-dev`) i ponowne przeklikanie w UI wszystkich ścieżek, w których wystąpiły błędy, pełnego cyklu `RegionMeshSpec` oraz pełnej pętli `automesh / build → zmiana parametrów → rebuild → quality → relax`. Raport zostaje uzupełniony o tabelę **Przed / Po** i zrzuty końcowe.

---

## 9. Organizacja `/swarm` (po akceptacji projektu i planu)

1. **`env-builder`** (`inherit`): tworzy worktree `worktrees/fem-mesh-ui-audit-20261213` z `origin/master`, rejestruje w `fullmag_storage.py`, uruchamia `just docker-dev` (z GPU), generuje lekki `mini_buckyball.stl` do `audit_evidence/`, potwierdza zdrowie API/UI i odbudowuje kontenery po poprawkach.
2. **`ui-tester`** (`inherit`, deleguje interakcje przeglądarkowe do subagenta `browser`): klika przez wszystkie 5 grup w Control Room, zbiera metryki i zrzuty ekranu (flagowane do Swarm UI), a po poprawkach wykonuje pełny retest.
3. **`code-auditor`** (`inherit`, read-only + pisanie raportu audytu): na bieżąco bada przyczyny źródłowe usterek zgłaszanych przez `ui-tester` w kodzie frontendu/Rust/Python i redaguje `docs/reports/2026-12-13-fem-mesh-ui-audit.md`.
4. **`fixer-ui` i `fixer-backend`** (uruchamiani po audycie z rozłączną własnością katalogów: `apps/control-room/**` vs `crates/**` + `packages/**`): wdrażają poprawki, pełną obsługę `object_regions` i testy regresyjne.
5. **`verifier`** (`inherit`): sprawdza diff, uruchamia testy jednostkowe/integracyjne (Vitest, Cargo, pytest) i kontroluje zgodność z `AGENTS.md` oraz `.agents/instructions/frontend.md`.
6. **`monitor`**: standardowy stall monitor z `swarm_monitor`.

---

## 10. Co zostaje do decyzji wykonawcy (Builder)

- Dokładny port loopback przydzielony przez `just docker-dev` i konkretne wartości rozmiarów `hmax`/`hmin` dobrane tak, aby pojedynczy rebuild trwał poniżej ~30 s.
- Dokładna geometria otworu/regionu w `mini_slab_regions` i gęstość trójkątów w `mini_buckyball.stl` (cel: ~1.5–4 tys. trójkątów, watertight).
- Dokładna wartość pola bias dla etapu `relax` (np. `0.15 T` vs `0.25 T`) dająca szybką zbieżność przy wyraźnej wrażliwości na airbox i gęstość siatki.
- Podział napraw na logiczne, atomowe commity na gałęzi zadania.
