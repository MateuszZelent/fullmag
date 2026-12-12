# Audyt UI/UX, Inspekcja Produkcyjna Na Żywo, Dostępność WCAG 2.2 AA i Ergonomia Tworzenia Testów — FullMagValid

- **Data audytu:** 2026-12-12
- **Zakres:** Portal webowy FullMagValid (`testlab/portal/web/src/`), powiązane kontrakty prezentacji i wersjonowania w `testlab/portal/orchestration/src/` oraz `testlab/portal/api/src/`, a także inspekcja produkcyjna na żywo pod adresem `https://valid.fullmag.mzelent.pl:8443/?scenario=mx3-demagcube&tab=variants` (tryb w 100% tylko do odczytu).
- **Zastosowane ramy kryteriów:** `better-interface` (macierz pokrycia 6 domen, reguły eskalacji `HIGH`, konsolidacja systemowa, werdykt `Block` / `Approve`), `design-review` (10 wymiarów oceny interfejsu + zachowanie mocnych stron) oraz wiążący kontrakt wizualny i architektoniczny projektu Fullmag (`AGENTS.md`, `.agents/instructions/frontend.md`).
- **Dokumenty powiązane:**
  - Audyt biznesowy, operacyjny i fizyczny: `docs/audits/2026-12-12-fullmagvalid-business-and-physics-audit.md`
  - Specyfikacja projektowa FullMagValid v4 i Stage Recordera: `docs/superpowers/specs/2026-12-12-fullmagvalid-v4-production-and-stage-recorder-design.md`

---

## 1. Podsumowanie Wykonawcze, Metodologia i Pokrycie Domen

### 1.1. Werdykt (`better-interface`): **`Block`**

Portal **FullMagValid** wprowadza wartościową architekturę **Study Studio** dla walidacji mikromagnetycznej (4-grupowe drzewo badania, translacja `.mx3` → Fullmag Python, kalibracja i zamrażanie wzorca MuMax3 Oracle OVF, podgląd wariantów FEM z Airboxem, ewaluacja próbna tolerancji *dry-run* na historii oraz trójwymiarowy werdykt *wykonanie × wierność × fizyka*). Połączenie pełnego audytu kodu źródłowego z inspekcją produkcyjną na żywo (`https://valid.fullmag.mzelent.pl:8443`) wykazuje jednak **12 błędów blokujących (`B-01..B-12`, `BLOCKING / HIGH`)** oraz **7 skonsolidowanych grup barier ergonomicznych (`M-01..M-07`, `MEDIUM`)**, które w obecnym stanie:

1. **Niszczą pliki pakietów testowych i blokują tworzenie testów UI:** kliknięcie `Nowa wersja` na istniejącym scenariuszu i zapisanie formularza `ScenarioDraftForm` bezpowrotnie kasuje `scenario.spec.ts` / `scenario.py` / `reference.mx3` w nowej wersji (`extraFiles = {}`), nowy szkic UI nie posiada żadnego edytora `scenario.spec.ts`, edycja pola `ID` w tabeli kryteriów odmontowuje wiersz i gubi fokus po każdym znaku, a zakładka `Skrypty i wzorce` na testach Playwright wyświetla przycisk MuMax3, tabelę `numeric.close` oraz podświetlanie składni Pythona.
2. **Prezentują fałszywe lub wewnętrznie sprzeczne dane diagnostyczne na żywym Hubie:** tabela parytetu (`?tab=results`) oznacza wszystkie warianty GPU jako `"CPU"` obok zużycia VRAM `1.31–1.75 GiB`; zakładka `Historia` wyświetla ucięte nagłówki `"Baza A (run:run_)"` oraz sprzeczny baner regresji zgłaszający jednocześnie `PASS` (z MuMax3 Oracle) i `FAIL` (z Fullmaga) na tym samym commicie `02b0677f`; szyna boczna zgłasza `4` scenariusze wymagające powtórzenia przy `0` w widoku `Macierz regresji`; a Kreator v3 pokazuje `3` kombinacje zablokowane przez planner w Kroku 3, po czym raportuje `Zablokowane przez planner: 0` w Kroku 4.
3. **Degradują stabilność i przestrzeń roboczą na standardowych ekranach `1440×900` i `1280×800`:** niepaginowane renderowanie wszystkich **750 historycznych uruchomień** naraz (w parze z zapytaniami N+1 SQLite i przejściowymi błędami `HTTP 502` połykanymi przez pusty blok `catch {}`) spowalnia DOM; rozbudowany baner świeżości (`~230px`) wraz z dolnym dokiem zostawia na `1440×900` **mniej niż `200px`** wysokości na treść zakładki (`< 100px` na `1280×800`); a próg `@container study-stage (inline-size < 780px)` powoduje, że tryb `"Obok siebie (.mx3 ↔ Fullmag)"` na desktopie `1440×900` układa edytory w pionową kolumnę o wysokości `4776px`.
4. **Łamią semantykę kolorów, kontrast WCAG 2.2 AA i dostępność klawiaturową:** wszystkie globalne komunikaty błędów `bannerNotice` renderują się na **zielono** (`tl-alert--ok`), podczas gdy nieistniejąca klasa `tl-alert--warn` spada do **czerwonego** `.tl-alert`; odznaki stanów w motywie jasnym mają kontrast **`1.43:1`–`2.17:1`** (w ciemnym liczniki błędów mają **`2.32:1`**); edytory CodeMirror `readOnly` więżą klawisz `Tab`; a na telefonie `390×844` prawa listwa i nagłówek ulegają ucięciu i nakładaniu.

### 1.2. Pięć zmian o najwyższej dźwigni (Highest-Leverage Changes)

1. **Zabezpieczenie wersjonowania pakietów i wdrożenie docelowego `Stage Recorder Rail` dla testów UI:** zachowywać `package_files` i `entrypoint_source` przy `Nowa wersja`, ustabilizować `rowKey` w tabeli kryteriów, odseparować tryb UI (`TypeScript`) od fizycznego (`MuMax3/Python`) w `StudyDefinitionTab` oraz zastąpić martwy formularz kroków UI zintegrowanym rejestratorem **Mode A + Mode B (`Ctrl+Click` → `Stage` + `Auto-Seed` + `GuardianSuite`)** opisanym w `docs/superpowers/specs/2026-12-12-fullmagvalid-v4-production-and-stage-recorder-design.md`.
2. **Naprawa spójności danych diagnostycznych w tabelach wyników, historii, macierzy i kreatora:** rozwiązywać `device` w `compareStudyResults` z `resolved_solver_spec` / `requested_solver_spec`, odfiltrować przebiegi `mumax3` z `getScenarioRegressionSummary` i formatować klucze `run:run_...`, ujednolicić licznik świeżości `LeftSideRail` ↔ `RegressionMatrixView` oraz rozróżnić środowisko `MuMax3 Oracle` od `Fullmag GPU` na pigułkach workerów w `StudyWizard`.
3. **Odzyskanie przestrzeni pionowej i poziomej w Study Studio (`1440×900` / `1280×800`):** zwinąć baner `<FreshnessBadge>` do jednowierszowego paska `36px` z rozwijaną listą zmienionych plików, obniżyć próg dwukolumnowego porównania `.tl-split-editor` z `780px` do `600px` (aby `"Obok siebie"` faktycznie działało obok siebie na `1440×900`), wprowadzić panoramowanie/dopasowanie `viewBox` i skrócone etykiety węzłów w `SweepDagGraph` oraz poprawić marginesy osi i `labelStride` wykresów Canvas.
4. **Paginacja/wirtualizacja listy 750 uruchomień i jawna obsługa błędów sieciowych (`HTTP 502`):** dodać stronicowanie `limit/offset` i wirtualizację wierszy w `QueueView` oraz `LeftNavigationPanel`, a w `loadScenarioDetail` (`App.tsx:418`) raportować błędy HTTP w typowanym banerze błędu zamiast cichego `catch {}`.
5. **Naprawa semantyki alertów, tokenów kontrastu WCAG AA, dostępności ARIA/klawiatury i responsywności `< 960px`:** rozdzielić `BannerNotice` na `ok | warn | danger`, dopisać `.tl-alert--warn`, przełączyć odznaki na tokeny `--fm-*-text` / `--fm-text-inverse` (`≥ 4.5:1` w Mocha i Latte), uzupełnić brakujące `aria-label`/`htmlFor`, usunąć pułapkę `Tab` w CodeMirror, zastosować natywne `<dialog>.showModal()` i zamienić panele boczne `< 960px` w arkusze nakładkowe (`position: fixed`).

### 1.3. Metodologia i tabela pokrycia domen (`better-interface` + `design-review`)

- **Analiza statyczna 100% frontendu (`testlab/portal/web/`):** przejrzano wszystkie 30 komponentów w `testlab/portal/web/src/components/`, główny kontroler `testlab/portal/web/src/App.tsx` (`2747` linii), rozszerzenia CodeMirror 6 (`testlab/portal/web/src/editor/*`), modele (`testlab/portal/web/src/model/*`), hooki (`testlab/portal/web/src/hooks/*`), klienta API (`testlab/portal/web/src/api/client.ts`) oraz pełne drzewo arkuszy CSS (`testlab/portal/web/src/styles/testlab.css` — `4924` linii + 11 plików `testlab/portal/web/src/styles/control-room/*.css`).
- **Inspekcja na żywo (`https://valid.fullmag.mzelent.pl:8443`):** pełne przeklikanie produkcyjnego Huba w uwierzytelnionej sesji tylko do odczytu — wszystkie 7 zakładek badania `mx3-demagcube` (v6), badania `anisenergy-parity-convergence` i `regional-exchange-spatial-convergence`, scenariusz UI `control-room-workspace-smoke`, wszystkie 7 sekcji lewej szyny nawigacyjnej, kreator `Nowe badanie` (Kroki 1–4), formularz `Nowy szkic UI` oraz macierz rozdzielczości `1440×900`, `1280×800`, `1024×768`, `768×1024` i `390×844`.
- **Nota o pod-skillach:** środowisko repozytorium zawiera główne skille `better-interface` oraz `design-review` (bez osobnych paczek `better-accessibility`, `better-layout` itd.); pełną ocenę wszystkich 6 domen wykonano bezpośrednio według reguł eskalacji `better-interface` i 10-wymiarowej listy kontrolnej `design-review` wraz z matematycznym wyliczeniem luminancji względnej WCAG 2.x.

