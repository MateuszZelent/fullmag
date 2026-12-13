# FullMagValid v4 — Platforma Produkcyjna, Walidacja 4 Torów i Zautomatyzowane Laboratorium Nagrywania Etapów UI (`Stage Recorder Lab`)

- **Data:** 2026-12-12
- **Status:** Zatwierdzona specyfikacja architektoniczna v4 (gotowa do planowania wdrożeniowego)
- **Poprzednie specyfikacje (zachowane rozszerzająco):**
  - `docs/superpowers/specs/2026-12-07-fullmagvalid-v2-architecture-design.md` (v2: rewizje, świeżość `watch_paths`, ingest CI, poświadczanie binariów)
  - `docs/superpowers/specs/2026-12-08-fullmagvalid-v3-study-workbench-design.md` (v3: Study Workbench, kampanie porównawcze FDM/FEM, 3-częściowy werdykt)
  - `docs/superpowers/specs/2026-12-10-mumax3-oracle-reference-ovf-design.md` (MuMax3 Oracle i fundamenty OVF 2.0)
- **Powiązane audyty bazowe:**
  - `docs/audits/2026-12-12-fullmagvalid-business-and-physics-audit.md`
  - `docs/audits/2026-12-12-fullmagvalid-ui-ux-and-authoring-audit.md`
- **Zakres repozytorium:** `testlab/**`, `apps/control-room/**` (wyłącznie minimalne, bezpieczne haki testowe `window.__FULLMAG_TEST_HOOKS__` i brakujące selektory semantyczne), `packages/fullmag-py/src/fullmag/importers/mx3/**` (mostek CLI translatora), `scripts/ci/**`, `.github/workflows/**`.

---

## 1. Intencja, Cele, Anty-Cele, Ograniczenia i Zatwierdzone Decyzje Architektoniczne

### 1.1. Dlaczego powstaje FullMagValid v4 (Intent / Why)

Platforma **FullMagValid** zbudowała w wersjach v2 i v3 silny rdzeń kryptograficzno-rewizyjny: uwierzytelnianie GitHub OAuth (`__Host-`), haszowane tokeny maszynowe `fmv_...`, poświadczanie tożsamości commita (`COMMIT_SHA_MISMATCH`, `BINARY_COMMIT_MISMATCH`), wyłączność fizycznych kart GPU po UUID, niezależną wyrocznię **MuMax3 Oracle** oraz trójwymiarowy werdykt (`execution_status` × `fidelity_status` × `physics_verdict`).

Przegląd kodu oraz żywej instancji produkcyjnej (`https://valid.fullmag.mzelent.pl:8443`) wykazał jednak, że pięć luk systemowych blokuje dziś wykorzystanie FullMagValid jako **codziennego narzędzia nagrywania i strażnika jakości UI Control Room**, **rygorystycznej walidacji naukowej wszystkich 4 torów solvera** oraz **autorytatywnej bramki wydawniczej (Release Gate)**:

1. **Brak działającego łańcucha testów E2E UI na prawdziwym Fullmagu:** `HttpUiTargetObserverAdapter` (`testlab/workers/ui/src/index.ts:126-223`) odpytuje nieistniejący w `fullmag-api` endpoint `/api/testlab/executions/latest` (obecny wyłącznie w atrapie `testlab/targets/neutral-app/server.mjs:208`), przez co każdy test `interface_and_solver` kończy się `verdict: "incomplete"` (`MISSING_TARGET_EXECUTION_ID`). Obraz `runner-ui` używa przestarzałego Playwrighta `1.52.0` (zamiast `1.65.2`), nie przekazuje flag WebGL2/SwiftShader/EGL, nie izoluje ani nie seeduje sesji `/v2/sessions/current`, a formularz `Nowa wersja` (`ScenarioDraftForm.tsx`) bezpowrotnie kasuje `scenario.spec.ts`.
2. **Wycieki worktree i grup Docker Compose oraz wyścigi sieciowe Multi-GPU:** `fullmag-provisioner` (`testlab/adapters/fullmag-provisioner/server.mjs:283-329, 549-619, 744-753`) tworzy niezarejestrowane worktree `_valid-<shortSha>` i grupy Compose `fullmag-worktree-_valid-*`, których `cleanup` nigdy nie zamyka przez `scripts/worktree_lifecycle.py close`, używa zakazanego `git worktree remove --force`, rozłącza sieć współdzielonego kontenera `runner-solver` podczas trwania równoległego biegu na drugim GPU oraz blokuje szybkie zadania `cleanup` za 15-minutowymi buildami w ulotnej kolejce RAM (`server.ts:606-607`).
3. **Brak interaktywnego nagrywania kroków UI („Zapisywanie kroków”) i automatycznego strażnika czytelności/responsywności:** pisanie ręcznych skryptów Playwrighta dla Control Room wymaga znajomości dwufazowych pól `NumericDraftInput`, transakcji CodeMirror 6, rewizji `x-fullmag-session-scope`, picking'u 3D WebGL i asynchronicznych barier siatki/solvera, a pojedynczy test funkcjonalny nie wykrywa uciętych etykiet, kolizji kontrolek, `NaN`, nieczytelnego kontrastu na półprzezroczystym szkle (`backdrop-filter`), utraty kontekstu WebGL ani błędów responsywności.
4. **Luki rygoru naukowego 4 torów i brak porównania pól 3D (`OVF 2.0 ↔ Zarr`):** portal używa uproszczonego analizatora regexowego `analyzeMx3Source` (`study-codegen.ts:1303`) zamiast pełnego importera AST `packages/fullmag-py/src/fullmag/importers/mx3/`, przepuszcza pominiętą fizykę (`severity: "unsupported"`) jako potencjalny `passed`, nie weryfikuje `FemGpuExecutionReceipt.v1`, zamraża zewnętrzny Airbox przy sweepie `nx`, wywraca się na `fdm_multilayer` i 9 z 13 rodzin `StudyIR`, nie porównuje przestrzennie pól 3D `OVF 2.0 ↔ Zarr`, a po stronie workera wysyła całe katalogi chunków `.zarr` pojedynczymi żądaniami Base64 JSON.
5. **Wąskie gardła SQLite, luki CI/Release/DR/RBAC oraz błędy UX/WCAG 2.2 AA w portalu:** nieograniczone `GET /api/runs` wykonuje ~7 synchronicznych zapytań N+1 na każdą próbę (zamrażając pętlę zdarzeń Node.js przy >750 uruchomieniach i wywołując błędy `HTTP 502`), brak zakresu `ci:ingest` w `store.ts:9285` i `getSuiteRun` w `GET /api/ci/runs/:id` blokuje integrację z GitHub Actions i `release.yml`, karty GPU mogą utknąć na stałe w `held_reconciling`, a portal zawiera błędy prezentacji danych na żywo (etykieta `"CPU"` na wierszach GPU, ucięte `"Baza A ( run:run_ )"`, sprzeczny baner regresji, `< 200 px` wysokości roboczej na `1440×900`, zielone alerty błędów i kontrast `1.43:1` w motywie Latte).

### 1.2. Cele (Goals)

1. **Pillar 1 — Zero-Leak UI & Solver Lifecycle Provisioner:** deterministyczne uruchamianie, seedowanie (`.py`, `.fms`, pusty Start Screen), weryfikacja 5 bramek gotowości (w tym WebGL2 SwiftShader / NVIDIA EGL na Playwright `1.65.2`), korelacja z API v2 (`FullmagV2UiTargetObserverAdapter`) i gwarantowane sprzątanie ograniczonej puli slotów `valid-slot-1..K` bez wycieków dysku, kontenerów ani podsieci Dockera.
2. **Pillar 2 — Zunifikowany Rejestrator Etapów UI (`Ctrl + Click` Stage Recorder) w Trybach Mode A + Mode B:** jedno wspólne jądro protokołu (`FullmagRecorderAgent`) i ta sama prawa szyna **`Stage Recorder Rail`** działające identycznie w lokalnym oknie Chromium 60 FPS (**Mode A**) oraz bezpośrednio w przeglądarce wewnątrz portalu `https://valid.fullmag.mzelent.pl:8443` (**Mode B**), z modelem **`Ctrl + Click` -> `Stage`**, automatycznym zrzutem przygotowanego stanu **`Stage 0 (Auto-Seed)`**, buforem akcji przygotowawczych i deterministycznym kompilatorem YAML `ui_stages[]` → Playwright `.spec.ts`.
3. **Pillar 3 — Pięciosilnikowy Strażnik Jakości Wizualnej (`@testlab/playwright` `GuardianSuite`):** automatyczna weryfikacja kontrastu (w tym na warstwach szkła nad WebGL), ucięć/kolizji tekstu i wycieków `NaN`/`undefined`, responsywności i okluzji `z-index`, zdrowia bufora WebGL 3D / ECharts 2D oraz higieny konsoli/sieci/stabilności Inspectora na macierzy rozdzielczości i motywów z trójstanowym werdyktem `visual_hygiene: "clean" | "warning" | "failed"`.
4. **Pillar 4 — Rygor Naukowy 4 Torów i Redukcja Przestrzenna 3D `OVF 2.0 ↔ Zarr` po Stronie Workera:** integracja natywnego importera AST `.mx3`, bramka fail-closed `blocked_by_fidelity`, weryfikacja `FemGpuExecutionReceipt.v1` i wieloetapowej proweniencji, sprzężone skalowanie Airboxa w sweepach zbieżności, obsługa wszystkich 13 rodzin `StudyIR`, 7 pierwszoklasowych walidatorów fizycznych oraz lokalne na workerze porównanie pól 3D `field3d.close` bez przesyłania surowych drzew `.zarr` przez sieć.
5. **Pillar 5 — Skalowalny Hub Produkcyjny, Autorytatywny Release Gate i Naprawa UI/UX Portalu:** paginacja kursorowa i wsadowa hydracja SQLite (`< 15 ms` blokady wątku), strumieniowy binarny upload artefaktów (`< 4 MiB` RAM), podział na katalog bramek w Git (`pr_gate`, `release_gate`) oraz studia eksploracyjne w Hubie (`exploratory`) z eksportem PR 1 kliknięciem, podpisany `ReleaseQualificationReceipt.v1` w `release.yml`, auto-reconcile dla `held_reconciling`, bezpieczny rollback migracji SQLite w `update-hub.ps1`, zespołowy RBAC z zasadą dwóch par oczu oraz pełna naprawa defektów UI/UX i WCAG 2.2 AA.

### 1.3. Poza zakresem (Non-Goals) i Anty-Cele (Anti-Goals)

- **Non-Goals:**
  - Budowa ogólnego narzędzia RPA do nagrywania dowolnych zewnętrznych stron WWW spoza ekosystemu Fullmag Control Room.
  - Zastępowanie szybkich testów jednostkowych Rust (`cargo test`) i frontendowych (`vitest`) pełnymi przebiegami kontenerowymi E2E.
  - Wprowadzanie zewnętrznego serwera relacyjnego (PostgreSQL) — Hub pozostaje jednoplikową usługą `node:sqlite` (`DatabaseSync` w trybie WAL) na hoście Windows, zoptymalizowaną zapytaniowo i strumieniowo.
- **Anti-Goals (twarde zakazy architektoniczne):**
  - **Zero `page.waitForTimeout(...)`** w wygenerowanych testach UI i barierach rejestratora — każda synchronizacja opiera się na rewizjach zasobów API v2, statusach komend lub klatkach renderera.
  - **Zero cichego fallbacku GPU → CPU** (zarówno dla solverów `fdm_gpu` / `fem_gpu`, jak i dla profilu sprzętowego WebGL `nvidia_egl`).
  - **Zero nieautoryzowanych zapisów in-tree `target/`, globalnego `docker system prune` ani `git worktree remove --force`** — pełna zgodność z kontraktem `AGENTS.md` i `scripts/worktree_lifecycle.py`.
  - **Zero przesyłania surowych drzew katalogowych `.zarr` przez wielokrotne żądania Base64 JSON.**
  - **Zero automatycznej kwalifikacji zaślepek katalogowych** bez fizycznego pliku wejściowego i skrótu `sha256` artefaktów referencyjnych.

### 1.4. Ograniczenia środowiskowe i kontraktowe (Constraints)

1. **Topologia hybrydowa:** Hub (`testlab/portal/`) działa natywnie na Windows (`https://valid.fullmag.mzelent.pl:8443`, `node:sqlite` `DatabaseSync`), natomiast ciężkie workery (`runner-solver`, `runner-ui`) oraz `fullmag-provisioner` działają w środowisku Linux / WSL2 z lokalnym systemem plików `ext4` i dostępem do fizycznych kart NVIDIA GPU.
2. **Niezmienniki Control Room (`.agents/instructions/frontend.md` oraz `AGENTS.md`):** jeden workspace, jeden viewport WebGL, cienki JSON control plane sterowany rewizjami + trzyczęściowy nagłówek `x-fullmag-session-scope`, binary data plane dla pól i topologii, jeden szablon Inspectora ze stabilną tożsamością węzła DOM podczas mutacji (`Apply` / `Ctrl+Enter`) oraz zakaz tworzenia prywatnych endpointów testowych łamiących kontrakt OpenAPI v2.
3. **Budżet pętli zdarzeń Huba:** pojedyncza transakcja synchroniczna `DatabaseSync` w procesie API nie może przekraczać `15 ms` przy `10 000+` historycznych uruchomieniach w bazie.

### 1.5. Podsumowanie zatwierdzonych decyzji architektonicznych (Approved Decisions)

| # | Obszar decyzyjny | Zatwierdzony wybór architektoniczny v4 |
| :- | :--- | :--- |
| **D1** | Nagrywanie UI (Mode A vs Mode B) | **Oba tryby na jednym wspólnym protokole (`FullmagRecorderAgent`) i jednej prawej szynie `StageRecorderRail`:** Mode A (lokalne okno Chromium 60 FPS podpięte do slotu) + Mode B (zdalny strumień CDP Screencast / WebRTC wbudowany bezpośrednio w portal `valid.fullmag.mzelent.pl:8443`). |
| **D2** | Interakcja i przygotowanie sceny | **Model `Ctrl + Click` → `Stage` z `Stage 0 (Auto-Seed)`:** wstępne „kliknięcia na brudno” nie tworzą kroków testu; pierwszy `Ctrl + Click` (`Stage 1`) w fazie `capture` przed wykonaniem kliku zrzuca aktualny `ProblemIR` (`fixtures/auto_seed.py`) i układ workspace'u (`fixtures/auto_seed.workspace.json`) jako `Stage 0 (Auto-Seed)`. Drobne akcje między kolejnymi `Ctrl + Click` trafiają jako znormalizowane `setup_actions[]` z przełącznikiem `[Tło: Śledź \| Eksploracja (ignoruj)]` i przełącznikiem modyfikatora `[Ctrl+Klik \| Alt+Klik]` dla testów multi-selekcji. |
| **D3** | Model werdyktu wizualnego UI | **Trójstanowa oś `visual_hygiene: "clean" \| "warning" \| "failed"`** ortogonalna do `execution_status` oraz `functional_verdict`. Błędy twarde (`failed`: `NaN`, kontrast `< 3.8` na szkle / `< 4.5` na pełnym tle, ucięty tekst bez tooltipa, kolizja kontrolek, pusty/utracony WebGL, błąd konsoli/`5xx`) blokują PR/Release; miękkie ostrzeżenia (`warning`) świecą jako osobna bursztynowa plakietka bez fałszywego czerwonego alarmu. |
| **D4** | Walidacja pól 3D `OVF 2.0 ↔ Zarr` | **Worker-Side Spatial Reduction (`field3d.close`):** porównanie przestrzenne (wyrównanie afiniczne `xmin/ymin/zmin`, kwadratura $P_1$/wokseli po masce magnetycznej $M_s > 0$, separacja wnętrza od warstwy brzegowej $2h$, niezmienniczość cechowania/przesunięcia) wykonuje się lokalnie na workerze GPU; do Huba trafiają wyłącznie lekkie metryki JSON i przekroje diagnostyczne PNG/NPZ (`< 500 KiB`), a surowe pliki binarne na żądanie płyną strumieniowo (`pipeline()`, `< 4 MiB` RAM). |
| **D5** | Tłumaczenie `.mx3` i ochrona *anti-false-green* | **Natywny importer AST `packages/fullmag-py/src/fullmag/importers/mx3/`** jako główne źródło translacji; każda diagnostyka `severity: "unsupported"` wymusza fail-closed `fidelity_status = "blocked_by_fidelity"` (brak przejścia jako `passed`); twarda weryfikacja `FemGpuExecutionReceipt.v1` oraz proweniencji każdego etapu `1..N`. |
| **D6** | Zarządzanie katalogiem i Release Gate | **Rozdział katalogu bramek w Git (`pr_gate`, `release_gate`) od studiów `exploratory` w Hubie** z akcją 1-kliknięciem `Eksportuj jako PR do Git`, blokadą auto-kwalifikacji zaślepek oraz podpisanym `ReleaseQualificationReceipt.v1` weryfikowanym w `.github/workflows/release.yml`. |
| **D7** | Izolacja i higiena Dockera/worktree | **Stała, ograniczona pula slotów `valid-slot-1..K`** rejestrowana w `fullmag_storage.py`, zamykana przez `worktree_lifecycle.py close` (bez `--force`), z licznikiem referencji `docker network connect/disconnect` dla Multi-GPU oraz trwałą kolejką `provision_jobs` w SQLite z osobnym szybkim pasem `cleanup`. |
| **D8** | Bezpieczeństwo zespołowe i DR | **Czteropoziomowy RBAC (`viewer`, `member`, `scientific_reviewer`, `admin`)**, zasada dwóch par oczu (`reviewer !== author`) przy zmianie tolerancji, miękka archiwizacja zamiast `DELETE`, trwały `security_audit_log`, auto-reconcile kart `held_reconciling` oraz automatyczny snapshot i rollback pliku SQLite w `update-hub.ps1`. |

---

## 2. Pillar 1: Zero-Leak Automated Fullmag UI & Solver Lifecycle Provisioner

### 2.1. Trwała kolejka `provision_jobs` w SQLite i priorytetowy pas `cleanup`

Ulotne mapy w pamięci procesu Huba (`provisionJobs` oraz `attemptProvisionRecords` w `testlab/portal/api/src/server.ts:606-607`) oraz szeregowa pętla pojedynczego zadania w `testlab/adapters/fullmag-provisioner/server.mjs:1107-1112` zostają zastąpione tabelami SQLite (pełny DDL w Sekcji 6.1):

1. **Dwa szybkie pasy sterujące oraz pas budowania (`lane`):**
   - `lane = 'fast_rpc'` — najwyższy priorytet (`priority = 200`), współbieżność `4`, limit `15 s`. Ponieważ `fullmag-provisioner` działa za NAT/WSL wyłącznie jako klient wychodzący (bez otwartego serwera HTTP), pas `fast_rpc` obsługuje przez natychmiastowy long-polling (`POST /api/provisioner/claim?lanes=fast_rpc,cleanup,reconcile&wait_ms=15000`) krótkie wywołania bezstanowe Huba: `translate_mx3` (`python3 -m fullmag.importers.mx3.valid_bridge`) oraz `git_diff_files` (`git diff --name-only <base>..<head>` przy obcięciu GitHub Compare API `>= 300` plików).
   - `lane = 'cleanup' | 'reconcile'` — wysoki priorytet (`priority = 100`), współbieżność na hoście provisionera `cleanup_concurrency = 4`, krótki limit wykonania `60 s`. Zadanie `cleanup` po zakończonej próbie **nigdy nie czeka** za trwającym 15 minut kompilowaniem `docker_dev.py up` na innym slocie.
   - `lane = 'build_up'` — standardowy priorytet (`priority = 50` dla `release_gate`/`pr_gate`, `priority = 10` dla `exploratory`), współbieżność ograniczona liczbą slotów `K`, czas życia dzierżawy `lease_ttl_s = 120` odnawiany co `30 s` przez `POST /api/provisioner/jobs/:job_id/heartbeat` wraz ze strumieniowaniem postępu kompilacji do `attempt_logs` (`stream = 'build'`).
2. **Odporność na restart Huba i provisionera:** po restarcie Huba aktywne rekordy `provision_jobs` ze stanem `claimed` zachowują swoją dzierżawę; po przekroczeniu `lease_expires_at` przechodzą deterministycznie w zadanie `reconcile`, które sprząta osierocony slot przed zwolnieniem rezerwacji.