| Domena (`better-interface` / `design-review`) | Status weryfikacji (Kod + Live Hub) | Liczba znalezisk (systemowe / szczegółowe) | Najwyższa waga |
| :--- | :--- | :--- | :--- |
| **UI Polish, Data Integrity & Authoring Flows** | Zweryfikowano w kodzie + potwierdzono na żywo (`mx3-demagcube`, `anisenergy`, `Kreator`, `Kolejka`) | 6 grup systemowych (14 defektów) | **HIGH (BLOCKING)** |
| **Layout, Workspace Budget & Responsiveness** | Zweryfikowano matematyką CSS + pomiary DOM na żywo (`1440×900` → `390×844`) | 4 grupy systemowe (9 defektów) | **HIGH (BLOCKING)** |
| **Colors, Alert Semantics & WCAG Contrast** | Zweryfikowano w CSS + obliczenia luminancji względnej WCAG 2.x w Mocha i Latte | 2 grupy systemowe (8 defektów) | **HIGH (BLOCKING)** |
| **Accessibility (WCAG 2.2 AA, ARIA, Klawiatura)** | Zweryfikowano w 100% drzewa JSX i handlerów zdarzeń | 2 grupy systemowe (10 defektów) | **HIGH (BLOCKING)** |
| **Writing, Terminology & Microcopy** | Zweryfikowano w kodzie + teksty widoczne na żywo | 1 grupa systemowa (7 defektów) | **MEDIUM** |
| **Typography & Design-System Coherence** | Zweryfikowano względem `.agents/instructions/frontend.md` §3–§10 | 1 grupa systemowa (4 defekty) | **MEDIUM / POLISH** |

---

## 2. Inspekcja Produkcyjna Na Żywo (`https://valid.fullmag.mzelent.pl:8443`) i Mapowanie Przyczyn Źródłowych

Poniżej zestawiono kompletny obraz zachowania żywego portalu produkcyjnego wraz z dokładnym wskazaniem linii kodu odpowiedzialnych za każdy zaobserwowany błąd.

### 2.1. Badanie `mx3-demagcube` (v6) — przejście przez wszystkie 7 zakładek Study Studio

Wejście na adres `https://valid.fullmag.mzelent.pl:8443/?scenario=mx3-demagcube&tab=variants`:

- **Bramka OAuth dla niezalogowanego operatora (`testlab/portal/web/src/components/AuthGateAndTokens.tsx:68-75`):** przed uwierzytelnieniem portal wyświetla `<GitHubAuthGate>` ze statycznym linkiem `<a href="/api/auth/github/start">`, który **porzuca `window.location.search`** (`?scenario=mx3-demagcube&tab=variants`). Po zalogowaniu operator trafia na główny katalog zamiast do wskazanego badania.
- **Stan kampanii `mx3-demagcube` v6 na żywo:** na serwerze zapisana jest kampania z wynikiem `Execution: 1/7 completed, 6 errors` oraz `Physics: PASS 1, FAIL/BLOCK 6` — jedynym zaliczonym węzłem jest `MuMax3 Oracle`, natomiast wszystkie 6 wariantów solvera Fullmag zakończyło się błędem. Ponadto nad paskiem zakładek stale widnieje wysoki czerwony baner świeżości `Wymaga powtórzenia (19 plików)`.

| Zakładka `mx3-demagcube` | Zaobserwowane zachowanie na żywo (`valid.fullmag.mzelent.pl:8443`) | Dokładna przyczyna w kodzie (`plik:linia`) |
| :--- | :--- | :--- |
| **1. `Skrypty`** (`?tab=definition`) | Kliknięcie trybu **`"Obok siebie (.mx3 ↔ Fullmag)"`** na ekranie `1440×900` **nie ustawia edytorów obok siebie**, lecz układa je pionowo jeden pod drugim w kolumnę o wysokości **`4776px`**. Wpisanie dowolnego znaku w `reference.mx3` natychmiast usuwa wyekstrahowane kryteria `expect()`. | `testlab/portal/web/src/styles/testlab.css:3484-3488` zwija `.tl-split-editor` do 1 kolumny przy `@container study-stage (inline-size < 780px)`, a przy otwartych panelach na `1440×900` szerokość `study-stage` wynosi `~700–712px`. Kasowanie kryteriów wywołuje `discardSourceCriteria()` w `testlab/portal/web/src/components/StudyDefinitionTab.tsx:514`. |
| **2. `MuMax3`** (`?tab=definition`, `focus=oracle`) | Panel kalibracji `MuMax3 Oracle (OVF)` ładuje się poprawnie, ale kliknięcie zakładki **nie aktualizuje adresu URL** (pozostaje `?tab=definition`), więc odświeżenie `F5` cofa użytkownika do edytora skryptów. | `testlab/portal/web/src/App.tsx:487-506, 916-925`: `mapStudyFocusToSubTab({ kind: "oracle" })` zwraca `"definition"`, a `syncScenarioUrl` zapisuje wyłącznie `tab`, pomijając parametr `focus`. |
| **3. `Kryteria (10)`** (`?tab=definition`, `focus=criteria`) | Tabela 10 asercji na `1440×900` zapada się w długą listę pionowych kart o łącznej wysokości **`> 3000px`**, spychając pasek ewaluacji próbnej (*Dry-run na historii*) na `y ≈ 3390px`. Próba edycji pola `ID` traci fokus po pierwszym znaku, a URL nie zapisuje `focus=criteria`. | Próg `@container criteria-table (inline-size < 920px)` w `testlab/portal/web/src/styles/testlab.css:4686` jest większy niż szerokość `~712px` sceny na `1440×900`. Utratę fokusu powoduje `key={`${row.assertion_id}-${idx}`}` w `testlab/portal/web/src/components/StudyDefinitionTab.tsx:1656`. |
| **4. `Warianty`** (`?tab=variants` — ekran startowy) | Widoczne kafelki 6 realizacji FDM/FEM, konfiguracja Airboxa i Sweepu. Tryb `"Porównaj obok siebie"` podglądu skryptów również układa edytory w pionie na `1440×900`; przycisk startu ma błąd fleksji `"Uruchom kampanię (4 symulacji)"`; pola liczbowe Airboxa blokują wyczyszczenie Backspace'em; komunikaty odsyłają do nieistniejącej `"zakładki 1. Skrypt i translacja"`. | `.tl-split-editor` (`testlab.css:3484`); brak `formatPolishCount` w `testlab/portal/web/src/components/StudyVariantsCampaignTab.tsx:1462`; koercja `Number(e.target.value) \|\| default` w `StudyVariantsCampaignTab.tsx:916, 991-1031`; przestarzała mikrokopia w `lines 647, 1258, 1382`. |
| **5. `Graf (1/7)`** (`?tab=dag`) | Kontener SVG obcina krawędzie górnego węzła (`MuMax3 Oracle`), dolnego (`Fredkin-Koehler`) i prawej kolumny (`Agregacja...`) bez panoramowania/zoomu; plakietka **`CACHE HIT`** nachodzi na tytuł węzła; kliknięcie żadnego z 6 błędnych węzłów Fullmaga nie pokazuje przyczyny awarii bez opuszczenia Study Studio do `Kolejki`. | W `testlab/portal/web/src/components/SweepDagGraph.tsx:492-521` węzeł o szerokości `NODE_W = 248` (`v3Helpers.ts:503`) rysuje tytuł `<text x={14}>` (23 znaki ≈ `180px`, do `x ≈ 194`) bezpośrednio pod pigułką `<rect x={pos.width - 78} width={70}>` (`x = 170..240`). Przycisk skoku w `SweepDagGraph.tsx:578` przełącza `centerTab = "queue"`. |
| **6. `Wyniki`** (`?tab=results`, zbadane też na `anisenergy-parity-convergence`) | **1)** W kolumnie `Host / GPU / SHA` tabeli parytetu wszystkie przebiegi GPU (`FDM GPU FP64`, `FDM GPU FP32`, `FEM GPU FP64`) wyświetlają napis **`"CPU"`**, mimo raportowania obok `1.31 GiB` / `1.75 GiB` VRAM! **2)** Nad wykresem sklejony napis `"Przebieg: mx [1]Najedź kursorem..."`. **3)** Obcięta etykieta `2.00e-9` / `t [s]`, a w pod-zakładce zbieżności napis `"Błąd error względem h"`. **4)** Tabela (`775px`) przepełnia środek na `1440×900` z otwartym inspektorem. | **1)** `testlab/portal/orchestration/src/store.ts:12974` liczy `const dev = run.device ?? "cpu"` bez fallbacku do `run.resolved_solver_spec?.device ?? run.requested_solver_spec?.device`, a gdy `gpu_model`/`gpu_uuid` są puste, `testlab/portal/web/src/components/ConvergenceChartsView.tsx:936` drukuje `"CPU"`. **2)** `.tl-chart-caption` (`testlab.css:3988-3992`) nie ma `display: flex; gap: 8px` dla dzieci z `ConvergenceChartsView.tsx:781-801`. **3)** `pad.right = 20, pad.bottom = 32` w `ConvergenceChartsView.tsx:253, 329` oraz `Błąd <code>{metric_key}</code>` w `line 989`. |
| **7. `Historia`** (`?tab=history`) | **1)** Tabela porównania A/B pokazuje zepsute nagłówki **`"Baza A (run:run_)"`** i **`"Kandydat B (run:run_)"`**. **2)** Baner regresji pod spodem zgłasza jednocześnie `Ostatnia porównywalna kompilacja PASS: 02b0677f` i `Pierwsza kompilacja FAIL: 02b0677f` (ten sam commit!) z wiszącą kropką `"· 2026-12-11"`. | **1)** `testlab/portal/web/src/components/CheckoutHistoryTab.tsx:525-526` wykonuje `commitA.slice(0, 8)` na syntetycznym kluczu `run:run_<id>` (gdy brak `executed_commit_sha`). **2)** `ScenarioCard.tsx:921-947` montuje pod spodem `ScenarioHistoryTab`, a `store.ts:10367-10415` (`getScenarioRegressionSummary`) miesza w jednym zapytaniu `MuMax3 Oracle` (`PASS` na `02b0677f`) z wariantami Fullmaga (`FAIL` na `02b0677f`) bez separacji `solver_engine` / `variant_id`. Kropki `<span>· ...</span>` w `ScenarioHistoryTab.tsx:276-278, 303-305` zawijają się na początek nowego wiersza. |

### 2.2. Przegląd wszystkich 7 sekcji lewej szyny nawigacyjnej oraz Kreatora v3 na żywo