### 2.2. Ograniczona pula slotów `valid-slot-1..K` zgodna z `AGENTS.md`

Tworzenie nieograniczonych katalogów `<project-root>/worktrees/_valid-<shortSha>` (`server.mjs:744-753`) oraz wywołania `git worktree remove --force` (`server.mjs:271`) zostają całkowicie usunięte. Provisioner zarządza stałą pulą `K` reużywalnych slotów (`K = clamp(env.FULLMAG_PROVISIONER_MAX_SLOTS, 2, 6)`, domyślnie `max(2, gpu_count)`):

```
<project-root>/
├── fullmag/                       # główny checkout referencyjny (nigdy niemutowany przez provisioner!)
└── worktrees/
    ├── valid-slot-1/              # grupa Compose: fullmag-worktree-valid-slot-1
    └── valid-slot-2/              # grupa Compose: fullmag-worktree-valid-slot-2
```

#### Maszyna stanów slotu (`SlotState`)

```mermaid
stateDiagram-v2
    [*] --> EMPTY
    EMPTY --> PREPARING: allocate(sha) + fullmag_storage.py register
    PREPARING --> LEASED: docker_dev.py up + Readiness Gates
    WARM_IDLE --> LEASED: same SHA + clean git + (frontend_ready >= needs_ui) + session reset (< 3s)
    WARM_IDLE --> PROMOTING_FRONTEND: same SHA + needs_ui=1 & frontend_ready=0
    PROMOTING_FRONTEND --> LEASED: docker_dev.py up (with frontend:8080) + Gate 3 Ready
    WARM_IDLE --> EVICTING: different SHA needed / idle TTL (45m) / disk < 20 GiB
    LEASED --> RESETTING: attempt finished (cleanup lane)
    RESETTING --> WARM_IDLE: session purged + ephemeral dir removed
    RESETTING --> EVICTING: dirty tree / container unhealthy / disk pressure
    EVICTING --> EMPTY: worktree_lifecycle.py close --remove-worktree --allow-unmerged
```

1. **Preflight dyskowy przed każdym `PREPARING` (`AGENTS.md`):**
   - Provisioner sprawdza wolne miejsce na partycji `ext4` projektu oraz wolumenów Dockera (`df -Pk <project-root>`).
   - Jeżeli `free_bytes < 20 GiB` lub `used_pct >= 90%`, provisioner najpierw przeprowadza eksmisję wszystkich nieużywanych slotów w stanie `WARM_IDLE` (`EVICTING`) oraz uruchamia `python3 -B scripts/worktree_lifecycle.py trim-cache --repo-root <main-repo> --apply`. Jeżeli po zwolnieniu nadal `free_bytes < 20 GiB`, zadanie kończy się fail-closed z kodem `DISK_PRESSURE_ABORT` (`infra_error`) i czytelnym komunikatem dla operatora.
2. **Tworzenie i przełączanie slotu (`EMPTY -> PREPARING`):**
   - Utworzenie worktree bez dotykania głównego checkoutu: `git -C <main-repo> worktree add --detach <project-root>/worktrees/valid-slot-<k> <full_40_char_sha>`.
   - Obowiązkowa rejestracja w rejestrze storage (dokładna zamrożona sygnatura CLI `scripts/fullmag_storage.py:1713-1738`):
     `python3 -B scripts/fullmag_storage.py register --repo-root <project-root>/worktrees/valid-slot-<k> --task-id valid-slot-<k> --owner fullmagvalid --purpose "fullmagvalid-slot-<k>"`
   - Start grupy Compose (`testlab/adapters/fullmag-provisioner/server.mjs:800`):
     - Dla przebiegów `solver_headless`: `python3 -B scripts/docker_dev.py --repo-root <main-repo> up --source-root <project-root>/worktrees/valid-slot-<k> --headless` (uruchamia kontener `backend:8081`, zapisuje w `provision_slots` `frontend_ready = 0`).
     - Dla przebiegów `mode === "ui"` oraz sesji `ui_recorder_sessions`: `python3 -B scripts/docker_dev.py --repo-root <main-repo> up --source-root <project-root>/worktrees/valid-slot-<k>` (bez `--headless` — uruchamia `backend:8081` oraz `frontend:8080`, zapisuje `frontend_ready = 1`).
3. **Szybki reuse (`WARM_IDLE -> LEASED` w `< 3 s`) oraz dogrzewanie frontendu (`WARM_IDLE -> PROMOTING_FRONTEND -> LEASED`):**
   - Jeżeli w puli znajduje się slot `WARM_IDLE` zbudowany dokładnie na żądanym `full_40_char_sha`, `git status --porcelain` jest puste, a `http://backend:8081/v2/platform/openapi.json` potwierdza `x-fullmag-build-identity.git_commit === sha`:
     - gdy `needs_ui === false` **lub** `slot.frontend_ready === 1` (oraz `http://frontend:8080` odpowiada `200`), provisioner pomija `docker_dev.py up`, czyści poprzednią sesję przez API v2 (Sekcja 2.4) i natychmiast wydaje dzierżawę;
     - gdy `needs_ui === true`, a `slot.frontend_ready === 0` (slot był wcześniej użyty przez `solver_headless`), slot przechodzi przez `PROMOTING_FRONTEND`: wywołuje `python3 -B scripts/docker_dev.py --repo-root <main-repo> up --source-root <project-root>/worktrees/valid-slot-<k>` (bez `--headless`), podnosząc brakujący kontener `frontend:8080` na tym samym zbudowanym backendzie, ustawia `frontend_ready = 1` i przechodzi do `LEASED`.
4. **Pełne zamknięcie slotu (`EVICTING -> EMPTY` — zero wycieków):**
   - Wywołanie kanonicznej recepty projektu z zamrożonymi flagami `scripts/worktree_lifecycle.py:689-700` (flaga `--allow-unmerged` pozwala czysto usunąć czysty detached worktree testowanego commita PR bez uciekania się do zakazanego `git worktree remove --force`, `worktree_lifecycle.py:178-184`):
     `python3 -B scripts/worktree_lifecycle.py close --repo-root <project-root>/worktrees/valid-slot-<k> --task-id valid-slot-<k> --owner fullmagvalid --purpose "fullmagvalid-slot-<k>" --remove-worktree --allow-unmerged`
     (zatrzymuje i usuwa wszystkie kontenery grupy `fullmag-worktree-valid-slot-<k>` łącznie z `Exited`, usuwa sieć bridge tej grupy, prywatne wolumeny i tagi obrazów `fullmag/fullmag-worktree-valid-slot-<k>-*`, czyści katalogi efemeryczne `storage/*/<worktree_id>` oraz usuwa sam worktree). Jeżeli `close_worktree` zgłosi blokadę (np. dirty files lub aktywny proces), slot przechodzi w stan `QUARANTINED_BLOCKED`, zapisuje dokładną przyczynę w `provision_jobs` i powiadamia Huba.

### 2.3. Licznik referencji sieci Dockera na węzłach Multi-GPU (`Refcounted Network Attach`)

Aby wyeliminować wyścig `docker network disconnect` z `server.mjs:581-590` (gdzie pojedynczy kontener `runner-solver` lub `runner-ui` obsługuje równolegle dwie próby na różnych kartach GPU przeciwko tej samej sieci Compose — np. dwa warianty na `fullmag-master_default` lub na wspólnym slocie):

1. Provisioner utrzymuje trwałą tabelę dowiązań `network_attachments(runner_container_id, docker_network_name, active_attempt_ids_json)` synchronizowaną z `docker network inspect <docker_network_name>` przy starcie procesu.
2. **Podpięcie (`attachRunnerToSlotNetwork`):** dodaje `attempt_id` do zbioru `active_attempt_ids`; wywołuje `docker network connect <network> <runner_container>` wyłącznie przy przejściu liczności `0 -> 1` (ignorując idempotentnie stan już podpiętego interfejsu).
3. **Odpięcie (`detachRunnerFromSlotNetwork` w `cleanup` / `reconcile`):** usuwa dokładnie bieżący `attempt_id` ze zbioru; wywołuje `docker network disconnect <network> <runner_container>` **wyłącznie wtedy, gdy po usunięciu zbiór `active_attempt_ids` jest pusty (`1 -> 0`)**. Równoległa symulacja na drugim GPU zachowuje nienaruszone połączenie TCP.

### 2.4. Deterministyczne seedowanie sesji (`.py`, `.fms`, `empty_workspace`) i ochrona aktywnego worktree dewelopera

Zastępujemy martwą zmienną środowiskową `FULLMAG_EPHEMERAL_STORAGE_DIR` (`server.mjs:502-511`, `workers/ui/src/index.ts:726-728`) jawnym protokołem seedowania przez OpenAPI v2 wykonywanym przed otwarciem strony w Playwrightcie:

1. **Ochrona aktywnej sesji człowieka na worktree deweloperskim (`Active-Worktree Dirty Session Guard`):**
   - Gdy użytkownik uruchamia test UI przeciwko `target_ref_kind = "active_worktree"` (własny roboczy checkout dewelopera, nie izolowany `valid-slot-<k>`), provisioner najpierw odpytuje `GET /v2/sessions/current` (`crates/fullmag-api/src/router_v2/mod.rs:124-126, 1990-2025`).
   - Jeżeli zwraca `200` dla sesji nienależącej do FullMagValid (`!name.startsWith("fmv-")`) i wywołanie nie zawiera jawnego zatwierdzenia `allow_disposable_session_replace: true`, przebieg zatrzymuje się fail-closed przed jakąkolwiek mutacją z błędem `ACTIVE_USER_SESSION_PROTECTED` (`infra_error`). Na izolowanych slotach `valid-slot-1..K` wymiana sesji jest zawsze autoryzowana.
2. **Trzy kanoniczne tryby `ui_seed` (zweryfikowane względem `crates/fullmag-api/src/router_v2/`):**
   - **`kind: "empty_workspace"` (ekran startowy bez sesji):**
     - Odpytuje `GET /v2/sessions` (`router_v2/mod.rs:101-103`). Dla każdej aktywnej sesji wywołuje **`DELETE /v2/sessions/{session_id}`** (`router_v2/mod.rs:105-107` — uwaga: na `/v2/sessions/current` metoda `DELETE` nie istnieje!) i potwierdza `404` na `GET /v2/sessions/current`, dzięki czemu Control Room montuje czysty ekran startowy `[data-state="no-session"]`.
   - **`kind: "python_script"` (`script_path: "fixtures/seed.py"` lub `"fixtures/auto_seed.py"`):**
     - *Uwaga:* trasa `POST /v2/persistence/projects/from-script` tworzy wyłącznie bezsesyjny dokument i nie montuje `/v2/sessions/current`. Kanoniczna sekwencja montująca żywą sesję runtime:
       1. Wywołuje **`POST /v2/sessions`** (`handlers/sessions/create.rs:29-45`) z `{ name: "fmv-<attempt_id>", backend: "<lane_backend>", device: "<lane_device>", precision: "<lane_precision>", replace_current: true }` (oraz `gpu_selection` dla przypiętego `allocated_gpu_uuid` na torach GPU).
       2. Pobiera trzyczęściowy zakres z **`GET /v2/sessions/current/status`** (`pole response.session: { session_id, session_epoch, request_scope_epoch }`, `router_v2/mod.rs:128-130`, `scripts/docker_dev_run_script.py:155-171`) oraz tożsamość powiązania skryptu (`script_binding_id`, `binding_revision`) z `GET /v2/sessions/current` (`pole response.script`).
       3. Aplikuje treść `source` skryptu Python DSL przez **`POST /v2/sessions/current/model/script/apply`** (`handlers/model/script_authoring.rs:1154-1216`) z nagłówkiem `x-fullmag-session-scope: session=<id>&epoch=<epoch>&request_scope_epoch=<rse>` (oraz `x-fullmag-authoring-pin`, jeżeli skonfigurowano na kontenerze) i ciałem `{ source, consent: { executed_by_user: true, script_sha256: sha256Hex(source), script_binding_id, binding_revision } }`, czekając na `GET /v2/sessions/current/model/readiness`.
       4. Jeżeli pakiet zawiera `workspace_state_path` (`fixtures/auto_seed.workspace.json`), aplikuje z tym samym nagłówkiem `x-fullmag-session-scope`: `PUT /v2/sessions/current/workspace/layout`, `PUT /v2/sessions/current/workspace/ribbon`, `PUT /v2/sessions/current/workspace/selection` oraz `PATCH /v2/sessions/current/visualization/state`.
   - **`kind: "fms_archive"` (`archive_path: "fixtures/seed.fms"` lub `"fixtures/auto_seed.fms"`, `restore_mode?: "replace_project" | "resume"`):**
     - *Uwaga:* trasa `POST /v2/persistence/projects/open` jest bezsesyjna. Aby zamontować archiwum `.fms` (wraz z ewentualnie zapisaną siatką FEM i wynikami solvera z `Stage 0`!) w żywej sesji `/v2/sessions/current`:
       1. Gwarantuje aktywny slot sesji przez `POST /v2/sessions` (`{ name: "fmv-<attempt_id>", backend: "<lane_backend>", device: "<lane_device>", precision: "<lane_precision>", replace_current: true }`) i pobiera nagłówek zakresu z `GET /v2/sessions/current/status`.
       2. Przesyła archiwum do **`POST /v2/sessions/current/persistence/imports`** (`handlers/persistence/session.rs:60-84`, `session_persistence.rs:1133-1148`) z `{ fms_base64: base64(fmsBytes), restore_mode: seed.restore_mode ?? "replace_project" }` (`"resume"` przy odtwarzaniu gotowej siatki/wyników z `Stage 0`), po czym aplikuje opcjonalny `workspace_state_path`.
3. **Dynamiczne śledzenie zakresu sesji (`SessionScopeTracker` na bazie `GET /v2/sessions/current/status`):**
   - `GET /v2/sessions/current` nie zwraca `session_epoch` ani `request_scope_epoch` (`router_v2/mod.rs:2016-2024`) — autorytatywnym źródłem trójki `{ session_id, session_epoch, request_scope_epoch }` jest zawsze **`GET /v2/sessions/current/status`** (`response.session`).
   - Gdy badany scenariusz UI sam wykonuje w trakcie testu operacje `New Project`, `Open Project` lub `Close Project` (zmieniające aktywny `session_id` i `session_epoch` lub przechodzące w `404 no-session`), `FullmagV2UiTargetObserverAdapter` oraz `waitForApiV2Barrier` automatycznie odświeżają bieżący `SessionScopePin` z `GET /v2/sessions/current/status` i dopisują nową epokę do listy `observed_session_lineage[]` (dzięki czemu korelacja `target_execution_id = "${active_session_id}:${run_id}"` w Sekcji 2.6 działa bezbłędnie również po otwarciu nowego projektu w teście).

### 2.5. Pięciobramkowy protokół gotowości (`5-Gate Readiness`) i dwutrybowy WebGL2 na Playwright `1.65.2`

Wszystkie pakiety wykonawcze UI (`testlab/deploy/Dockerfile.runner-ui`, `testlab/workers/ui/package.json`, `testlab/workers/playwright/package.json`) zostają zrównane dokładnie do wersji **`playwright@1.65.2`** oraz obrazu **`mcr.microsoft.com/playwright:v1.65.2-noble`** (zgodnie z `apps/control-room/package.json:132` i `scripts/docker_dev_browser_qa.py:44`). W `testlab/deploy/compose.yaml` oraz `testlab/deploy/remote-runner/compose.yaml` usługa `runner-ui` otrzymuje obowiązkowo `init: true` (eliminacja procesów zombie Chromium) oraz `shm_size: "2gb"` (brak crashy `/dev/shm` przy dużych buforach WebGL2).

#### Dwa jawne profile renderowania WebGL2 (`webgl_profile`)

| Profil | Środowisko docelowe | Flagi startowe Chromium (`launchOptions.args`) | Wymagany `gl.RENDERER` (fail-closed) |
| :--- | :--- | :--- | :--- |
| **`swiftshader`** *(domyślny dla CI i CPU)* | Dowolny kontener Linux bez GPU | `--use-gl=angle`, `--use-angle=swiftshader-webgl`, `--enable-unsafe-swiftshader`, `--ignore-gpu-blocklist`, `--enable-webgl2-compute-context` | Zawiera `SwiftShader` (brak degradacji do braku kontekstu) |
| **`nvidia_egl`** *(kwalifikacja sprzętowa GPU UI)* | Węzeł `runner-ui` z przydzielonym UUID NVIDIA GPU (`NVIDIA_DRIVER_CAPABILITIES=compute,utility,graphics`) | `--use-gl=angle`, `--use-angle=gl-egl`, `--ignore-gpu-blocklist`, `--enable-gpu-rasterization`, `--enable-zero-copy` | Zawiera `NVIDIA` oraz model zgodny z `allocated_gpu_model` (**zakaz cichego fallbacku do SwiftShadera!**) |

#### Sekwencja 5 Bramek Gotowości przed Klatką 1 testu (`awaitFiveGateReadiness`)

1. **Gate 1 (`API & Build Identity`):** `GET /v2/platform/health` zwraca `200`, a `GET /v2/platform/openapi.json` zawiera `info["x-fullmag-build-identity"].git_commit === requested_commit_sha` (w przeciwnym razie natychmiastowy `BINARY_COMMIT_MISMATCH`).
2. **Gate 2 (`Session Seed & Scope Lock`):** wykonanie `ui_seed` z Sekcji 2.4 i zapisanie początkowego `SessionScopePin` (lub potwierdzenie `[data-state="no-session"]` dla `empty_workspace`).
3. **Gate 3 (`Frontend Bundle & Hydration`):** otwarcie `CONTROL_ROOM_URL` w Playwrightcie z `window.__FULLMAG_CONFIG__ = { controlRoomApiBase, enableTestHooks: true }` oraz pojawienie się `[data-project-document-state]` w `< 30 s` bez błędów ładowania chunków JS/CSS.
4. **Gate 4 (`Realtime WS & Model Readiness`):** dla aktywnej sesji potwierdzenie zestawienia WebSocketu `/v2/sessions/current/events/ws` oraz `GET /v2/sessions/current/model/readiness` (`status !== "loading"`), brak wiszących początkowych żądań topologii `/v2/sessions/current/data/domain/topology`.
5. **Gate 5 (`WebGL2 Context & Non-Zero Buffer Attestation`):** dla widoków z aktywnym viewportem 3D potwierdzenie, że element `<canvas>` wewnątrz `[data-testid="viewport-3d"]` istnieje, posiada kontekst `webgl2` z `isContextLost() === false`, `drawingBufferWidth > 0 && drawingBufferHeight > 0`, a ciąg `UNMASKED_RENDERER_WEBGL` odpowiada żądanemu `webgl_profile`.

### 2.6. `FullmagV2UiTargetObserverAdapter` — natywna korelacja UI ↔ Solver przez OpenAPI v2

Zamiast modyfikować produkcyjny `crates/fullmag-api` sztucznymi trasami `/api/testlab/*`, `PlaywrightUiExecutor` wybiera adapter obserwatora na podstawie `target_key`:
- `neutral-ui-app` → zachowuje dotychczasowy `NeutralMockUiTargetObserverAdapter` (kompatybilność wsteczna dla testów własnych Huba).
- `fullmag-control-room*` → używa nowego **`FullmagV2UiTargetObserverAdapter`**, który rozmawia wyłącznie z oficjalnym kontraktem OpenAPI v2 Fullmaga:

1. **Snapshot bazowy przed startem testu (`beforeScenario`):**
   - Zapisuje `initial_session_id` z `GET /v2/sessions/current` (jeżeli istnieje) oraz zbiór wcześniej zakończonych `run_id` / `command_id` z `GET /v2/sessions/current/simulation/runs/current` i `/v2/sessions/current/simulation/stages/execution`.
2. **Śledzenie w trakcie testu (`onNetworkResponse` + `waitForObservedSolver` w `@testlab/playwright`):**
   - Nasłuchuje odpowiedzi `POST /v2/sessions/current/simulation/commands` (`{ accepted: true, command_id }`) oraz zmian na `GET /v2/sessions/current/simulation/runs/current`.
   - Helper `await lab.waitForSolverRun(page, { timeoutMs })` (zastępujący zepsute `waitForObservedSolver` na `/api/testlab/executions/latest` z `testlab/workers/playwright/src/index.ts:167-204`) czeka na przejście `command_id` oraz `run_id` w stan terminalny `"completed"` na `/v2/sessions/current/simulation/commands/{command_id}` i `/v2/sessions/current/simulation/runs/{run_id}`.
3. **Synteza dowodów po zakończeniu testu (`resolveSolverExecutionLink` dla `ui_scope: "interface_and_solver"`):**
   - Odczytuje z API v2:
     - `/v2/sessions/current/simulation/runs/{run_id}` (identyfikator przebiegu, status, czasy etapów, `execution_provenance` / `resolved_execution` / `fem_gpu_execution_receipt`),
     - `/v2/sessions/current/diagnostics/performance` oraz `/v2/sessions/current/diagnostics/gpu` i `/v2/sessions/current/diagnostics/cpu` (metryki `duration_ms`, `ram_peak_bytes`, `vram_peak_bytes`, `resolved_gpu_uuid`),
     - `/v2/platform/openapi.json` (`x-fullmag-build-identity`).
   - Zwraca kanoniczny identyfikator **`target_execution_id = "${session_id}:${run_id}"`** (bez prefiksu `exec_`, przechodzący walidację `evidence_tier = "runtime_solver"` w `store.ts:6071-6195`!), pełny `resolved_solver_spec` dla wybranego toru (`fdm_cpu | fdm_gpu | fem_cpu | fem_gpu`), `confirmed_gpu_uuid` oraz niepusty `telemetry_summary`. Problem ciągłego `verdict: "incomplete"` dla testów `interface_and_solver` zostaje trwale wyeliminowany.

---

## 3. Pillar 2: Zunifikowany Rejestrator Etapów UI (`Ctrl + Click` Stage Recorder) — Mode A + Mode B

### 3.1. Architektura wspólnego rdzenia: `FullmagRecorderAgent` + `StageRecorderRail`

Aby inżynier QA i fizyk mogli nagrywać testy UI zarówno z pełną płynnością 60 FPS na lokalnej stacji roboczej (**Mode A**), jak i jednym kliknięciem z dowolnej przeglądarki wewnątrz portalu `https://valid.fullmag.mzelent.pl:8443` bez instalowania czegokolwiek lokalnie (**Mode B**), oba tryby współdzielą **dokładnie ten sam wstrzykiwany skrypt `FullmagRecorderAgent`**, **ten sam dwukierunkowy protokół JSON-RPC 2.0 po WebSocket (`RecorderWireProtocol.v1`)** oraz **ten sam komponent React `<StageRecorderRail>`**:

```mermaid
flowchart LR
    subgraph TargetSlot["Izolowany slot: fullmag-worktree-valid-slot-k"]
        CR["Control Room Frontend (:8080)\n+ FullmagRecorderAgent (injected)\n+ window.__FULLMAG_TEST_HOOKS__"]
        API["fullmag-api + Native Solver (:8081)\nOpenAPI v2 + /events/ws"]
        CR <--> API
    end

    subgraph ModeA["Mode A — Lokalna stacja (60 FPS Native WebGL)"]
        LocalProxy["Same-Origin Loopback Multiplexer (127.0.0.1:<port>)\n/__fmv_recorder__ (powłoka + szyna)\n/, /_next/*, /v2/*, WS -> proxy do Control Room"]
        LocalPW["Lokalny Headed Chromium (1760×900)\n<iframe src='/workspace' 1440×900> + <StageRecorderRail 320px>"]
        LocalProxy <--> LocalPW
    end

    subgraph ModeB["Mode B — Wbudowany w Portal valid.fullmag.mzelent.pl:8443"]
        RunnerUI["runner-ui za NAT/WSL (1440×900)\nOutbound claim + Outbound WSS tunnel\nCDP Page.startScreencast + Input.dispatch*"]
        HubRelay["Hub WSS Relay Bridge\nParuje tunel worker:ui (fmv_...) z sesją autora (__Host-)"]
        HubUI["Przeglądarka użytkownika w Portalu\n<RemoteRecorderCanvas> + <StageRecorderRail>"]
        RunnerUI <-->|"Outbound WSS /api/workers/ui-recorder/sessions/:id/tunnel"| HubRelay
        HubRelay <-->|"WSS /api/ui-recorder/sessions/:id/client"| HubUI
    end

    CR <-->|"HTTP + WS proxy"| LocalProxy
    CR <-->|"Playwright exposeBinding / CDP"| RunnerUI
    LocalPW -->|"HTTPS Bearer fmv_... (lub --offline-dir)\nPATCH draft ui_stages[]"| HubStore["FullMagValid Hub\nui_stages[] YAML + compileUiStagesToPlaywrightSpec()"]
    HubUI -->|"Same-origin session\nPATCH draft ui_stages[]"| HubStore
```

#### Kluczowy niezmiennik geometryczny i topologia sieciowa obu trybów (CSP `frame-ancestors 'self'` oraz NAT-safe WSS Relay)
Wstrzykiwanie pływającego paska bezpośrednio na wierzch `1440×900` okna Control Room zasłaniałoby prawy Inspector Fullmaga i fałszowało pomiary responsywności! Dlatego:
- **Topologia Mode B (worker `runner-ui` za NAT/WSL bez otwartych portów przychodzących):**
  1. Autor klika `Nagrywaj tutaj (Mode B)` → `POST /api/ui-recorder/sessions` tworzy wiersz `ui_recorder_sessions(status='provisioning')`, zleca przygotowanie slotu w `provision_jobs` oraz zakłada blokadę w `resource_reservations` na `resource_kind = 'browser_session'` (oraz wyłączność fizycznego `gpu_uuid`, gdy `webgl_profile === 'nvidia_egl'`), z dzierżawą odnawianą co `30 s` i automatycznym wygaszeniem po `15 min` bezczynności.
  2. `runner-ui` pobiera zlecenie wychodzącym pollingiem `POST /api/workers/ui-recorder/claim` (`Authorization: Bearer fmv_...`, zakres `worker:ui`), otwiera czyste okno Control Room (`1440×900`) i zestawia **wychodzący** tunel WebSocket `WSS /api/workers/ui-recorder/sessions/:id/tunnel` (`Bearer fmv_...`) do Huba.
  3. Przeglądarka autora łączy się z `WSS /api/ui-recorder/sessions/:id/client` (ciasteczko `__Host-fmv_session`, weryfikacja `owner_user_id`), a Hub paruje oba gniazda w pamięci z kontrolą przepływu (`1` klatka JPEG w locie z potwierdzeniem ACK), renderując `<StageRecorderRail>` (`320 px`) w Reactcie **obok** `<RemoteRecorderCanvas>`.
- **Topologia Mode A (`testlab ui record` — zgodność z `Content-Security-Policy: frame-ancestors 'self'` w `apps/control-room/next.config.ts:339-355`):**
  1. Ponieważ produkcyjny Control Room blokuje osadzanie w obcych originach (`frame-ancestors 'self'`), polecenie `testlab ui record` uruchamia lokalny multiplekser HTTP/WS na `http://127.0.0.1:<ephemeral_port>`, który z **jednego i tego samego originu** serwuje pod `/__fmv_recorder__` powłokę rejestratora (`1760×900`: `<iframe id="fmv-target-frame" src="/workspace" width="1440" height="900">` + `<StageRecorderRail>` `320 px`), a wszystkie pozostałe ścieżki (`/`, `/_next/*`, `/v2/*`, WebSocket `/v2/sessions/current/events/ws`) przekierowuje do wybranego celu Control Room. Zarówno strona nadrzędna, jak i `<iframe>` mają identyczny origin `'self'`, bez osłabiania polityki CSP Control Room!
  2. Mode A obsługuje dwa cele: (a) lokalny stack dewelopera / przekierowany po SSH port slotu (`--target-url http://127.0.0.1:3104`, w tym tryb czysto dyskowy `--offline-dir <katalog_scenariusza>` oraz sesję zsynchronizowaną z Hubem przy `node_id = 'local_workstation'`), albo (b) zdalny `valid-slot-<k>` tunelowany przez Huba.

#### Przekazywanie modyfikatorów w Mode B (`CDP Input Forwarding`)
`<RemoteRecorderCanvas>` przechwytuje zdarzenia `pointerdown`, `pointermove`, `pointerup`, `wheel`, `keydown`, `keyup` oraz `paste` i przesyła je po binarnym/JSON kanale WSS do `runner-ui`, który wywołuje `cdpSession.send("Input.dispatchMouseEvent", ...)` oraz `Input.dispatchKeyEvent` z dokładną maską bitową `modifiers`:
`Alt = 1`, `Ctrl = 2`, `Meta/Cmd = 4`, `Shift = 8`.
Dzięki temu naciśnięcie **`Ctrl + Click`** przez inżyniera we własnej przeglądarce na `https://valid.fullmag.mzelent.pl:8443` dociera do `FullmagRecorderAgent` wewnątrz zdalnego Chromium z `event.ctrlKey === true` identycznie jak w Mode A! Aby zapobiec otwieraniu menu kontekstowego lub nowej karty w zewnętrznej przeglądarce użytkownika na elemencie `<canvas>`, `<RemoteRecorderCanvas>` wywołuje `event.preventDefault()` oraz `event.stopPropagation()` na wszystkich zdarzeniach wskazujących z `ctrlKey || metaKey || altKey` w obrębie strumienia.

### 3.2. Dokładny protokół interakcji `Ctrl + Click` → `Stage` oraz `Stage 0 (Auto-Seed)`

#### A. Cykl życia sesji nagrywania krok po kroku