1. **`Solvery bez UI` (`solver_headless` — Katalog badań fizycznych):**
   - Kafelki katalogu (`testlab/portal/web/src/App.tsx:2472`) wyświetlają surowe klucze enumów `fem`, `fdm`, `python_dsl`, `docs_contracts`, `control_room` zamiast zlokalizowanych etykiet z `productAreaLabel()` (`testlab/portal/web/src/model/v2Helpers.ts:349-371`, które są poprawnie używane na liście bocznej w `LeftNavigationPanel.tsx:365`!).
   - Każda rodzina katalogu jest po cichu przycinana przez `group.items.slice(0, 12)` (`App.tsx:2443`) bez przycisku `Pokaż wszystkie`.
2. **`UI i solvery przez UI` (`ui` — Scenariusze Playwright, m.in. `control-room-workspace-smoke`):**
   - Kliknięcie kafelka `control-room-workspace-smoke` podczas przejściowego błędu `HTTP 502 Bad Gateway` na `GET /api/scenarios/control-room-workspace-smoke?ref_name=master` **nie daje żadnej reakcji w UI** — `loadScenarioDetail` w `testlab/portal/web/src/App.tsx:418-420` połyka wyjątek w pustym `catch {}`.
   - Sam wpis `control-room-workspace-smoke` w `testlab/catalog/repo-suites.json` jest martwą atrapą bez `scenario.spec.ts` (podczas gdy prawdziwy pakiet na dysku nazywa się `testlab/adapters/fullmag-scenarios/fullmag-control-room-smoke/`).
3. **`Macierz regresji i świeżość` (`matrix` — Sprzeczność `4` vs `0`):**
   - Plakietka na ikonie szyny bocznej (`App.tsx:1880`, zasilana z `summarizeFreshnessCounts(scenarios)`) wyświetla czerwone **`4`**, natomiast po otwarciu widoku `RegressionMatrixView` karta KPI pokazuje **`Wymagają powtórzenia: 0`** i nieaktywny przycisk **`Uruchom wszystkie wymagające powtórzenia (0)`**.
   - **Przyczyna w kodzie (`testlab/portal/web/src/components/RegressionMatrixView.tsx:81-134`):** komponent inicjalizuje `matrix = null` i bez bramki skeletonu podstawia `const summary = matrix?.summary ?? { needs_rerun_count: 0 }`. Podczas wolnego zapytania `SELECT * FROM lab_runs LIMIT 1000` (`store.ts:10521-10528`) lub błędu `HTTP 502` na `/api/matrix` użytkownik widzi fałszywe zera sprzeczne z szyną nawigacji.
4. **`Kolejka i uruchomienia` (`runs` — 750 niepaginowanych wierszy i blokady DOM):**
   - `testlab/portal/web/src/App.tsx:583` pobiera pełną historię `testlabApi.listRuns()` bez parametru `limit`, a zarówno `LeftNavigationPanel.tsx:464-508`, jak i `QueueView.tsx:128-242` renderują jednocześnie **wszystkie 750 rekordów** w drzewie DOM (bez paginacji i bez wirtualizacji). W połączeniu z synchronicznym hydrowaniem N+1 po stronie Huba (`store.ts:2444-2582`) powoduje to wielosekundowe przycięcia wątku i błędy `502` przy równoległych żądaniach.
5. **`Zestawy i pipeline'y` (`suites`), `Harmonogramy` (`schedules`), `Środowiska` (`environments`):**
   - Przełączanie na te trzy widoki nie aktualizuje adresu URL (`?view=...`), przez co przeładowanie strony wyrzuca operatora do Katalogu.
   - Etykiety pól formularzy w `SuitesPipelinesView.tsx:220-235, 377-384` i `SchedulesView.tsx:113-166` nie mają powiązań `htmlFor`, a `EnvironmentsView.tsx:111` używa nieistniejącej klasy `tl-alert--warn` (renderującej się na czerwono).
6. **Kreator `Nowe badanie` (`StudyWizard.tsx` — Sprzeczność Kroku 3 vs Kroku 4 i duplikacja workera `eos`):**
   - W Kroku 3 sekcja `Kombinacje zablokowane przez planner` (`StudyWizard.tsx:1542-1556`) wyświetla **3 pozycje** z globalnego katalogu `blockedCells` (nieobsługiwane kombinacje FP32). Po przejściu do Kroku 4 kafelek o tej samej nazwie **`Zablokowane przez planner`** (`StudyWizard.tsx:2037-2040`) pokazuje **`0`**, ponieważ czyta `renderedPlan?.blocked_simulations ?? 0` (liczące wyłącznie *zaznaczone* warianty, które zostały zablokowane).
   - Tuż pod kafelkami Krok 4 (`StudyWizard.tsx:2059-2069`) renderuje dwie identycznie wyglądające pigułki: `eos (NVIDIA GeForce RTX 3080, 2× NVIDIA GeForce RTX 2080 Ti): 1 zadanie` oraz `eos (NVIDIA GeForce RTX 3080, 2× NVIDIA GeForce RTX 2080 Ti): 2 zadania`, ponieważ wypisuje wyłącznie `ws.worker_hint` z pominięciem nazwy środowiska (`ws.environment_id`: `MuMax3 Oracle` vs `Fullmag Solver GPU`).

---

## 3. Budżet Przestrzeni Roboczej, Geometria DOM/SVG/Canvas i Matryca Responsywności (`1440×900` → `320px`)

### 3.1. Anatomia głodu przestrzeni pionowej na desktopie (`1440×900`, `1280×800`, `1024×768`)

Na żywym badaniu `mx3-demagcube` (oraz każdym scenariuszu ze statusem `needs_rerun` i otwartym `BottomDock`) stałe i nad-zakładkowe elementy powłoki konsumują niemal całą wysokość okna przeglądarki, zanim użytkownik zobaczy pierwszą linię kodu, wykresu lub tabeli:

| Warstwa pionowa | Lokalizacja w kodzie | Wysokość (`px`) | Uwagi architektoniczne |
| :--- | :--- | :--- | :--- |
| Pasek nagłówka `.fm-header` + marginesy slotu | `AppHeader.tsx`, `slots.css:17-29` | `~52 px` | Stały wiersz górny |
| Pasek kontekstu `.tl-context-bar` | `App.tsx:2005-2086` | `~36 px` | Powtarza tytuł otwartego badania tuż nad nagłówkiem Study Studio |
| Nagłówek badania `.tl-studio-header` + pasek 7 zakładek | `ScenarioCard.tsx:299-539`, `testlab.css:4474` | `~92 px` | Tytuł, selektor wersji `@v6`, akcje `origin/master`, `Diff`, `YAML`, `Usuń` + karty |
| **Pełny baner `<FreshnessBadge>` (19 plików)** | `ScenarioCard.tsx:427-436`, `FreshnessBadge.tsx:54-127` | **`~220–240 px`** | Niezwijalny blok z opisem, 6 pełnymi ścieżkami plików, pigułkami SHA i przyciskiem ponowienia umieszczony **nad** zawartością każdej zakładki |
| Dolny dok `<BottomDock>` + uchwyt zmiany rozmiaru | `BottomDock.tsx`, `App.tsx:1606` | `~220–260 px` | Po rozwinięciu zabiera dół okna na pełnej szerokości między listwami |
| Pasek stanu `<StatusBar>` + odstępy siatki | `StatusBar.tsx`, `status-bar.css:9` | `~30 px` | Stały wiersz dolny |
| **Suma zajętej wysokości poza treścią zakładki** | — | **`~650–710 px`** | — |

- **Skutek mierzalny:**
  - Przy **`1440 × 900`**: na właściwą treść zakładki w `.tl-center-scroll` zostaje **`190–250 px`** (z otwartym banerem błędu/ostrzeżenia **poniżej `200 px`**).
  - Przy **`1280 × 800`**: zostaje **`90–150 px`** (**poniżej `100 px`** użytecznej treści edytora lub wykresu!).
  - Przy **`1024 × 768`**: suma nad-zakładkowa wpycha pasek zakładek i początek treści poniżej dolnej krawędzi widocznego obszaru.
- **Rozwiązanie docelowe:** Zastąpić pełny blok `<FreshnessBadge>` w `ScenarioCard.tsx:427-436` kompaktowym, jednowierszowym paskiem `34px` (`Wymaga powtórzenia (19 plików) · origin/master @ ad13e7dd  [Pokaż pliki ▾]  [Uruchom ponownie]`) oraz scalić redundantny `.tl-context-bar` z nagłówkiem `.tl-studio-header` w trybie Study Studio (odzyskując natychmiast `~230 px` wysokości pionowej na każdej rozdzielczości!).

### 3.2. Kolizje geometryczne w nagłówku, grafie SVG DAG i wykresach Canvas 2D

1. **Nachodzenie kontrolek i sklejanie tekstu w `AppHeader` (`1440×900`):**
   - W `testlab/portal/web/src/components/AppHeader.tsx:396-445` oraz `testlab/portal/web/src/styles/testlab.css:256-388` przycisk `Synchronizuj zdalne repozytorium` (`x = 837.8, w = 24`) oraz `<select id="tl-env-selector" className="tl-env-select">` (`x = 829.2, w = 132`) kolidują w ciasnym klastrze akcji, obcinając tekst pigułki zdalnej `master@ad13e7dd` do `master@a`. Dodatkowo `<select className="tl-env-select">` nie posiada atrybutu `title={selectedEnv?.name}`, więc po ucięciu długiej nazwy środowiska nie da się jej odczytać kursorem.
   - Gdy podtytuł marki `.fm-header__brand-subtitle` ukrywa się w węższym kontenerze, brak jawnego `margin-inline-end` / `gap` między `.fm-header__brand` a pierwszym elementem `.fm-header__menubar` powoduje wizualne sklejenie tekstu `"FullMagValidKatalog"`.
2. **Obcinanie węzłów i kolizja plakietki `CACHE HIT` w `SweepDagGraph` (`testlab/portal/web/src/components/SweepDagGraph.tsx:419-535`):**
   - `computeDagLayout` (`testlab/portal/web/src/model/v3Helpers.ts:503-583`) używa stałego `NODE_W = 248`, `PAD_X = 24`, `PAD_Y = 24`. W `SweepDagGraph.tsx:492-521` plakietka statusu zajmuje `x = 170..240, y = 9..27`, a tytuł węzła startuje w `x = 14, y = 23` i dopuszcza `23` znaki w font-size `12px` (`fontWeight: 600`), co daje szerokość tekstu `~175–185px` (`x_end ≈ 199 > 170`) i gwarantuje **nachodzenie tytułu na pigułkę `CACHE HIT` / `ANULOWANO` / `NIEPEŁNE`**.
   - Kontener `.tl-dag-scroll` nie oferuje przycisków dopasowania (`Dopasuj do widoku` / `100%`) ani zapasu `viewBox` na grubość obrysu `strokeWidth={2.6}` (`SweepDagGraph.tsx:486`), przycinając zewnętrzne obrysy węzłów.
3. **Błędy podpisów i osi wykresów Canvas (`testlab/portal/web/src/components/ConvergenceChartsView.tsx:253, 320-330, 780-803`):**
   - Brak `display: flex; justify-content: space-between; flex-wrap: wrap; gap: 8px` na `.tl-chart-caption` (`testlab/portal/web/src/styles/testlab.css:3988-3992`) skleja `<strong>Przebieg: mx [1]</strong>` ze `<span>Najedź kursorem...</span>` w jeden ciąg bez spacji.
   - W `drawLineChart` (`ConvergenceChartsView.tsx:253, 322-330`) sztywna pętla `for (let t = 0; t <= 4; t += 1)` rysuje 5 etykiet naukowych (`5.00e-10` .. `2.00e-9`) z wyśrodkowaniem `textAlign = "center"` przy `pad.right = 20` i `pad.bottom = 32`: ostatnia etykieta `2.00e-9` wystaje o `~6px` poza prawą krawędź płótna, a przy szerokości mobilnej `390×844` sąsiednie napisy zlewają się w nieczytelny ciąg `"5.00e-101.00e-91.50e-92.00e-9"`. Wystarczy zastosować adaptacyjny krok `const tickCount = Math.max(2, Math.min(5, Math.floor(plotW / 88)))` oraz wyrównanie skrajnej prawej etykiety `ctx.textAlign = t === tickCount ? "right" : t === 0 ? "left" : "center"`.

### 3.3. Matryca responsywności (`1440×900`, `1280×800`, `1024×768`, `768×1024`, `390×844`, `320×568`)

| Rozdzielczość | Domyślny stan paneli (`App.tsx:132-139`) | Dostępna szerokość sceny centralnej | Potwierdzone błędy układu (CSS + Live DOM) |
| :--- | :--- | :--- | :--- |
| **`1440 × 900`** *(Desktop)* | `leftOpen: true` (`268px`), `rightOpen: true` (`316px`) | `~712–736 px` | **1)** Tryb `"Obok siebie"` wpada w `@container study-stage (inline-size < 780px)` i układa edytory w pionie (`4776px`). **2)** Tabela `Kryteria` wpada w `< 920px` (`> 3000px` kart). **3)** Tabela parytetu (`775px`) wywołuje poziomy scroll. **4)** Przy otwartym banerze świeżości i doku zostaje `< 200px` wysokości. |
| **`1280 × 800`** *(Laptop)* | `leftOpen: true` (`268px`), `rightOpen: false` (`< 1400px`) | `~870–894 px` (`~550 px` po otwarciu Inspectora) | **1)** Domyślnie ukryty prawy Inspector chowa wybór gałęzi/worktree (`TargetRevisionBar`). **2)** Wysokość treści z banerem świeżości i dokiem spada **`< 100 px`**. |
| **`1024 × 768`** *(Mały laptop / iPad)* | `leftOpen: false` (`< 1040px`), `rightOpen: false` | `~888 px` (zamknięte), `316 px` (oba otwarte — przekracza `min-width: 320px`) | **1)** Baner świeżości spycha pasek zakładek pod dolną krawędź okna. **2)** Ręczne otwarcie obu paneli przekracza `1024px`. **3)** Cele dotykowe `22–28px` poniżej minimum dotykowego. |
| **`768 × 1024`** *(Tablet Portrait)* | `leftOpen: false`, `rightOpen: false` | `~632 px` (zamknięte), **przepełnienie o `256 px`** przy otwarciu obu paneli | Brak trybu szuflad (`position: fixed`) dla `.tl-dock-column--left` i `.tl-dock-column--right` — otwarcie obu paneli ucina prawy Inspector w `.tl-dock-upper { overflow: hidden }` (`testlab.css:60`). |
| **`390 × 844`** *(Telefon Mobile)* | `leftOpen: false`, `rightOpen: false` | Wymagane minimum `432 px > 390 px` (**przepełnienie o `42 px`!**) | **BLOKER:** Prawa listwa ikon nachodzi na karty/jest ucięta (`x = 333..390` nad `x = 57..375` przez `min-width: 320px` na `.tl-dock-column--center` w `testlab.css:79`). Prawa strona `.fm-header` (tokeny, motyw, użytkownik, wylogowanie, status API — suma `~626px`) wypada poza ekran. Etykiety osi X Canvas zlewają się ze sobą. |
| **`320 × 568`** *(WCAG 1.4.10 Reflow)* | `leftOpen: false`, `rightOpen: false` | Wymagane minimum `432 px > 320 px` (**przepełnienie o `112 px`!**) | **BLOKER WCAG 1.4.10:** Prawa listwa jest w 100% odcięta, a kolumna środkowa ucięta o `64px` bez dostępu do przewijania. |

---

## 4. Kolory, Semantyka Alertów, Dostępność WCAG 2.2 AA i Spójność z Systemem Projektowym Control Room

### 4.1. Odwrócona semantyka kolorów komunikatów i brak klasy `.tl-alert--warn`

1. **Wszystkie błędy globalne w `App.tsx` świecą na zielono (sukces):**
   - W `testlab/portal/web/src/App.tsx:2089-2111` globalny pasek powiadomień `bannerNotice` ma na sztywno wpisane `className="tl-alert tl-alert--ok"` oraz `role="status"`.
   - Jednocześnie aż **11 bloków obsługi błędów** zapisuje komunikaty awarii bezpośrednio do `setBannerNotice(...)`: `App.tsx:320` (wygasła sesja), `1173` (`Błąd synchronizacji remote`), `1206` (`Błąd masowego ponowienia`), `1269` (`Błąd kolejkowania` / brak zgodnego środowiska), `1351` (`Błąd anulowania`), `1395` (`Błąd kwalifikacji wersji`), `1419` (`Błąd aktywacji`), `1444` (`Błąd wycofania wersji`), `1469` (`Błąd usuwania scenariusza`), `1493` (`Błąd zgłaszania GitHub Issue`), `1534` (`Błąd pojednania próby`).
2. **Wszystkie ostrzeżenia `tl-alert--warn` świecą na czerwono (błąd krytyczny):**
   - Komponenty `RunPipelineView.tsx:689, 695` (`Powód oczekiwania w kolejce`), `HubUpdateModal.tsx:242, 398, 412, 418` oraz `EnvironmentsView.tsx:111` używają `className="tl-alert tl-alert--warn"`.
   - W `testlab/portal/web/src/styles/testlab.css:1067-1081` zdefiniowano jednak wyłącznie bazowy `.tl-alert` (czerwony `--fm-danger`!) oraz `.tl-alert--ok` (zielony `--fm-success`) — klasa `.tl-alert--warn` **nie istnieje**, więc normalne informacje o oczekiwaniu w kolejce wyglądają jak czerwone awarie. Ten sam błąd dotyczy `StudyVariantsCampaignTab.tsx:1195` (czerwony `.tl-alert` z `role="status"` dla podpowiedzi o zaznaczeniu co najmniej jednego wariantu).

### 4.2. Zmierzone naruszenia kontrastu WCAG 1.4.3 AA (Luminancja Względna w Latte i Mocha)

System motywów `testlab/portal/web/src/styles/control-room/theme.css` definiuje poprawne, wysoko-kontrastowe tokeny tekstowe dla obu motywów (`--fm-success-text`, `--fm-warning-text`, `--fm-danger-text`, `--fm-accent-text`, `--fm-text-inverse`). Arkusz `testlab.css` oraz `SweepDagGraph.tsx` omijają jednak te tokeny na rzecz zahardkodowanych jasnych kolorów Tailwinda oraz tokenów obrysu:

| Element / Selektor | Lokalizacja | Motyw | Kolor tekstu (`fg`) na tle (`bg`) | Zmierzony kontrast | Wymóg WCAG AA |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `.tl-run-state-badge--warn` | `testlab.css:1389-1393` | Jasny (Latte `#fafbfe`) | `#fbbf24` na `16% #f59e0b` | **`1.43 : 1`** ❌ | `4.50 : 1` |
| `.tl-run-state-badge--ok` | `testlab.css:1377-1381` | Jasny (Latte `#fafbfe`) | `#4ade80` na `16% #22c55e` | **`1.47 : 1`** ❌ | `4.50 : 1` |
| `.tl-matrix-cell--running` | `testlab.css:3019-3023` | Jasny (Latte `#fafbfe`) | `#38bdf8` na `18% #38bdf8` | **`1.81 : 1`** ❌ | `4.50 : 1` |
| `.tl-run-state-badge--running` | `testlab.css:1395-1399` | Jasny (Latte `#fafbfe`) | `#38bdf8` na `16% #38bdf8` | **`1.84 : 1`** ❌ | `4.50 : 1` |
| `.tl-run-state-badge--fail`, `.tl-live-dot-pill` | `testlab.css:1383-1387, 1401-1413` | Jasny (Latte `#fafbfe`) | `#f87171` na `16% #ef4444` | **`2.17 : 1`** ❌ | `4.50 : 1` |
| `.tl-rail-count-badge--danger`, `.tl-tab-alert-count`, `.tl-header-remote-pill__badge` | `testlab.css:2080-2098, 2138-2145` | Ciemny (Mocha) | `#ffffff` na `--fm-danger` (`#f38ba8`) *(z `--fm-text-inverse` `#11111b` daje `8.10:1`!)* | **`2.32 : 1`** ❌ | `4.50 : 1` |
| Plakietka SVG węzła DAG `WARN` / `PASS` / `RUNNING` | `SweepDagGraph.tsx:501-511` | Jasny (Latte `#f5f6fa`) | `--fm-warning` (`#a86808`) / `--fm-success` (`#348622`) / `--fm-accent` (`#1e66f5`) na `18%` podkładu | **`3.35–3.57 : 1`** ❌ | `4.50 : 1` |

Dodatkowo wykryto **5 niezdefiniowanych tokenów CSS** (opierających się wyłącznie na przygodnych fallbackach lub przyjmujących wartość pustą): `--fm-bg-base` (`testlab.css:1868, 2059, 2356`), `--fm-surface-subtle` (`HubUpdateModal.tsx:313, 325, 537`), `--fm-accent-border` (`testlab.css:2034`), `--fm-ok` (`StudyWizard.tsx:1288`) oraz `--fm-space-2-5` (`testlab.css:542`).

### 4.3. Inwentarz defektów dostępności WCAG 2.2 AA (ARIA, nazwy pól, klawiatura, fokus, dotyk)