1. **Faza 0 — Swobodne przygotowanie „na brudno” (przed pierwszym `Ctrl + Click`):**
   - Użytkownik uruchamia nagrywanie (na wybranym commicie/worktree i z opcjonalnym początkowym projektem lub pustym workspace'em).
   - Szyna `StageRecorderRail` wyświetla u góry pulsujący status:
     `Przygotowanie sceny (na brudno) — skonfiguruj Control Room, a następnie użyj Ctrl + Klik na pierwszej akcji testowej, aby zapisać Stan 0 i utworzyć Etap 1.`
   - Użytkownik może dowolnie tworzyć geometrię, wklejać kod w edytorze skryptu, otwierać panele, obracać kamerę 3D i zmieniać motyw. Żadne z tych kliknięć nie zaśmieca docelowego testu.

2. **Moment pierwszego `Ctrl + Click` — Atomowy zrzut `Stage 0 (Auto-Seed)` PRZED wykonaniem kliknięcia `Stage 1`:**
   - `FullmagRecorderAgent` rejestruje nasłuchiwacz w fazie **`capture`** na `window` (`window.addEventListener("pointerdown", onPointerDownCapture, true)` oraz `"click"` capture).
   - Gdy użytkownik wykonuje **pierwszy** gest pieczętujący etap (`Ctrl + LeftClick`, albo `Cmd + LeftClick` na macOS, albo alternatywny `Alt + LeftClick` — patrz pkt C poniżej):
     1. Agent **wstrzymuje propagację** bieżącego kliknięcia (`event.preventDefault(); event.stopImmediatePropagation()`), zapamiętuje element docelowy `targetEl`, współrzędne względne `(clientX, clientY)` i zsyntetyzowany lokator semantyczny dla `Stage 1`.
     2. Przed wywołaniem akcji na `targetEl` agent wywołuje asynchroniczną barierę mostka `await recorderBridge.captureStage0AutoSeed()`:
        - Odpytuje `GET /v2/sessions/current` oraz sprawdza obecność zbudowanej siatki (`GET /v2/sessions/current/meshing/builds/latest-successful`) i wyników solvera (`GET /v2/sessions/current/simulation/runs/current`, `/simulation/stages/results`):
        - **Przypadek 1A — Aktywna sesja autorska (bez zbudowanej siatki i bez ukończonych wyników solvera):**
          - Wywołuje `GET /v2/sessions/current/model/script` (kanoniczny skrypt Python DSL wyeksportowany z `ProblemIR`) i zapisuje go jako `fixtures/auto_seed.py` (`ui_seed.kind = "python_script"`).
          - Odczytuje `GET /v2/sessions/current/workspace/layout`, `GET /v2/sessions/current/workspace/ribbon`, `GET /v2/sessions/current/workspace/selection`, `GET /v2/sessions/current/visualization/state`, pozycję kamery z `window.__FULLMAG_TEST_HOOKS__.getViewport3DCamera()` oraz `localStorage` (`theme`, `density`) i zapisuje je jako `fixtures/auto_seed.workspace.json`.
        - **Przypadek 1B — Aktywna sesja z już policzoną „na brudno” siatką FEM lub ukończonym przebiegiem solvera (np. autor policzył symulację w Fazie 0, aby od `Stage 1` testować zakładkę Analyze lub przekroje pól 3D!):**
          - Sam skrypt `auto_seed.py` nie zawierałby siatki ani wyników. Dlatego mostek automatycznie wywołuje **`POST /v2/sessions/current/persistence/exports`** (`crates/fullmag-api/src/router_v2/handlers/persistence/session.rs:20-41`), zapisuje pełne archiwum sesji `fixtures/auto_seed.fms` (przesyłane strumieniowo do Huba przez `artifacts-stream` / zapis pakietu, limit `64 MiB`) i ustawia `ui_seed = { kind: "fms_archive", archive_path: "fixtures/auto_seed.fms", restore_mode: "resume", workspace_state_path: "fixtures/auto_seed.workspace.json" }`! Podczas replayu `POST /v2/sessions/current/persistence/imports` z `restore_mode: "resume"` odtwarza kompletną siatkę i wyniki przed `Stage 1`.
        - **Przypadek 2 — Brak sesji (`[data-state="no-session"]`, ekran startowy):**
          - Zapisuje `ui_seed = { kind: "empty_workspace", workspace_state_path: "fixtures/auto_seed.workspace.json" }`. Pierwszy `Ctrl + Click` (np. na `New Project`) staje się `Stage 1` startującym z ekranu startowego.
        - **Przypadek 3 — Otwarty niezatwierdzony formularz `staged` w Inspectorze (`[data-inspector-dirty="true"]`) w chwili pierwszego `Ctrl + Click`:**
          - `Stage 0 (Auto-Seed)` zrzuca ostatni zatwierdzony w backendzie stan sesji (`auto_seed.py` lub `auto_seed.fms`) oraz zaznaczenie obiektu w `auto_seed.workspace.json`, natomiast zbuforowane w otwartym formularzu Inspectora edycje pól przenosi do `Stage 1.setup_actions[]`.
     3. **Zaufane odtworzenie wstrzymanego kliknięcia `Stage 1` (obsługa Radix UI `onPointerDown` oraz raycastingu `<canvas>` WebGL):**
        - Ponieważ `preventDefault()` + `stopImmediatePropagation()` na `pointerdown` w fazie `capture` pochłania fizyczną parę `pointerdown`/`pointerup`, a niezaufane wywołanie JS `targetEl.click()` nie otwiera kontrolek **Radix UI** (wymagających `pointerdown` z `button === 0 && !ctrlKey`) ani nie wyzwala raycastingu Three.js na `<canvas>`, po zakończeniu `captureStage0AutoSeed()` host rejestratora ustawia jednorazowy znacznik przepuszczenia `window.__FMV_PASSTHROUGH_NEXT_TRUSTED_POINTER__ = true` i emituje **zaufany klik silnika przeglądarki** w punkcie `(clientX, clientY)` z wyzerowanymi modyfikatorami **`modifiers: 0`** (`page.mouse.click(x, y)` w Mode A / `CDP Input.dispatchMouseEvent` `mousePressed` + `mouseReleased` w Mode B, o ile nie włączono trybu przekazania modyfikatora). Wyzwala to pełny, natywny łańcuch `pointerdown → mousedown → pointerup → mouseup → click`, po czym agent obserwuje żądania API v2 / WebSocket, dołącza bariery i zamyka **`Stage 1`**!

3. **Kolejne etapy (`Stage 2 .. Stage N`) i bufor akcji przygotowawczych (`setup_actions[]`):**
   - Między `Stage N-1` a `Stage N` zwykłe interakcje bez `Ctrl` (wpisanie liczby w `NumericDraftInput` + `Enter`, wybór pozycji z listy Radix `<Select>`, edycja kodu w CodeMirror 6, obrót kamery 3D) trafiają w czasie rzeczywistym do widocznego w szynie bufora *„Akcje przygotowawcze do kolejnego etapu (k)”*.
   - Kolejny **`Ctrl + Click`** na elemencie docelowym (albo kliknięcie przycisku **`[+ Zamknij etap teraz]`** w szynie, gdy etap kończy się akcją klawiaturową jak `Ctrl+Enter` lub samym obrotem kamery) dołącza znormalizowane `setup_actions[]`, rejestruje `seal_action`, wyznacza automatyczne `barriers[]`, opcjonalnie uruchamia szybki `GuardianSuite` (`mode: "quick"`) i zapisuje **`Stage N`**.

#### B. Przełącznik `[Tło: Śledź (domyślnie) | Eksploracja (ignoruj)]` — reguła spójności modelu
W szynie `StageRecorderRail` znajduje się dwustanowy przełącznik:
- **`Tło: Śledź` *(domyślnie po `Stage 1`)*:** wszystkie akcje przygotowawcze między kolejnymi `Ctrl + Click` są koalescencyjnie nagrywane do `setup_actions[]` nadchodzącego etapu.
- **`Tło: Eksploracja (ignoruj)`:** pozwala autorowi po nagraniu `Stage k` swobodnie zajrzeć do innej zakładki lub obrócić kamerę bez dopisywania tych ruchów do testu.
  - **Zabezpieczenie przed rozjazdem stanu (`Model Drift Guard` i deterministyczne cofanie bez `/undo`):** w chwili przełączenia przełącznika na `Tło: Eksploracja (ignoruj)` mostek zapisuje w pamięci migawkę wejściową: `savedScene = await GET /v2/sessions/current/model/scene` oraz `savedScript = await GET /v2/sessions/current/model/script` (a jeżeli sesja posiada żywy stan magnetyzacji, tworzy tymczasowy checkpoint `POST /v2/sessions/current/persistence/checkpoints`, `handlers/persistence/session.rs:127-149`). Jeżeli podczas eksploracji autor przypadkowo zmutuje `ProblemIR` (`scene_revision` wzrośnie) lub uruchomi komendę solvera, szyna wyświetla ostrzeżenie z dwiema opcjami:
    - **`[Dołącz tę zmianę do akcji tła]`** (przenosi mutację do `setup_actions[]`), albo
    - **`[Cofnij zmianę w sesji]`** (zatrzymuje ewentualny aktywny bieg przez `POST /v2/sessions/current/simulation/commands` `{ kind: "stop", ... }`, przywraca sparowany stan sceny i skryptu przez **`POST /v2/sessions/current/model/script/restore`** / **`PUT /v2/sessions/current/model/scene`**, `router_v2/mod.rs:156-159, 624-630`, oraz odtwarza tymczasowy checkpoint przez `POST /v2/sessions/current/persistence/checkpoints/{id}/restore`).

#### C. Rozwiązanie kolizji `Ctrl + Click` z multi-selekcją w Control Room i linkami `<a>`
Ponieważ Control Room używa `Ctrl + Click` do zaznaczania wielu węzłów w drzewie sceny (`ExplorerTreeView.tsx`) oraz wielu obiektów w Viewporcie 3D:
1. W nagłówku `StageRecorderRail` znajduje się przełącznik skrótu pieczętowania etapu (skrót klawiszowy `Ctrl+Shift+M`):
   - **`Pieczęć etapu: [Ctrl / Cmd + Klik]`** *(domyślny)* — przechwytuje `Ctrl+Click`, blokuje natywne otwieranie linków `<a>` w nowej karcie przeglądarki i przekazuje do Reacta czysty pojedynczy klik bez `ctrlKey`.
   - **`Pieczęć etapu: [Alt + Klik]`** — zwalnia `Ctrl + Click` całkowicie dla natywnej multi-selekcji w drzewie Explorer / Viewporcie 3D (nagrywanej wtedy jako zwykła akcja `click` z `modifiers: ["ControlOrMeta"]` w `setup_actions[]`), a rolę pieczęci etapu przejmuje `Alt + Click`!

### 3.3. Obsługa trudnych kontrolek Control Room i drabina priorytetów lokatorów

#### Drabina syntezy lokatorów semantycznych (`SemanticTargetLocator`, od najwyższego priorytetu)

| Ranga | Typ lokatora (`locator.strategy`) | Źródło w DOM Control Room | Emitowany kod Playwrighta |
| :-: | :--- | :--- | :--- |
| **1** | `action_id` / `command_id` | `[data-action-id="..."]` (`RibbonGroupsRow.tsx:127`), `[data-command-id="..."]` | `page.locator('[data-action-id="simulation.run"]')` |
| **2** | `scene_node` | `[data-node-id="..."]` (`ExplorerTreeView.tsx:680`) z zapisem stabilnej ścieżki nazwy węzła, gdy `object_id` jest generowany dynamicznie | `lab.sceneNode(page, { nodeId, label: "Box 1" })` |
| **3** | `scoped_testid` | `[data-testid="..."]` lub `[data-slot="..."]` zawężony do landmarku (`#fm-inspector`, `[data-testid="viewport-3d"]`, `[role="dialog"]`) | `page.getByTestId('inspector-panel').getByTestId('apply-btn')` |
| **4** | `aria_role` | Semantyczna rola WAI-ARIA + dostępna nazwa (z automatycznym odcięciem skrótu klawiszowego na `menuitem` Radixa, np. `"New Project"` zamiast `"New ProjectCtrl+Shift+N"` wg `smoke-project-lifecycle-runtime.mjs:50-52`) | `page.getByRole('menuitem', { name: /^New Project/ })` |
| **5** | `form_label` | Powiązanie `<label for="...">` / `aria-labelledby` wewnątrz sekcji Inspectora | `inspector.getByLabel('Saturation magnetization Ms')` |
| **6** | `css_fallback` *(oznaczany ostrzeżeniem)* | Ścieżka strukturalna (tylko gdy rangi 1–5 nie są unikalne; szyna podświetla wiersz na żółto z prośbą o dodanie `data-testid` lub wybór roli) | `page.locator('...')` |

#### Specjalizowane reguły dla 4 klas złożonych kontrolek

1. **Dwufazowe pola liczbowe Inspectora (`NumericDraftInput.tsx:98-137` + `InspectorFooter.tsx:60`):**
   - Wpisanie tekstu bez `Enter` i bez `blur` nie wysyła transakcji w Control Room. Kompilator emituje zawsze atomową sekwencję:
     `await input.click(); await input.fill("800e3"); await input.press("Enter");`
   - Jeżeli sekcja Inspectora działa w trybie `data-edit-mode="staged"`, a etap kończy się zatwierdzeniem `Apply` lub `Ctrl+Enter`, helper `await lab.commitInspectorStagedEdit(page)` przed kliknięciem `Apply` zapisuje referencję `ElementHandle` na korzeniu `.fm-inspector` i po otrzymaniu ACK nowej `scene_revision` asertuje `await expect(sameDomRoot).toBe(true)` (egzekwując niezmiennik stabilności korzenia DOM z `.agents/instructions/frontend.md §10`!).
2. **Edytor skryptu CodeMirror 6 (`ScriptEditorModule.tsx:1-36` — NIE Monaco!):**
   - `window.__FULLMAG_TEST_HOOKS__.getCodeMirrorView(slotId)` udostępnia referencję do aktywnego `EditorView`.
   - Podczas nagrywania zmiany w dokumencie CodeMirror między fokusem a utratą fokusu / skrótem `Apply Script` są koalescencjonowane do `{ kind: "codemirror_set_doc", slot: "script-editor", text: "..." }` (lub `{ kind: "codemirror_replace_range", from, to, insert }`).
   - Podczas odtwarzania helper `await lab.setCodeMirrorContent(page, text)` aplikuje transakcję `view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } })` (lub symuluje fokus `.cm-content` + `SelectAll` + wklejenie schowka, gdy test ma zweryfikować ścieżkę zdarzeń klawiatury), unikając kruchych kliknięć w linie wirtualizowanego DOM CodeMirror.
3. **Picking i nawigacja 3D WebGL (`Viewport3DModule.tsx`):**
   - Kliknięcie w `<canvas>` wewnątrz `[data-testid="viewport-3d"]` zapisuje:
     - znormalizowane współrzędne `uv: [u, v]` ($u, v \in [0, 1]$ względem `getBoundingClientRect()`),
     - pełną pozę kamery `camera_pose: { position: [x,y,z], target: [x,y,z], up: [x,y,z], zoom, projection }` odczytaną z `__FULLMAG_READ_VIEWPORT_3D_CAMERA_CONTROLS__()`,
     - oczekiwany efekt semantyczny z API v2: `expected_selection` z `GET /v2/sessions/current/workspace/selection` (np. `selected_object_names: ["Waveguide"]`).
   - Podczas odtwarzania helper `await lab.pickViewport3D(page, { uv, cameraPose, expectedSelection })` najpierw ustawia deterministycznie kamerę i czeka 2 klatki `requestAnimationFrame`, następnie klika punkt `(rect.left + u * rect.width, rect.top + v * rect.height)` i czeka na zbieżność zasobu `/v2/sessions/current/workspace/selection`! Dzięki temu picking 3D jest w 100% niezależny od rozdzielczości ekranu i drobnych różnic rasteryzacji SwiftShader vs NVIDIA EGL.
4. **Menu portalowe Radix, okna dialogowe plików (`filechooser`) i pobierania (`download`):**
   - Otwarcie `Open Project` (`.fms`) lub `Import Script` przechwytuje w agencie wywołanie `<input type="file">`, zapisuje wybrany plik jako zasób w pakiecie scenariusza `fixtures/<filename>` i kompiluje do `const fc = page.waitForEvent("filechooser"); await trigger.click(); await (await fc).setFiles(fixturePath);`.

### 3.4. Automatyczne bariery rewizji OpenAPI v2 (`StageBarrier[]` — Zero `waitForTimeout`)

Po każdej akcji pieczętującej etap `FullmagRecorderAgent` monitoruje przez okno wyciszenia (`quietWindowMs = 350`, z wydłużeniem przy aktywnym żądaniu mutującym lub otwartym `command_id`) ruch HTTP `/v2/*` oraz komunikaty WebSocket `/v2/sessions/current/events/ws` i automatycznie dopisuje do etapu deterministyczne bariery:

| Typ bariery (`barrier.kind`) | Wyzwalacz podczas nagrywania | Warunek zaliczenia podczas odtwarzania w Playwrightcie |
| :--- | :--- | :--- |
| **`scene_revision_advance`** | `POST/PUT/PATCH/DELETE` na `/v2/sessions/current/model/**` zwróciło nową `revision` | `GET /v2/sessions/current/model/scene` osiąga `revision >= baseline + delta` oraz WebSocket potwierdza adopcję w UI |
| **`mesh_build_completed`** | `POST /v2/sessions/current/simulation/commands` wyzwalające budowę/przygotowanie siatki (lub zdarzenie WS budowy siatki) | `GET /v2/sessions/current/meshing/builds/current` osiąga brak aktywnego buildu / `completed` oraz `GET /v2/sessions/current/meshing/builds/latest-successful` ma nową rewizję siatki |
| **`simulation_run_completed`** | `POST /v2/sessions/current/simulation/commands` (`kind: "run" \| "start"`) | `/v2/sessions/current/simulation/commands/{command_id}` oraz `/simulation/runs/{run_id}` osiągają `status === "completed"` (bez błędów w `/diagnostics/session-errors`) |
| **`field_revision_rendered`** | Odpowiedź binarna `/v2/sessions/current/data/fields/**` z nagłówkiem `x-fullmag-field-revision` | Frontend wysyła ACK lub atrybut rewizji viewportu osiąga nową wartość + 2 klatki `requestAnimationFrame` z niepustym buforem WebGL |
| **`workspace_state_settled`** | Mutacja `/v2/sessions/current/workspace/{selection,layout,ribbon}` lub `/visualization/state` | Odpowiedź `200` + zgodność stanu DOM (`aria-selected`, widoczność doków) |
| **`project_lifecycle_state`** | `New Project` / `Open Project` / `Close Project` | `[data-project-document-state]` osiąga oczekiwany stan tekstowy (np. `"Untitled project"` lub `[data-state="no-session"]`) |

### 3.5. Schemat YAML `ui_stages[]` oraz deterministyczny kompilator `compileUiStagesToPlaywrightSpec()`

Schemat `ScenarioManifest` (`testlab/contracts/src/types.ts` oraz `testlab/contracts/scenario-v1.schema.json`) zostaje rozszerzony **addytywnie i wstecznie kompatybilnie** (istniejące ręczne scenariusze `mode: "ui"` z samym `scenario.spec.ts` i `steps[]` działają bez zmian!):

```yaml
schema_version: "testlab/v1"
id: control-room-fem-inspector-and-solve
name: "Control Room: Edycja materiału FEM w Inspectorze, budowa siatki i przebieg solvera"
mode: ui
ui_scope: interface_and_solver
test_level: ui_e2e
product_area: control_room
evidence_tier: runtime_solver
requested_lane: fem_cpu
webgl_profile: swiftshader
watch_paths:
  - "apps/control-room/src/modules/inspector/**"
  - "apps/control-room/src/modules/viewport-3d/**"
  - "crates/fullmag-api/**"

ui_seed:
  kind: python_script               # "empty_workspace" | "python_script" | "fms_archive"
  script_path: fixtures/auto_seed.py
  workspace_state_path: fixtures/auto_seed.workspace.json

ui_guardian_policy:
  quick_on_every_stage: true
  full_matrix_stages: ["stage_2", "stage_3"]
  viewports: ["1920x1080", "1440x900", "1280x800", "1024x768", "720x1000"]
  themes: ["dark", "light"]
  check_reduced_transparency: true
  fail_on_warning: false

ui_stages:
  - stage_id: stage_1
    title: "Wybór falowodu i zatwierdzenie Ms = 860 kA/m w Inspectorze"
    setup_actions:
      - kind: click
        target: { strategy: scene_node, label: "Waveguide", node_kind: "object" }
      - kind: numeric_commit
        target: { strategy: form_label, scope: "#fm-inspector", label: "Saturation magnetization Ms" }
        value: "860e3"
        commit_via: Enter
    seal_action:
      kind: inspector_apply
      target: { strategy: scoped_testid, scope: "#fm-inspector", testid: "inspector-apply-button" }
      assert_dom_root_preserved: true
    barriers:
      - kind: scene_revision_advance
        min_delta: 1
    assertions:
      - kind: dom_text_contains
        target: { strategy: scoped_testid, scope: "#fm-inspector", testid: "inspector-dirty-badge" }
        absent: true
    guardian_checkpoint: quick

  - stage_id: stage_2
    title: "Zbudowanie siatki współdzielonej FEM z Airboxem"
    setup_actions: []
    seal_action:
      kind: click
      target: { strategy: action_id, action_id: "meshing.build_shared_domain" }
    barriers:
      - kind: mesh_build_completed
        timeout_ms: 60000
      - kind: field_revision_rendered
    assertions:
      - kind: viewport_3d_healthy
        min_pixel_entropy_bits: 0.45
    guardian_checkpoint: full_matrix

  - stage_id: stage_3
    title: "Uruchomienie relaksacji FEM CPU i weryfikacja wykresu energii"
    setup_actions: []
    seal_action:
      kind: click
      target: { strategy: action_id, action_id: "simulation.run" }
    barriers:
      - kind: simulation_run_completed
        timeout_ms: 180000
      - kind: field_revision_rendered
    assertions:
      - kind: echarts_non_empty
        target: { strategy: scoped_testid, testid: "analysis-energy-chart" }
    guardian_checkpoint: full_matrix
```

#### Reguły kompilatora `compileUiStagesToPlaywrightSpec(manifest, existingSpecSource?)`

1. **Deterministyczność i czystość kodu:** dla tego samego `ui_stages[]` kompilator generuje bajt-w-bajt identyczny plik TypeScript `scenario.spec.ts` importujący wyłącznie `@playwright/test` oraz `@testlab/playwright` (`executeUiStage`, `waitForApiV2Barrier`, `GuardianSuite`, `commitInspectorStagedEdit`, `pickViewport3D`).
2. **Zachowanie ręcznych bloków Escape Hatch (`// @testlab-custom-start:<stage_id>` .. `// @testlab-custom-end:<stage_id>`):**
   - Przed wygenerowaniem nowej wersji `scenario.spec.ts` (np. po dograniu `stage_4` lub zmianie lokatora w `StageRecorderRail`) kompilator parsuje istniejący `scenario.spec.ts` i wyodrębnia mapę `Map<stage_id | "preamble" | "epilogue", string>` wszystkich bloków ograniczonych znacznikami:
     ```ts
     // @testlab-custom-start:stage_2
     await expect(page.getByTestId("mesh-element-count")).toHaveText(/[1-9]\d+/);
     // @testlab-custom-end:stage_2
     ```
   - Bloki te są wstrzykiwane z powrotem dokładnie na końcu odpowiedniego `test.step("stage_2: ...", async () => { ... })`. Jeżeli autor usunie etap posiadający niepusty blok customowy, UI wymaga jawnego potwierdzenia przed odrzuceniem kodu użytkownika.
3. **Minimalny kontrakt haków testowych w `apps/control-room/` (`src/kernel/testing/installFullmagTestHooks.ts`):**
   - Montowany wyłącznie wtedy, gdy `window.__FULLMAG_CONFIG__?.enableTestHooks === true` lub `import.meta.env.DEV`:
     ```ts
     export interface FullmagControlRoomTestHooks {
       readonly version: "1.0.0";
       getSessionScope(): { session_id: string; session_epoch: string; request_scope_epoch: string } | null;
       getSceneRevision(): number | null;
       getViewport3DCamera(): Viewport3DCameraSnapshot | null;
       setViewport3DCamera(pose: Viewport3DCameraSnapshot): Promise<void>;
       getWebGLHealth(): { hasContext: boolean; isContextLost: boolean; renderer: string; drawingBuffer: [number, number] } | null;
       getCodeMirrorView(slotId: string): EditorView | null;
     }
     ```
   - Haki są czystymi adapterami odczytu/ustawienia kamery i bufora edytora nad istniejącymi zasobami; nie tworzą żadnych nowych endpointów backendowych ani bocznych ścieżek mutacji `ProblemIR`.

---

## 4. Pillar 3: Pięciosilnikowy Strażnik Jakości Wizualnej (`@testlab/playwright` `GuardianSuite`) i Trójstanowy Werdykt `visual_hygiene`

### 4.1. Cykl wykonania na macierzy rozdzielczości i motywów z blokadą mutacji (`Read-Only Matrix Sweep`)

`GuardianSuite` jest wbudowany bezpośrednio w `@testlab/playwright`, przyjmuje jako cel **`target: Page | Frame`** (dzięki czemu działa identycznie na głównym `Page` `1440×900` w `runner-ui` oraz wewnątrz ramki `<iframe id="fmv-target-frame">` `1440×900` w oknie `1760×900` Mode A — licząc `innerWidth`/`scrollWidth` względem `document` ramki i przesuwając `clip` zrzutów ekranu o `(iframeRect.left, iframeRect.top)`) i jest wywoływany automatycznie na koniec etapów `ui_stages[]`:
- **`guardian_checkpoint: "quick"`** *(domyślnie po każdym etapie pośrednim)* — uruchamia pełne 5 silników w aktualnej rozdzielczości i aktualnym motywie (`< 180 ms` narzutu na etap).
- **`guardian_checkpoint: "full_matrix"`** *(na kluczowych etapach stanu aplikacji)* — zapisuje aktualny stan okna (`viewport`, `theme`, `prefers-reduced-transparency`), zakłada **blokadę mutacji sieciowych** (`GuardianReadOnlyNetworkGuard`), a następnie iteruje po macierzy:
  - **Rozdzielczości:** `1920×1080` (desktop FHD), `1440×900` (laptop 16:10), `1280×800` (kompaktowy laptop), `1024×768` (minimum desktopowe / tablet poziomo), `720×1000` (wąskie podzielone okno robocze / tablet pionowo). *(Opcjonalnie dla widoków portalu administracyjnego: `390×844` mobile).*
  - **Motywy i materiały:** `[data-theme="dark"]` (Catppuccin Mocha), `[data-theme="light"]` (Catppuccin Latte) oraz wariant dostępności `page.emulateMedia({ reducedMotion: "reduce" })` + klasa redukcji przezroczystości szkła (`prefers-reduced-transparency: reduce`).
- **Gwarancja braku efektów ubocznych podczas macierzy:**
  1. W trakcie pętli macierzy każdy nieoczekiwany ruch mutujący (`POST/PUT/PATCH/DELETE` na `/v2/sessions/current/model/**`, `/meshing/**` lub `/simulation/**`, z wyjątkiem nieszkodliwych `client-acks` wizualizacji) natychmiast przerywa test błędem `GUARDIAN_MATRIX_MUTATION_VIOLATION`.
  2. Po każdej zmianie `page.setViewportSize(...)` strażnik czeka na `ResizeObserver` + 2 klatki `requestAnimationFrame` przed uruchomieniem geometrii DOM i samplera pikseli.
  3. Na końcu pętli przywracany jest pierwotny rozmiar okna oraz motyw sprzed `full_matrix`, z weryfikacją braku utraty kontekstu WebGL2.

### 4.2. Dokładne algorytmy i progi klasyfikacji (`clean` / `warning` / `failed`) dla 5 silników

Każde znalezisko strażnika otrzymuje ustrukturyzowany rekord `GuardianFinding`:
`{ engine, code, severity: "warning" | "failed", viewport, theme, stage_id, selector, bounding_box, measured_value, threshold_value, message, screenshot_annotation_id }`.

#### Silnik 1: `LegibilityAndContrastEngine` (WCAG 2.2 AA + kompozytor szkła nad WebGL)
1. **Skan bazowy `@axe-core/playwright`:** uruchamia reguły WCAG 2.2 AA (`color-contrast`, `button-name`, `label`, `aria-valid-attr`, `aria-required-children`, `scrollable-region-focusable`). Każde twarde naruszenie `axe` na nieprzezroczystym tle otrzymuje `severity: "failed"` (`WCAG_AXE_VIOLATION`).
2. **Rozwiązywanie elementów na półprzezroczystym szkle (`.fm-glass`, `backdrop-filter: blur(...)` z `apps/control-room/src/design/styles/theme.css:181-184, 391-429`), które `axe-core` pozostawia jako `incomplete`:**
   - Dla każdego widocznego węzła tekstowego i ikony interaktywnej na warstwie z `alpha < 0.98` lub `backdrop-filter !== "none"`:
   - Silnik wykonuje zrzut pikseli wycinka `page.screenshot({ clip: textBoundingBox })` (lub odczytuje bufor kompozytora CDP), maskuje piksele glifów koloru pierwszoplanowego i wyznacza **10. oraz 90. percentyl luminancji względnej tła pod tekstem** ($L_{\text{bg}, p10}, L_{\text{bg}, p90}$ wg wzoru sRGB IEC 61966-2-1), po czym liczy najgorszy lokalny współczynnik kontrastu:
     $$CR_{\text{worst}} = \min_{q \in \{p10, p90\}} \frac{\max(L_{\text{fg}}, L_{\text{bg}, q}) + 0.05}{\min(L_{\text{fg}}, L_{\text{bg}, q}) + 0.05}$$
   - **Progi decyzyjne:**
     - Tekst normalny (`< 18.66 px` regular / `< 14 px` bold) na pełnym tle: $CR < 4.5 \Rightarrow \mathbf{\text{failed}}$ (`CONTRAST_SOLID_BELOW_AA`).
     - Tekst normalny na szkle nad aktywnym `<canvas>` WebGL: $CR_{\text{worst}} \ge 4.5 \Rightarrow \text{clean}$; $3.8 \le CR_{\text{worst}} < 4.5 \Rightarrow \mathbf{\text{warning}}$ (`CONTRAST_GLASS_MARGINAL`); $CR_{\text{worst}} < 3.8 \Rightarrow \mathbf{\text{failed}}$ (`CONTRAST_GLASS_ILLEGIBLE`).
     - Tekst duży (`>= 18.66 px` lub `>= 14 px` bold) oraz obrysy aktywnych kontrolek / ikony funkcyjne (WCAG 1.4.11): $CR_{\text{worst}} \ge 3.0 \Rightarrow \text{clean}$; $2.5 \le CR_{\text{worst}} < 3.0 \Rightarrow \mathbf{\text{warning}}$; $CR_{\text{worst}} < 2.5 \Rightarrow \mathbf{\text{failed}}$.

#### Silnik 2: `TextIntegrityAndCollisionEngine` (Ucięcia, kolizje AABB, wycieki `NaN` / surowych tokenów)
1. **Skaner uszkodzonych wartości tekstowych (`TEXT_VALUE_CORRUPTION` → zawsze `failed`):**
   - Przeszukuje wszystkie widoczne węzły `Text` oraz wartości `HTMLInputElement.value` / `HTMLSelectElement` (z wyłączeniem wnętrza edytorów kodu `.cm-content` i surowych logów konsoli):
   - Wzorce zakazane: `/\bNaN\b/`, `/\bundefined\b/`, `/\[object Object\]/`, `/\bInfinity\b/`, `/-Infinity/`, niezinterpolowane szablony `/\{\{[^}]+\}\}/` oraz surowe klucze i18n `/^[a-z]{2,16}(\.[a-z0-9_]+){2,}$/i`.
2. **Detektor niezamierzonego ucięcia tekstu (`scrollWidth > clientWidth + 2` lub `scrollHeight > clientHeight + 2` przy `overflow: hidden | clip`):**
   - Jeżeli element używa kanonicznego prymitywu `[data-slot="overflow-text"]` (`apps/control-room/src/shared/ui/OverflowText.tsx:106-117`) **oraz** eksponuje pełny tekst w `title` lub `aria-label`:
     - gdy widoczna szerokość mieści $\ge 55\%$ szerokości tekstu (`clientWidth / scrollWidth >= 0.55`) $\Rightarrow \text{clean}$,
     - gdy tekst jest skrajnie zdławiony (`clientWidth / scrollWidth < 0.55`, np. ucięte `"Baza A ( run:run_ )"`) $\Rightarrow \mathbf{\text{warning}}$ (`INTENTIONAL_ELLIPSIS_SEVERE_SQUEEZE`).
   - Jeżeli ucięcie występuje na przycisku, etykiecie pola, nagłówku sekcji lub plakietce **bez** `[data-slot="overflow-text"]` lub bez dostępnego pełnego tekstu $\Rightarrow \mathbf{\text{failed}}$ (`UNINTENDED_TEXT_CLIPPING`).
3. **Detektor kolizji prostokątów ograniczających (AABB Overlap):**
   - W obrębie każdego kontenera pasków narzędzi, nagłówków, wierszy Inspectora i stopki porównuje pary widocznych elementów interaktywnych i etykiet w tym samym kontekście warstwowania:
   - Pole przecięcia $\text{Area}(R_i \cap R_j) > 4\ \text{px}^2$ $\Rightarrow \mathbf{\text{failed}}$ (`CONTROL_BOUNDING_BOX_COLLISION`).

#### Silnik 3: `ResponsivenessAndOcclusionEngine` (Przepełnienia, zerowe panele, `z-index`, cele kliknięcia)
1. **Poziome przepełnienie dokumentu:** `document.documentElement.scrollWidth > window.innerWidth + 1` $\Rightarrow \mathbf{\text{failed}}$ (`DOCUMENT_HORIZONTAL_OVERFLOW`).
2. **Zdegenerowane / zdławione panele robocze:**
   - Widoczny landmark (`main`, `#fm-inspector`, `[data-testid="viewport-3d"]`, główny obszar treści `.tl-study-stage`) o `width < 180` lub **`height < 240`** na ekranach o wysokości `>= 768 px` $\Rightarrow \mathbf{\text{failed}}$ (`PRIMARY_WORKSPACE_STARVED` — eliminuje zdławienie pionowe `< 200 px` wykryte na żywej instancji portalu!).
   - Niezwinięty panel z `width === 0 || height === 0` $\Rightarrow \mathbf{\text{failed}}$ (`ZERO_SIZED_PANEL`).
3. **Kontrolki wyrzucone poza ekran:** aktywny przycisk akcji głównej (np. `Apply`, `Run`, wylogowanie, zamknięcie modalu) z `rect.right > window.innerWidth + 1` lub `rect.bottom > window.innerHeight + 1` wewnątrz nieprzewijalnego kontenera (`overflow: hidden`) $\Rightarrow \mathbf{\text{failed}}$ (`OFF_VIEWPORT_PRIMARY_CONTROL`).
4. **Okluzja `z-index` (`document.elementsFromPoint(cx, cy)`):** dla otwartego modalu (`[role="dialog"]`), menu podręcznego lub stopki Inspectora sprawdza środek każdego widocznego przycisku; jeżeli pierwszy element trafienia nie należy do tego przycisku ani jego potomka SVG $\Rightarrow \mathbf{\text{failed}}$ (`Z_INDEX_HIT_OCCLUSION`).
5. **Minimalny rozmiar celu wskaźnika (WCAG 2.2 SC 2.5.8 AA):**
   - Desktop (`pointer: fine`): wymiar lub ekwiwalentny odstęp `< 24×24 px` $\Rightarrow \mathbf{\text{failed}}$ (`TARGET_SIZE_BELOW_WCAG_AA_24PX`); `24..27 px` $\Rightarrow \mathbf{\text{warning}}$.
   - Dotyk (`pointer: coarse` na `720×1000` / `1024×768`): `< 44×44 px` $\Rightarrow \mathbf{\text{warning}}$ (lub `failed` dla głównych przycisków nawigacji).

#### Silnik 4: `ScientificViewportHealthEngine` (WebGL2 3D + ECharts 2D + budżet klatek)
1. **Kontekst i bufor rysowania WebGL2 (`AGENTS.md` + `.agents/instructions/frontend.md`):**
   - Licznik zdarzeń `webglcontextlost > 0` lub `gl.isContextLost() === true` $\Rightarrow \mathbf{\text{failed}}$ (`WEBGL_CONTEXT_LOST`).
   - `drawingBufferWidth === 0 || drawingBufferHeight === 0` przy widocznym `<canvas>` $\Rightarrow \mathbf{\text{failed}}$ (`WEBGL_ZERO_DRAWING_BUFFER`).
   - Próbkowanie pikseli wyrenderowanego `<canvas>` (`PNG` z `locator.screenshot()`):
     - gdy scena ma `>= 1` widoczny obiekt lub aktywną siatkę/pole, a `100%` pikseli ma identyczny kolor tła lub `alpha === 0` $\Rightarrow \mathbf{\text{failed}}$ (`WEBGL_BLANK_RENDER`),
     - entropia Shannona histogramu jasności $H < 0.15\ \text{bit}$ przy niepustej scenie 3D $\Rightarrow \mathbf{\text{warning}}$ (`WEBGL_LOW_ENTROPY_SUSPECT`).
2. **Wykresy naukowe 2D (`EChartsCanvasSurface.tsx` / Canvas 2D):**
   - Kontener aktywnego wykresu z załadowaną serią danych musi posiadać niezerowy `<canvas>`/`<svg>` oraz piksele serii różniące się od koloru tła i siatki osi; pusty wykres przy niepustym zasobie danych $\Rightarrow \mathbf{\text{failed}}$ (`CHART_EMPTY_WITH_DATA`).
3. **Budżet zacięć pętli renderowania (`Frame-Time Stall Budget`):**
   - Podczas interakcji/zmiany rozmiaru mierzy odstępy `requestAnimationFrame`: `p95 <= 50 ms` $\Rightarrow \text{clean}$; `50 ms < p95 <= 120 ms` $\Rightarrow \mathbf{\text{warning}}$; pojedyncze zamrożenie głównego wątku `> 500 ms` po zakończeniu ładowania $\Rightarrow \mathbf{\text{failed}}$ (`UI_MAIN_THREAD_FREEZE`).

#### Silnik 5: `RuntimeAndInspectorHygieneEngine` (Konsola, błędy HTTP, zawieszone spinnery, stabilność DOM Inspectora)
1. **Błędy wykonawcze JS:** każdy nieobsłużony `pageerror` lub `console.error` (spoza jawnie zadeklarowanej w `scenario.yaml` listy `expected_errors` dla testów negatywnych) $\Rightarrow \mathbf{\text{failed}}$ (`RUNTIME_JS_ERROR`).
2. **Błędy warstwy HTTP `/v2/*` i `/api/*`:**
   - Każda odpowiedź `status >= 500` $\Rightarrow \mathbf{\text{failed}}$ (`HTTP_5XX_ERROR`).
   - Każda nieoczekiwana odpowiedź `400..499` $\Rightarrow \mathbf{\text{failed}}$ (`UNEXPECTED_HTTP_4XX`), z **jawną białą listą znanych sond stanu spoczynkowego Control Room** (udokumentowaną w `apps/control-room/scripts/smoke-project-lifecycle-runtime.mjs:68-71`):
     - `GET /v2/sessions/current/simulation/preparation` → `404` dozwolone maks. `2` razy przed pierwszym przygotowaniem symulacji,
     - `GET /v2/sessions/current/simulation/runs/current` → `404` dozwolone maks. `1` raz przed pierwszym uruchomieniem solvera,
     - `GET /v2/sessions/current` → `404` dozwolone, gdy `ui_seed.kind === "empty_workspace"`.
3. **Zawieszone stany ładowania:** widoczny spinner / szkielet (`[aria-busy="true"]`, `.fm-skeleton`) utrzymujący się `> 5 000 ms` po spełnieniu wszystkich barier etapu $\Rightarrow \mathbf{\text{failed}}$ (`STUCK_LOADING_INDICATOR`).
4. **Stabilność korzenia DOM Inspectora (`.agents/instructions/frontend.md §10`):** odmontowanie i ponowne zamontowanie głównego kontenera `.fm-inspector` podczas zatwierdzania mutacji Object/Airbox (`Apply` / `Ctrl+Enter`) $\Rightarrow \mathbf{\text{failed}}$ (`INSPECTOR_ROOT_REMOUNTED`).

### 4.3. Artefakty diagnostyczne z mapą ciepła oraz ortogonalny model werdyktu UI

1. **Wizualna mapa defektów (`guardian-<stage_id>-<viewport>-<theme>.png` + `guardian-report.json`):**
   - Dla każdej kombinacji `(stage_id, viewport, theme)`, w której wystąpiło co najmniej jedno znalezisko `warning` lub `failed`, strażnik zapisuje zrzut ekranu z naniesioną warstwą adnotacji SVG→PNG: czerwone ramki `2 px` z numerowanymi etykietami dla `failed` (np. `#1 CONTRAST 1.43:1 < 4.5`) oraz bursztynowe przerywane ramki dla `warning`. W przypadku `clean` zrzuty macierzy nie są duplikowane na dysku (oszczędność miejsca w `artifacts/attempts/`).
2. **Ortogonalny model werdyktu dla scenariuszy `mode: "ui"`:**
   - `execution_status`: `"completed" | "infra_error" | "timed_out" | "cancelled"`
   - `functional_verdict`: `"passed" | "failed" | "incomplete"` (wynik kroków, barier, asercji funkcjonalnych oraz połączenia `target_execution_id` dla `interface_and_solver`)
   - `visual_hygiene`: `"clean" | "warning" | "failed" | "not_applicable"`
   - **Złożenie na główny `verdict` uruchomienia (`lab_runs.verdict`):**
     - `execution_status !== "completed"` → `verdict = execution_status`
     - `functional_verdict !== "passed"` → `verdict = functional_verdict`
     - `visual_hygiene === "failed"` → **`verdict = "failed"`** (twardo blokuje PR i Release Gate!)
     - `visual_hygiene === "warning"` i `ui_guardian_policy.fail_on_warning !== true` → **`verdict = "passed"`** z jawną kolumną `visual_hygiene = "warning"` renderowaną w Portalu, Macierzy Regresji i komentarzu GitHub PR jako dwukolorowa plakietka `ZALICZONY · Ostrzeżenie wizualne (N)`.

---

## 5. Pillar 4: Rygor Naukowy 4 Torów (`FDM/FEM × CPU/GPU`), Importer AST `.mx3` i Lokalny Komparator 3D `OVF 2.0 ↔ Zarr`

### 5.1. Integracja natywnego importera AST `.mx3 → Fullmag` (`packages/fullmag-py/src/fullmag/importers/mx3/`)

Uproszczony analizator regexowy `analyzeMx3Source` (`testlab/portal/orchestration/src/study-codegen.ts:1303-1985`) przestaje być domyślnym translatorem w `POST /api/studies/translate-mx3` (`testlab/portal/api/src/server.ts:1520-1533`):

1. **Kanoniczny mostek CLI Pythona (`python -m fullmag.importers.mx3.valid_bridge`):**
   - Lekki moduł wejściowy w `packages/fullmag-py/src/fullmag/importers/mx3/` przyjmuje na `stdin` treść `reference.mx3`, parsuje pełne drzewo AST i ewaluuje interpreter MuMax3 z istniejącego pakietu produkcyjnego (`emitter.py`), zwracając na `stdout` ustrukturyzowany JSON:
     `{ canonical_python_script, extracted_expects, fidelity_diagnostics, geometry_summary, characteristic_lengths_nm: { l_ex_nm, delta_w_nm }, heterogeneous_ms: boolean, translator_source: "fullmag_importer" }`.
   - Zachowuje 100% fizycznej semantyki MuMax3:
     - domyślne $\alpha = 0.0$ (brak fabrykacji dyssypacji $\alpha = 0.02$),
     - domyślne $A_{\text{ex}} = 0 \Rightarrow \text{study.disable\_exchange()}$ (brak fabrykacji Permalloyu),
     - dokładny współczynnik żyromagnetyczny $\gamma_{\text{MuMax3}} = 1.7595\times 10^{11}\cdot 4\pi\times 10^{-7}\ \text{m/(A\cdot s)}$ dla każdego badania z wyrocznią `.mx3`,
     - domyślny adaptacyjny integrator Dormanda-Prince'a `rk45` z `rtol/atol` odpowiadającym `MaxErr = 1e-5` (z możliwością jawnego nadpisania w wariancie),
     - pełne kształty CSG `SetGeom` (`Cylinder`, `Ellipsoid`, `Sphere`, operacje boolowskie), wieloregionowe `DefRegion` + `ext_InterExchange`, tekstury `vortex`/`TwoDomain`/`Skyrmion`, anizotropię sześcienną $K_{c1..3}$ z konwersją bazy sferycznej, `SetPBC`, `Dind`/`Dbulk`, `Temp`, `J` oraz `FrozenSpins`.
2. **Wykonanie mostka (bez otwartego portu HTTP na provisionerze):**
   - Jeżeli Hub nie posiada lokalnie zainstalowanego środowiska `fullmag-py`, wstawia zadanie `provision_jobs(lane = 'fast_rpc', payload_json = { rpc_kind: 'translate_mx3', mx3_source })`, odbierane w `< 50 ms` przez wychodzący long-polling `fullmag-provisioner` (`timeout = 15 s`).
   - Statyczny analizator TS jest zachowany wyłącznie jako tryb podglądu offline (`translator_source: "static_analyzer"`), gdy żaden węzeł Pythona nie jest online — wersja wygenerowana przez `static_analyzer` jest automatycznie oznaczana `fidelity_diagnostics: [{ code: "STATIC_FALLBACK_UNVERIFIED", severity: "unsupported" }]` i nie może zostać zakwalifikowana.

### 5.2. Bramka Fail-Closed `blocked_by_fidelity` oraz egzekwowanie 4 torów i `FemGpuExecutionReceipt.v1`

Zamykamy wszystkie 7 luk *anti-false-green* zidentyfikowanych w audycie naukowym:

1. **Bramka `blocked_by_fidelity` w `completeWorkerAttempt` (`store.ts:6296-6324`):**
   - Podczas ewaluacji każdej próby Hub przekazuje zapisane na wersji `version.fidelity_diagnostics` do `evaluateThreePartVerdict`.
   - Jeżeli którakolwiek diagnostyka ma `severity === "unsupported"` lub `"diverged"`:
     - `fidelity_status` otrzymuje wartość **`"blocked_by_fidelity"`** (rozszerzenie unii `FidelityStatus`: `"verified" | "warning" | "diverged" | "blocked_by_fidelity" | "not_applicable"`),
     - `physics_verdict` nie może otrzymać `"passed"` — główny `verdict` uruchomienia staje się **`"incomplete"`** z kodem przyczyny `BLOCKED_BY_FIDELITY_DIAGNOSTIC:<codes>`.
     - Dla badań roboczych (`exploratory`) `scientific_reviewer` może załączyć jawny, audytowany `fidelity_waiver` (z uzasadnieniem fizycznym i podpisem w `scientific_reviews`), co pozwala zobaczyć wynik z plakietką `WAIVED_EXPLORATORY`, ale **nigdy** nie kwalifikuje badania do `pr_gate` ani `release_gate`.
2. **Twarda weryfikacja `FemGpuExecutionReceipt.v1` oraz `FdmGpuExecutionReceipt.v2`:**
   - `_read_native_stage_provenance` w `testlab/workers/solver/python/fullmagvalid_harness.py` odczytuje dla każdego etapu pełne pokwitowanie sprzętowe z `metadata.json` (`crates/fullmag-runner/src/types.rs:4582, 5139`):
     - Dla toru **`fem_gpu`** (gdy `requested_solver_spec.execution_mode` jest domyślne / `"device_resident"`): wymaga istnienia `fem_gpu_execution_receipt` z `execution_class == "device_resident"`, `host_operator_mask == 0`, `fallback_count == 0`, `hot_loop_h2d_bytes == 0` oraz `hot_loop_d2h_bytes == 0`. Wykrycie `hybrid_cpu_poisson` bez jawnego zamówienia tego trybu skutkuje `fidelity_status = "diverged"` i `verdict = "failed"` (`FEM_GPU_HYBRID_FALLBACK_FORBIDDEN`).
     - Dla toru **`fdm_gpu`**: weryfikuje `precision_contract` (`full_double.v1` dla `double` vs `single_storage_fp64_reduction.v1` dla `single`).
3. **Proweniencja każdego etapu `stages_provenance[1..N]` i pełne dopasowanie specyfikacji:**
   - Zamiast nadpisywać proweniencję wyłącznie ostatnim etapem (`last_native_prov`), harness zapisuje tablicę `stages_provenance` dla wszystkich etapów `1..N`, a Hub sprawdza brak fallbacku, zgodność `backend`, `device`, `precision`, `fem_demag`, **`integrator`**, **`relaxation`** (`llg_overdamped | projected_gradient_bb | nonlinear_cg | tangent_plane_implicit` — przekazywanych teraz poprawnie przez generator wariantów do `study.stages.add_relax(algorithm=...)`) oraz **`execution_mode`** na **każdym** etapie.
4. **Naprawa wariantu `fdm_multilayer` oraz spójności `lookupOracleCache`:**
   - Macierz `getPlannerCapabilityMatrix()` (`study-codegen.ts:156-332`) otrzymuje jawne komórki legalności dla `fdm_multilayer` (`CPU FP64`, `GPU FP64`, `GPU FP32`), generator emituje konfigurację wielowarstwową, a `fullmagvalid_harness.py` zachowuje `discretization = "fdm_multilayer"`, gdy natywna proweniencja potwierdza aktywny układ warstwowy `multilayer_layout` — usuwając gwarantowany błąd `DISCRETIZATION_MISMATCH`.
   - `lookupOracleCache` (`store.ts:10324-10520`) weryfikuje istnienie i skrót `sha256` fizycznych plików artefaktów na dysku (`observables.json`, `series.json`, `final_m.ovf`) oraz zgodność `epilogue_version` przed zwróceniem trafienia z cache'u, automatycznie unieważniając osierocone wpisy SQLite.

### 5.3. Metodologia zbieżności przestrzennej, sprzężone skalowanie Airboxa i strażnik wielomateriałowego $M_s$

1. **Skalowanie siatki względem długości fizycznych ($l_{\text{ex}}, \delta_w$):**
   - Na podstawie wyekstrahowanych z `ProblemIR` stałych materiałowych wyznaczane są:
     $$l_{\text{ex}} = \min_{r \in \Omega_{\text{mag}}} \sqrt{\frac{2 A_{\text{ex}, r}}{\mu_0 M_{s, r}^2}}, \qquad \delta_w = \min_{r:\, |K_{u1, r}| > 0} \sqrt{\frac{A_{\text{ex}, r}}{|K_{u1, r}|}}, \qquad \ell_{\text{char}} = \min(l_{\text{ex}}, \delta_w)$$
   - Domyślny rozmiar elementu w ciele magnetycznym ustawiany jest na $h_{\max, \text{body}} = \min(8.0\ \text{nm},\ 0.6\,\ell_{\text{char}})$. Próba uruchomienia wariantu z $h_{\max, \text{body}} > \ell_{\text{char}}$ generuje ostrzeżenie wierności `UNDER_RESOLVED_EXCHANGE_LENGTH`.
2. **Sprzężone zagęszczanie i rozszerzanie zewnętrznego Airboxa podczas sweepów przestrzennych (`coupled_airbox_refinement`):**
   - Usuwamy zamrożenie Airboxa w `study-codegen.ts:2650-2656, 2783-2841`! Podczas badania zbieżności przestrzennej o współczynniku zagęszczenia $s_k = h_0 / h_k \ge 1$ (zarówno dla `Box`, jak i `Cylinder`, `Sphere`, `Ellipsoid` oraz układów wielociałowych, ze spójnym izotropowym 3D skalowaniem $(h_x, h_y, h_z) = (h_{x,0}, h_{y,0}, h_{z,0}) / s_k$ w FDM i FEM oraz obsługą topologii cienkowarstwowej `prism6` i `tet4`):
     - rozmiar elementu w ciele magnetycznym skaluje się jak $h_{\text{body}}(s_k) = h_{\text{body}, 0} / s_k$,
     - rozmiar elementu w zewnętrznym powietrzu skaluje się proporcjonalnie: $h_{\text{air}}(s_k) = h_{\text{air}, 0} / s_k$ (bez dolnego obcięcia `0.25 * min(airboxDims)`!),
     - promień zewnętrznego Airboxa rośnie asymptotycznie, aby błąd obcięcia brzegu malał w tym samym tempie $O(h^2)$ co błąd dyskretyzacji wnętrza $P_1$:
       $$R_{\text{air}}(s_k) = R_{\text{air}, 0} \cdot s_k^{\beta}, \qquad \beta = \begin{cases} \tfrac{1}{2} & \text{dla asymptotycznego warunku dipolowego Robina } \big(O(R_{\text{air}}^{-4}) = O(h^2)\big), \\[4pt] \tfrac{2}{3} & \text{dla warunku Dirichleta } \phi_m = 0 \big(O(R_{\text{air}}^{-3}) = O(h^2)\big). \end{cases}$$
   - Eliminuje to sztuczne plateau błędu dalekiego pola i pozwala zmierzyć prawdziwy rząd zbieżności $p \approx 2$ dla FEM z Airboxem.
3. **Strażnik miary uśredniania magnetyzacji dla układów wielomateriałowych ($M_{s,1} \neq M_{s,2}$):**
   - Gdy model posiada więcej niż jedną niezerową wartość $M_s$, harness Fullmaga oblicza i zapisuje w `observables.json` **obie** wyraźnie nazwane wielkości:
     - `mx_moment_weighted`, `my_moment_weighted`, `mz_moment_weighted` ($\int M_s \mathbf{m}\,dV / \int M_s\,dV$ — natywna konwencja krokowa Fullmaga),
     - `mx_volume_weighted`, `my_volume_weighted`, `mz_volume_weighted` ($\frac{1}{|\Omega_{\text{mag}}|} \int_{\Omega_{\text{mag}}} \mathbf{m}\,dV$ — z całkowania elementowego $P_1$/wokseli w Zarr, dokładnie odpowiadająca `m.Average()` w MuMax3!).
   - Przy porównaniu z wyrocznią MuMax3 dla układu o niejednorodnym $M_s$ translator i ewaluator automatycznie wiążą `m.Average()` z `*_volume_weighted` i blokują niejednoznaczny alias `mx_final` komunikatem `HETEROGENEOUS_MS_AVERAGING_AMBIGUITY`.

### 5.4. Obsługa wszystkich 13 rodzin `StudyIR` i uogólniony weryfikator zachowania hamiltonianu

1. **Uogólnienie `portal_energy_ratio_v1` (`energy.conservation`):**
   - Sztywne stałe jednego pliku `anisenergy.mx3` (`32×20×6 nm`, `[32,10,2]`, `Ms=1e6` w `verification/src/anisenergy.ts:17-180` i `fullmagvalid_harness.py:1161-1278`) zostają zastąpione parametrycznym kontraktem `energy_conservation_spec` odczytywanym z `ProblemIR`: dowolna geometria, dowolny zestaw aktywnych oddziaływań zachowawczych (wymiana, anizotropia jednoosiowa/sześcienna, demagnetyzacja, DMI, stałe pole Zeemana), pod warunkiem $\alpha = 0$ i braku jawnie zależnych od czasu wymuszeń zewnętrznych w etapie zachowawczym.
2. **Bezpośrednie uruchomienie wszystkich 13 rodzin `StudyIR` w `runner-solver` przez PyO3 `fullmag_runner::run_problem` (bez wymogu `fullmag-api`):**
   - Natywny silnik Rusta `fullmag_runner::run_problem(&ir, until_seconds, &resolved_output_dir)` wywoływany w procesie przez `_fullmag_core.run_problem_json` (`crates/fullmag-py-core/src/lib.rs:88-201`, `crates/fullmag-runner/src/lib.rs:4294-4301`) **obsługuje już bezpośrednio wszystkie 13 wariantów `StudyIR`** (`hysteresis.rs`, `eigen/`, `mtj_sweeps.rs`, `nonlinear_orbit.rs`, `floquet_stability.rs`, `dispersive_nep.rs`, `antenna_stage.rs`). Dotychczasowa blokada wynikała wyłącznie ze zwracania `until=None` przez `_resolve_stage_until_seconds` (`fullmagvalid_harness.py:597-615` → wczesny powrót `status="planned"` w `packages/fullmag-py/src/fullmag/runtime/simulation.py:187`) oraz fałszywego wymogu `not steps` w `fullmagvalid_harness.py:1393`.
   - W v4 `_resolve_stage_until_seconds` zwraca jawnie **`0.0`** dla wszystkich 11 rodzin sterowanych etapowo poza `TimeEvolution`, przekazując wykonanie bezpośrednio do `Simulation.run(until=0.0, ...)` → `_fullmag_core.run_problem_json(ir_json, 0.0, ...)`, a dedykowane ekstraktory artefaktów per rodzina czytają wyniki z `<stage_out_dir>` bez wymagania niepustej listy kroków LLG `steps`:
     - `TimeEvolution` oraz `Relaxation`: pełna ekstrakcja wszystkich pól `StepStats` (w tym **`e_dmi`**, **`e_rotated_dmi`**, `max_dm_dt`, `max_torque_T`, `poisson_iterations`, `poisson_final_residual`, `per_object_scalars`).
     - `Hysteresis`: ekstrakcja gałęzi $M(H)$, pola koercji $H_c$, remanencji $M_r$, pola przełączenia i strat pętli do `hysteresis.json` + `observables.json`.
     - `Eigenmodes` oraz `FrequencyResponse`: ekstrakcja częstotliwości modów własnych $f_n\ [\text{GHz}]$, tłumień $\Gamma_n$, krzywych dyspersji $f(k)$ i pików podatności FMR $\chi''(f, H)$ do `spectrum.json` + `observables.json`.
     - `FieldOnly` oraz `AntennaFieldSolve`: ekstrakcja rozwiązanego pola magnetostatycznego / pola anteny RF $\mathbf{H}_{\text{ant}}(\mathbf{r})$ do `field_solve.json` + Zarr.
     - `IvSweep`, `BiasCurrentSweep`, `RfFrequencySweep`: ekstrakcja charakterystyk $I(V)$, $R_{\text{TMR}}(I_{\text{bias}})$ oraz napięcia diody spinowej $V_{\text{dc}}(f_{\text{rf}})$.
     - `NonlinearDispersion`, `FloquetStability`, `DispersiveNep`: ekstrakcja przesunięcia nieliniowego częstości, mnożników Floqueta $\max |\mu_i|$ oraz wartości własnych NEP.

### 5.5. Redukcja przestrzenna 3D `OVF 2.0 ↔ Zarr` po stronie workera (`field3d.close`) i 7 pierwszoklasowych walidatorów fizycznych

#### Architektura zero-zalewu Zarr (`Worker-Side Spatial Reduction`) i autorytatywne źródło topologii FEM na dysku
1. W `testlab/workers/solver/src/index.ts` natywny katalog wyjściowy solvera (`.zarr`) jest kierowany do lokalnego katalogu roboczego na szybkim dysku `ext4` stacji GPU: `TESTLAB_SCRATCH_DIR` (**poza** automatycznie wysyłanym `ctx.outputDir`!). Rekurencyjne wysyłanie tysięcy plików chunków `.zarr` przez Base64 JSON (`workers/solver/src/index.ts:918-921`) zostaje **całkowicie wyłączone**.
2. **Autorytatywne źródło węzłów, konektywności elementów FEM (`tet4`/`prism6`/`pyramid5`), maski Airboxa i regionalnego $M_s(\mathbf{x})$:**
   - Ponieważ `artifacts/fields/m.zarr` zapisuje wyłącznie tablicę wektorów węzłowych `[sample, 3, n_nodes]`, `fullmagvalid_harness.py` dla każdego etapu FEM wywołuje istniejące wiązanie PyO3 **`_fullmag_core.extract_fem_mesh_ir_json(ir_json)`** (`crates/fullmag-py-core/src/lib.rs:480-495`), zapisując w `TESTLAB_SCRATCH_DIR/<stage_id>/fem_mesh_ir.json` pełny `MeshIR` (`nodes` w metrach, `cells: FemConnectivityIR` z elementami `tet4`/`prism6`/`pyramid5`, `element_markers`, gdzie `0` oznacza wycinany Airbox, a `m > 0` indeks regionu magnetycznego `m - 1` z przypisanym $M_s$ z `ProblemIR.regions`/`materials`).
   - Przed użyciem komparator krzyżowo weryfikuje `MeshIR.topology_fingerprint == metadata.json["mesh"]["topology_fingerprint"]`, `len(nodes) == artifact_layout["n_nodes"]` oraz `cell_count == artifact_layout["n_elements"]` (zgodnie z `fullmagvalid_harness.py:474-491`), mogąc korzystać zarówno z bezpośredniej kwadratury Gaussa po elementach `MeshIR`, jak i z gotowego rzutowania Rusta `MeshTopology::from_ir` + `transfer_fem_field_to_grid` (`crates/fullmag-py-core/src/lib.rs:449-456`). To samo `fem_mesh_ir.json` zasila obliczanie objętościowej średniej `mx/my/mz_volume_weighted` w Sekcji 5.3.3.
3. Gdy scenariusz zawiera asercję **`field3d.close`**, worker odczytuje z lokalnego cache'u `oracle-ovf-cache/<script_sha256>/final_m.ovf` (lub pobiera z Huba) referencyjny plik OVF 2.0 wyroczni MuMax3 (albo Zarr + `fem_mesh_ir.json` przebiegu bazowego Fullmaga) i uruchamia lokalnie moduł `fullmagvalid_field3d.py`.

#### Matematyka komparatora `field3d.close`
1. **Transformacja współrzędnych świata (`Affine World Alignment`):**
   - Rozszerzony parser OVF 2.0 odczytuje `xmin, ymin, zmin, xmax, ymax, zmax, xbase, ybase, zbase, xstepsize, ystepsize, zstepsize, xnodes, ynodes, znodes`. Środek woksela $(i, j, k)$ w układzie OVF ma współrzędne $\mathbf{x}_{ijk}^{\text{OVF}} = (x_{\min} + (i + \tfrac{1}{2})\Delta x,\dots)$, które są mapowane afinicznie na układ `study.universe.center` Fullmaga (np. przesunięcie z $[0, L_x]$ na $[-L_x/2, L_x/2]$ z weryfikacją zgodności wymiarów pudełka ograniczającego $\Omega_{\text{mag}}$ do $10^{-13}\ \text{m}$).
2. **Rzutowanie konserwatywne między siatkami (`Projection & Airbox Excision`):**
   - Elementy powietrzne Airboxa FEM (`region_is_magnetic == False` / $M_s = 0$) są jawnie wycinane przed porównaniem magnetyzacji $\mathbf{m}$ (dla pola magnetostatycznego $\mathbf{H}_d$ można opcjonalnie porównać również obszar zewnętrzny w przekroju pudełka OVF).
   - **Przypadek `FDM Zarr ↔ OVF 2.0`:** przy identycznej siatce bezpośrednia różnica woksel-do-woksela po wspólnej masce aktywnej; przy różnych rozdzielczościach dokładne uśrednienie objętościowe po przecięciach prostopadłościanów $\frac{1}{|C_I|}\int_{C_I} \mathbf{u}_{\text{fine}}(\mathbf{x})\,dV$.
   - **Przypadek `FEM P1/P2 Zarr ↔ OVF 2.0` (lub `FEM ↔ FEM`):** ewaluacja liniowych/kwadratowych funkcji bazowych $P_1/P_2$ na 4-punktowej (lub 11-punktowej rzędu 4) symetrycznej kwadraturze Gaussa wewnątrz każdego magnetycznego czworościanu/graniastosłupa $K \subset \Omega_{\text{mag}}$ (z drzewem BVH / `scipy.spatial.cKDTree` lub lokalizacją indeksową $O(1)$ w regularnej kracie OVF!):
     $$e_{L^2}(\Omega_{\text{mag}}) = \left( \frac{\sum_{K \subset \Omega_{\text{mag}}} \sum_{q=1}^{Q} w_{K,q}\,\big\|\mathbf{u}_h(\mathbf{x}_{K,q}) - \mathcal{I}_{\text{OVF}}\mathbf{u}_{\text{ref}}(\mathbf{x}_{K,q})\big\|_2^2}{\sum_{K \subset \Omega_{\text{mag}}} |K|} \right)^{1/2}$$
     oraz wariant ważony momentem magnetycznym $M_s(\mathbf{x})\,dV$.
3. **Separacja wnętrza od artefaktów schodkowych brzegu (`Interior vs Staircase Boundary Split`):**
   - Wyznacza maskę odległości od brzegu niemagnetycznego $d(\mathbf{x}, \partial\Omega_{\text{mag}})$. Warstwa brzegowa $\mathcal{N}_{2h} = \{\mathbf{x} \in \Omega_{\text{mag}} : d(\mathbf{x}, \partial\Omega_{\text{mag}}) < 2 h_{\text{ovf}}\}$ izoluje lokalne ładunki schodkowe FDM na zakrzywionych krawędziach dysków i falowodów.
   - Raportuje oddzielnie: `rel_l2_global`, `linf_global`, **`rel_l2_interior`**, **`linf_interior`** oraz `rel_l2_boundary`.
4. **Niezmienniczość symetrii, fazy i cechowania (`invariance`):**
   - `none`: porównanie punktowe.
   - `collective_shift`: wyznacza środek struktury $\mathbf{X}_{\text{core}}$ (np. izopowierzchnia $m_z = 0$ ściany domenowej lub centroid gęstości ładunku topologicznego skyrmionu $q(\mathbf{x}) = \frac{1}{4\pi}\mathbf{m}\cdot(\partial_x\mathbf{m}\times\partial_y\mathbf{m})$), raportując osobno błąd położenia $|\Delta \mathbf{X}_{\text{core}}|\ [\text{nm}]$ oraz błąd profilu po wyrównaniu przesunięcia.
   - `discrete_group`: minimum po zadanej grupie symetrii dyskretnych układu (np. odbicie chiralności stanu C/S lub polaryzacji rdzenia wiru $p = \pm 1$).
   - `zero_mean_gauge`: $\tilde{\phi} = \phi - \frac{1}{|\Omega|}\int_\Omega \phi\,dV$ dla potencjałów skalarnych $\phi_m, V$.
   - `u1_complex_phase`: obrót o optymalną fazę globalną $e^{i\theta^\star}$, $\theta^\star = -\arg \int_{\Omega_{\text{mag}}} \boldsymbol{\psi}_{\text{ref}}^\dagger \boldsymbol{\psi}\,dV$ dla zespolonych profili modów własnych.
5. **Lekki artefakt wyjściowy wysyłany do Huba (`< 500 KiB`):**
   - Worker zapisuje w `ctx.outputDir` wyłącznie `field3d_comparison.json` (wszystkie normy, pokrycie objętościowe, przesunięcie środka, maksymalne odchylenie długości $|\|\mathbf{m}\|-1|$) oraz 3 przekroje diagnostyczne błędów `field3d_slice_{xy,xz,yz}.png` (lub lekki skompresowany `field3d_midplane.npz` do interaktywnego podglądu w zakładce `Wyniki`). Pełny surowy `.zarr` jest archiwizowany jako pojedynczy strumieniowy `.tar.zst` wyłącznie na żądanie debugowania (`retain_raw_field_archive: "on_failure" | "always" | "never"`, domyślnie `"never"`).

#### Zestaw 7 pierwszoklasowych asercji fizycznych w silniku werdyktu v4

| # | Typ asercji (`assertion.type`) | Naprawiane luki i egzekwowane metryki w `evaluateThreePartVerdict` |
| :- | :--- | :--- |
| **1** | `numeric.close` / `parity.close` | **Naprawa martwego pola `norm` (`"abs" \| "rel" \| "l2" \| "linf"`)** w `verification/src/index.ts:26-132` + hierarchia profili tolerancji zależna od pary porównawczej: `same_disc_fp64_cpu_gpu` ($10^{-11}$), `fdm_fp64_vs_fp32` ($10^{-5}$), `fdm_vs_mumax3_fp32` ($5\cdot 10^{-4}$ ze skalą energii $E_{\text{scale}} = \mu_0 M_s^2 V_{\text{mag}}$), `fdm_vs_fem_converged` ($5\cdot 10^{-3}$). |
| **2** | **`series.close`** *(nowy w werdykcie)* | Podpięcie porównania całych trajektorii `series.json` pod certyfikację `physics_verdict`: względny błąd $L^2([0, T])$, błąd $L^\infty$, maksymalne opóźnienie fazowe z korelacji krzyżowej $|\Delta t_{\text{lag}}|$ oraz błąd czasu przełączenia $|\Delta t_{\text{switch}}|$ (wykrywa odwróconą skrętność precesji i dryft fazy SP4!). |
| **3** | **`field3d.close`** *(nowy)* | Certyfikacja wyników z `field3d_comparison.json`: progi dla `rel_l2_global`, `rel_l2_interior`, `linf_interior` oraz opcjonalnie `max_core_shift_nm`. |
| **4** | **`convergence.order`** *(egzekwowany)* | Egzekwowanie obserwowanego nachylenia log-log $p_{\text{obs}} \ge p_{\min}$ (np. $p_{\min} = 1.8$ dla metody rzędu 2) przy współczynniku determinacji $R^2 \ge 0.98$ i monotonicznym maleniu błędu na 3 najgęstszych siatkach/krokach (eliminuje fałszywy `passed` przy $p \le 0$!). |
| **5** | **`spectrum.peaks`** *(nowy)* | Porównanie położenia pików FMR / modów własnych $|f_n - f_{n,\text{ref}}|$, szerokości połówkowych $\Delta f_n$ oraz parametrów dopasowania relacji Kittela / Kalinikosa-Slavina. |
| **6** | **`hysteresis.metrics`** *(nowy)* | Walidacja pola koercji $H_c$, remanencji $M_r$, nasycenia, powierzchni pętli histerezy oraz symetrii gałęzi $\pm H$ (lub przesunięcia exchange-bias $H_{\text{eb}}$). |
| **7** | **`stochastic.ensemble` & `perf.regression`** *(nowe)* | Dla termiki (`Temp > 0`): test zgodności rozkładu Boltzmanna / średniej i wariancji po zespole realizacji z przedziałem ufności $99\%$. Dla wydajności: strażnik budżetu czasu kroku solvera (`ms_per_step_max_ratio <= 1.20` względem linii bazowej na tym samym `gpu_uuid`) oraz szczytowego VRAM. |

---

## 6. Pillar 5: Skalowalny Hub Produkcyjny, SQLite `012`, Strumieniowy Upload, CI/Release Gate, Auto-Reconcile, DR, RBAC i Naprawa UI/UX Portalu

### 6.1. Addytywna migracja SQLite `012_fullmagvalid_v4_platform_and_stage_recorder`

Kolejna migracja w `testlab/portal/orchestration/src/migrations.ts` (bezpośrednio po `011_multi_gpu_per_uuid_scheduling`) jest w **100% addytywna** — unika przebudowy tabeli `users` (aby nie wyzwolić `ON DELETE CASCADE` na `user_sessions` i `api_tokens`, dodając kolumnę `rbac_role` zsynchronizowaną z `role`):

```sql
-- Migration ID: 012_fullmagvalid_v4_platform_and_stage_recorder

-- 1. Trwała kolejka provisionera z oddzielnym szybkim pasem cleanup/reconcile i TTL dzierżawy
CREATE TABLE IF NOT EXISTS provision_jobs (
  job_id TEXT PRIMARY KEY,
  attempt_id TEXT REFERENCES run_attempts(attempt_id) ON DELETE CASCADE,
  node_id TEXT NOT NULL,
  lane TEXT NOT NULL CHECK (lane IN ('build_up', 'cleanup', 'reconcile', 'fast_rpc')),
  priority INTEGER NOT NULL DEFAULT 50,
  status TEXT NOT NULL DEFAULT 'queued' CHECK (
    status IN ('queued', 'claimed', 'completed', 'failed', 'cancelled')
  ),
  slot_id TEXT,
  requested_commit_sha TEXT,
  payload_json TEXT NOT NULL,
  result_json TEXT,
  error_code TEXT,
  error_detail TEXT,
  claimed_by TEXT,
  lease_expires_at TEXT,
  attempt_count INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  finished_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_provision_jobs_claim
  ON provision_jobs(node_id, lane, status, priority DESC, created_at ASC);

CREATE INDEX IF NOT EXISTS idx_provision_jobs_lease
  ON provision_jobs(status, lease_expires_at)
  WHERE status = 'claimed';

-- 2. Rejestr slotów valid-slot-1..K na węzłach wykonawczych
CREATE TABLE IF NOT EXISTS provision_slots (
  node_id TEXT NOT NULL,
  slot_id TEXT NOT NULL,
  compose_project TEXT NOT NULL,
  state TEXT NOT NULL CHECK (
    state IN ('empty', 'preparing', 'warm_idle', 'promoting_frontend', 'leased', 'resetting', 'evicting', 'quarantined_blocked')
  ),
  current_commit_sha TEXT,
  frontend_ready INTEGER NOT NULL DEFAULT 0 CHECK (frontend_ready IN (0, 1)),
  leased_attempt_id TEXT,
  leased_recorder_session_id TEXT,
  free_disk_bytes INTEGER,
  block_reason TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (node_id, slot_id)
);

-- 3. Sesje interaktywnego nagrywania UI (Mode A + Mode B)
CREATE TABLE IF NOT EXISTS ui_recorder_sessions (
  recorder_session_id TEXT PRIMARY KEY,
  scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
  base_version_id TEXT REFERENCES scenario_versions(version_id),
  mode TEXT NOT NULL CHECK (mode IN ('local_headed', 'remote_stream')),
  node_id TEXT NOT NULL DEFAULT 'local_workstation',
  slot_id TEXT,
  target_commit_sha TEXT NOT NULL,
  webgl_profile TEXT NOT NULL DEFAULT 'swiftshader' CHECK (webgl_profile IN ('swiftshader', 'nvidia_egl')),
  viewport_spec TEXT NOT NULL DEFAULT '1440x900',
  seal_modifier TEXT NOT NULL DEFAULT 'ctrl' CHECK (seal_modifier IN ('ctrl', 'alt')),
  background_tracking TEXT NOT NULL DEFAULT 'track' CHECK (background_tracking IN ('track', 'ignore_explore')),
  status TEXT NOT NULL DEFAULT 'provisioning' CHECK (
    status IN ('provisioning', 'dirty_prep', 'recording', 'saving', 'closed', 'failed')
  ),
  auto_seed_captured INTEGER NOT NULL DEFAULT 0 CHECK (auto_seed_captured IN (0, 1)),
  draft_ui_seed_json TEXT,
  draft_ui_stages_json TEXT NOT NULL DEFAULT '[]',
  custom_blocks_json TEXT NOT NULL DEFAULT '{}',
  owner_user_id TEXT NOT NULL,
  lease_expires_at TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

-- 4. Rozszerzenie werdyktu UI (GuardianSuite), wieloetapowej proweniencji, archiwizacji i katalogu Git vs Exploratory
ALTER TABLE scenarios ADD COLUMN catalog_tier TEXT NOT NULL DEFAULT 'exploratory'
  CHECK (catalog_tier IN ('exploratory', 'pr_gate', 'release_gate'));
ALTER TABLE scenarios ADD COLUMN archived_at TEXT;
ALTER TABLE scenarios ADD COLUMN archived_by TEXT;

ALTER TABLE scenario_versions ADD COLUMN ui_seed_json TEXT;
ALTER TABLE scenario_versions ADD COLUMN ui_stages_json TEXT;
ALTER TABLE scenario_versions ADD COLUMN ui_guardian_policy_json TEXT;
ALTER TABLE scenario_versions ADD COLUMN webgl_profile TEXT;

ALTER TABLE lab_runs ADD COLUMN functional_verdict TEXT;
ALTER TABLE lab_runs ADD COLUMN visual_hygiene TEXT
  CHECK (visual_hygiene IS NULL OR visual_hygiene IN ('clean', 'warning', 'failed', 'not_applicable'));
ALTER TABLE lab_runs ADD COLUMN guardian_summary_json TEXT;

ALTER TABLE run_attempts ADD COLUMN functional_verdict TEXT;
ALTER TABLE run_attempts ADD COLUMN visual_hygiene TEXT
  CHECK (visual_hygiene IS NULL OR visual_hygiene IN ('clean', 'warning', 'failed', 'not_applicable'));
ALTER TABLE run_attempts ADD COLUMN guardian_summary_json TEXT;
ALTER TABLE run_attempts ADD COLUMN stages_provenance_json TEXT;
ALTER TABLE run_attempts ADD COLUMN fem_gpu_receipt_json TEXT;

-- 5. Zespołowy RBAC, zasada dwóch par oczu, wygasanie tokenów i dziennik audytu bezpieczeństwa
ALTER TABLE users ADD COLUMN rbac_role TEXT NOT NULL DEFAULT 'member'
  CHECK (rbac_role IN ('viewer', 'member', 'scientific_reviewer', 'admin'));
UPDATE users SET rbac_role = role;

ALTER TABLE api_tokens ADD COLUMN expires_at TEXT;

CREATE TABLE IF NOT EXISTS scientific_reviews (
  review_id TEXT PRIMARY KEY,
  scenario_id TEXT NOT NULL REFERENCES scenarios(scenario_id) ON DELETE CASCADE,
  version_id TEXT NOT NULL REFERENCES scenario_versions(version_id) ON DELETE CASCADE,
  review_kind TEXT NOT NULL CHECK (review_kind IN ('criteria_change_approval', 'exploratory_fidelity_waiver')),
  author_user_id TEXT NOT NULL,
  reviewer_user_id TEXT NOT NULL CHECK (reviewer_user_id <> author_user_id),
  rationale TEXT NOT NULL,
  diff_hash TEXT NOT NULL,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS security_audit_log (
  audit_id INTEGER PRIMARY KEY AUTOINCREMENT,
  actor_kind TEXT NOT NULL CHECK (actor_kind IN ('user', 'api_token', 'system')),
  actor_id TEXT NOT NULL,
  action TEXT NOT NULL,
  target_type TEXT NOT NULL,
  target_id TEXT,
  ip_address TEXT,
  metadata_json TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_security_audit_created
  ON security_audit_log(created_at DESC);

-- 6. Indeks pokrywający dla szybkiej paginacji kursorowej GET /api/runs
CREATE INDEX IF NOT EXISTS idx_lab_runs_cursor
  ON lab_runs(created_at DESC, lab_run_id DESC);
```

### 6.2. Ochrona pętli zdarzeń SQLite (`< 15 ms`), niemutowalność `package_sha256` i strumieniowy upload binarny

1. **Eliminacja katastrofalnego N+1 na `GET /api/runs` oraz `listScenarioCampaigns` (`store.ts:2444-2582, 3605-3632, 12774-12785`):**
   - `GET /api/runs` przyjmuje parametry `limit` (domyślnie `50`, maks. `200`), `cursor` (`<created_at>|<lab_run_id>`), `scenario_id`, `campaign_id`, `status` oraz `view=summary|full` (domyślnie `summary`).
   - W trybie `summary` (używanym przez `QueueView`, `BottomDock` i kafelki historii) hydracja pobiera `50` wierszy `lab_runs` w **1 zapytaniu**, a powiązane najnowsze próby i ich podsumowania w **3 wsadowych zapytaniach `WHERE attempt_id IN (...)`** (pomijając pełne listy wszystkich plików artefaktów i pojedynczych przypadków testowych do czasu wejścia w szczegóły `GET /api/runs/:id`). Czas obsługi spada z kilku sekund (>17 500 zapytań przy 2 500 runach i błędów `HTTP 502` przy 750 runach na żywo!) do **`< 6 ms`**.
2. **Buforowane odświeżanie `last_seen_at` / `last_used_at` (`Write Amplification Fix`):**
   - `resolveUserSession` (`store.ts:9221`) oraz `resolveApiToken` (`store.ts:9374`) zapisują znacznik czasu w mapie RAM `pendingActivityTouches: Map<string, string>` i spłukują go pojedynczą transakcją wsadową raz na **`60 s`** (oraz podczas czystego zamknięcia procesu `SIGTERM`/`SIGINT`), eliminując kilkadziesiąt transakcji zapisu WAL na sekundę w stanie spoczynku.
   - Równocześnie `oracle_result_cache` przestaje kopiować wielomegabajtowe `series_json` do kolumny `TEXT` SQLite — przechowuje ścieżkę i `sha256` do pliku na dysku `artifacts/oracle-cache/<oracle_cache_key>/series.json`.
3. **Przywrócenie kryptograficznej niemutowalności `artifacts/packages/<package_sha256>/`:**
   - Metoda `persistCampaignScriptInternal` (`store.ts:1183-1298, 12587`) **nigdy więcej nie zapisuje plików do `artifacts/packages/<package_sha256>/`**. Wygenerowane dla kampanii warianty i punkty sweepu trafiają wyłącznie do `artifacts/campaigns/<campaign_id>/variants/<node_id>.py` z własnym `effective_script_sha256` zapisywanym na próbie.
4. **Strumieniowy binarny upload artefaktów (`< 4 MiB` stałego RAM) + higiena `trace.zip`:**
   - Nowy endpoint `PUT /api/workers/attempts/:id/artifacts-stream?path=<rel>&role=<role>` z nagłówkami `Content-Type: application/octet-stream` oraz `X-Content-Sha256: <hex>`:
     - używa `await pipeline(req, sha256PassThrough, createWriteStream(stagingTmpPath))` z twardym limitem rozmiaru strumienia (`512 MiB` dla archiwów diagnostycznych, `64 MiB` dla pojedynczych plików raportowych), bez ładowania bufora i bez kodowania Base64 w RAM!
     - po zakończeniu strumienia weryfikuje zgodność obliczonego `sha256` z `X-Content-Sha256`, wykonuje atomowy `renameSync(stagingTmpPath, finalArtifactPath)` i rejestruje wiersz w `attempt_artifacts`.
   - Domyślny tryb śledzenia Playwrighta w `PlaywrightUiExecutor` (`workers/ui/src/index.ts:680`) zostaje zmieniony z `trace: "on"` na **`trace: "retain-on-failure"`** (z opcją wymuszenia `"on"` w pojedynczym uruchomieniu debugowym).

### 6.3. Autorytatywna bramka CI i Release Gate oraz podział katalogu `Git-Backed` vs `Exploratory`

1. **Naprawa blokad protokołu CI (`ci:ingest`, `GET /api/ci/runs/:id`, `tickSchedules`):**
   - `TestLabStore.createApiToken` (`store.ts:9285-9295`) dodaje `"ci:ingest"` oraz `"ui:recorder"` do `validScopes`.
   - `GET /api/ci/runs/:id` (`server.ts:2450-2487`) sprawdza kolejno: `store.getPipelineRun(ciId)` → **`store.getSuiteRun(ciId)`** → `store.getRun(ciId)`, zwracając pełny licznik `{ kind: "suite", id, status, verdict, total_count, passed_count, failed_count, incomplete_count, visual_hygiene_warnings }`.
   - `tickSchedules` (`store.ts:8914-9030`) rozwiązuje `target_ref_kind = "latest_remote_master"` względem zsynchronizowanego SHA w `remote_refs` (wymuszając świeży `git ls-remote origin refs/heads/master`, gdy wpis ma `> 5 min`), dzięki czemu nocne harmonogramy zawsze testują najnowszy commit `master` na czystym slocie `valid-slot-<k>`.
   - `GitHubRemoteSyncer` przy obcięciu GitHub Compare API (`>= 300` plików) wstawia zadanie `provision_jobs(lane = 'fast_rpc', payload_json = { rpc_kind: 'git_diff_files', base_sha, head_sha })` odbierane wychodzącym long-pollingiem przez `fullmag-provisioner` (`git diff --name-only <base>..<head>`), eliminując fałszywe `unknown` przy dużych PR-ach bez otwierania żadnego portu przychodzącego za NAT/WSL. Równocześnie domyślne reguły `DEFAULT_WATCH_PATHS_BY_AREA` (`testlab/portal/orchestration/src/impact.ts:13-39`) zostają zawężone do faktycznych zależności danego toru (np. zmiany w `crates/fullmag-session/**` nie unieważniają badań czystego kernela `fdm_gpu`).
2. **Rozdział `catalog_tier` (`release_gate` / `pr_gate` w Git vs `exploratory` w Hubie) i likwidacja atrap:**
   - `syncDeclarativeCatalog` (`store.ts:13605-13739`) **odmawia oznaczenia scenariusza jako `qualified` lub `active`**, jeżeli w repozytorium brakuje fizycznego katalogu `testlab/adapters/fullmag-scenarios/<id>/`, pliku wejściowego (`scenario.py` / `scenario.spec.ts` / `reference.mx3`) lub wymaganych skrótów `sha256` referencji. Brak pliku kończy test kontraktowy `testlab-contracts.yml` błędem w CI!
   - Cztery puste atrapy w `testlab/catalog/repo-suites.json` zostają zastąpione prawdziwymi, wykonywalnymi pakietami:
     - `mumag-sp4` (jeden wielowariantowy scenariusz v3/v4 obejmujący wszystkie 4 tory: `fdm_cpu`, `fdm_gpu`, `fem_cpu`, `fem_gpu` z walidacją `series.close` oraz `field3d.close` stanu zrelaksowanego S-state i przełączenia),
     - `mx3-demagcube` (wyeksportowany z lokalnej bazy produkcyjnej do repozytorium Git z pełną walidacją 4 torów i `field3d.close`),
     - `fullmag-control-room-smoke` (istniejący pakiet na dysku podpięty pod `repo-suites.json` z `GuardianSuite` `full_matrix`).
   - W portalu badania tworzone interaktywnie przez użytkowników otrzymują domyślnie `catalog_tier = "exploratory"`. Przycisk **`Eksportuj jako PR do Git`** w nagłówku badania generuje kompletną paczkę katalogową (`testlab/adapters/fullmag-scenarios/<id>/**` + wpis w `repo-suites.json`) gotową do pobrania lub bezpośredniego otwarcia gałęzi/PR przez API GitHub, awansując badanie do `pr_gate` lub `release_gate` po przeglądzie kodu.
3. **Podpisany `ReleaseQualificationReceipt.v1` w `.github/workflows/release.yml`:**
   - Przed publikacją paczek wydawniczych `release.yml` wywołuje `POST /api/ci/release-qualification/verify` z `{ git_commit: $GITHUB_SHA, source_snapshot_sha256 }`.
   - Hub sprawdza, że każdy scenariusz o `catalog_tier = "release_gate"` posiada na dokładnie tym `executed_commit_sha` (`target_dirty = 0`, `commit_mismatch = 0`) aktualny wynik `verdict = "passed"`, `fidelity_status = "verified"` (pokrywający wszystkie 4 tory obliczeniowe) oraz `visual_hygiene IN ("clean", "warning")` dla testów UI Control Room.
   - Po spełnieniu warunków Hub wystawia podpisany kluczem HMAC-SHA256 / Ed25519 dokument `release-qualification-receipt.json` (oraz eksportowalny **Compliance / Publication Dossier ZIP** dla klientów i załączników publikacji naukowych), dołączany do artefaktów GitHub Release. Brak kwitu blokuje wydanie fail-closed.

### 6.4. Automatyczne odzyskiwanie kart GPU (`held_reconciling`), Retencja GC, Alerty i Disaster Recovery

1. **Auto-Reconciler dla `held_reconciling` (`ReconcileSupervisorLoop` co `30 s`):**
   - Pętla w Hubie wyszukuje wszystkie rezerwacje w stanie `held_reconciling` (`store.ts:3919-3968`) i wystawia priorytetowe zadanie `provision_jobs(lane = 'reconcile')` dla właściwego `node_id` oraz `gpu_uuid`.
   - Provisioner / `runner-solver` zatrzymuje kontener lub grupę procesów danej próby, wywołuje `nvidia-smi --id=<gpu_uuid> --query-compute-apps=pid --format=csv,noheader` potwierdzając **zero aktywnych procesów obliczeniowych** z tej próby, odpina licznik referencji sieci i wysyła potwierdzenie `POST /api/provisioner/reconcile/:attempt_id/confirm-clean`.
   - Hub automatycznie zwalnia rezerwację GPU (`status = 'released'`) i wznawia kolejkę! Jeżeli ta sama fizyczna karta `gpu_uuid` ulegnie `3` kolejnym błędom `Xid` / `CUDA_ERROR_ECC` / zawieszeniu sterownika, kwarantannuje wyłącznie tę jedną kartę (`gpu_quarantined`) i wysyła natychmiastowy alert Webhook (Slack / Discord / Teams / e-mail) — również dla powtarzających się `infra_error` / `timed_out` na `master` oraz wygasłych węzłów `offline`.
2. **Bezpieczny rollback migracji SQLite w `update-hub.ps1` oraz atomowy `backup-restore.mjs`:**
   - W `testlab/deploy/windows/update-hub.ps1` **przed** uruchomieniem nowej wersji `app-next` (która aplikuje migracje SQLite przy starcie!) skrypt wykonuje spójną kopię bazy `VACUUM INTO 'F:\FullMagValid\backups\pre-update-<timestamp>.sqlite'` oraz zapisuje aktualny numer migracji. Jeżeli `app-next` nie przejdzie testu zdrowia HTTP i nastąpi rollback kodu do `app-current`, skrypt automatycznie odtwarza bazę sprzed nieudanej migracji!
   - `testlab/deploy/backup-restore.mjs` zakłada blokadę wyłączną (odmawiając nadpisania pliku `.sqlite` przy żywym procesie Huba), generuje manifest `backup-manifest.json` ze skrótami SHA-256 bazy i referencyjnych pakietów oraz wspiera harmonogram codziennych kopii zapasowych Windows Task Scheduler.
3. **Polityka retencji i Garbage Collection (`RetentionGcLoop` — domyślnie dry-run z progami):**
   - Artefakty i logi prób `exploratory` nieprzypiętych do wydań/publikacji podlegają automatycznej rotacji po `30 dniach` (z zachowaniem lekkich wierszy metryk `attempt_numeric_metrics` dla wykresów trendów!). Próby powiązane z `release_gate`, aktywnymi zgłoszeniami GitHub Issues oraz ręcznie przypięte (`pinned = 1`) są chronione bezterminowo.

### 6.5. Zespołowy RBAC, Zasada Dwóch Par Oczu, Archiwizacja i Odnowione CLI `@testlab/cli` v4

1. **Cztery role RBAC + reguła zachowania roli przy logowaniu OAuth (`upsertGitHubUser`):**
   - Zmienna `FULLMAGVALID_ADMIN_USERS` (lista loginów GitHub) oraz panel administracyjny w UI pozwalają przypisywać w `users.rbac_role` role `viewer` (tylko odczyt), `member` (tworzenie szkiców, nagrywanie UI, uruchamianie kampanii), `scientific_reviewer` (zatwierdzanie zmian tolerancji i przegląd fizyczny) oraz `admin`.
   - **Niezmiennik synchronizacji `users.rbac_role` ↔ `users.role` w `upsertGitHubUser`:** jeśli login znajduje się w `FULLMAGVALID_ADMIN_USERS` (lub jest właścicielem repozytorium bootstrap), `rbac_role` jest podnoszone do `'admin'`. W przeciwnym razie dla istniejącego użytkownika kolejne logowania GitHub OAuth **zachowują dotychczasowe `users.rbac_role`** (nigdy nie nadpisując `'scientific_reviewer'` ani `'viewer'` z powrotem na `'member'`), natomiast historyczna kolumna `users.role` (`CHECK (role IN ('admin', 'member'))` z migracji `007`) jest utrzymywana jako deterministyczna projekcja `CASE WHEN rbac_role = 'admin' THEN 'admin' ELSE 'member' END`.
2. **Zasada dwóch par oczu (`Four-Eyes Principle` w `activateScenarioVersion`, `store.ts:7524`):**
   - Gdy nowa wersja zmienia kryteria akceptacji lub poluzowuje `atol`/`rtol` (`diff.criteria_changed === true`) na scenariuszu `pr_gate` lub `release_gate`, aktywacja wymaga rekordu w tabeli `scientific_reviews` podpisanego przez użytkownika o roli `scientific_reviewer` lub `admin` **różnego od autora wersji** (`reviewer_user_id !== author_user_id`).
3. **Zakaz niszczącego `DELETE` historii dowodowej + `security_audit_log` + rate-limiting:**
   - `DELETE /api/scenarios/:id` zostaje wycofany dla ról poniżej `admin` i całkowicie zablokowany dla scenariuszy `catalog_managed` oraz scenariuszy posiadających jakiekolwiek historyczne uruchomienia kwalifikacyjne; w jego miejsce pojawia się odwracalny `POST /api/scenarios/:id/archive` (`archived_at`, `archived_by`).
   - Każda operacja wrażliwa (wystawienie/unieważnienie tokenu `fmv_...`, zmiana roli, archiwizacja, zatwierdzenie kryteriów, start sesji rejestratora, ręczny reconcile) zapisuje nieusuwalny rekord w `security_audit_log`. Tokeny `fmv_...` otrzymują obowiązkowe `expires_at` (domyślnie `90 dni`, maks. `365 dni`), a endpointy uwierzytelniania i wyzwalania kampanii otrzymują lekki in-memory token-bucket rate limiter.
4. **Modernizacja `@testlab/cli` do v4 (`testlab/authoring/cli/`):**
   - Pełna obsługa `FMV_TOKEN` / `--token` (`Authorization: Bearer fmv_...`), pobieranie pełnego drzewa plików przez `GET /api/versions/:id/files` przy `testlab pull <scenario-id>` (koniec nadpisywania kodu pustym stubem!), walidacja pełnego schematu v3/v4 (`reference.mx3`, `observables.py`, `ui_stages[]`, `field3d.close`) oraz nowe komendy `testlab ui record <id>` (Mode A) i `testlab ui compile <dir>`.

### 6.6. Kompletna naprawa błędów danych na żywo (`mx3-demagcube`), UX Authoringu oraz WCAG 2.2 AA w Portalu

Poniższa tabela mapuje **każdy** defekt wykryty w kodzie oraz podczas inspekcji żywej instancji produkcyjnej (`docs/audits/2026-12-12-fullmagvalid-ui-ux-and-authoring-audit.md`) na dokładną naprawę w `testlab/portal/`:

| Defekt | Dokładna przyczyna i specyfikacja naprawy w `testlab/portal/` |
| :--- | :--- |
| **1. Etykieta `"CPU"` na wierszach przebiegów GPU z `1.31–1.75 GiB` VRAM (`mx3-demagcube`)** | Naprawić mapowanie urządzenia w `testlab/portal/orchestration/src/store.ts:12974, 12994-12995` oraz `testlab/portal/web/src/components/ConvergenceChartsView.tsx:875, 921-938`: odczytywać `attempt.resolved_solver_spec?.device ?? (attempt.confirmed_gpu_uuid \|\| attempt.allocated_gpu_uuid ? "gpu" : null) ?? attempt.requested_solver_spec?.device ?? attempt.device`, wyświetlając model karty (`RTX ...` / `GPU`) i nigdy nie podstawiając domyślnego `"cpu"` dla przebiegów GPU. |
| **2. Ucięta etykieta `"Baza A ( run:run_ )"` i wisząca kropka `"· 2026-12-11"`** | W `testlab/portal/web/src/components/CheckoutHistoryTab.tsx:525-526` formatować selektory porównania A/B bez podwójnego prefiksu `run:run_` jako `"Baza A · fdm_gpu · 02b0677 (#8f3a)"` z pełnym `title`; w `ScenarioHistoryTab.tsx:276-278, 303-305` pomijać separator `"·"` przy pustym polu poprzedzającym. |
| **3. Sprzeczny baner regresji `02b0677f` (`PASS` + `FAIL` na tym samym commicie)** | W `testlab/portal/orchestration/src/store.ts:10331-10416` odfiltrować przebiegi wyroczni `solver_engine === "mumax3"` od przebiegów wariantów `fullmag` podczas agregacji regresji po commicie oraz zawęzić baner do aktualnego `(scenario_id, variant_key, branch_ancestry)`. |
| **4. Rozjazd świeżości `4 vs 0`, `"Zablokowane przez planner: 0"` vs `3`, duplikat pigułki `eos` i połykanie `HTTP 502`** | 1) Ujednolicić predykat świeżości między lewą szyną (`App.tsx:1880`) a `RegressionMatrixView.tsx:81-134`. 2) W `App.tsx:418-420` nie połykać błędów `HTTP 502` w `loadScenarioDetail` — wyświetlać baner ponowienia z zachowaniem poprzedniego stanu, a w `App.tsx:583`, `LeftNavigationPanel.tsx:464-508` i `QueueView.tsx:128-242` przejść na stronicowane `GET /api/runs?limit=50` zamiast renderowania wszystkich 750+ wierszy w DOM. 3) Zsynchronizować licznik blokad plannera (`study-codegen.ts:3140-3200`) i usunąć duplikację pigułek węzła `eos` w `StudyWizard.tsx:1542-1557, 2036-2069`. |
| **5. Zdławienie pionowe `< 200 px` na `1440×900` i pionowe układanie edytorów `"Obok siebie"` (`4776 px`)** | 1) Skondensować `.tl-studio-header` do pojedynczego paska `44 px` (z selektorem **`Cel: origin/master ▾`** i przyciskiem CTA **`Uruchom`** — naprawa **F-12**), zastąpić `~230 px` baner `<FreshnessBadge>` kompaktowym jednowierszowym paskiem `32 px` i domyślnie zwijać `BottomDock` do `32 px`, gwarantując **`>= 580 px`** wysokości roboczej na `1440×900`. 2) W `testlab/portal/web/src/styles/testlab.css:3484-3488` obniżyć próg `@container study-stage` dla widoku 2-kolumnowego edytorów z `780 px` do `620 px` (na `1440×900` z otwartymi panelami bocznymi scena ma `~712 px`, co dziś fałszywie wymusza układ pionowy!). |
| **6. Kasowanie `scenario.spec.ts` / pakietu przy `Nowa wersja` i brak studia UI (`F-01`, `F-03`)** | 1) W `store.ts:createScenarioVersion` przy braku `package_files` w żądaniu dziedziczyć niemutowane pliki z `base_version_id`. 2) Dla `mode === "ui"` zastąpić fizyczny widok `.mx3` dedykowanym **`UI Stage Studio`**: lista etapów `ui_stages[]`, podgląd `Stage 0 (Auto-Seed)`, edytor CodeMirror z kolorowaniem **TypeScript** (`@codemirror/lang-javascript` z `{ typescript: true }`), podgląd mapy ciepła `GuardianSuite` oraz dwa przyciski startu nagrywania: **`Nagrywaj tutaj (Mode B)`** i **`Nagrywaj lokalnie 60 FPS (Mode A)`**. |
| **7. Utrata fokusu co znak w tabeli kryteriów (`F-02`) oraz walka z Backspace / kasowanie `.mx3` (`F-11`)** | 1) Nadać wierszom `EditableAssertionRow` stabilny identyfikator `_rowKey` (`<tr key={row._rowKey}>`). 2) Wprowadzić wspólny komponent `NumericDraftInput` (bufor tekstowy zatwierdzany na `onBlur`/`Enter`) we wszystkich polach Airboxa, powtórzeń i tolerancji. 3) Edycja `reference.mx3` oznacza kryteria wyekstrahowane jako `wymaga synchronizacji` zamiast wywoływać niszczące `discardSourceCriteria()`. 4) Dodać zakładkę `observables.py`, kolumnę `rtol` i wybór integratora w `StudyWizard`. |
| **8. Odwrócona semantyka kolorów alertów (`F-04`) i błędy kontrastu WCAG AA `1.43:1` (`F-05`)** | 1) Zmienić `bannerNotice` w `App.tsx` na `{ text, tone: "ok" \| "warn" \| "danger" }` z `role={tone === "danger" ? "alert" : "status"}` i zdefiniować `.tl-alert--warn` oraz `.tl-alert--info` w `testlab.css`. 2) Zastąpić surowe hexy `#fbbf24`, `#4ade80`, `#38bdf8`, `#f87171` w `.tl-run-state-badge--*`, `.tl-matrix-cell--*` i `SweepDagGraph.tsx` tokenami semantycznymi `var(--fm-*-text)` oraz `var(--fm-text-inverse)` na pełnym tle `--fm-danger`, podnosząc kontrast w obu motywach Mocha i Latte do **`>= 4.8:1`**. |
| **9. Dostępność formularzy, pułapka `Tab` w CodeMirror, modale i tabele (`F-06`, `F-07`, `F-15`)** | 1) Powiązać wszystkie `<label htmlFor>` i dodać `aria-label` na przyciskach ikonowych (`RefreshCw`), wyszukiwarce `Ctrl+K` i komórkach tabeli kryteriów. 2) W `FullmagCodeEditor` wyłączyć `indentWithTab` dla `readOnly` i obsłużyć `Escape` do opuszczenia edytora. 3) Zamienić klikalne `<tr onClick>` w `QueueView`, `BottomDock` i `CheckoutHistoryTab` na dostępne klawiaturowo `<button>` w pierwszej kolumnie, przenieść `ApiTokensModal` i `HubUpdateModal` na natywny `<dialog>.showModal()`, zmienić `<svg role="img">` w `SweepDagGraph` na `role="group"`, dodać obsługę strzałek w `CommandPalette` oraz podpiąć `useToolbarRovingFocus` do pasków `role="tablist"`. |
| **10. Responsywność `< 900 px`, cele dotykowe `44×44 px` i zachowanie deep-linków OAuth (`F-08`, `F-09`, `F-10`, `F-13`, `F-14`)** | 1) Poniżej `900 px` przełączyć boczne panele w nakładkowe szuflady (`position: fixed`) i zwinąć akcje nagłówka do menu, likwidując sztywne minimum `432 px` / `626 px`. 2) Dodać `@media (pointer: coarse)` powiększające cele dotykowe do `>= 44×44 px`. 3) W `<GitHubAuthGate>` przekazywać `?return_to=${encodeURIComponent(location.pathname + location.search)}`, w katalogu dodać `Pokaż wszystkie (${N})`, zsynchronizować `?version=` i `?campaign=` w URL, dodać przycisk `← Wróć do badania` w `RunPipelineView`, zaktualizować stare nazwy zakładek w komunikatach oraz usunąć martwy `CommandRibbon.tsx`. |