1. **WCAG 4.1.2 (Brak dostępnych nazw na kontrolkach i polach formularzy):**
   - `testlab/portal/web/src/components/ConvergenceChartsView.tsx:709-716`: przycisk ikony odświeżania `<RefreshCw>` bez `aria-label`, bez `title` i bez tekstu.
   - `testlab/portal/web/src/components/CommandPalette.tsx:94-100`: pole `<input className="tl-palette-input">` bez `aria-label` i bez `<label>`.
   - `testlab/portal/web/src/components/StudyDefinitionTab.tsx:1658-1785`: wszystkie 7 kolumn kontrolek `<input>` / `<select>` w każdym wierszu tabeli kryteriów (`ID`, `Źródło`, `Artefakt`, `Obserwabla`, `Wartość oczekiwana`, `atol`, `rtol`, `Jednostka`) pozbawione `aria-label` (atrybut `data-label` na `<td>` generuje wyłącznie wizualny `::before` w CSS).
   - `testlab/portal/web/src/components/ScenarioDraftForm.tsx:543-701` (12 pól w kartach asercji), `SuitesPipelinesView.tsx:220-235, 377-384` (3 pola) oraz `SchedulesView.tsx:113-166` (5 pól): elementy `<label className="tl-label">` umieszczone jako rodzeństwo nad `<input>` / `<select>` bez atrybutu `htmlFor`.
2. **WCAG 2.1.1 & 2.1.2 (Pułapki klawiaturowe, brak fokusu w modalach i kontrolki tylko dla myszy):**
   - **Pułapka klawisza `Tab` w CodeMirror 6 (`testlab/portal/web/src/components/FullmagCodeEditor.tsx:124-126`):** `indentWithTab` jest aktywny bezwarunkowo — nawet na edytorach `readOnly={true}` (podgląd `scenario.yaml`, podgląd wygenerowanego wariantu FEM), blokując przejście klawiszem `Tab` przez stronę bez skrótu `Escape`/`Ctrl+M`.
   - **Wiersze tabel niedostępne z klawiatury:** wybór uruchomienia w `QueueView.tsx:129-136` i `BottomDock.tsx:162-166` oraz rozwijanie powtórzeń w `CheckoutHistoryTab.tsx:583-594` są podpięte wyłącznie do `<tr onClick={...}>` bez `<button>`, `tabIndex`, `onKeyDown` i `aria-expanded`.
   - **Ucieczka fokusu z modali:** `ApiTokensModal` (`AuthGateAndTokens.tsx:399-410`) oraz `HubUpdateModal` (`HubUpdateModal.tsx:208-217`) używają `<div role="dialog" aria-modal="true">` bez pętli fokusu i bez początkowego ustawienia fokusu (w przeciwieństwie do `ConfirmDialog.tsx:66-92`, który wzorcowo stosuje natywny `<dialog>.showModal()`).
   - **Niekompletne wzorce klawiaturowe WAI-ARIA:** `CommandPalette.tsx:94-138` nie obsługuje wyboru wyniku klawiszami `ArrowDown`/`ArrowUp`/`Enter` z pola wyszukiwania; `AppHeader.tsx:318-338` nadaje kontenerowi `role="menubar"` bez `role="menuitem"` na wyzwalaczach; paski `role="tablist"` (`ScenarioCard.tsx:440, 715`, `BottomDock.tsx:46`, `ConvergenceChartsView.tsx:612`, `StudyVariantsCampaignTab.tsx:1303`, `StudyDefinitionTab.tsx:1159, 1350`) nie podpinają gotowego hooka `useToolbarRovingFocus` (`src/hooks/useToolbarRovingFocus.ts:24`) ani `role="tabpanel"`; a `SweepDagGraph.tsx:421` nadaje `<svg role="img">` wokół interaktywnych przycisków `<g role="button" tabIndex={0}>`.
3. **WCAG 2.5.8 (Rozmiar celów dotykowych):**
   - Przyciski `.tl-icon-btn` (`22×22px`), `.tl-cm-tool-btn` (`height: 22px`), `.tl-user-pill__logout` (`22×22px`), `.tl-studio-back-btn` (`24px`), `.tl-nav-add-btn` (`26×26px`) i `.tl-center-tab` (`28px`) spadają poniżej `24×24px` (minimum WCAG 2.2 AA) oraz znacznie poniżej `44×44px` na ekranach dotykowych (`@media (pointer: coarse)`).

### 4.4. Rozbieżność z językiem wizualnym i szablonem Inspectora Control Room (`.agents/instructions/frontend.md`)

- Plik `testlab/portal/web/src/styles/index.css:9-15` ładuje pełne arkusze systemu projektowego Control Room: `inspector.css` (`3214` linii), `explorer.css` (`1346` linii), `footer.css` (`1232` linii) oraz `ribbon.css` (`707` linii) — łącznie **~6 500 linii CSS**, z których `RightInspectorPanel.tsx`, `StudyTreePanel.tsx` i `BottomDock.tsx` praktycznie nie korzystają, definiując równoległy zestaw klas `.tl-*` w `testlab.css` (`4924` linii), a komponent `testlab/portal/web/src/components/CommandRibbon.tsx` (`325` linii) jest w 100% martwym kodem.
- `RightInspectorPanel.tsx:600-740` nie realizuje kanonicznego 8-slotowego szablonu `.fm-inspector` (`.agents/instructions/frontend.md` §5) i wystawia w interfejsie surowe nazwy kolumn bazy SQLite (`lab_run_id`, `attempt_id`, `entrypoint`, `schema_version`, `qualification_status`, `test_level · product_area`).

---

## 5. Ergonomia Tworzenia Testów i Diagnostyki Awarii (Fizyk vs Inżynier QA) oraz Docelowy Przepływ v4

### 5.1. Ścieżka Fizyka: Od skryptu `.mx3` / Pythona do diagnozy nieudanego wariantu

| Etap pracy fizyka | Co działa dobrze w obecnym UI | Zidentyfikowane punkty tarcia, ukryty stan i błędy poznawcze |
| :--- | :--- | :--- |
| **1. Programowanie nowego badania (`StudyWizard.tsx`)** | Szybki wybór `.mx3` vs Python DSL, autouzupełnianie `fm.*` z jednostkami SI i symbolami fizycznymi (`cmFullmagDsl.ts`), szablony parytetu z MuMax3 Oracle i podgląd legalności torów FDM/FEM. | **1)** Ukryty stan `observablesPy` (`StudyWizard.tsx:145, 930-934`) — brak zakładki w UI do podglądu lub napisania ekstraktora własnych obserwabli. **2)** Brak kolumny `rtol` i zablokowane `unit` w Kroku 2 (`lines 1310-1377`). **3)** Brak uniwersalnego `custom sweep` i wyboru integratora LLG (`rk45`/`rk23`/`abm3`). **4)** Sprzeczny licznik `Zablokowane przez planner` (Krok 3: `3` vs Krok 4: `0`) i zduplikowana pigułka workera `eos`. |
| **2. Edycja skryptu, tolerancji `atol`/`rtol` i wzorca (`StudyDefinitionTab.tsx`)** | Ewaluacja próbna **Dry-run na historii** (`lines 1807-1865`) pozwala dobrać `atol`/`rtol` w mniej niż sekundę na zapisanych wynikach; kalibracja i zamrażanie `MuMax3 Oracle (OVF)` z kontrolą SHA-256. | **1) BLOKER:** edycja `ID` kryterium gubi fokus po każdym znaku (`line 1656`). **2)** Wpisanie nawet komentarza w `reference.mx3` natychmiast kasuje wszystkie wyekstrahowane kryteria `.mx3` i ręcznie ustawione na nich tolerancje (`line 514`: `discardSourceCriteria()`). **3)** Na `1440×900` zarówno edytory `"Obok siebie"`, jak i tabela kryteriów zapadają się w kilkutysięcznopikselowe kolumny pionowe. |
| **3. Konfiguracja wariantów, Airboxa i ponowne uruchomienie (`StudyVariantsCampaignTab.tsx`)** | Walidacja `autoAirboxIssue`, uniwersalny `custom sweep`, podgląd efektywnego skryptu każdego wariantu i auto-zapis brudnego szkicu przed startem kampanii. | **1)** Pola liczbowe Airboxa i powtórzeń (`Number(v) \|\| default`) uniemożliwiają wyczyszczenie pola klawiszem Backspace. **2)** Na ekranach `< 1400px` wybór docelowego checkoutu/gałęzi/PR (`TargetRevisionBar`) jest schowany w zamkniętym prawym Inspectorze, a w nagłówku badania fizycznego brak głównego przycisku `Uruchom`. |
| **4. Diagnoza, dlaczego wariant (np. 6/7 w `mx3-demagcube`) nie przeszedł (`SweepDagGraph` → `Wyniki` → `Kolejka`)** | Wyraźne rozdzielenie `Wykonania`, `Wierności` i `Werdyktu fizycznego`; podwójny wykres `y(t)` i rezyduów `\|y - y_ref\|` oraz krzywa zbieżności `log-log` z rzędem `p`. | **1)** Węzeł `FAIL` w `SweepDagGraph` nie pokazuje ani tabeli oblanych asercji, ani komunikatu wyjątku/tracebacku solvera — kliknięcie `Otwórz logi i artefakty w Kolejce` (`line 578`) **zamyka Study Studio i kasuje `?scenario=` z URL** bez przycisku powrotu do badania. **2)** Tabela parytetu fałszywie oznacza warianty GPU jako `"CPU"`, a baner historii zgłasza fałszywą regresję commita względem samego siebie (`MuMax3` vs `Fullmag`). |

### 5.2. Ścieżka Inżyniera QA: Czterokrotnie przerwany łańcuch tworzenia testów UI i docelowy model v4 (`Stage Recorder Rail`)

W obecnym portalu ścieżka tworzenia i utrzymania testu UI dla aplikacji **Fullmag Control Room** jest niefunkcjonalna z czterech niezależnych powodów UI/UX:

1. **Brak możliwości zaprogramowania testu UI przy tworzeniu szkicu (`testlab/portal/web/src/components/ScenarioDraftForm.tsx:430-708`):** formularz przyjmuje wyłącznie opis słowny kroków dla człowieka oraz prostą listę asercji `test_id`/`role`, nie generując i nie pozwalając napisać wykonywalnego skryptu Playwright `scenario.spec.ts` (przez co nowy szkic natychmiast kończy się błędem `ui.missing_entrypoint` w `testlab/workers/ui/src/index.ts:386-412`).
2. **Kasowanie `scenario.spec.ts` przy edycji przez `Nowa wersja` (`App.tsx:1087-1145` + `draftFormModel.ts:356-374`):** główny przycisk edycji na karcie scenariusza UI (`ScenarioCard.tsx:662-670`) zapisuje nową wersję z pustym słownikiem `extraFiles = {}` (`store.ts:716-743`), niszcząc plik `scenario.spec.ts` istniejącego testu.
3. **Narzucenie interfejsu mikromagnetycznego w zakładce `Skrypty i wzorce` (`ScenarioCard.tsx:907` → `StudyDefinitionTab.tsx`):** otwarcie pliku `scenario.spec.ts` koloruje kod TypeScript jako Python (`cmLanguages.ts:251-256`), podpowiada metody `fm.Box`, wyświetla przycisk `Dołącz / porównaj z MuMax3 (.mx3)` oraz tabelę `numeric.close`, która opisuje asercje `ui.visible` jako `"Potwierdzenie wykonania bez cichego fallbacku"`.
4. **Brak wsparcia dla rzeczywistych interakcji Control Room:** ręczne formularze nie potrafią wyrazić dwustopniowego zatwierdzania pól `NumericDraftInput` (`Enter`/`blur` → transakcja `staged` `Apply`), edycji w CodeMirror 6, pickingu na canvasie WebGL 3D ani barier rewizyjnych API v2 (`/v2/sessions/current/status`).

> **Spójność z zatwierdzoną architekturą FullMagValid v4 (`docs/superpowers/specs/2026-12-12-fullmagvalid-v4-production-and-stage-recorder-design.md`):**  
> Zamiast łatać ręczny formularz tekstowy `ScenarioDraftForm`, docelowy przepływ autorski UI w FullMagValid v4 wprowadza zintegrowany **Unified Mode A (lokalne Chromium 60 FPS) + Mode B (strumień CDP/WebRTC osadzony w portalu) `Stage Recorder`** z prawym panelem **`Stage Recorder Rail`**:
> - Operator najpierw swobodnie przygotowuje scenę w Control Room; pierwsze **`Ctrl + Click`** automatycznie zapisuje **`Stage 0 (Auto-Seed)`** (`seed.py` z `ProblemIR` + układ paneli workspace z API v2).
> - Pomiędzy kolejnymi `Ctrl + Click` zwykłe edycje pól (`NumericDraftInput`, CodeMirror 6, `<select>`) są składane jako *akcje przygotowawcze* kolejnego etapu (z przełącznikiem `[Tło: Śledź | Eksploracja (ignoruj)]` w prawej szynie).
> - Każde **`Ctrl + Click`** (z przełącznikiem na `Alt + Click` przy testowaniu wielokrotnego zaznaczenia w drzewie sceny) domyka **`Stage N`**, podpina deterministyczną barierę rewizyjną API v2 (zero `waitForTimeout`), uruchamia 5-silnikowy **`@testlab/playwright` GuardianSuite** w macierzy rozdzielczości/motywów (`visual_hygiene: "clean" | "warning" | "failed"`) i kompiluje `ui_stages[]` do czystego, edytowalnego `scenario.spec.ts` (z podświetlaniem TypeScript w Studio).

---

## 6. Skonsolidowany Ranking Naprawczy (`BLOCKING / HIGH` → `MEDIUM` → `POLISH`) z Dokładnymi Poprawkami `plik:linia`

### 6.1. Tabela priorytetów naprawczych (`better-interface` + `design-review`)