---

## 7. Co Pozostaje w Gestii Buildera (What's Left to the Builder)

Aby wykonawca planu implementacyjnego miał pełną jasność co do granic swobody inżynieryjnej:

1. **Kontrakty nienegocjowalne (zamrożone niniejszą specyfikacją):**
   - Schemat migracji SQLite `012_fullmagvalid_v4_platform_and_stage_recorder`, nazwy kolumn i ograniczenia `CHECK`.
   - Cykl życia slotów `valid-slot-1..K` wywołujący wyłącznie oficjalne `fullmag_storage.py register --repo-root ... --task-id ... --owner fullmagvalid --purpose ...` oraz `worktree_lifecycle.py close --repo-root ... --task-id ... --owner fullmagvalid --purpose ... --remove-worktree --allow-unmerged` (bez `git --force`), rozróżnienie `frontend_ready` (`WARM_IDLE -> PROMOTING_FRONTEND`) oraz licznik referencji `docker network connect/disconnect`.
   - Protokół `Ctrl + Click` → `Stage` ze zrzutem `Stage 0 (Auto-Seed)` przed wykonaniem pierwszego kliknięcia, przełącznikami `[Ctrl+Klik | Alt+Klik]` oraz `[Tło: Śledź | Eksploracja (ignoruj)]`, schematem YAML `ui_stages[]` i zachowaniem bloków `// @testlab-custom-start:<stage_id>`.
   - Pięć silników `GuardianSuite` z podanymi progami liczbowymi i trójstanową osią `visual_hygiene: "clean" | "warning" | "failed"`.
   - Integracja importera AST `packages/fullmag-py/src/fullmag/importers/mx3/`, bramka fail-closed `blocked_by_fidelity`, weryfikacja `FemGpuExecutionReceipt.v1`, sprzężone skalowanie Airboxa $R_{\text{air}}(s_k) = R_{\text{air},0} s_k^\beta$ oraz lokalne na workerze porównanie 3D `field3d.close` bez wysyłania surowych chunków `.zarr`.
   - Paginacja kursorowa `GET /api/runs`, strumieniowy `PUT .../artifacts-stream` (`< 4 MiB` RAM), niemutowalność `artifacts/packages/<package_sha256>/`, podpisany `ReleaseQualificationReceipt.v1` w `release.yml`, auto-reconcile GPU `held_reconciling`, rollback SQLite w `update-hub.ps1` oraz naprawa wszystkich pozycji tabeli 6.6.