| ID | Waga | Domena | Dokładna lokalizacja (`repo-relative-path:line`) | Problem (`Before`) | Konkretna naprawa (`After`) |
| :- | :--- | :--- | :--- | :--- | :--- |
| **B-01** | **BLOCKING (HIGH)** | Authoring / Data Loss | `testlab/portal/web/src/App.tsx:1087-1145`, `testlab/portal/web/src/model/draftFormModel.ts:39-52, 157-234, 356-374`, `testlab/portal/orchestration/src/store.ts:716-743, 1943-1948` | `Nowa wersja` w `ScenarioDraftForm` pomija `package_files` i `entrypoint_source`, zapisując pusty pakiet `extraFiles = {}` i kasując `scenario.spec.ts` / `scenario.py`; nowy szkic UI nie generuje `scenario.spec.ts`. | Wczytywać i przesyłać `package_files` oraz `entrypoint_source` w `handleEditAsNewVersion` / `DraftFormState`, w `store.ts:createScenarioVersion` dziedziczyć pliki poprzedniej wersji przy braku `package_files`, a tworzenie testów UI oprzeć na kompilatorze `ui_stages[]` → `scenario.spec.ts` i edytorze TypeScript. |
| **B-02** | **BLOCKING (HIGH)** | UI State / Focus | `testlab/portal/web/src/components/StudyDefinitionTab.tsx:1656-1664` | `<tr key={`${row.assertion_id}-${idx}`}>` zmienia klucz React przy każdej zmianie znaku w polu `<input value={row.assertion_id}>`, odmontowując wiersz i gubiąc fokus. | Dodać niezmienne pole `readonly rowKey: string` w `EditableAssertionRow` (`testlab/portal/web/src/model/studyDefinitionDraft.ts:9`) i renderować `<tr key={row.rowKey}>`. |
| **B-03** | **BLOCKING (HIGH)** | UI Architecture | `testlab/portal/web/src/components/ScenarioCard.tsx:897-920`, `testlab/portal/web/src/components/StudyDefinitionTab.tsx:992-1003, 1575-1805`, `testlab/portal/web/src/editor/cmLanguages.ts:5, 251-256`, `FullmagCodeEditor.tsx:161` | Zakładka `Skrypty i wzorce` na testach UI (`mode === "ui"`) wyświetla `Dołącz MuMax3 (.mx3)`, tabelę `numeric.close` (błędnie opisującą `ui.visible` jako solver) i koloruje `.spec.ts` jako Python z DSL `fm.*`. | Ukryć kontrolki `.mx3`, `Oracle` i tabelę `numeric.close` gdy `scenario.mode !== "solver_headless"`, dodać język `"typescript"` (`@codemirror/lang-javascript`) w `cmLanguages.ts` dla `.ts`/`.tsx` i ładować `createFullmagDslExtension()` tylko dla `.py`. |
| **B-04** | **BLOCKING (HIGH)** | Data Accuracy (Live) | `testlab/portal/orchestration/src/store.ts:12974, 12994-12995`, `testlab/portal/web/src/components/ConvergenceChartsView.tsx:921-938` | Tabela parytetu (`?tab=results`) wyświetla `"CPU"` dla wszystkich przebiegów GPU, gdy top-level `run.device` i `confirmed_gpu_model` są puste (mimo `vram_peak_bytes > 0` i `requested_solver_spec.device === "gpu"`). | W `store.ts:12974` wyliczać `const dev: SolverDevice = run.resolved_solver_spec?.device ?? run.device ?? run.requested_solver_spec?.device ?? ((attempt?.telemetry?.vram_peak_bytes ?? 0) > 0 ? "gpu" : "cpu");`, a `channelGpuModel` uzupełniać z `run.resolved_solver_spec?.gpu_name`. |
| **B-05** | **BLOCKING (HIGH)** | Data Accuracy (Live) | `testlab/portal/web/src/components/CheckoutHistoryTab.tsx:525-526`, `testlab/portal/orchestration/src/store.ts:10367-10415`, `testlab/portal/web/src/components/ScenarioHistoryTab.tsx:268-308` | Nagłówki A/B pokazują `"Baza A (run:run_)"`, a baner regresji zgłasza jednocześnie `PASS` i `FAIL` na tym samym commicie `02b0677f` (mieszając `MuMax3 Oracle` z wariantami `Fullmag`) oraz zawija wiszącą kropkę `"· 2026-12-11"`. | Dodać helper `formatCommitOrRunKey(key)` (dla `key.startsWith("run:")` zwracający krótki ID próby `key.slice(4, 16)`), w `store.ts:getScenarioRegressionSummary` wykluczyć `solver_engine = 'mumax3'` i porównywać w obrębie tego samego `variant_id`/`resolved_lane`, a separatory `·` zastąpić CSS `gap` / `::before`. |
| **B-06** | **BLOCKING (HIGH)** | Data Consistency (Live) | `testlab/portal/web/src/components/RegressionMatrixView.tsx:81-134` vs `App.tsx:1880`; `testlab/portal/web/src/components/StudyWizard.tsx:1542-1556` vs `2037-2069` | 1) Szyna boczna pokazuje `4` nieaktualne testy, a `RegressionMatrixView` podczas ładowania/błędu `0`. 2) Kreator Krok 3 pokazuje `3` zablokowane kombinacje, a Krok 4 `0` i dwie identyczne pigułki `eos`. | 1) Przekazać `freshnessSummary` z `App.tsx` jako wartość inicjalną KPI w `RegressionMatrixView` (ze skeletonem w trakcie `loading` i banerem błędu przy `error`). 2) Zmienić etykietę Kroku 4 na `Wybrane i zablokowane` (lub pokazywać `0 z wybranych / 3 w katalogu`), a na pigułkach workerów drukować `{envName} · {ws.worker_hint}`. |
| **B-07** | **BLOCKING (HIGH)** | Performance & Error Handling (Live) | `testlab/portal/web/src/App.tsx:376-420, 583`, `testlab/portal/web/src/components/LeftNavigationPanel.tsx:464-508`, `testlab/portal/web/src/components/QueueView.tsx:128-242` | Pobieranie i renderowanie w DOM wszystkich **750 przebiegów** bez paginacji/wirtualizacji; kliknięcie karty scenariusza przy błędzie `HTTP 502` kończy się cichym `catch {}` bez żadnej informacji dla użytkownika. | Dodać paginację `limit = 50` (`Załaduj starsze` / stronicowanie serwerowe) oraz wirtualizację listy uruchomień, a w `App.tsx:418` raportować błąd w `setBannerNotice({ tone: "danger", message: ... })`. |
| **B-08** | **BLOCKING (HIGH)** | Colors / Alert Semantics | `testlab/portal/web/src/App.tsx:2089-2111` (+ 11 wywołań błędów), `testlab/portal/web/src/styles/testlab.css:1067-1081`, `RunPipelineView.tsx:689, 695`, `HubUpdateModal.tsx:242, 398, 412, 418`, `EnvironmentsView.tsx:111`, `StudyVariantsCampaignTab.tsx:1195` | Wszystkie globalne błędy `bannerNotice` renderują się na **zielono** (`tl-alert--ok`), a nieistniejące `tl-alert--warn` spada do **czerwonego** `.tl-alert`. | Wprowadzić `BannerNotice { tone: "ok" \| "warn" \| "danger"; message: string }` z `role={tone === "danger" ? "alert" : "status"}` oraz zdefiniować `.tl-alert--danger`, `.tl-alert--warn` i `.tl-alert--info` w `testlab.css`. |
| **B-09** | **BLOCKING (HIGH)** | Colors / WCAG 1.4.3 Contrast | `testlab/portal/web/src/styles/testlab.css:1377-1413, 2080-2098, 2138-2145, 3019-3023`, `testlab/portal/web/src/components/SweepDagGraph.tsx:492-511` | Surowe hexy `#fbbf24`, `#4ade80`, `#38bdf8`, `#f87171` dają w motywie jasnym kontrast **`1.43:1`–`2.17:1`**; `#fff` na `--fm-danger` (`#f38ba8`) w ciemnym daje **`2.32:1`**; plakietki SVG DAG w jasnym dają **`3.35:1`–`3.57:1`**. | Zastąpić surowe kolory tokenami `var(--fm-warning-text)`, `var(--fm-success-text)`, `var(--fm-accent-text)`, `var(--fm-danger-text)` oraz `color: var(--fm-text-inverse)` na pełnym tle `--fm-danger` (`8.10:1` w Mocha); usunąć 5 niezdefiniowanych zmiennych `--fm-*`. |
| **B-10** | **BLOCKING (HIGH)** | Accessibility (WCAG 4.1.2) | `testlab/portal/web/src/components/ConvergenceChartsView.tsx:709-716`, `testlab/portal/web/src/components/CommandPalette.tsx:94-100`, `testlab/portal/web/src/components/StudyDefinitionTab.tsx:1658-1785`, `testlab/portal/web/src/components/ScenarioDraftForm.tsx:543-701`, `testlab/portal/web/src/components/SuitesPipelinesView.tsx:220-235, 377-384`, `testlab/portal/web/src/components/SchedulesView.tsx:113-166` | Brak dostępnej nazwy na przycisku ikony `<RefreshCw>`, polu `CommandPalette`, 7 kolumnach tabeli kryteriów oraz 20 polach formularzy z `<label>` bez `htmlFor`. | Dodać jawne `aria-label` na przycisku odświeżania, polu wyszukiwania palety i wszystkich komórkach edycyjnych tabeli kryteriów oraz powiązać wszystkie `<label htmlFor={id}>` z kontrolkami. |
| **B-11** | **BLOCKING (HIGH)** | Accessibility (WCAG 2.1.1 / 2.1.2) | `testlab/portal/web/src/components/FullmagCodeEditor.tsx:124-126`, `testlab/portal/web/src/components/QueueView.tsx:129-136`, `testlab/portal/web/src/components/BottomDock.tsx:162-166`, `testlab/portal/web/src/components/CheckoutHistoryTab.tsx:583-594`, `testlab/portal/web/src/components/AuthGateAndTokens.tsx:399-410`, `testlab/portal/web/src/components/HubUpdateModal.tsx:208-217`, `testlab/portal/web/src/components/CommandPalette.tsx:94-138`, `testlab/portal/web/src/components/SweepDagGraph.tsx:421` | `indentWithTab` więzi `Tab` w CodeMirror (nawet `readOnly`); wiersze `<tr>` działają tylko myszą; modale tokenów i aktualizacji nie mają focus trapu; `Ctrl+K` nie obsługuje strzałek/Enter; `<svg role="img">` ukrywa przyciski węzłów. | Wyłączyć `indentWithTab` dla `readOnly` i dodać wyjście `Escape`/`Ctrl+M`; osadzić `<button>` w pierwszej komórce klikalnych wierszy; użyć natywnego `<dialog>.showModal()` jak w `ConfirmDialog.tsx:69`; dodać `ArrowUp`/`ArrowDown`/`Enter` w `CommandPalette` i `role="group"` na `<svg>` DAG. |
| **B-12** | **BLOCKING (HIGH)** | Workspace Budget & Mobile Layout | `testlab/portal/web/src/components/ScenarioCard.tsx:427-436`, `testlab/portal/web/src/components/FreshnessBadge.tsx:54-127`, `testlab/portal/web/src/styles/testlab.css:54-85, 3484-3488, 4686`, `testlab/portal/web/src/styles/control-room/header.css:2-45` | 1) Na `1440×900` i `1280×800` baner świeżości + dok zostawiają `< 200px` / `< 100px` w pionie, a `"Obok siebie"` układa edytory w pionie (`4776px`). 2) Na `390×844` prawa listwa (`432px > 390px`) i nagłówek (`~626px`) są ucięte / nachodzą na treść. | 1) Zwinąć `<FreshnessBadge>` w Study Studio do jednowierszowego paska `34px`, obniżyć próg `.tl-split-editor` z `780px` do `600px` i przykleić pasek *Dry-run* w `Kryteria`. 2) Poniżej `960px` zamienić panele boczne w szuflady `position: fixed`, ustawić `min-width: 0` dla centrum i dodać menu przepełnienia w `AppHeader`. |
| **M-01** | **MEDIUM** | SVG / Canvas Geometry (Live) | `testlab/portal/web/src/components/AppHeader.tsx:305-445`, `testlab/portal/web/src/components/SweepDagGraph.tsx:419-525`, `testlab/portal/web/src/components/ConvergenceChartsView.tsx:253, 320-330, 780-803`, `testlab/portal/web/src/styles/testlab.css:3988-3992` | Nachodzenie przycisku synchronizacji na `.tl-env-select` (bez `title`) i `"FullMagValidKatalog"`; obcięte krawędzie SVG DAG i kolizja `CACHE HIT` z tytułem; sklejone `"Przebieg: mx [1]Najedź..."` i zlane etykiety osi X Canvas na `390px`. | Rozdzielić flex-gap w `AppHeader` i dodać `title` na `.tl-env-select`; skrócić tytuł węzła DAG do `14–16` znaków przy szerokim badge'u + dodać pan/fit `viewBox`; nadać `.tl-chart-caption { display: flex; justify-content: space-between; gap: 8px; flex-wrap: wrap }` i dynamiczny `tickCount` w Canvas. |
| **M-02** | **MEDIUM** | Deep Links & URL Sync | `testlab/portal/web/src/components/AuthGateAndTokens.tsx:68-75`, `testlab/portal/web/src/App.tsx:487-506, 817-886, 990-1036` | Link logowania GitHub OAuth gubi `?scenario=&tab=`; zakładki `MuMax3` i `Kryteria` oraz widoki `suites`/`schedules`/`environments`, `version` i `campaign` nie są zapisywane w URL. | Przekazywać `?return_to=${encodeURIComponent(location.pathname + location.search)}` w OAuth oraz synchronizować `focus`, `version`, `campaign` i `view` w `URLSearchParams`. |
| **M-03** | **MEDIUM** | Physics Authoring UX | `testlab/portal/web/src/components/StudyDefinitionTab.tsx:514`, `testlab/portal/web/src/components/StudyWizard.tsx:145, 310, 930-934, 1310-1377, 1648, 1720-1757`, `testlab/portal/web/src/components/StudyVariantsCampaignTab.tsx:916, 991-1031` | 1) Dopisanie znaku w `reference.mx3` kasuje wyekstrahowane kryteria i tolerancje. 2) Pola `Number(v) \|\| default` blokują Backspace. 3) Kreator ukrywa `observables.py`, `rtol`, `custom sweep` i integrator LLG. | 1) Oznaczać kryteria `.mx3` jako `stale` z zachowaniem ręcznych `atol`/`rtol` przy re-translacji. 2) Wprowadzić `NumericDraftInput` z commitem na `onBlur`/`Enter`. 3) Odsłonić zakładkę `observables.py`, kolumnę `rtol`, `custom sweep` i wybór integratora w `StudyWizard`. |
| **M-04** | **MEDIUM** | Failure Triage & Discoverability | `testlab/portal/web/src/components/SweepDagGraph.tsx:540-660`, `testlab/portal/web/src/components/ScenarioCard.tsx:299-425`, `testlab/portal/web/src/App.tsx:136, 2443` | 1) Węzeł `FAIL` w DAG nie pokazuje przyczyny błędu bez wyrzucenia z badania do `Kolejki`. 2) Brak przycisku `Uruchom` w nagłówku badania i ukryty `TargetRevisionBar` `< 1400px`. 3) Ciche `.slice(0, 12)` w Katalogu. | 1) Pokazywać oblane asercje i ostatnie linie `stderr` bezpośrednio w karcie węzła DAG + dodać `← Wróć do kampanii` w `RunPipelineView`. 2) Dodać CTA `Uruchom` i popover `Cel: origin/master ▾` w `.tl-studio-header`. 3) Dodać `Pokaż wszystkie (${group.items.length})` w Katalogu. |
| **M-05** | **MEDIUM** | Touch Ergonomics | `testlab/portal/web/src/styles/testlab.css:766-785, 1140-1165, 2205-2218, 3260-3285, 4088-4101, 4201-4215` | Przyciski akcji mają `22×22px` – `28px` wysokości bez rozszerzenia obszaru trafienia dla ekranów dotykowych. | Dodać reguły `@media (pointer: coarse)` podnoszące minimalny obszar trafienia przycisków do `44×44px` (`min-height: 36–44px` lub `::after` hit-slop). |
| **M-06** | **MEDIUM** | Writing, Flexion & Raw Keys (Live) | `testlab/portal/web/src/App.tsx:2472`, `testlab/portal/web/src/components/RightInspectorPanel.tsx:636`, `testlab/portal/web/src/components/StudyVariantsCampaignTab.tsx:647, 1258, 1382, 1462`, `testlab/portal/web/src/components/StudyDefinitionTab.tsx:606, 956`, `testlab/portal/web/src/components/ConvergenceChartsView.tsx:989`, `testlab/portal/web/src/components/AppHeader.tsx:129-140` | Surowe klucze `fem`, `python_dsl`, `docs_contracts` na kartach Katalogu; `"4 symulacji"`; `"Błąd error względem h"`; odwołania do `"zakładki 1/2"` przy 7 nienumerowanych kartach; mylące skróty `Alt+1`/`Alt+2` w menu `Plik`. | Użyć `productAreaLabel()`/`testLevelLabel()` w `App.tsx:2472` i `RightInspectorPanel.tsx:636`; `formatPolishCount(..., ["symulację", "symulacje", "symulacji"])`; pominąć prefiks `"Błąd"` gdy `metric_key` zaczyna się od `err`; zaktualizować nazwy zakładek i skróty menu `Plik`. |
| **M-07** | **MEDIUM** | Design-System Coherence | `testlab/portal/web/src/styles/index.css:9-15`, `testlab/portal/web/src/components/CommandRibbon.tsx:1-325`, `testlab/portal/web/src/components/RightInspectorPanel.tsx:1-782` | ~6 500 linii nieużywanego zaimportowanego CSS Control Room (`inspector.css`, `explorer.css`, `footer.css`, `ribbon.css`), martwy `CommandRibbon.tsx` i własny szablon `.tl-inspector-panel` zamiast `.fm-inspector`. | Usunąć martwy `CommandRibbon.tsx` i `ribbon.css`, zaadaptować kanoniczny 8-slotowy szablon `.fm-inspector` w `RightInspectorPanel` i zastąpić surowe klucze SQLite polskimi etykietami w `sentence case`. |
| **P-01..04** | **POLISH (LOW)** | ARIA Tabs, Sort, Unsaved Guard & Typography | `testlab/portal/web/src/components/ScenarioCard.tsx:440, 715`, `testlab/portal/web/src/components/ScenarioHistoryTab.tsx:310-395`, `testlab/portal/web/src/App.tsx:990-1085`, `testlab/portal/web/src/styles/testlab.css:1095, 4290, 4731` | Brak `useToolbarRovingFocus` i `role="tabpanel"` na paskach kart; brak `aria-sort` na `<th>` w historii; brak `<ConfirmDialog>` przy porzuceniu brudnego szkicu; nadmiarowe `UPPERCASE` na etykietach. | Podpiąć `useToolbarRovingFocus` do pasków kart, dodać `aria-sort` na sortowalnych kolumnach, wywoływać `ConfirmDialog` przy zmianie scenariusza z `draftDirty === true` i przełączyć etykiety pomocnicze na `sentence case`. |