2. **Decyzje wewnętrzne pozostawione Builderowi:**
   - Wewnętrzny podział plików pakietu `@testlab/ui-recorder` (np. osobny pakiet workspace'owy `testlab/workers/ui-recorder/` vs moduł w `testlab/workers/playwright/src/recorder/`).
   - Wybór kodeka transportu obrazu w **Mode B**: podstawowy, bezstratny protokolarne strumień CDP `Page.startScreencast` (`JPEG quality=82` z dynamicznym throttlingiem ACK klatek po WSS, który nie wymaga dodatkowych binariów WebRTC ICE/TURN za firewallem Windows) z opcjonalnym rozszerzeniem WebRTC na LAN.
   - Dokładna dekompozycja wewnętrznych komponentów React w `UI Stage Studio` i `RightInspectorPanel` (przy zachowaniu 8-slotowego języka wizualnego `.fm-inspector` oraz tokenów Catppuccin Mocha/Latte).

---

## 8. Fazowy Plan Wdrożenia i Bramki Weryfikacji (Milestones M1–M5)

Praca implementacyjna dzieli się na **5 uporządkowanych zależnościowo kamieni milowych** (każdy kończy się zielonymi testami jednostkowymi, kontraktowymi i dowodem runtime na izolowanym worktree):

1. **Milestone M1 — Fundament Huba v4, SQLite `012`, Skalowalność, Bezpieczeństwo i Naprawa Protokołu CI:**
   - Migracja `012`, paginacja kursorowa `GET /api/runs` + wsadowa hydracja, buforowanie `last_seen_at`/`last_used_at`, niemutowalne `artifacts/campaigns/<id>/`, strumieniowy `PUT .../artifacts-stream`, naprawa `ci:ingest` + `getSuiteRun` + `tickSchedules`, RBAC + zasada dwóch par oczu + `archive` + `security_audit_log`, snapshot/rollback SQLite w `update-hub.ps1` oraz auto-reconcile `held_reconciling`.
   - *Bramka weryfikacji M1:* benchmark `10 000` zsyntetyzowanych `lab_runs` w SQLite (`GET /api/runs?limit=50` `< 10 ms`), test strumieniowego uploadu `256 MiB` przy zużyciu RSS delta `< 16 MiB`, testy bezpieczeństwa RBAC/4-eyes/rollbacku migracji.
2. **Milestone M2 — Zero-Leak Slot Provisioner (`valid-slot-1..K`), Playwright `1.65.2` Dual-WebGL i `FullmagV2UiTargetObserverAdapter`:**
   - Kolejka `provision_jobs` z szybkim pasem `cleanup`, pula `valid-slot-1..K` z `fullmag_storage.py register` i `worktree_lifecycle.py close`, refcount sieci Multi-GPU, seedowanie `.py`/`.fms`/`empty_workspace` + strażnik sesji dewelopera, aktualizacja `runner-ui` do Playwright `1.65.2` (`init: true`, SwiftShader / NVIDIA EGL), 5-Gate Readiness oraz `FullmagV2UiTargetObserverAdapter`.
   - *Bramka weryfikacji M2:* wykonanie pełnego scenariusza `interface_and_solver` na żywym kontenerze Fullmag z `verdict: "passed"`, prawdziwym `target_execution_id = "${session_id}:${run_id}"`, a następnie potwierdzenie `0` osieroconych kontenerów/wolumenów/worktree oraz równoległego biegu 2 GPU bez zerwania sieci.
3. **Milestone M3 — Pięciosilnikowy `GuardianSuite` (`visual_hygiene`) oraz Pełna Naprawa UI/UX i WCAG 2.2 AA Portalu:**
   - Wdrożenie 5 silników `GuardianSuite` w `@testlab/playwright` z generatorem map ciepła PNG i trójstanowym `visual_hygiene`, naprawa wszystkich błędów z Tabeli 6.6 (`mx3-demagcube` GPU badge, `Baza A`, wysokość robocza `>= 580 px` na `1440×900`, kontrast Latte/Mocha `>= 4.8:1`, alerty, dostępność klawiaturowa/ARIA, zachowanie plików przy `Nowa wersja`, responsywność `< 900 px`).
   - *Bramka weryfikacji M3:* sam portal FullMagValid oraz Control Room przechodzą pełny przebieg `GuardianSuite` (`full_matrix`: 5 rozdzielczości × 2 motywy) z wynikiem `visual_hygiene === "clean"` (zero znalezisk `failed`).
4. **Milestone M4 — Zunifikowany Rejestrator Etapów UI (`Ctrl + Click` Stage Recorder Mode A + Mode B) i Kompilator `ui_stages[]`:**
   - Haki `window.__FULLMAG_TEST_HOOKS__` w Control Room, `FullmagRecorderAgent`, `StageRecorderRail`, zrzut `Stage 0 (Auto-Seed)` przed pierwszym kliknięciem, obsługa `NumericDraftInput` / CodeMirror 6 / picking'u 3D WebGL, automatyczne bariery API v2, `compileUiStagesToPlaywrightSpec()` z zachowaniem bloków `@testlab-custom`, `UI Stage Studio` w portalu (Mode B WSS screencast + Mode A w `@testlab/cli` v4).
   - *Bramka weryfikacji M4:* nagranie wieloetapowego testu Control Room (przygotowanie na brudno → `Ctrl+Click` `Stage 1` w Inspectorze → `Stage 2` siatka FEM → `Stage 3` solver + wykres), kompilacja do `.spec.ts` (zero `waitForTimeout`) i powtarzalne `3× PASS` w `runner-ui`.
5. **Milestone M5 — Rygor Naukowy 4 Torów, Importer AST `.mx3`, `field3d.close` (`OVF 2.0 ↔ Zarr`) i Autorytatywny Release Gate:**
   - Mostek CLI do `packages/fullmag-py/src/fullmag/importers/mx3/`, bramka `blocked_by_fidelity`, weryfikacja `FemGpuExecutionReceipt.v1` i `stages_provenance[1..N]`, naprawa `fdm_multilayer`, sprzężone skalowanie Airboxa $R_{\text{air}}(s_k)$, adaptery 13 rodzin `StudyIR`, lokalny komparator `field3d.close` + 7 walidatorów fizycznych, wymiana atrap w `repo-suites.json` na pełne badania (`mumag-sp4`, `mx3-demagcube`, `fullmag-control-room-smoke`), akcja `Eksportuj jako PR do Git` oraz wpięcie `ReleaseQualificationReceipt.v1` w `.github/workflows/release.yml` i `ci-required.yml`.
   - *Bramka weryfikacji M5:* pełna kampania 4 torów (`fdm_cpu`, `fdm_gpu`, `fem_cpu`, `fem_gpu`) + `MuMax3 Oracle` z certyfikowanym `series.close`, `field3d.close` i `convergence.order` ($p \ge 1.8$) oraz wygenerowanie i weryfikacja podpisanego `ReleaseQualificationReceipt.v1`.