---

### 6.2. Wzorcowe poprawki kodu (`Before` → `After`) dla najważniejszych blokerów

#### 1. Zachowanie `package_files` przy wersjonowaniu i stabilny klucz wiersza kryteriów (`B-01`, `B-02`)
```tsx
// BEFORE — testlab/portal/web/src/components/StudyDefinitionTab.tsx:1656-1664
<tr key={`${row.assertion_id}-${idx}`}>
  <td data-label="ID" className="tl-crit-col-id">
    <input
      className="tl-input tl-input--mono"
      value={row.assertion_id}
      onChange={(e) => handleUpdateAssertion(idx, { assertion_id: e.target.value })}
    />
  </td>

// AFTER — stabilny rowKey + dostępna nazwa WCAG 4.1.2 (B-02 + B-10)
<tr key={row.rowKey}>
  <td data-label="ID" className="tl-crit-col-id">
    <input
      className="tl-input tl-input--mono"
      aria-label={`Identyfikator kryterium ${idx + 1}`}
      value={row.assertion_id}
      disabled={row.kind !== "numeric.close" && row.kind !== "parity.close"}
      onChange={(e) => handleUpdateAssertion(idx, { assertion_id: e.target.value })}
    />
  </td>
```

#### 2. Naprawa błędnego `"CPU"` na wierszach GPU oraz uciętych nagłówków `"Baza A (run:run_)"` (`B-04`, `B-05`)
```ts
// BEFORE — testlab/portal/orchestration/src/store.ts:12974, 12994
const dev: SolverDevice = run.device ?? "cpu";
const channelGpuModel = attempt?.confirmed_gpu_model ?? run.confirmed_gpu_model ?? null;

// AFTER — uwzględnienie resolved_solver_spec, requested_solver_spec oraz telemetrii VRAM
const dev: SolverDevice =
  run.resolved_solver_spec?.device ??
  run.device ??
  run.requested_solver_spec?.device ??
  ((attempt?.telemetry?.vram_peak_bytes ?? 0) > 0 ? "gpu" : "cpu");
const channelGpuModel =
  attempt?.confirmed_gpu_model ??
  run.confirmed_gpu_model ??
  run.resolved_solver_spec?.gpu_name ??
  null;
```
```tsx
// BEFORE — testlab/portal/web/src/components/CheckoutHistoryTab.tsx:525-526
<th scope="col">Baza A ({commitA.slice(0, 8)})</th>
<th scope="col">Kandydat B ({commitB.slice(0, 8)})</th>

// AFTER — czytelny skrót zarówno dla 40-znakowego SHA, jak i syntetycznego klucza "run:run_..."
function formatCheckoutGroupBadge(groupKey: string): string {
  if (!groupKey) return "—";
  if (groupKey.startsWith("run:")) {
    const runId = groupKey.slice(4);
    return runId.length > 14 ? `${runId.slice(0, 14)}…` : runId;
  }
  return groupKey.slice(0, 8);
}
// <th scope="col">Baza A ({formatCheckoutGroupBadge(commitA)})</th>
```

#### 3. Naprawa semantyki kolorów alertów oraz kontrastu WCAG AA w obu motywach (`B-08`, `B-09`)
```css
/* BEFORE — testlab/portal/web/src/styles/testlab.css:1067-1081, 1377-1399, 2080-2098 */
.tl-run-state-badge--warn {
  background: color-mix(in srgb, #f59e0b 16%, transparent);
  color: #fbbf24; /* 1.43:1 w motywie jasnym Latte! */
}
.tl-rail-count-badge--danger {
  background: var(--fm-danger, #ef4444);
  color: #fff; /* 2.32:1 w motywie ciemnym Mocha! */
}

/* AFTER — tokeny semantyczne z theme.css gwarantujące >= 4.5:1 w Mocha i Latte */
.tl-alert--danger {
  border-color: color-mix(in srgb, var(--fm-danger) 45%, var(--fm-border-subtle));
  background: color-mix(in srgb, var(--fm-danger) 12%, transparent);
  color: var(--fm-danger-text);
}
.tl-alert--warn {
  border-color: color-mix(in srgb, var(--fm-warning) 48%, var(--fm-border-subtle));
  background: color-mix(in srgb, var(--fm-warning) 12%, transparent);
  color: var(--fm-warning-text);
}
.tl-run-state-badge--ok {
  background: color-mix(in srgb, var(--fm-success) 14%, transparent);
  color: var(--fm-success-text);
  border: 1px solid color-mix(in srgb, var(--fm-success) 40%, transparent);
}
.tl-run-state-badge--warn {
  background: color-mix(in srgb, var(--fm-warning) 14%, transparent);
  color: var(--fm-warning-text);
  border: 1px solid color-mix(in srgb, var(--fm-warning) 42%, transparent);
}
.tl-run-state-badge--fail,
.tl-live-dot-pill {
  background: color-mix(in srgb, var(--fm-danger) 14%, transparent);
  color: var(--fm-danger-text);
  border: 1px solid color-mix(in srgb, var(--fm-danger) 40%, transparent);
}
.tl-run-state-badge--running,
.tl-matrix-cell--running {
  background: color-mix(in srgb, var(--fm-accent) 14%, transparent);
  color: var(--fm-accent-text);
  border: 1px solid color-mix(in srgb, var(--fm-accent) 42%, transparent);
}
.tl-rail-count-badge--danger,
.tl-tab-alert-count,
.tl-header-remote-pill__badge {
  background: var(--fm-danger);
  color: var(--fm-text-inverse); /* 8.10:1 w Mocha, >= 4.8:1 w Latte */
}
```

#### 4. Odzyskanie układu dwukolumnowego `"Obok siebie"` na `1440×900` i szuflady mobilne `< 960px` (`B-12`)
```css
/* testlab/portal/web/src/styles/testlab.css */
/* Na 1440x900 z otwartym drzewem i inspektorem study-stage ma ~712px — próg 600px utrzymuje 2 kolumny obok siebie */
@container study-stage (inline-size < 600px) {
  .tl-split-editor {
    grid-template-columns: minmax(0, 1fr);
  }
}

@media (max-width: 960px) {
  .tl-dock-column--left,
  .tl-dock-column--right {
    position: fixed;
    inset-block: 56px 34px;
    z-index: 40;
    width: min(320px, calc(100vw - 64px)) !important;
    box-shadow: var(--fm-elevation-lg);
  }
  .tl-dock-column--left { inset-inline-start: 44px; }
  .tl-dock-column--right { inset-inline-end: 44px; }
}

@media (max-width: 640px) {
  .tl-dock-column--center { min-width: 0; }
  .fm-side-rail { width: 38px; min-width: 38px; }
}
```

---

## 7. Mocne Strony Interfejsu FullMagValid do Bezwzględnego Zachowania (`Strengths`)

Podczas realizacji powyższego planu naprawczego należy zachować pięć wzorcowych elementów obecnej architektury Study Studio:

1. **Czteroetapowe Drzewo Badania (`testlab/portal/web/src/components/StudyTreePanel.tsx`, `testlab/portal/web/src/model/studyStudioModel.ts`):** czytelne prowadzenie fizyka przez `1. Źródło i alternatywy` → `2. Wzorzec i kryteria` → `3. Warianty i uruchomienie` → `4. Pomiary i wyniki` z żywymi kropkami statusów węzłów kampanii.
2. **Trójwymiarowy model werdyktu (`testlab/portal/web/src/model/v3Helpers.ts:725-779`):** jawne rozdzielenie *Stanu wykonania*, *Wierności eksperymentu* i *Werdyktu fizycznego*, zapobiegające myleniu awarii infrastruktury lub niezgodnego modelu z błędem numerycznym solvera.
3. **Ewaluator próbny tolerancji (*Dry-run na historii*, `StudyDefinitionTab.tsx:1807-1865`) oraz kalibracja `MuMax3 Oracle (OVF)`:** natychmiastowa weryfikacja zmian `atol`/`rtol` względem certyfikowanych artefaktów poprzednich uruchomień bez ponownego zajmowania kart GPU.
4. **Naukowe wykresy trajektorii, rezyduów `|y - y_ref|` i zbieżności `log-log` (`ConvergenceChartsView.tsx`, `v3Helpers.ts:681-718, 945-966`):** bezpieczna obsługa zer na osi logarytmicznej (`drawSeriesLine`), interpolacja kursora bez ekstrapolacji (`sampleTrajectoryAtX`), obsługa `devicePixelRatio` i wyznaczanie empirycznego rzędu zbieżności `p`.
5. **Integracja CodeMirror 6 z Fullmag Python DSL (`testlab/portal/web/src/editor/cmFullmagDsl.ts`, `cmCellsFold.ts`):** kontekstowe podpowiedzi metod `fm.*` / `study.*` / `MagnetHandle.*` z symbolami fizycznymi (`M_s`, `A_ex`, `K_u1`, `Δt`, `h_max`) i jednostkami SI, składanie bloków `# %%` oraz poszanowanie `prefers-reduced-motion` i `prefers-reduced-transparency`.
