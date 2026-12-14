# Tryb zdalny (`remote` / `remote-controlled`), serwerowa przeglądarka plików, zapis/otwieranie projektów `.fms` i upload plików do katalogu sesji (Podejście A)

**Data:** 2026-12-14
**Status:** Draft — do akceptacji przed planem implementacji
**Gałąź / Worktree:** `antigravity/remote-mode-files-and-projects` (`/home/kkingstoun/git/fullmag/worktrees/remote-mode-files-and-projects`, baza `0f4f40285d`)
**Powiązane ADR i specyfikacje:**
- `docs/adr/0033-project-document-host-save-bridge.md` (**wymaga ograniczonej poprawki — patrz §3.1**)
- `docs/adr/0038-file-backed-archive-import.md`
- `docs/adr/0039-project-workspace-without-runtime-session.md`
- `docs/adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md`
- `docs/superpowers/specs/2026-12-01-multi-session-and-remote-api-design.md`
- `docs/design/start-screen/docs/07-workspace-database.md`

---

## 1. Intencja i kontekst (migracja na PCSS)

FullMag przechodzi migrację z architektury wyłącznie lokalnej (desktop Tauri + loopback `fullmag-api` współdzielące ten sam dysk) na architekturę obsługującą zdalne serwery obliczeniowe HPC/PCSS (w tym infrastrukturę MicroLab / `amucontainers.zfns.eu.org`) w **dwóch równoważnych topologiach zdalnych**:

1. **Zdalny serwer WebUI + API (`server_mode = "remote"`):** `fullmag-api` (oraz opcjonalnie statyczny bundle Control Room lub reverse proxy Next.js) działa bezpośrednio na serwerze PCSS, a użytkownik otwiera interfejs w przeglądarce przez HTTPS (często pod prefiksem ścieżki, np. `https://www.amucontainers.zfns.eu.org/@user/fullmag/backend_1`, z uwierzytelnianiem OAuth cookie lub `Authorization: Bearer`).
2. **Zdalnie sterowany backend headless (`server_mode = "remote-controlled"`):** `fullmag-api` działa jako bezinterfejsowy serwer obliczeniowy na PCSS (bez serwowania WebUI), a użytkownik łączy się z nim ze swojej lokalnej aplikacji desktopowej Tauri lub lokalnej przeglądarki przez kartę zdalną (**Remote Tab**, `RemoteBackendWorkspaceHost`).

### Podstawowy niezmiennik trybu zdalnego

> **W trybach `remote` i `remote-controlled` backend nigdy nie zakłada dostępu do systemu plików klienta, a klient (w tym desktop Tauri połączony ze zdalnym backendem) nigdy nie uruchamia natywnych systemowych okien dialogowych OS w celu czytania/zapisywania ścieżek serwera.**
> Całe przeglądanie plików, otwieranie/zapisywanie projektów `.fms`, odczyt skryptów `.py` oraz wybór katalogów danych odbywa się **wyłącznie wewnątrz jawnej przestrzeni danych serwera (`DataRootPolicy`)**. Przenoszenie plików między komputerem użytkownika a serwerem (np. wgranie `.stl`, `.ovf`, `.py`, `.csv`, `.fms` do bieżącej sesji albo pobranie `.fms`/wyników na dysk lokalny) odbywa się wyłącznie przez jawne, uwierzytelnione, strumieniowe operacje HTTP **Upload** i **Download**.

### Zdiagnozowane przyczyny obecnych awarii (podsumowanie audytów #5, #6, #7, #11)

1. **Brak pojęcia trybu serwera i przestrzeni danych:** `fullmag-api` nie udostępnia `server_mode` ani `data_root` w żadnym endpoincie `/v2/platform/*`, a frontend używa `tauriInvoke() !== null` jako zastępczego testu lokalności. W efekcie Tauri podłączone do PCSS otwiera lokalny dialog laptopa, próbuje otwierać ścieżki PCSS z `workspace.db` na dysku laptopa (`ENOENT`), albo wysyła lokalne ścieżki laptopa do API PCSS.
2. **Brak serwerowego Open/Save/Save As dla `.fms`:** `ProjectApplication<FileProjectRepository>::commit` (`crates/fullmag-application/src/file_repository.rs:108-243`) istnieje, ale nie jest wystawione przez HTTP — `POST /v2/persistence/projects{,/open,/authoring}` działają wyłącznie na `archive_base64` w RAM (≤64 MiB), a zapis na dysk realizuje wyłącznie Tauri (`save_project_archive`) lub lokalny Blob download. Brak też komendy `Save As`.
3. **Brak izolacji (jail) na istniejących endpointach ścieżkowych:** `GET /v2/workspace/browse` (`workspace_items.rs:450`), `POST .../trajectories/scan-folder`, `GET/PUT /v2/analysis/persistence/sidecar` i `PUT /v2/workspace/roots` przyjmują dowolne ścieżki absolutne na serwerze (`canonicalize_validated_host_path`) bez ograniczenia do `data_root`, a `PUT /sidecar` pozwala zapisać `.fullmag-analysis.json` w dowolnym zapisywalnym katalogu hosta.
4. **Brak dedykowanego katalogu sesji i strumieniowego uploadu:**
   - Sesje scratch (`POST /v2/sessions`, `sessions/create.rs:1033,1061`) mają `artifact_dir = ""` i `script_path = ""`.
   - Jedyny endpoint uploadu (`POST /v2/sessions/current/persistence/assets/import`) używa JSON+base64 (limit 128 MiB HTTP -> ~96 MiB binarnie; `axum` nie ma nawet włączonej cechy `multipart`), zapisuje pliki do **wspólnego, nieizolowanego** `<workspace_root>/artifacts/imports/asset-<uuid>-<name>`, **nie ustawia `snapshot.session.artifact_dir`**, wskutek czego `GET .../data/artifacts/:artifact_id` zwraca `404` (a przy zagnieżdżonych ścieżkach dodatkowo psuje się na jednocentralnym `:artifact_id`), `field-states/imports` rozwiązuje ścieżki względem pustego `""` (CWD procesu!), a skrypty Python nie mogą otworzyć wgranych plików po ich oryginalnej nazwie.
   - Allowlista źródeł STL (`imported_geometry_sources.rs:32-40`) ma na sztywno wpisane `[repo_root, workspace_root, "/user-data"]`, odrzucając pliki STL w dowolnym innym katalogu PCSS.
5. **Bariera HPC FS oraz Tauri CSP / auth na pobraniach:**
   - `fullmag-session/src/writer.rs:445-509` (`classify_local_filesystem`) odrzuca przez Linux `statfs` wszystkie sieciowe/równoległe systemy plików HPC (NFS, Lustre, GPFS, BeeGFS, CephFS, ZFS, FUSE).
   - `apps/desktop/src-tauri/tauri.conf.json:13` ma `connect-src 'self' http://localhost:* ws://localhost:*`, co blokuje **wszystkie** połączenia HTTPS/WSS do PCSS z Tauri.
   - Pobieranie archiwów (`<a href>`) i miniaturek (`<img src>`) nie wysyła nagłówka `Authorization: Bearer`, zwracając `401` na zdalnym backendzie z tokenem.

---

## 2. Cele, non-goals i anti-goals

### Cele
1. Jawne tryby uruchomienia serwera (`local`, `remote`, `remote-controlled`), komenda CLI `fullmag serve` oraz kontrakt discovery `GET /v2/platform/runtime-context`.
2. Jednolita, bezpieczna polityka przestrzeni danych serwera (`DataRootPolicy`) obejmująca wszystkie operacje dyskowe w trybach zdalnych oraz strategia **Split Local State vs Shared HPC `data_root`** zgodna z PCSS (Lustre/NFS/GPFS).
3. Serwerowe **Open**, **Save**, **Save As** i **Record Run Outcome** projektów `.fms` z wykorzystaniem jedynego writera `ProjectApplication<FileProjectRepository>`, pełnym optimistic concurrency, auto-indeksowaniem w `workspace.db` oraz strumieniowym pobieraniem/wgrywaniem `.fms`.
4. Zunifikowany serwerowy przeglądarkowy eksplorator plików (`ServerFileBrowserDialog`) i API `/v2/fs/*` (browse, mkdir, rename, delete, text read, streaming download, streaming upload) zastępujące natywne dialogi OS i gołe pola tekstowe we wszystkich 11 zidentyfikowanych miejscach w UI.
5. Gwarantowany, odizolowany **katalog bieżącej sesji** (także dla sesji scratch) z panelem **Files (`session-files`)** w Explorerze oraz strumieniowym uploadem **`axum/multipart`** zachowującym oryginalne nazwy plików, dostępnym natychmiast dla skryptów Python, STL i field states.
6. Pełne wsparcie uwierzytelniania `Authorization: Bearer` + OAuth cookies dla pobrań, uploadów (z paskiem postępu i anulowaniem) i miniaturek (`blob:` URL) oraz poprawa CSP w Tauri.

### Non-Goals (poza zakresem tego kamienia milowego)
- Wielodostępny (multi-tenant) system kont użytkowników i uprawnień ACL wewnątrz pojedynczego procesu `fullmag-api` (zakładamy model PCSS/MicroLab: jedna instancja `fullmag-api` na użytkownika / kontener / alokację SLURM).
- Kwalifikacja durability `SessionStore` bezpośrednio na NFS/Lustre/GPFS (oddzielny przyszły ADR; w tym etapie `SessionStore` i `workspace.db` działają na lokalnym POSIX FS węzła, a `data_root` może leżeć na współdzielonym HPC FS).
- Szyfrowane wznawianie przerwanych uploadów (TUS / chunked resumable protocol) — w tym etapie zapewniamy pełny strumieniowy `multipart/form-data` z anulowaniem, ponawianiem per plik i stałym zużyciem RAM `O(1)`.
- Automatyczne uruchamianie nowych kontenerów SLURM/MicroLab z poziomu UI (MicroLab pozostaje osobnym modułem discovery/podglądu).
- Zdalny terminal / zdalna egzekucja dowolnych poleceń powłoki (shell).

### Anti-Goals
- **Nigdy** nie wprowadzać drugiego writera/serializera `.fms` obok `ProjectApplication<FileProjectRepository>` (ADR 0033).
- **Nigdy** nie wywoływać natywnych dialogów Tauri (`open_project_archive_dialog`, `save_project_archive`, `pick_output_directory`, `pick_script_dialog`, `reveal_in_file_manager`) gdy `!canUseLocalDesktopFs(runtimeContext)`.
- **Nigdy** nie kodować uploadowanych plików sesji ani dużych `.fms` w base64 wewnątrz JSON-a w nowych przepływach.
- **Nigdy** nie wykonywać skryptu Python ani nie startować solvera podczas przeglądania, czytania, uploadu lub otwierania `.fms` (ADR 0033, ADR 0091 R1).
- **Nigdy** nie przekazywać tokenów uwierzytelniających w parametrach URL (`?token=...`) ani nie zapisywać tokenów w `localStorage`.
- **Nigdy** nie używać surowego `fetch()` poza `ControlRoomApi` (`frontend.md` §2).

---

## 3. Ograniczenia, kontrakty i poprawka do ADR 0033

### 3.1 Zakresowana poprawka do ADR 0033 (`docs/adr/0033-project-document-host-save-bridge.md`)

ADR 0033 (z 2026-09-20) wprowadził regułę: *„HTTP nie przyjmuje ścieżki hosta i nie publikuje celu plikowego”*, delegując fizyczny Open/Save projektu `.fms` wyłącznie do mostka Tauri. Reguła ta powstała dla modelu desktop-only i blokuje pracę w topologiach `remote` oraz `remote-controlled` (gdzie dysk z projektami znajduje się na serwerze PCSS, a nie na laptopie użytkownika).

Niniejszy dokument wprowadza **zakresowaną poprawkę do ADR 0033** (do utrwalenia jako sekcja `## Poprawka (2026-12-14)` w `0033` lub nowy `ADR 009x` odwołujący się do `0033`):

- **Co się zmienia:** `fullmag-api` udostępnia jawne endpointy serwerowego odczytu i zapisu `.fms` (`/v2/persistence/projects/open-path`, `/save`, `/record-outcome`), ale **wyłącznie dla ścieżek zwalidowanych i uwięzionych w `DataRootPolicy`** (w trybach zdalnych ściśle wewnątrz `data_root` / `extra_data_roots` / `session_dir`, bez możliwości ucieczki poza dozwolone korzenie).
- **Jakie niezmienniki ADR 0033 pozostają w 100% nienaruszone:**
  1. **Jedyny właściciel formatu i zapisu:** wszystkie serwerowe operacje Open/Save/Save As/Record Outcome przechodzą przez `ProjectApplication<FileProjectRepository>` (`crates/fullmag-application/src/file_repository.rs:108-243`). Zakaz tworzenia alternatywnego serializera ZIP/JSON. W `crates/fullmag-application` rozszerzamy `RepositoryCommitRequest` (`repository.rs:30-40`), `FileProjectRepository::commit` (`file_repository.rs:140-186`) oraz `ProjectApplication::save_as` (`application.rs:483-546`) o jawny tryb nadpisania istniejącego pliku projektu (patrz pkt 4 i §7.2).
  2. **Open bez skutków ubocznych:** otwarcie projektu `.fms` wyłącznie parsuje i waliduje archiwum (oraz materializuje osadzone zasoby STL w prywatnym cache); **nigdy** nie wykonuje Pythona, nie uruchamia solvera i nie tworzy sesji runtime.
  3. **Separacja tożsamości:** `ProjectId` ≠ `SessionId` ≠ `server_path`.
  4. **Semantyka create-only, optimistic concurrency i bezpieczne nadpisanie Save As:**
     - Pierwszy zapis na nowej ścieżce jest create-only (`409 file_already_exists` bez jawnego `overwrite: true`).
     - Zapis in-place (`save_as: false`) wymaga `expected_project_id` + `expected_revision` zgodnych z plikiem na dysku pod lockiem.
     - Zapis `save_as: true, overwrite: true` z nowym `CommitOverwritePolicy::ReplaceExistingWritableProject` (w `crates/fullmag-application`): pod lockiem `.fullmag-writer.lock` sprawdza istniejący cel i **bezwarunkowo odmawia nadpisania**, jeśli cel jest symlinkiem, projektem tylko do odczytu o nowszym schemacie (`can_write == false` → `409 project_read_only`) albo dowolnym plikiem niebędącym zapisywalnym projektem FullMag `.fms` (np. uszkodzony plik, czyste archiwum sesji, inny binarny plik → `409 target_not_writable_project`). Jeśli cel jest zapisywalnym projektem o innym `project_id`, wymaga jawnego `force_replace_different_project: true` (w przeciwnym razie `409 project_identity_conflict`).
  5. **Atomowość i ochrona przed symlinkami:** `FileProjectRepository` zachowuje lock `.fullmag-writer.lock`, staging `.part`, `sync_all`, atomowy `rename`, odrzucanie symlinków/reparse points na każdym komponencie ścieżki oraz uczciwe raportowanie `DurabilityGuarantee` (nigdy nie deklaruje `power_loss_qualified: true` na NFS/Lustre/GPFS ani Windows).
  6. **Nieznany schemat:** otwarty dokument o nieznanej/nowszej wersji schematu pozostaje ściśle `read_only` (`can_write == false`) i nie może zostać nadpisany — ani przez Save, ani przez Save As (`force_replace_different_project: true`).

### 3.2 Pozostałe wiążące ADR i kontrakty repozytorium

- **ADR 0038 (`0038-file-backed-archive-import.md`) i `AGENTS.md:267`:**
  - Import archiwum sesji (`.fms` z `manifest/session.json`) nadal przechodzi przez dyskowy `preflight_fms_staged` (CRC/EOF, SHA-256, budżet dokumentów sterujących 16 MiB, zapas wolnego miejsca `2× decoded + 256 MiB`, atomowa publikacja bez nadpisywania).
  - Realizujemy strumieniowy upload multipart wprost odroczony w ADR 0038 (linia 50).
  - **Dyskryminacja manifestu (`AGENTS.md:267`) i zgodność z `parse_legacy_archive`:** samo rozszerzenie `.fms` nie rozstrzyga typu archiwum. Endpointy `open-path` i `projects/upload` wykonują wstępną inspekcję wpisów ZIP przed wywołaniem `FileProjectRepository::open`:
    - jeśli archiwum zawiera `manifest/session.json` **bez** `manifest/project.json` **i bez** `manifest/workspace.json` (**czyste archiwum sesji**), zwracają deterministyczny błąd `422 session_archive_requires_import` z metadaną `archive_kind: "session"` (oraz `staged_import_token` przy uploadzie — patrz §7.1), aby UI zaproponowało import sesji jednym kliknięciem;
    - jeśli archiwum zawiera `manifest/project.json` **lub** `manifest/session.json` razem z `manifest/workspace.json` (starszy format projektu), trafia normalnie do `FileProjectRepository::open`, zachowując w pełni ścieżkę migracji `parse_legacy_archive` (`file_repository.rs:95-99, 513-639`).
- **ADR 0039 (`0039-project-workspace-without-runtime-session.md`):**
  - `GET /v2/platform/runtime-context`, całe `/v2/fs/*`, `/v2/workspace/*` oraz `/v2/persistence/projects/*` działają w pełni bez aktywnej sesji runtime (`project` scope).
  - Panel `Session Files` w Explorerze pozostaje uśpiony (wyświetla `EmptyState` bez przycisków mutacji i wykonuje **zero** wywołań `/v2/sessions/current/...`) w trybie bezsesyjnym.
- **ADR 0091 (`0091-bidirectional-python-script-authoring-and-surgical-sync.md`, reguły R1–R3):**
  - **R1:** Przeglądanie, odczyt tekstu i upload plików (`.py`, `.stl`, itd.) nigdy nie uruchamiają interpretera Python.
  - **R2:** Frontend nie przekazuje nieograniczonych surowych ścieżek do zapisu/bindowania skryptów; wszystkie operacje `/v2/sessions/current/model/script/save-as` i `/bind` są uwięzione w `DataRootPolicy` / `session_dir` / `workspace.db`, wymuszają `O_NOFOLLOW` i respektują read-only `/opt/fullmag/source` (poza `FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR`).
  - **R3:** Przepięcie skryptu (`bind`, `save-as` z `bind_session: true`) lub nadpisanie zbindowanego pliku przez upload do katalogu sesji **musi** podbić `binding_revision` / `script_revision` i unieważnić poprzednią zgodę na wykonanie, wymuszając świeżą zgodę użytkownika związaną z `(script_binding_id, binding_revision, script_sha256, session_scope)`. Archiwalny wpis `project/source/script.py` wewnątrz `.fms` pozostaje niemutowalny.
- **Kontrakty inżynieryjne (`AGENTS.md`, `CLAUDE.md`, `.agents/instructions/{contracts,backend,frontend}.md`):**
  - Dokumentacja, plany i raporty po **polsku**; kod, identyfikatory, komentarze i commity po **angielsku**.
  - Jeden typowany klient `ControlRoomApi` + warstwa hooków zasobowych (`useResource`), zero ad-hoc `fetch()` w komponentach React; regeneracja OpenAPI + klienta TS przez `just docker-dev-codegen`.
  - Granica wielkości modułów (~1000 linii jako sygnał przeglądu): wszystkie nowe obszary trafiają do osobnych, wyspecjalizowanych modułów zamiast rozbudowywać `main.rs` czy `workspace_items.rs`.
  - **Zakaz kompilacji hostowych testów Rust (`cargo test`, `just test`) do odwołania (`CLAUDE.md:21-22`):** kompilacja backendu odbywa się wyłącznie w kontenerze `backend` izolowanego worktree (`fullmag-worktree-remote-mode-files-and-projects-1590cdf703c7e8df`); bramki źródeł: `just check-api-source`, `just check-cli-source`, `just lint-control-room-source`, `just check-control-room-production-source`.

---

## 4. Rozważane podejścia (A, B, C)

| Podejście | Opis | Zalety | Wady / Ryzyka | Decyzja |
|---|---|---|---|---|
| **A (Wybrane)** | Jawne `server_mode` (`local` / `remote` / `remote-controlled`) + `GET /v2/platform/runtime-context` + `DataRootPolicy` (Split Local State / Shared HPC `data_root`) + serwerowy Open/Save/Save As `.fms` (`FileProjectRepository`) + zunifikowany `ServerFileBrowserDialog` (`/v2/fs/*`) + izolowany katalog bieżącej sesji ze strumieniowym `axum/multipart` | Rozwiązuje wszystkie 4 topologie (w tym Tauri->PCSS i PCSS same-origin Web) spójnym modelem; eliminuje luki bezpieczeństwa (brak jaila) i limity base64; w pełni zgodne z HPC FS (Lustre/NFS/GPFS) oraz ADR 0033/0038/0039/0091 | Większy zakres początkowy (backend + CLI + OpenAPI + frontend + CSP), wymaga precyzyjnego podziału na moduły i fazy | **Wybrane przez użytkownika** |
| **B (Minimalna łata)** | Rozbudowa `GET /v2/workspace/browse` + base64 upload do `assets/import` bez `server_mode`, `DataRootPolicy` i bez serwerowego zapisu `.fms` | Mały diff w backendzie | Nie rozwiązuje Save/Save As na PCSS (nadal tylko lokalny download), zostawia dziurę bezpieczeństwa (przeglądanie `/etc` i zapis sidecara gdziekolwiek), nie usuwa limitu ~96 MiB base64 ani kolizji sesji scratch | Odrzucone |
| **C (Wirtualne repozytorium obiektowe)** | Zastąpienie ścieżek dyskowych wirtualnym API projektów/obiektów w bazie/CAS (bez bezpośrednich ścieżek w `data_root`) | Pełna abstrakcja nad dyskiem | Rozbija kluczowy workflow naukowy na PCSS (użytkownicy potrzebują widzieć i współdzielić pliki `.fms`, `.py`, `.zarr`, `.stl` bezpośrednio w swoich katalogach Lustre/SLURM i narzędziach CLI/Jupyter) | Odrzucone |

---

## 5. Tryby uruchomienia i runtime discovery (`local` / `remote` / `remote-controlled`)

### 5.1 Konfiguracja zmiennymi środowiskowymi (`fullmag-api`)

| Zmienna środowiskowa | Wartości / Format | Domyślna | Opis |
|---|---|---|---|
| `FULLMAG_SERVER_MODE` | `local` \| `remote` \| `remote-controlled` | `local` | Jawny tryb wdrożenia serwera. Niepoprawna wartość = fail-fast przy starcie (`exit(1)`). |
| `FULLMAG_DATA_ROOT` | Ścieżka absolutna (bez `..`) | Patrz §6.1 | Główny katalog danych użytkownika na serwerze (projekty `.fms`, skrypty `.py`, katalogi wyników, sesje). |
| `FULLMAG_EXTRA_DATA_ROOTS` | Lista ścieżek absolutnych rozdzielona `:` (Unix) / `;` (Windows) | pusta | Opcjonalne dodatkowe dozwolone katalogi w `DataRootPolicy` (np. współdzielone katalogi grupowe PCSS `/mnt/lustre/group/sims`). |
| `FULLMAG_LOCK_DATA_ROOT` | `0` \| `1` | `1` w `remote`/`remote-controlled`, `0` w `local` | Wymusza uwięzienie (jail) wszystkich endpointów FS/projektów/analiz w dozwolonych korzeniach `DataRootPolicy`. W trybach `remote` i `remote-controlled` wartość `0` jest **odrzucana przy starcie** (fail-closed). |
| `FULLMAG_MAX_UPLOAD_BYTES` | Liczba całkowita (bajty), zakres `1 MiB ..= 16 GiB` | `536870912` (**512 MiB**) | Maksymalny rozmiar pojedynczego przesyłanego pliku i żądania multipart. |
| `FULLMAG_SESSION_FILES_ROOT` | Ścieżka absolutna (opcjonalna) | `<data_root>/.fullmag-sessions` (w `remote*`) lub `<current_workspace_root>/sessions` (w `local`) | Nadpisanie katalogu bazowego dla katalogów roboczych sesji. Musi należeć do `DataRootPolicy`. |
| `FULLMAG_API_BIND_IP` | IPv4/IPv6 | `127.0.0.1` (przez `fullmag serve --mode local`) / `0.0.0.0` (domyślna binarki `fullmag-api`) | Adres nasłuchu TCP. |
| `FULLMAG_API_PORT` | `u16` | `8081` | Port nasłuchu TCP. |
| `FULLMAG_API_AUTH_TOKEN` | Tajny token Bearer | brak | Wymagany domyślnie przez `fullmag-api` w trybach `remote` i `remote-controlled` przy bindowaniu poza loopbackiem (`!ip.is_loopback()`), chyba że ustawiono `FULLMAG_ALLOW_INSECURE_NO_AUTH=1`. |
| `FULLMAG_ALLOW_INSECURE_NO_AUTH` | `0` \| `1` | `0` | Jawne zezwolenie w `fullmag-api` na start w trybie `remote` / `remote-controlled` na adresie spoza loopbacku bez `FULLMAG_API_AUTH_TOKEN` (np. za zaufanym reverse proxy OAuth MicroLab). |
| `FULLMAG_CORS_ALLOW_ORIGINS` | Lista originów po przecinku | brak | Dozwolone originy CORS z `allow_credentials(true)`. W trybach `remote` i `remote-controlled` brak tej zmiennej **wyłącza** fallback `AllowOrigin::Any` (domyślnie wyłącznie same-origin, fail-closed przeciw CSRF). |
| `FULLMAG_DISABLE_STATIC_CONTROL_ROOM` | `0` \| `1` | `1` w `remote-controlled`, `0` w `local`/`remote` | Wyłącza serwowanie statycznego WebUI. |
| `FULLMAG_STATE_ROOT` / `FULLMAG_WORKSPACE_STATE_DIR` | Ścieżki absolutne na lokalnym POSIX FS | Patrz §6.4 | Stan wewnętrzny (`SessionStore`, CAS, `workspace.db`, tymczasowe uploady/scratch) — na PCSS odseparowany od HPC `data_root`. |
| `FULLMAG_AUTHOR_IDENTITY` | `"Name <email>"` lub `"Name"` | `<os_user>@<hostname>` | Tożsamość autora wpisywana po stronie serwera do `project/provenance.json` przy serwerowym Save i Record Outcome. |

### 5.2 Podział odpowiedzialności: `fullmag-api` vs nowa podkomenda CLI `fullmag serve` (`crates/fullmag-cli`)

Wszystkie krytyczne niezmienniki bezpieczeństwa i działania na PCSS żyją **bezpośrednio w `fullmag-api`** (dzięki czemu bezpośrednie uruchomienia kontenerowe / MicroLab / SLURM bez `fullmag serve` mają identyczne gwarancje):
1. **Strażnik fail-closed auth w `fullmag-api`:** w trybach `remote` i `remote-controlled`, jeśli `FULLMAG_API_BIND_IP` nie jest adresem loopback (`!ip.is_loopback()`), a `FULLMAG_API_AUTH_TOKEN` jest nieustawiony/pusty, `fullmag-api` **odmawia startu** z czytelnym błędem (`exit(1)`), chyba że operator jawnie ustawił `FULLMAG_ALLOW_INSECURE_NO_AUTH=1`.
2. **Automatyczne wykrywanie HPC FS i inicjalizacja `workspace.db` w `fullmag-api`:** patrz §6.4 (auto-fallback `state_root`/`workspace_state_dir` na lokalny węzłowy FS + automatyczne dodanie `data_root` / `extra_data_roots` do `workspace.db` i nieblokujący początkowy skan przy starcie).
3. **Brak zakleszczenia auth dla statycznego WebUI w trybie `remote` (`main.rs:6630-6642`, `auth.rs:40-63`):** gdy `FULLMAG_API_AUTH_TOKEN` jest ustawiony i `server_mode == "remote"` (ze statycznym Control Room), statyczne zasoby WebUI (`/`, `/_next/*`, pliki statyczne SPA — **nigdy** `/v2/*`, `/v1/*` ani upgrade WS) omijają `bearer_auth_middleware`, aby przeglądarka mogła załadować Control Room i wyświetlić bramkę logowania tokenem Bearer (§5.4). W `remote-controlled` statyczne WebUI jest zawsze wyłączone (`FULLMAG_DISABLE_STATIC_CONTROL_ROOM=1`).

Podkomenda `fullmag serve` (`crates/fullmag-cli/src/serve.rs`) jest ergonomicznym launcherem i nadzorcą procesów dla obu topologii PCSS:

```text
fullmag serve
  --mode <local|remote|remote-controlled>   (domyślnie: remote)
  --bind <ip>                               (domyślnie: 127.0.0.1 dla local, 0.0.0.0 dla remote*)
  --port <u16>                              (domyślnie: 8081)
  --data-root <path>                        (domyślnie: jak FULLMAG_DATA_ROOT -> kanoniczny domyślny §6.1: $PWD z fallbackiem na $HOME)
  --extra-data-root <path>                  (wielokrotne)
  --state-root <path>                       (domyślnie: auto-detekcja lokalnego POSIX FS w fullmag-api)
  --workspace-state-dir <path>              (domyślnie: jak state-root)
  --max-upload-bytes <bytes>                (domyślnie: 536870912)
  --static-web-dir <path>                   (tylko local/remote; odrzucane z błędem w remote-controlled)
  --auth-token-env <VAR>                    (domyślnie: FULLMAG_API_AUTH_TOKEN)
  --generate-auth-token                     (generuje 256-bitowy losowy token i wypisuje go raz na stderr / plik 0600)
  --cors-allow-origins <origin1,origin2>    (wymagane przy zdalnej przeglądarce cross-origin)
  --allow-insecure-no-auth                  (ustawia FULLMAG_ALLOW_INSECURE_NO_AUTH=1, np. za proxy OAuth MicroLab)
  --no-runtime-service                      (wyłącza domyślny nadzór nad fullmag-runtime-service)
```

- **Domyślny nadzór runtime service:** `fullmag serve` domyślnie uruchamia i nadzoruje parę `fullmag-runtime-service` + `fullmag-api` (z czystym propagowaniem `SIGTERM`/`SIGINT`). Flaga `--no-runtime-service` pozwala uruchomić samo `fullmag-api`, gdy runtime service jest zarządzany zewnętrznie.
- **Diagnostyka startu:** `fullmag serve` wypisuje czytelny blok podsumowania (`mode`, `bind`, `data_root`, `extra_data_roots`, `state_root`, `auth: bearer|insecure-no-auth`, `cors_origins`, `max_upload_bytes`, `runtime_service: supervised|external`), **bez** powtarzania wartości tokena w logach po jednorazowym wydruku z `--generate-auth-token`.

### 5.3 Endpointy odkrywania kontekstu: `GET /v2/platform/public-context` i `GET /v2/platform/runtime-context`

Aby rozwiązać problem odkrywania `server_mode` przed uwierzytelnieniem **bez wycieku prywatnych ścieżek serwera** (`hostname`, `data_root`, `extra_data_roots`), rozdzielamy kontrakt discovery na dwa przejrzyste, ściśle typowane endpointy (oba dodane do białej listy odczytów diagnostycznych w `development_admission.rs:580-588` oraz `cold_runtime_diagnostic_only_middleware` w `main.rs:6739-6744`):

1. **`GET /v2/platform/public-context` (bez wymogu Bearer auth — na białej liście w `auth.rs` obok `/healthz`):**
   Zwraca wyłącznie minimalne, niesekretne metadane rozruchowe (ZERO ścieżek, ZERO nazwy hosta):
   ```json
   {
     "schema_version": "1.0.0",
     "server_mode": "remote",
     "auth_required": true,
     "static_ui_enabled": true
   }
   ```
2. **`GET /v2/platform/runtime-context` (wymaga Bearer auth, gdy `FULLMAG_API_AUTH_TOKEN` jest ustawiony):**
   Zwraca pełny, silnie typowany kontekst środowiska po uwierzytelnieniu (bez nullowalnych ścieżek):
   ```json
   {
     "schema_version": "1.0.0",
     "server_mode": "remote-controlled",
     "hostname": "pcss-gpu-node-04",
     "platform_os": "linux",
     "path_separator": "/",
     "data_root": "/mnt/lustre/users/kowalski/fullmag",
     "extra_data_roots": ["/mnt/lustre/groups/magnonics/shared"],
     "browse_root_locked": true,
     "max_upload_bytes": 536870912,
     "max_text_read_bytes": 8388608,
     "static_ui_enabled": false,
     "auth_required": true,
     "capabilities": {
       "server_file_browser": true,
       "server_project_io": true,
       "session_files": true,
       "multipart_upload": true,
       "streaming_download": true
     }
   }
   ```

**Schematy Rust (`crates/fullmag-api/src/schemas/runtime_context.rs`):**
- `ServerDeploymentMode` (`#[serde(rename_all = "kebab-case")]`): `Local` (`"local"`), `Remote` (`"remote"`), `RemoteControlled` (`"remote-controlled"`).
- `PublicRuntimeContextResource` oraz `RuntimeContextResource`: dokładnie powyższe pola z `#[derive(Serialize, ToSchema)]`.

### 5.4 Kontrakt rozwiązywania topologii po stronie klienta (fail-closed) i bramka logowania same-origin

Frontend (`apps/control-room/src/kernel/runtime/runtimeContext.ts`) wykonuje dwuetapowy start:
1. Natychmiast odpytuje `GET /v2/platform/public-context` (działa bez tokena) → wyprowadza `serverMode` ze stanu `"unknown"` i ustala `authRequired`.
2. Jeśli `!authRequired` lub klient posiada już token Bearer (z profilu Remote Tab albo z `sessionStorage` dla bieżącego originu), pobiera `GET /v2/platform/runtime-context` (pełne `data_root`, `max_upload_bytes`, `capabilities`).
3. Jeśli w topologii same-origin `remote` serwer zgłasza `auth_required: true` i brak poprawnego tokena (lub zapytanie zwraca `401 unauthorized`), Control Room wyświetla lekki ekran/dialog **Bearer Token Sign-In** (`RemoteAuthGate`), zapisując zatwierdzony token **wyłącznie w `sessionStorage`** (odseparowanym per karta/origin, czyszczonym przy zamknięciu karty; **nigdy** w `localStorage` ani parametrach URL) i podpinając go do `ControlRoomApi` (`Authorization: Bearer` + subprotokół WS `fullmag.auth.b64.*`).

Łączenie kontekstu lokalnego połączenia (`hasTauriBridge`, `isExplicitRemote`, `isLoopbackApiBase`, `isLoopbackWindowOrigin`) z odpowiedzią serwera (`serverMode`, startowo `"unknown"`):

| Topologia | `hasTauriBridge` | `isExplicitRemote` | `serverMode` | `isRemoteBackend` | `canUseLocalDesktopFs` |
|---|---|---|---|---|---|
| 1. Lokalny Desktop Tauri (loopback sidecar/bridge) | `true` | `false` | `"local"` | `false` | **`true`** *(jedyny przypadek)* |
| 2. Lokalny Web / Docker DEV (`localhost:3197`) | `false` | `false` | `"local"` | `false` | **`false`** |
| 3. PCSS / MicroLab Same-Origin Web (`https://…zfns.eu.org`) | `false` | `false` | `"remote"` | **`true`** | **`false`** |
| 4. Remote Tab (w Tauri LUB w Web → `RemoteBackendWorkspaceHost`) | `true`/`false` | `true` | `"remote"` / `"remote-controlled"` | **`true`** | **`false`** |

Reguły fail-closed:
```ts
export function canUseLocalDesktopFs(ctx: ResolvedRuntimeContext): boolean {
  return (
    ctx.hasTauriBridge &&
    !ctx.isExplicitRemote &&
    ctx.isLoopbackApiBase &&
    ctx.serverMode === "local" // false w stanie "unknown"/loading oraz dla "remote"/"remote-controlled"
  );
}

export function isRemoteBackend(ctx: ResolvedRuntimeContext): boolean {
  return (
    ctx.isExplicitRemote ||
    ctx.serverMode === "remote" ||
    ctx.serverMode === "remote-controlled" ||
    !ctx.isLoopbackApiBase ||
    !ctx.isLoopbackWindowOrigin
  );
}
```
- Każdy guard wywołań Tauri FS/dialogowych w `apps/control-room` zostaje zastąpiony przez `canUseLocalDesktopFs(ctx)`.
- Komendy Tauri niezwiązane z FS (`local_window_bridge_capability`, `local_compute_operator_capability`, `app_build_info`) pozostają przy własnych guardach origin/bridge.

---

## 6. Przestrzeń danych serwera (`DataRootPolicy`) i zgodność z PCSS HPC FS

### 6.1 Model `DataRootPolicy` (`crates/fullmag-api/src/data_root.rs`)

`DataRootPolicy` jest tworzona raz przy starcie w `AppState` (niemutowalna w czasie życia procesu, z dynamicznym dołączeniem katalogu aktywnej sesji na czas żądania):

1. **Wyznaczanie `data_root` (kanoniczna zasada wspólna dla `fullmag-api` i `fullmag serve`):**
   - Jeśli ustawiono `FULLMAG_DATA_ROOT`: musi być absolutna, bez `..`, nie może być symlinkiem wskazującym poza istniejący katalog; jeśli katalog nie istnieje, serwer próbuje go utworzyć (`create_dir_all`), a błąd kończy start komunikatem diagnostycznym.
   - Jeśli nie ustawiono `FULLMAG_DATA_ROOT`:
     - W `remote` / `remote-controlled`: kanonicznym domyślnym `data_root` jest **`$PWD`** (katalog roboczy uruchomienia procesu — zgodny z intencją operatora uruchamiającego serwer w katalogu roboczym projektu), z automatycznym fallbackiem na **`$HOME`** wyłącznie gdy `$PWD` to `/` lub niezapisywalny/systemowy katalog instalacyjny (np. `/opt/fullmag`, `/usr`, `/etc`, `/var` lub brak uprawnień zapisu dla bieżącego UID; w ostateczności `current_workspace_root`). Serwer zawsze loguje wyznaczony `data_root` przy starcie.
     - W `local`: używa `$HOME` / `%USERPROFILE%`, a w ostateczności `$PWD` / `current_workspace_root`.
2. **Lista dozwolonych korzeni (`allowed_roots`):**
   - `data_root` (id: `"data_root"`, `writable: true`),
   - każdy wpis z `FULLMAG_EXTRA_DATA_ROOTS` (id: `"extra_0"`, `"extra_1"`, ..., `writable` wg praw katalogu),
   - `session_files_root` (dla katalogów sesji; domyślnie pod `data_root` w trybach zdalnych, więc automatycznie mieści się w `data_root`),
   - w trybie `local` z `browse_root_locked == false`: domyślnie brak twardego jaila dla odczytu/przeglądania (zachowanie kompatybilności z istniejącymi lokalnymi testami i ścieżkami poza `$HOME`, np. inne dyski na Windows), **ale** zawsze odrzucane są `..`, znaki kontrolne/NUL i zepsute symlinki.
   - w trybach `remote` i `remote-controlled` (`browse_root_locked == true`, niewyłączalne): **każda** ścieżka (istniejąca lub nowo tworzona) musi po kanonikalizacji należeć do jednego z `allowed_roots` (albo do katalogu bieżącej sesji).

### 6.2 Algorytm bezpiecznej weryfikacji ścieżek (bez TOCTOU i ucieczek przez symlinki)

`DataRootPolicy` udostępnia trzy jednoznaczne prymitywy:

1. `resolve_existing_entry(raw_path, extra_session_dir) -> Result<ResolvedServerPath, ApiError>`:
   - Odrzuca pusty napis, NUL, znaki kontrolne, komponenty `Component::ParentDir` (`..`).
   - Wymaga ścieżki absolutnej (lub względnej względem `data_root` gdy jawnie dozwolone przez wywołującego).
   - Sprawdza każdy prefiks przez `fs::symlink_metadata`: przy napotkaniu symlinka (lub reparse point na Windows) weryfikuje, że **cel kanoniczny** również leży wewnątrz dozwolonego korzenia (`canonical_target.starts_with(&canonical_root)`). Jeśli wykracza poza korzeń lub jest zepsuty → **`403 path_outside_data_root`** (lub `400 broken_symlink`).
   - Zwraca `ResolvedServerPath { canonical, root_id, relative_to_root }`.
2. `resolve_new_target(raw_path, extra_session_dir) -> Result<ResolvedNewTarget, ApiError>`:
   - Do operacji zapisu / tworzenia (`mkdir`, `save`, `upload`, `save-as`): rozdziela istniejącego rodzica i nowy liść (1 lub więcej komponentów).
   - Odrzuca komponenty `.` / `..`, nazwy zastrzeżone Windows (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9` — przez `fullmag_session::repository_path::validate_relative_path`), spacje/kropki na końcu nazwy oraz symlinki na każdym komponencie (zarówno rodzicu jak i istniejącym docelowym liściu).
   - Na Unix otwiera katalog docelowy przez zakotwiczony `dirfd` (`openat(..., O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)` — reużywając wzorca z `router_v2/handlers/model/script_authoring/disk.rs:145-228`), zamykając wyścig TOCTOU zamiany katalogu na symlink.
3. `resolve_relative_in_dir(anchor_root, rel_path) -> Result<PathBuf, ApiError>`:
   - Ściśle dla katalogu sesji (`/v2/sessions/current/files/*`): waliduje `rel_path` przez `validate_relative_path`, wymaga braku symlinków na każdym segmencie i operuje względem `anchor_root` z `O_NOFOLLOW`.

### 6.3 Utwardzenie istniejących endpointów ścieżkowych w trybie zdalnym

Gdy `DataRootPolicy::is_locked()` (`remote` / `remote-controlled` lub `FULLMAG_LOCK_DATA_ROOT=1`), **wszystkie** istniejące endpointy przyjmujące ścieżki hosta przechodzą przez `DataRootPolicy`:

| Istniejący endpoint | Obecne zachowanie | Zachowanie po utwardzeniu (`browse_root_locked = true`) |
|---|---|---|
| `GET /v2/workspace/browse` | Dowolna ścieżka na hoście (`canonicalize_validated_host_path`) | Wymusza `DataRootPolicy`; `parent_path = None` w korzeniu jaila; nie zwraca wpisów wskazujących poza jail; domyślny start = `data_root`. |
| `GET/PUT /v2/analysis/persistence/sidecar` | `PUT` zapisuje `.fullmag-analysis.json` (≤8 MiB) w **dowolnym** zapisywalnym katalogu hosta | `GET` i `PUT` uwięzione w `DataRootPolicy` (`403 path_outside_data_root`). |
| `POST /v2/analysis/postprocessing/trajectories/{scan-folder,inspect,run,frame}` | Dowolna ścieżka na hoście | Uwięzione w `DataRootPolicy` (+ katalog aktywnej sesji). |
| `/v2/analysis/runs/:run_id/...?folder_path=...` | Dowolna ścieżka na hoście | `folder_path` uwięziony w `DataRootPolicy` (+ katalog aktywnej sesji / `submit_store_root`). |
| `PUT /v2/workspace/roots`, `POST /v2/workspace/scan`, `POST /v2/workspace/items` | Dowolny absolutny katalog/plik na hoście | Każdy root/plik musi należeć do `DataRootPolicy` (`403 path_outside_data_root`). |
| Odczyty i akcje na istniejących wpisach `workspace.db` (`GET /v2/workspace/items`, `GET /v2/workspace/items/:id{,/archive,/frames,/playback,/content,/download}`, `script/bind`, `open-path`, `from-script` po `workspace_item_id`) | Zwracają i odczytują dowolne ścieżki zapisane wcześniej w `workspace.db` bez kontroli jaila | Listy (`GET /v2/workspace/items`, `GET /v2/workspace/roots`) **odfiltrowują** wiersze spoza `DataRootPolicy` w trybach `remote*`; bezpośredni dostęp po `id` zwraca **`403 path_outside_data_root`** dla ścieżki spoza jaila. |
| `output_storage` (`GET/PUT /v2/platform/output-storage`, `POST /v2/sessions`, aktualizacje sceny `output_storage`) | Domyślny `output_parent` = `state_dir().join("projects")` (na PCSS efemeryczne `$SLURM_TMPDIR`!) i brak jaila na `output_parent` / `temp_parent` | W `remote*`: domyślny `output_parent` = **`<data_root>/results`** (trwały, wewnątrz `DataRootPolicy`), domyślny `temp_parent` = **`<state_root>/tmp`** (szybki lokalny scratch). Wszystkie mutacje wymuszają `output_parent` w `DataRootPolicy` (`403 path_outside_data_root`), a `temp_parent` dozwolony wyłącznie pod `<state_root>/tmp` **lub** w `DataRootPolicy`. |
| `POST /v2/sessions/current/persistence/exports` (`save_to_source=true`) | Bez `FULLMAG_SCRIPT_OUTPUT_ROOT` dowolna ścieżka `.fms` na hoście | `target_path` uwięziony w `DataRootPolicy` (lub `FULLMAG_SCRIPT_OUTPUT_ROOT` jeśli ustawiono). |
| Allowlista źródeł STL (`imported_geometry_sources.rs`, `projects.rs`, `script_project.rs`, `imported_surface.rs`) | Sztywne `[repo_root, workspace_root, "/user-data"]` (odrzuca pliki na PCSS!) | Rozszerzona o wszystkie korzenie `DataRootPolicy` (`data_root`, `extra_data_roots`) oraz katalog bieżącej sesji (`session_dir`). |

### 6.4 Strategia zgodności z PCSS HPC FS: **Split Local State vs Shared HPC `data_root`**

Analiza `crates/fullmag-session/src/writer.rs:403-509` wykazała, że `classify_local_filesystem` (wywoływane przez `SessionStore`, `CasStore`, `HostResourceLedger`, `RuntimeService`, `fms.rs:467`) twardo akceptuje na Linuksie wyłącznie `ext2/3/4`, `XFS`, `Btrfs`, `tmpfs`, `overlayfs` oraz atestowany Docker Desktop `9p`, odrzucając NFS, Lustre, GPFS, BeeGFS, CephFS, ZFS i FUSE. Dodatkowo `workspace.db` używa SQLite WAL (`-shm` mmap), co jest niebezpieczne na NFS/Lustre.

**Architektura wdrożenia PCSS (wbudowana bezpośrednio w `fullmag-api` oraz wspierana przez `fullmag serve`):**

```text
Węzeł obliczeniowy PCSS (SLURM / kontener MicroLab):
├── Lokalny POSIX FS węzła (np. $SLURM_TMPDIR, /tmp, NVMe XFS/ext4, overlayfs)
│   ├── FULLMAG_STATE_ROOT            -> SessionStore, CAS, WRITER.lock, HostResourceLedger
│   │   └── tmp/                      -> domyślny `temp_parent` solvera + tymczasowe uploady/staged-imports
│   └── FULLMAG_WORKSPACE_STATE_DIR   -> workspace.db (SQLite WAL — bezpieczne lokalnie)
└── Współdzielony HPC FS (Lustre / NFS / GPFS)
    └── FULLMAG_DATA_ROOT             -> /mnt/lustre/users/<user>/fullmag
        ├── projects/*.fms            -> zapis przez FileProjectRepository::commit (POSIX O_CREAT|O_EXCL + .part + rename)
        ├── scripts/*.py              -> skrypty użytkownika
        ├── results/                  -> domyślny `output_parent` (trwałe wyniki symulacji `.zarr`!)
        └── .fullmag-sessions/<key>/  -> katalogi bieżących sesji (wgrane .stl/.ovf/.csv/.py + .fullmag/artifacts/)
```

**Szczegóły techniczne gwarantujące działanie tego podziału:**
1. **`FileProjectRepository::commit` (`fullmag-application/src/file_repository.rs:108-243`):** NIE woła `classify_local_filesystem`. Działa na POSIX NFSv3+/Lustre/GPFS przez `.fullmag-writer.lock` (`O_CREAT|O_EXCL`), `.part`, `sync_all`, `fs::rename`, `sync_parent` i raportuje uczciwie `power_loss_qualified: false`. W ramach tego zadania należy dodać czytelną diagnostykę w komunikacie błędu locka (np. wskazanie ścieżki locka i PID/hosta przy ewentualnym stale lock po `SIGKILL`).
2. **Trwały domyślny `output_parent` vs szybki lokalny `temp_parent` (`handlers/platform/output_storage.rs:111-129`):** w trybach `remote` i `remote-controlled` domyślny `output_parent` wskazuje na **`<data_root>/results`** (nigdy na efemeryczne `$SLURM_TMPDIR`/`state_dir`, co eliminuje cichą utratę wyników po zakończeniu zadania SLURM!), natomiast domyślny `temp_parent` wskazuje na **`<state_root>/tmp`** (wykorzystując szybki lokalny scratch NVMe/tmpfs węzła). Jeśli ustawiono `FULLMAG_PROJECT_STORAGE_ROOT`, w trybach `remote*` musi ono mieścić się w `DataRootPolicy` (fail-fast przy starcie).
3. **Eksport sesyjnego `.fms` na `data_root`:** obecnie `fullmag-session/src/fms.rs:467` woła `require_local_filesystem(parent)` dla ścieżki docelowej. Dla eksportu archiwum sesji do `data_root` (`POST /v2/sessions/current/persistence/exports` z `save_to_source: true` lub nowym `target_path` w `data_root`) backend pakuje archiwum do pliku tymczasowego w lokalnym `SessionStore/temp` (gdzie `require_local_filesystem` przechodzi), a następnie publikuje je do `data_root` przez bezpieczny staging `.part` + `sync_all` + atomowy link/rename (zwracając uczciwe `power_loss_qualified: false` w odpowiedzi).
4. **Auto-detekcja HPC FS i seeding `workspace.db` bezpośrednio w `fullmag-api`:**
   - Jeśli `fullmag-api` startuje w trybie `remote` / `remote-controlled` bez jawnego `FULLMAG_STATE_ROOT` / `FULLMAG_WORKSPACE_STATE_DIR`, a domyślny katalog stanu leży na odrzucanym przez `statfs` sieciowym FS (np. `$HOME` na Lustre/NFS), sam **`fullmag-api`** automatycznie wybiera lokalny katalog węzłowy (`$SLURM_TMPDIR/fullmag-state` → `/tmp/fullmag-state-<uid>`) i wyraźnie loguje ten podział przy starcie.
   - Również sam **`fullmag-api`** (niezależnie od tego, czy uruchomiony przez `fullmag serve`, czy bezpośrednio w kontenerze MicroLab) przy starcie w trybach `remote*` upewnia się, że `data_root` (i `extra_data_roots`) są dodane do korzeni `workspace.db` oraz uruchamia nieblokujący początkowy skan `data_root` (z zachowaniem limitów `ScanOptions`), dzięki czemu na efemerycznym `$SLURM_TMPDIR` lista „Recent Projects & Results” natychmiast wypełnia się istniejącymi projektami z PCSS.

---

## 7. Serwerowe Open / Save / Save As / Record Outcome dla projektów `.fms`

Wszystkie poniższe endpointy działają **bez aktywnej sesji runtime** (ADR 0039) i podlegają `DataRootPolicy` (§6) oraz jedynemu writerowi `ProjectApplication<FileProjectRepository>` (poprawka do ADR 0033, §3.1). Dotychczasowe endpointy bytes-only (`POST /v2/persistence/projects`, `/open`, `/authoring`) pozostają w 100% wstecznie kompatybilne.

### 7.1 Mapa endpointów projektów

| Metoda i ścieżka | Przeznaczenie | Kluczowe kody błędów |
|---|---|---|
| `POST /v2/persistence/projects/open-path` | Otwiera i waliduje projekt `.fms` bezpośrednio z dysku serwera (po `path` w `DataRootPolicy` lub po `workspace_item_id` z `workspace.db`). Rejestruje zdarzenie `Open` w `workspace.db`. | `400 invalid_project_document`, `403 path_outside_data_root`, `404 file_not_found` / `workspace_item_not_found`, `413 project_archive_too_large`, `422 session_archive_requires_import` |
| `POST /v2/persistence/projects/save` | Serwerowy **Save** (in-place z optimistic concurrency) oraz **Save As** (na nową ścieżkę lub z jawnym `overwrite: true`) przez `ProjectApplication<FileProjectRepository>::commit`. Rejestruje zdarzenie `Save` + miniaturkę w `workspace.db`. | `400 invalid_scene_document`, `403 path_outside_data_root` / `path_read_only`, `409 file_already_exists`, `409 project_revision_conflict`, `409 project_identity_conflict`, `409 project_read_only`, `409 writer_lock_busy` |
| `POST /v2/persistence/projects/record-outcome` | Zapisuje wynik uruchomienia (wpis w `project/provenance.json` + opcjonalny podgląd `{ png_base64, colouring }` — pełna parzystość z Tauri) bezpośrednio do pliku `.fms` na serwerze przez `FileProjectRepository::commit` i współdzielony writer `fullmag_workspace_inspect::provenance`. | `400 invalid_preview`, `403 path_outside_data_root`, `404 file_not_found`, `409 project_revision_conflict` / `project_identity_conflict` / `project_read_only` |
| `POST /v2/persistence/projects/upload` | Strumieniowy upload `multipart/form-data` lokalnego pliku `.fms` z komputera użytkownika na serwer (do wybranego `target_dir` w `DataRootPolicy` lub katalogu tymczasowego `<state_root>/tmp/project-uploads/<uuid>/`), z opcjonalnym otwarciem (`open: true`). Jeśli przesłany plik to czyste archiwum sesji → zapisuje go w `<state_root>/tmp/staged-imports/<token>.fms` i zwraca `422` z `staged_import_token`. | `400 invalid_project_document`, `403 path_outside_data_root`, `409 file_already_exists`, `413 upload_too_large`, `422 session_archive_requires_import` |
| `GET /v2/persistence/projects/download?path=<abs>` | Uwierzytelnione, strumieniowe pobranie pliku `.fms` z serwera (`application/octet-stream`, `Content-Disposition: attachment`). | `400 invalid_path`, `403 path_outside_data_root`, `404 file_not_found` |
| `POST /v2/persistence/imports/upload` | Dedykowany strumieniowy upload `multipart/form-data` dla dużych (`>96 MiB`) archiwów sesji `.fms` z komputera użytkownika (`.layer(DefaultBodyLimit::disable())`, limit `max_upload_bytes`). Zapisuje plik w `<state_root>/tmp/staged-imports/<token>.fms`, wykonuje preflight ADR 0038 i zwraca `{ staged_import_token, inspection }`. | `400 invalid_fms_preflight`, `413 upload_too_large` |
| `POST /v2/persistence/imports/inspections/from-path` | Preflight archiwum sesji (`manifest/session.json`) ze ścieżki na serwerze (`path` w `DataRootPolicy`/`session_dir`) **albo** po `staged_import_token` (bez przesyłania base64 przez przeglądarkę). | `400 invalid_fms_preflight`, `403 path_outside_data_root`, `404 file_not_found` / `staged_import_expired` |
| `POST /v2/sessions/current/persistence/imports/from-path` | Commit/import archiwum sesji ze ścieżki na serwerze (`path`) **albo** po `staged_import_token` (z pełną walidacją ADR 0038 i sprzątaniem pliku staged po udanym imporcie). | `400`, `403`, `404`, `409 session_id_conflict` |

### 7.2 Kontrakty żądań i odpowiedzi (schematy JSON)

**`POST /v2/persistence/projects/open-path`**
```json
// Request (dokładnie jedno z: path lub workspace_item_id)
{
  "path": "/mnt/lustre/users/kowalski/fullmag/skyrmion.fms",
  "workspace_item_id": null,
  "include_archive_base64": false
}

// Response 200 (ServerProjectDocumentResource)
{
  "project_id": "proj-...",
  "name": "skyrmion",
  "schema_version": "project/1.0",
  "revision": 4,
  "persisted_revision": 4,
  "dirty": false,
  "mode": "read_write",
  "read_only_reason": null,
  "source_hash": "sha256...",
  "size_bytes": 184320,
  "server_path": "/mnt/lustre/users/kowalski/fullmag/skyrmion.fms",
  "workspace_item_id": "42",
  "migration": { "migrated": false, "source_schema": "project/1.0", "target_schema": "project/1.0", "can_write": true, "warnings": [] },
  "authoring_scene_document": { "version": "scene.v2", "...": "..." },
  "embedded_script_source": "...",
  "archive_base64": null
}
```
- **Dyskryminacja manifestu i zachowanie `parse_legacy_archive`:** wstępna inspekcja wpisów ZIP rozróżnia:
  - **czyste archiwum sesji** (`manifest/session.json` bez `manifest/project.json` i bez `manifest/workspace.json`) → `422 Unprocessable Entity` z `code: "session_archive_requires_import"` oraz diagnostyką `archive_kind: "session"` (przy `projects/upload` dodatkowo `staged_import_token`), co pozwala UI zaproponować 1-klikowy import sesji przez `POST /v2/sessions/current/persistence/imports/from-path` bez ponownego uploadu;
  - **projekt bieżący lub legacy** (`manifest/project.json` lub `manifest/session.json` + `manifest/workspace.json`) → przekazywane wprost do `FileProjectRepository::open`, zachowując w pełni ścieżkę migracji `parse_legacy_archive` (`file_repository.rs:95-99, 513-639`).
- **Cienki control plane i cykl życia plików tymczasowych przy `projects/upload`:**
  - `include_archive_base64` jest domyślnie `false`, dzięki czemu otwarcie dużego projektu `.fms` nie serializuje kilkudziesięciu MB base64 do pamięci przeglądarki.
  - Gdy `POST /v2/persistence/projects/upload` jest wywołane bez `target_dir`, plik trafia tymczasowo do `<state_root>/tmp/project-uploads/<uuid>/<sanitized_name>.fms` (sprzątanego przy starcie serwera oraz po TTL, np. 24h). Przy `open: true` serwer zwraca `server_path: null` (a `ProjectDocumentController` ustawia `storageLocation: null`), dzięki czemu projekt otwiera się jako **odłączony (detached)** i pierwszy `Save` kieruje użytkownika do `Save As` w docelowym folderze `data_root` — nigdy nie wiążąc edycji z efemeryczną ścieżką tymczasową.
  - Gdy `target_dir` jest podane (wewnątrz `DataRootPolicy`), plik jest zapisywany bezpośrednio w `target_dir`, a `open: true` zwraca kanoniczny `server_path` (`storageLocation: { kind: "server", path }`).
  - Dla czystego archiwum sesji wykrytego w `projects/upload` plik jest przenoszony do `<state_root>/tmp/staged-imports/<token>.fms` (nie ujawniając surowej ścieżki `state_root` klientowi!) i zwracany jako `staged_import_token` w odpowiedzi `422` (ważny do jednorazowego importu lub wygaśnięcia TTL / restartu).

**`POST /v2/persistence/projects/save`**
```json
// Request (ProjectServerSaveRequest)
{
  "target_path": "/mnt/lustre/users/kowalski/fullmag/skyrmion.fms",
  "source_path": "/mnt/lustre/users/kowalski/fullmag/skyrmion.fms",
  "archive_base64": null,
  "name": "skyrmion",
  "expected_project_id": "proj-...",
  "expected_revision": 4,
  "scene_document": { "version": "scene.v2", "...": "..." },
  "applied_source": "import fullmag as fm\n...",
  "save_as": false,
  "overwrite": false,
  "force_replace_different_project": false
}

// Response 200 (istniejący plik) / 201 (nowy plik) — ProjectServerSaveResource
{
  "project_id": "proj-...",
  "previous_project_id": null,
  "revision": 5,
  "server_path": "/mnt/lustre/users/kowalski/fullmag/skyrmion.fms",
  "workspace_item_id": "42",
  "source_hash": "sha256...",
  "size_bytes": 191004,
  "save_as": false,
  "durability": {
    "kind": "filesystem_synced",
    "data_file_synced": true,
    "parent_directory_synced": true,
    "power_loss_qualified": false
  }
}
```
- **Reguły walidacji, scalania stanu (`source_path`) i rozszerzenia `crates/fullmag-application`:**
  1. `target_path` musi kończyć się na `.fms` (case-insensitive) i przejść `DataRootPolicy::resolve_new_target`.
  2. **Scalanie z `source_path` (tryb cienkiego klienta, gdy `archive_base64 == null`):** dla zarówno `save` jak i `save_as`, jeśli przekazano `source_path` (w `DataRootPolicy`), backend otwiera najpierw `source_path` przez `FileProjectRepository::open` (weryfikując `expected_project_id` i `expected_revision` źródła, jeśli zostały podane, co chroni przed utratą zmian z innego okna nawet przy `save_as`), a następnie przenosi do kandydackiej koperty (`ProjectEnvelope`) wszystkie osadzone zasoby STL (`project/assets/imported-geometry/*`), nieprzezroczyste dokumenty (`project/provenance.json`, `project/preview/thumb.png` i nieznane dokumenty) oraz niemutowalny wpis `project/source/script.py` (ADR 0091 R3). Następnie nakłada nowe `scene_document` / `applied_source` / `name` oraz dopakowuje nowo przywołane zasoby STL z `DataRootPolicy` + `session_dir` (ta sama ścieżka co `authoring_update_blocking`, `projects.rs:2641-2647`).
  3. **Rozszerzenie kontraktu `crates/fullmag-application` (`repository.rs:30-40`, `file_repository.rs:140-186`, `application.rs:483-546`):**
     Dodajemy jawny `CommitOverwritePolicy` w `RepositoryCommitRequest` (oraz opcję polityki w `ProjectApplication::save_as`):
     - `CreateOnly`: dla nowego pliku (`!overwrite`); jeśli cel istnieje → `409 file_already_exists`.
     - `UpdateExistingSameProject { expected_project_id, expected_revision }`: dla `save_as == false` (lub `save_as == true && overwrite == true` na tę samą tożsamość projektu); wymaga zgodności `project_id` + `revision` oraz `can_write == true` pod lockiem `.fullmag-writer.lock`, zachowując `project_id` i podbijając rewizję; niezgodność → `409 project_revision_conflict` / `409 project_identity_conflict` / `409 project_read_only`.
     - `ReplaceExistingWritableProject`: wyłącznie dla `save_as == true && overwrite == true && force_replace_different_project == true`; pod lockiem `.fullmag-writer.lock` weryfikuje brak symlinków, parsuje istniejący cel i **odmawia nadpisania**, jeśli cel jest projektem `read_only` o nowszym schemacie (`can_write == false` → `409 project_read_only`) lub nie jest poprawnym projektem FullMag `.fms` (`409 target_not_writable_project`); dla zapisywalnego projektu generuje nowy `ProjectId` (z `previous_project_id` w odpowiedzi) i wykonuje atomową publikację `.part` + `sync_all` + `rename` + `sync_parent`.
     - Gdy `save_as == true && overwrite == true && !force_replace_different_project`, a plik docelowy ma inny `project_id` → `409 project_identity_conflict` (z nazwą i `project_id` pliku docelowego, aby UI wyświetliło jawne potwierdzenie nadpisania innego projektu).
  4. **Stemplowanie `project/provenance.json` po stronie serwera:** przed `commit` backend wywołuje współdzielony writer `fullmag_workspace_inspect::provenance::stamp_envelope` (wyciągnięty z `apps/desktop/src-tauri/src/provenance.rs`), dopisując wpis zapisu z tożsamością autora serwera (`FULLMAG_AUTHOR_IDENTITY` lub `<os_user>@<hostname>`, nigdy niesprawdzona tożsamość z klienta) i zachowując istniejącą miniaturkę (`carry_thumbnail`).
  5. Po sukcesie `commit` serwer rejestruje/odświeża element w `workspace.db` (`Actor::Web`, `EventKind::Save`, aktualizacja miniaturki i metadanych) — best-effort (nie cofa udanego zapisu pliku).

**`POST /v2/persistence/projects/record-outcome`**
- **Pełna parzystość z Tauri (`apps/desktop/src-tauri/src/commands.rs:575-672`):** przyjmuje:
  ```json
  {
    "path": "/mnt/lustre/users/kowalski/fullmag/skyrmion.fms",
    "expected_project_id": "proj-...",
    "expected_revision": 5,
    "run_entry": { "run_id": "...", "started_at": "...", "status": "completed", "...": "..." },
    "preview": { "png_base64": "...", "colouring": "mz" }
  }
  ```
- **Współdzielony moduł provenance:** przenosimy stronę zapisującą z `apps/desktop/src-tauri/src/provenance.rs` (`record_save`, `record_run`, `record_preview`, `validate_preview`, `set_document`, `carry_thumbnail`, `stamp_envelope`, `THUMBNAIL_PATH`, `PNG_SIGNATURE`, `MAX_INLINE_THUMBNAIL_BYTES`) do `crates/fullmag-workspace-inspect/src/provenance.rs` (gdzie żyje już strona czytająca i gdzie `fullmag-application` jest już zależnością); `apps/desktop/src-tauri/src/provenance.rs` staje się cienkim re-eksportem.
- Handler otwiera plik w `DataRootPolicy`, weryfikuje `expected_project_id` i `expected_revision`, dopisuje `run_entry` przez `record_run` z serwerowym `author_identity` (`FULLMAG_AUTHOR_IDENTITY` lub `<os_user>@<hostname>`), a gdy podano `preview`: waliduje `colouring` (`PREVIEW_COLOURINGS`), sygnaturę PNG i `MAX_INLINE_THUMBNAIL_BYTES`, zapisuje `project/preview/thumb.png` oraz `record_preview` w `project/provenance.json`, publikuje atomowo przez `FileProjectRepository::commit`, odświeża `workspace.db` i zwraca zaktualizowany `ProjectServerSaveResource`.

---

## 8. Zunifikowana serwerowa przeglądarka plików, odczyt/pobieranie i zdalne skrypty

### 8.1 Nowa rodzina endpointów `/v2/fs/*` (`crates/fullmag-api/src/router_v2/handlers/server_fs.rs`)

> **Decyzja transportowa (bezpieczeństwo za reverse proxy):** Ścieżki plików w zapytaniach `GET` i `DELETE` przekazywane są jako **parametry query (`?path=...`)**, a w `POST` w ciele JSON/multipart — nigdy jako segmenty URL z zakodowanym `%2F`. Reverse proxy takie jak Nginx, Traefik czy MicroLab/JupyterHub często odrzucają lub przedwcześnie dekodują `%2F` w ścieżce URL; parametry query są całkowicie odporne na prefiksy proxy i znaki specjalne/Unicode.

| Metoda i ścieżka | Opis i kluczowe reguły |
|---|---|
| `GET /v2/fs/roots` | Zwraca listę skrótów korzeni dla paska bocznego `ServerFileBrowserDialog`: `data_root`, `extra_data_roots`, zapisane `workspace_roots` (odfiltrowane przez `DataRootPolicy`), oraz `current_session_dir` (jeśli aktywna sesja istnieje i przekazano `session_id` lub użyto sesji `current`). |
| `GET /v2/fs/browse?path=<abs>&include_hidden=false&filter_ext=.fms,.py` | Uwięzione listowanie katalogu (`MAX_BROWSE_ENTRIES = 2000`, z polem `truncated: bool`). Gdy `path` pominięte → domyślnie `data_root`. Każdy wpis zwraca `{ name, path, kind, size_bytes, modified_unix_ms, readable, writable }`. Rozszerzony `ServerFsEntryKind`: `dir`, `run_dir`, `zarr`, `project` (`.fms`), `script` (`.py`), `mesh` (`.stl`/`.msh`/`.vtk`/`.vtu`/`.step`/`.stp`), `field_state` (`.ovf`/`.omf`/`.field-state.json`), `hdf5` (`.h5`/`.hdf5`), `csv` (`.csv`/`.tsv`), `file`. `parent_path` jest `null`, gdy `current_path` jest korzeniem jaila (uniemożliwia nawigację wyżej). |
| `POST /v2/fs/mkdir` | JSON `{ parent_path, name }` → tworzy pojedynczy podkatalog przez zakotwiczony `openat`/`mkdirat(O_NOFOLLOW)` w `DataRootPolicy`. Odrzuca `/`, `\`, `..`, nazwy zastrzeżone. Zwraca `201` z metadanymi utworzonego wpisu lub `409 already_exists`. |
| `POST /v2/fs/rename` | JSON `{ path, new_name }` → bezpieczne `renameat` wewnątrz tego samego katalogu rodzica w `DataRootPolicy`; odrzuca zmianę nazwy samego korzenia jaila oraz nadpisanie istniejącego celu (`409 already_exists`). |
| `DELETE /v2/fs/entry?path=<abs>&recursive=false` | Usuwa plik lub pusty katalog (rekurencyjnie tylko przy `recursive=true` z zakazem podążania za symlinkami — `symlink_metadata` + bezpieczny walk); **nigdy** nie pozwala usunąć żadnego korzenia `DataRootPolicy` ani katalogu `FULLMAG_STATE_ROOT` (`403 protected_root`). |
| `GET /v2/fs/read?path=<abs>&max_bytes=<u64>` | Ograniczony odczyt tekstowy UTF-8 (domyślnie i max `8 MiB`, `DISK_SCRIPT_IMPORT_MAX_BYTES`) dla `.py`, `.json`, `.csv`, `.txt`, `.log`, `.md`. Odrzuca pliki binarne / nie-UTF-8 (`415 unsupported_media_type`) i symlinki uciekające poza jail. Zwraca `{ path, name, size_bytes, sha256, content, truncated }`. |
| `GET /v2/fs/download?path=<abs>` | Uwierzytelnione, strumieniowe pobranie dowolnego pliku z `DataRootPolicy` (`tokio::fs::File` + `ReaderStream`, `O_NOFOLLOW`, stały bufor 64 KiB, `Content-Disposition: attachment; filename="..."`, `Cache-Control: no-store`, `Content-Length`). |
| `POST /v2/fs/upload` | Strumieniowy upload `multipart/form-data` (pola: `target_dir`, `conflict_policy: fail \| overwrite \| auto_rename`, `file` — jeden lub wiele plików) do dowolnego zapisywalnego katalogu w `DataRootPolicy` (obsługuje przycisk `Upload from computer…` w `ServerFileBrowserDialog`). |

**Kompatybilność wsteczna z `/v2/workspace/*`:**
- `GET /v2/workspace/browse` deleguje do tej samej implementacji `DataRootPolicy` i mapuje wpisy do swojego dotychczasowego DTO (`WorkspaceBrowseResponse`), więc żaden istniejący klient się nie psuje, a jednocześnie znika luka braku jaila.
- Dodajemy dwa brakujące endpointy dla elementów zarejestrowanych w `workspace.db`:
  - `GET /v2/workspace/items/:id/content` — ograniczony odczyt tekstu UTF-8 dla `ItemKind::Script` (≤8 MiB, weryfikowany przez `DataRootPolicy`),
  - `GET /v2/workspace/items/:id/download` — strumieniowe pobranie pliku dla `ItemKind::Project` (`.fms`) oraz `ItemKind::Script` (`.py`), uzupełniające istniejący `GET /v2/workspace/items/:id/archive` (zip dla `ItemKind::Result`).

### 8.2 Zdalne skrypty Python (zgodność z ADR 0091 R1–R3)

1. **`POST /v2/persistence/projects/from-script` oraz `POST /v2/sessions/previews/from-script`:**
   - Zdejmujemy ograniczenie odrzucające `script_item_id` (`script_project.rs:161-167`) oraz dodajemy opcjonalne `server_path`:
     - `source`: tekst inline (jak dotąd, ≤1 MiB), LUB
     - `script_item_id`: odczyt z `workspace.db` (weryfikacja `ItemKind::Script` + `DataRootPolicy`), LUB
     - `server_path`: odczyt pliku `.py` z `DataRootPolicy` / `session_dir` (≤8 MiB zgodnie z `DISK_SCRIPT_IMPORT_MAX_BYTES`).
   - Nadal **bezwzględnie** wymaga `consent.executed_by_user == true` (ADR 0091 R1/R3), limit approval gate i tego samego prywatnego stagingu helpera, z `allowed_roots` obejmującymi katalog skryptu (wewnątrz `DataRootPolicy`) oraz `session_dir` dla rozwiązywania relatywnych plików `.stl`.
2. **`POST /v2/sessions/current/model/script/save-as` (nowy endpoint zastępujący Tauri `script_save_and_bind` w Web/Remote):**
   - Request: `{ target_path, source, overwrite: bool, bind_session: bool }` (weryfikacja limitu `MAX_SCRIPT_SOURCE_BYTES`, `x-fullmag-session-scope`, uprawnień autoryzacji skryptów).
   - Waliduje `target_path` przez `DataRootPolicy::resolve_new_target` (wymaga rozszerzenia `.py`, odrzuca read-only `/opt/fullmag/source` bez mapowania `FULLMAG_SCRIPT_OUTPUT_ROOT`, `O_NOFOLLOW`, `409 file_already_exists` gdy `!overwrite`).
   - Zapisuje atomowo UTF-8 bez BOM (przez `disk::open_anchored_target_parent` + `write_file_atomically_in_dir`), rejestruje skrypt w `workspace.db` (`ItemKind::Script`, `EventKind::Save`), a jeśli `bind_session == true`: podpina `snapshot.session.script_path = canonical_target`, podbija `script_binding_id` / `binding_revision` / `script_revision` (unieważniając starą zgodę — ADR 0091 R3) i emituje thin WS `Script` invalidation.
3. **`POST /v2/sessions/current/model/script/bind`, autoryzacja mutacji skryptów i fail-closed CORS/CSRF:**
   - Rozszerzenie `ScriptBindRequest` o opcjonalny `server_path` (alternatywnie do `workspace_item_id`), walidowany przez `DataRootPolicy` i rejestrowany w `workspace.db`.
   - **Aktualizacja `crates/fullmag-api/src/router_v2/middleware/cors.rs`:**
     - Dodać `HeaderName::from_static("x-api-contract-version")` do `explicit_headers` (`cors.rs:78-94`), aby preflight CORS dla uploadów XHR `multipart/form-data` (wysyłających `x-api-contract-version`) działał poprawnie cross-origin.
     - W trybach `remote` i `remote-controlled` **wyłączyć** domyślny fallback `AllowOrigin::Any` (`cors.rs:140-145`): jeśli nie ustawiono `FULLMAG_CORS_ALLOW_ORIGINS` (ani legacy `FULLMAG_API_CORS_ALLOWED_ORIGIN`), serwer nie wysyła wildcardowych nagłówków CORS (dostęp z przeglądarki ściśle same-origin, fail-closed przeciw CSRF przy proxy OAuth). Fallback `AllowOrigin::Any` pozostaje wyłącznie w trybie `local`.
   - **Autoryzacja mutacji skryptów (`verify_desktop_authoring_pin` w `script_authoring.rs:2285-2310`):**
     - W trybie `local`: bez zmian (dotychczasowy pin Tauri przy ustawionym `FULLMAG_SCRIPT_AUTHORING_PIN` / bypass Docker DEV).
     - W trybach `remote` i `remote-controlled` z ustawionym `FULLMAG_API_AUTH_TOKEN` (żądanie przeszło już `bearer_auth_middleware`) lub z ważnym `x-fullmag-compute-operator-token`: operacje `apply`/`restore`/`bind`/`save-as` są dopuszczone bez blokowanego przez CORS nagłówka `x-fullmag-authoring-pin` (`cors.rs:250`).
     - W trybie `remote` z `FULLMAG_ALLOW_INSECURE_NO_AUTH=1` (np. za zaufanym proxy OAuth MicroLab) i nieustawionym `FULLMAG_SCRIPT_AUTHORING_PIN`: operacje `apply`/`restore`/`bind`/`save-as` są dopuszczone **wyłącznie po przejściu ścisłego strażnika CSRF/Origin** — serwer wymaga, aby nagłówek `Sec-Fetch-Site` (jeśli obecny) miał wartość `"same-origin"` lub `"none"` ORAZ aby `Origin` zgadzał się z `Host` (same-origin) lub znajdował się na jawnej liście `FULLMAG_CORS_ALLOW_ORIGINS`; naruszenie zwraca `403 csrf_origin_rejected`. W każdym przypadku obowiązuje modal jawnej zgody użytkownika z ADR 0091 R3 (`consent.executed_by_user == true`).

---

## 9. Katalog bieżącej sesji i strumieniowy upload (`axum/multipart`)

### 9.1 Gwarantowany, izolowany katalog sesji na dysku

**Problem w obecnym kodzie:** sesje scratch (`POST /v2/sessions`) mają `artifact_dir = ""` i `script_path = ""`, przez co wszystkie sesje scratch zapisują wgrane zasoby do jednego współdzielonego `<workspace_root>/artifacts/imports/` pod zmienioną nazwą `asset-<uuid>-<name>`, bez aktualizacji `snapshot.session.artifact_dir`.

**Nowy układ na dysku (tworzony deterministycznie już w `POST /v2/sessions` oraz przy imporcie/starcie sesji):**

```text
<session_files_root>/<session_folder_key>/        # <- `session_dir` (katalog roboczy sesji widoczny w UI „Files”)
├── disk.stl                                      # <- pliki wgrane przez użytkownika (ORYGINALNE bezpieczne nazwy!)
├── init_state.ovf
├── inputs/
│   └── params.csv
├── helper.py
└── .fullmag/                                     # <- ukryty katalog wewnętrzny (nie zaśmieca drzewa plików użytkownika)
    ├── artifacts/                                # <- `snapshot.session.artifact_dir` (zawsze niepusty!)
    │   ├── imports/                              # <- wsteczna kompatybilność dla legacy `assets/import`
    │   └── field-states/
    ├── exports/                                  # <- `managed_export_copy_path` (*.canonical.py)
    └── scene_document.py                         # <- domyślny wygenerowany skrypt sesji scratch
```

- **Gdzie leży `<session_files_root>`:**
  - W `remote` / `remote-controlled` (lub gdy ustawiono `FULLMAG_DATA_ROOT`): `<data_root>/.fullmag-sessions` (albo nadpisanie `FULLMAG_SESSION_FILES_ROOT`). Dzięki temu pliki sesji leżą na współdzielonym HPC FS w przestrzeni użytkownika, są widoczne w `ServerFileBrowserDialog` (skrót `Current Session`) i automatycznie należą do `DataRootPolicy`.
  - W `local` bez `FULLMAG_DATA_ROOT`: `<current_workspace_root>/sessions`.
- **Izolacja między sesjami:** `<session_folder_key>` używa istniejącego bezkolizyjnego klucza `crate::script::session_folder_key(&session_id)` (`<sanitized_prefix>-<sha256_16>`). Dwie równoległe sesje nigdy nie współdzielą katalogu ani plików.
- **Własność katalogu sesji dla KAŻDEGO typu sesji (bezpieczeństwo `?purge_files=true`):**
  - `<session_dir>` jest **ZAWSZE** dedykowanym podkatalogiem `<session_files_root>/<session_folder_key>/` dla **wszystkich** sesji: scratch (`POST /v2/sessions`), uruchomionych ze skryptu (`fullmag script.py`), podpiętych przez CLI oraz zaimportowanych z archiwum `.fms`.
  - `<session_dir>` **nigdy** nie wskazuje na katalog źródłowy ze skryptem użytkownika, dzięki czemu `DELETE /v2/sessions/{id}?purge_files=true` **nigdy** nie może skasować plików źródłowych ani katalogów projektów użytkownika.
- **Koniec pustego `artifact_dir`:** `scratch_snapshot` (`sessions/create.rs:1021-1104`) oraz pozostałe ścieżki tworzenia/importu sesji otrzymują `session_dir: PathBuf`, tworzą `<session_dir>` oraz `<session_dir>/.fullmag/artifacts` i **zawsze** ustawiają:
  - `snapshot.session.session_dir = session_dir.display().to_string()` (nowe pole w `SessionManifest` i `SessionSummary` zwracane w `/v2/sessions/current` oraz `/v2/sessions/current/status`),
  - `snapshot.session.artifact_dir = session_dir.join(".fullmag/artifacts").display().to_string()`.
- **Integracja z Pythonem, STL i field states (jednoznaczna kolejność wyszukiwania):**
  1. Przy uruchamianiu helpera Python (`apply_authoring_script`, `export_scene_document`, `run_script_helper`, `accepted_study_worker`):
     - **Sesja scratch (brak zewnętrznego `script_path`):** `logical_script_path = <session_dir>/.fullmag/scene_document.py` (zamiast globalnego `<workspace_root>/scene_document.py`), `current_dir = <session_dir>`, `FULLMAG_SESSION_DIR = <session_dir>`, a `<session_dir>` jest na początku `PYTHONPATH` — użytkownik wgrywa `disk.stl` lub `inputs/init.ovf` w panelu **Files** i w skrypcie odwołuje się wprost przez `"disk.stl"` / `"inputs/init.ovf"`.
     - **Sesja ze skryptu / zbindowana do zewnętrznego `script_path`:** `logical_script_path = <canonical_script_path>`, `current_dir = <script_dir>` (zachowuje pełną kompatybilność ze względnymi ścieżkami obok skryptu użytkownika), `FULLMAG_SESSION_DIR = <session_dir>`, `PYTHONPATH` zawiera najpierw `<script_dir>`, a tuż po nim `<session_dir>`; rozwiązywanie względnych zasobów (STL w `imported_geometry_sources.rs`, trajektorie w `trajectory_postprocessing.rs`, field states w `resolve_session_artifact_ref`) szuka kolejno w `<script_dir>`, a następnie w `<session_dir>` (a w Pythonie zawsze dostępne jest jawne `os.environ["FULLMAG_SESSION_DIR"]`).
  2. **Cykl życia i sprzątanie:** `DELETE /v2/sessions/{session_id}` domyślnie **nie kasuje bezpowrotnie** plików użytkownika z `<session_dir>` (chroni dane po przypadkowym zamknięciu karty); dodajemy opcjonalny parametr query `?purge_files=true` (dla jawnego usunięcia wyłącznie dedykowanego `<session_dir>` z potwierdzeniem). Zniszczone/osierocone pliki `.part` z przerwanych uploadów są natychmiast sprzątane przez RAII `Drop` guard w handlerze uploadu oraz przy starcie serwera.
  3. **Zakres pakowania sesyjnego `.fms` (domyślna decyzja v1 — oznaczona w §12.1 do potwierdzenia użytkownika):** eksport archiwum sesji (`POST /v2/sessions/current/persistence/exports`, `crates/fullmag-session/src/fms.rs`) w v1 nadal pakuje **wyłącznie zasoby powiązane ze sceną i magazynem sesji** (bez zmiany binarnego formatu archiwum sesji i bez ryzyka nieintencjonalnego napuchnięcia `.fms` o setki MB niepowiązanych plików tymczasowych). Dowolne pliki pomocnicze wgrane do `<session_dir>` pozostają dostępne i pobieralne przez panel `Session Files` oraz na dysku PCSS w `<data_root>/.fullmag-sessions/<key>/`.

### 9.2 Endpointy plików sesji (`/v2/sessions/current/files/*` → automatycznie `/v2/sessions/{session_id}/files/*`)

Dzięki istniejącemu middleware `session_target.rs` i post-procesorowi OpenAPI `add_explicit_session_id_paths` (`openapi_v2.rs:1772`), rejestracja tras pod `/v2/sessions/current/files...` automatycznie zapewnia wielosesyjną obsługę `/v2/sessions/{session_id}/files...`:

| Metoda i ścieżka | Opis |
|---|---|
| `GET /v2/sessions/current/files?path=<rel_dir>` | Listuje zawartość `<session_dir>/<rel_dir>` (pomijając wewnętrzny katalog `.fullmag`). Zwraca `SessionFileListResource { session_id, session_dir, current_rel_path, parent_rel_path, entries, total_bytes, max_upload_bytes }`. |
| `POST /v2/sessions/current/files/upload` | **Strumieniowy `multipart/form-data`** (`axum::extract::Multipart`). Pola: opcjonalny `target_dir` (ścieżka względna w sesji), `conflict_policy` (`fail` \| `overwrite` \| `auto_rename`, domyślnie `fail`), oraz pole/pola `file`. |
| `POST /v2/sessions/current/files/mkdir` | JSON `{ path }` (względna ścieżka w sesji) → tworzy podkatalog(i) z `O_NOFOLLOW`. |
| `POST /v2/sessions/current/files/rename` | JSON `{ from_path, to_path }` (względne w sesji) → atomowe przeniesienie/zmiana nazwy bez nadpisywania (`409 file_exists`). |
| `DELETE /v2/sessions/current/files?path=<rel_path>&recursive=false` | Usuwa plik lub katalog w `<session_dir>` (blokuje usuwanie `.fullmag` i korzenia sesji). |
| `GET /v2/sessions/current/files/download?path=<rel_path>` | Strumieniowe pobranie pliku z `<session_dir>` (`O_NOFOLLOW`, `Content-Disposition: attachment`, `Authorization: Bearer`). |
| `GET /v2/sessions/current/files/read?path=<rel_path>` | Ograniczony odczyt tekstowy UTF-8 (≤8 MiB) do podglądu skryptów/CSV/JSON. |
| `POST /v2/sessions/current/persistence/assets/import-from-session` | JSON `{ relative_path, target_realization, limit_consent? }` — parsuje i rejestruje istniejący plik z `<session_dir>` (np. `.stl` po uploadzie multipart) jako zasób geometrii/field-state bez ponownego przesyłania bajtów i bez duplikowania pliku. |

### 9.3 Mechanika strumieniowego uploadu `axum/multipart` i spójność limitów

1. **Włączenie `multipart` w Cargo:** w głównym `Cargo.toml:37` zmienić:
   `axum = { version = "0.7", features = ["ws", "multipart"] }`
2. **Limit rozmiaru i stałe zużycie pamięci `O(1)`:**
   - Na trasach uploadu (`POST /v2/sessions/current/files/upload`, `POST /v2/fs/upload`, `POST /v2/persistence/projects/upload`, `POST /v2/persistence/imports/upload`) podpinamy wewnętrzny `.layer(DefaultBodyLimit::disable())` (który nadpisuje zewnętrzny 128 MiB limit z `main.rs:6608`), a twardy limit `state.max_upload_bytes` (domyślnie **512 MiB**, konfigurowalny przez `FULLMAG_MAX_UPLOAD_BYTES`) egzekwujemy **strumieniowo** podczas pętli `while let Some(chunk) = field.chunk().await?`:
     - każdy chunk zapisywany jest bezpośrednio do pliku stagingowego `.<name>.<uuid>.part` przez `tokio::fs::File` (w katalogu docelowym otwartym z `O_NOFOLLOW`), równolegle aktualizując `Sha256` i licznik bajtów,
     - przekroczenie `max_upload_bytes` natychmiast przerywa pętlę, RAII `Drop` kasuje `.part`, a handler zwraca `413 Payload Too Large` (`code: "upload_too_large"`, z polem `max_upload_bytes`),
     - po EOF: `file.sync_all()`, a następnie publikacja zgodnie z `conflict_policy`:
       - `fail`: `hard_link` + usunięcie `.part` (lub `renameat2(RENAME_NOREPLACE)` na lokalnym Linux FS); przy kolizji → `409 file_exists` z metadanymi istniejącego pliku (bez utraty istniejącego pliku!),
       - `overwrite`: atomowy `rename` nad celem (odrzucając symlink na celu!); jeśli nadpisany plik to aktualnie zbindowany `snapshot.session.script_path`, podbija `script_revision` i `binding_revision` oraz emituje `Script` invalidation (ADR 0091 R3),
       - `auto_rename`: dopisuje `-1`, `-2`, ... przed rozszerzeniem (zachowując złożone rozszerzenia `.zarr.zip`, `.field-state.json`, `.mesh.json`).
   - **Walidacja nazwy pliku:** zachowujemy oryginalną, czytelność nazwy po oczyszczeniu (tylko pojedynczy komponent lub bezpieczna ścieżka względna; odrzucanie NUL, znaków kontrolnych, `..`, segmentów `.fullmag`, nazw zastrzeżonych Windows).
   - **Odpowiedź uploadu (`SessionFileUploadResponse`):** lista `{ relative_path, absolute_path, name, size_bytes, sha256, kind, renamed_from?, summary? }` (gdzie dla `.stl`/`.msh`/`.mesh.json` dołączany jest opcjonalny lekki `ImportedAssetSummary` bez odrzucania innych typów plików takich jak `.py`, `.ovf`, `.csv`, `.npz`, `.txt`, `.fms`, `.step`).
3. **Zdarzenie WebSocket (`RealtimeResourceName`):**
   - Dodajemy wariant `SessionFiles` (`"session_files"`) do `RealtimeResourceName` (`crates/fullmag-api/src/schemas/realtime.rs:42-63`) oraz pole `session_files_revision: u64` do `RealtimeResourceRevisionMap` (`realtime.rs:9-38`).
   - Każda mutacja `/v2/sessions/current/files/{upload,mkdir,rename,DELETE}` podbija `session_files_revision` i publikuje thin WS invalidation z `recommended_fetch: Some("/v2/sessions/current/files")`, dzięki czemu panel **Files** i inne otwarte karty tej samej sesji odświeżają się natychmiast bez pollingu.
4. **Naprawa `GET /v2/sessions/current/data/artifacts`:**
   - Zmieniamy trasę w `router_v2/mod.rs:1200` z `:artifact_id` na wildcard `*artifact_id` **oraz** dodajemy trasę `GET /v2/sessions/current/data/artifacts/content?path=<rel_path>` (bezpieczną za reverse proxy przy ścieżkach zagnieżdżonych typu `imports/...`, `field-states/...`).
   - Zamieniamy buforujący `std::fs::read` w `handlers/data/artifacts.rs:154` na strumieniowy `tokio::fs::File` + `ReaderStream` z weryfikacją `O_NOFOLLOW` wewnątrz `artifact_dir`.
   - Rozszerzamy `resolve_session_artifact_ref` (`session_persistence.rs:7872`) o wyszukiwanie w `artifact_dir`, a następnie w `session_dir` (i odrzucenie pustego `artifact_dir` z `404` zamiast łączenia z CWD).
5. **Wyrównanie limitów w proxy i mostku Tauri:**
   - `apps/control-room/next.config.ts:416`: podnieść `experimental.proxyClientMaxBodySize` z `"128mb"` na spójne z domyślnym `FULLMAG_MAX_UPLOAD_BYTES` (np. `process.env.FULLMAG_PROXY_MAX_BODY_SIZE ?? "512mb"`).
   - `crates/fullmag-runtime-control/src/window_bridge.rs:70`: zachować `MAX_BRIDGE_REQUEST_BODY_BYTES = 128 MiB` dla żądań JSON, natomiast dla tras multipart upload (`/files/upload`, `/v2/fs/upload`, `/v2/persistence/projects/upload`, `/v2/persistence/imports/upload`) streamować ciało bezpośrednio do upstreamu w granicach `max_upload_bytes` (lub podnieść limit mostka spójnie z `FULLMAG_MAX_UPLOAD_BYTES`).

---

## 10. Architektura frontendu (`apps/control-room`) i powłoki desktop (`apps/desktop`)

Sekcja w pełni integruje specyfikację z #17 zgodnie z `frontend.md` (jeden `ControlRoomApi`, zero surowego `fetch()`, warstwa hooków zasobowych, spójny system szklany / Catppuccin Mocha & Latte).

### 10.1 `useRuntimeContext()`, `RemoteAuthGate` i `ControlRoomApi`
- `ControlRoomApi` udostępnia dwuetapowy start: `getPublicContext()` (`GET /v2/platform/public-context`, bez auth) oraz `getRuntimeContext()` (`GET /v2/platform/runtime-context`, po auth) przez zasób `useResource`.
- Gdy same-origin serwer w trybie `remote` zwraca `auth_required: true` i brak tokena w `sessionStorage` (lub serwer zwraca `401 unauthorized`), `KernelProvider` renderuje lekki `RemoteAuthGate` (formularz tokena Bearer zapisywany wyłącznie w `sessionStorage`, nigdy w `localStorage`/URL, z przyciskiem `Sign out` czyszczącym `sessionStorage`).
- `KernelProvider` rozwiązuje `ResolvedRuntimeContext` (z funkcjami `canUseLocalDesktopFs` i `isRemoteBackend` z §5.4) i wystawia hook `useRuntimeContext()` oparty na `useSyncExternalStore` (bezpieczny dla SSR).
- Nowe przestrzenie metod w typowanym `ControlRoomApi` (wygenerowane z OpenAPI v2 + cienkie wrappery strumieniowe):
  - `api.platform.{getPublicContext, getRuntimeContext}`
  - `api.fs.{roots, browse, mkdir, rename, deleteEntry, readText, downloadToDevice, upload}`
  - `api.persistence.projects.{openPath, saveToServer, recordOutcomeOnServer, uploadArchive, downloadArchive}`
  - `api.persistence.imports.{uploadArchive, inspectFromPath, commitFromPath}` (obsługuje `path` oraz `staged_import_token` przy `422` recovery)
  - `api.sessionFiles.{list, upload, mkdir, rename, deleteEntry, readText, downloadToDevice, importAssetFromSession}`
  - `api.downloadBinaryToDevice(path, filename)` — uwierzytelniony `fetch` przez `ControlRoomApi` (`Authorization: Bearer` + `credentials`) → `Blob` → `URL.createObjectURL` → `<a download>` + obsługa błędów toastem (zastępuje `<a href>` w `downloadUrl.ts:7-15`).
  - `useAuthenticatedBlobUrl(api, path)` dla `ProjectThumb.tsx` — pobiera miniaturki z Bearer auth, utrzymuje ograniczony cache w `thumbnailCache.ts` i wywołuje `URL.revokeObjectURL` przy ewakuacji/odmontowaniu (zgodne ze ścisłym CSP `img-src 'self' data: blob:` bez tokenów w URL).

### 10.2 Zunifikowany `ServerFileBrowserDialog`
- **Lokalizacja:** `apps/control-room/src/shared/files/ServerFileBrowserDialog.tsx` (+ `.model.ts`, `useServerDirectoryResource.ts`, `src/design/styles/file-browser.css`).
- **5 trybów (`ServerFileBrowserMode`):**
  1. `open-project` — filtruje katalogi + `.fms`; zatwierdzenie zwraca `{ path, entry }` do `openPath`.
  2. `save-project` — nawigacja + pole nazwy pliku (automatyczne `.fms`, sanitizacja `/` i `..`) + `New folder` + `AlertDialog` potwierdzenia nadpisania (z `overwrite` / `expected_project_id` / `expected_revision`).
  3. `pick-directory` — wybór katalogu na serwerze (+ `New folder`) dla New Problem, Indexed Locations, Analyze.
  4. `pick-file` — filtracja `acceptExtensions` (`.py`, `.stl`, `.ovf`, `.h5`, `.zarr.zip`, `.field-state.json`, `.csv`) z obsługą katalogów-pakietów (`allowBundleDirs` dla `.zarr` / `run_dir`).
  5. `browse` — ogólny menedżer plików serwera (`New folder`, `Rename`, `Delete` z `AlertDialog`, upload/download).
- **Kompozycja i UX (`frontend.md` §§3, 6–8):**
  - Radix/shadcn `Dialog` (`--fm-glass-strong`, `backdrop-filter` wyłącznie na kontenerze dialogu, nigdy na scrollowanych wierszach; obsługa `prefers-reduced-transparency` i `prefers-reduced-motion`).
  - **Nagłówek:** tytuł trybu + plakietka zakresu (`REMOTE · <label>` w akcencie teal vs `LOCAL · Data Root`).
  - **Pasek narzędzi:** klikalne breadcrumbs zakotwiczone na korzeniu jaila, edytowalne pole ścieżki (`JetBrains Mono`), `Up`, `Refresh`, `New folder`, lokalny filtr tekstowy.
  - **Dwukolumnowy układ (container queries):**
    - Lewy pasek skrótów: `Current Session` (gdy sesja aktywna), `Data Root`, `Workspace Roots`, `Recent Locations` (zapisywane w `localStorage` **z kluczem po `apiBaseUrl`**, aby ścieżki lokalne i PCSS nigdy się nie mieszały).
    - Tabela wpisów: ikona + nazwa (`Inter`; rozszerzenia/ścieżki `JetBrains Mono`), odznaka typu (`Project`, `Script`, `Simulation`, `Zarr`, `HDF5`, `Mesh`, `Field`, `Folder`, `File`), rozmiar (`tabular-nums`), data modyfikacji; pełna nawigacja klawiaturą (`ArrowUp`/`Down`, `Enter`, `Backspace`, `Esc`).
  - **Stopka:** po lewej jawne transfery (`Upload from computer…`, `Download copy to computer`, oraz opcjonalny przycisk `System dialog…` **widoczny wyłącznie gdy `canUseLocalDesktopFs(ctx) === true`**); po prawej pole nazwy (w `save-project`), `Cancel` i główny przycisk akcji.

### 10.3 Zakładka `Session Files` w Explorerze (`session-files`)
- **Integracja:** dodać `"session-files"` (`label: "Files"`, ikona `FolderOpen`) do `ExplorerTabId` (`explorerTypes.ts:34-43`), `EXPLORER_TABS` (`explorerTabs.ts:17-27`), `explorerStore.ts`, `explorer/manifest.ts`, `eventTypes.ts`, `ExplorerModule.tsx:1143`, `LIVE_ZONE2_EXPLORER_TAB_IDS` (`WorkspaceSideRail.model.ts:86-91`) oraz zarejestrować komendę `explorer.open-session-files` (dostępną z menu File, Command Palette i paska Script Editora).
- **Stan bezsesyjny (ADR 0039):** renderuje `EmptyState` bez kontrolek mutacji z przyciskiem `Browse Server Files…` otwierającym `ServerFileBrowserDialog(mode="browse")`.
- **Stan aktywnej sesji:**
  - Pasek narzędzi: breadcrumb względny (`.`), `Upload files…` (`<input type="file" multiple>`), `New folder`, `Refresh`, `Open in Server Browser`.
  - Pełnopanelowy dropzone Drag & Drop.
  - **Transport `ControlRoomApi.sessionFiles.upload`:** `FormData` (`multipart/form-data`) przez `XMLHttpRequest` zamknięty wewnątrz `ControlRoomApi` dla prawdziwego `upload.onprogress` w bajtach i `xhr.abort()`, z zachowaniem `Authorization: Bearer`, `withCredentials`, `x-fullmag-session-scope`, `x-api-contract-version` i przepisywania prefiksu URL `/v2/sessions/{id}/...`.
  - Wstępna walidacja rozmiaru względem `runtimeContext.max_upload_bytes` przed wysłaniem; nieblokujący pasek kolejki uploadu (`Progress.tsx`, bajty w `tabular-nums`, przycisk `Cancel` per plik, ponów/odrzuć przy błędzie, toast podsumowujący).
  - Polityka kolizji: domyślnie `conflict_policy="fail"`; przy `409 file_exists` prompt z wyborami `Overwrite`, `Keep both (auto-rename)`, `Cancel` (+ `Apply to all` dla wielu plików).
  - Akcje per wpis: `Copy relative path`, `Download` (uwierzytelniony Blob), kontekstowe `Use in workspace` (`.stl` → modal Import STL, `.ovf`/`.h5`/`.zarr.zip` → Load Field State / Analyze, `.fms` → Open Project / Restore State, `.py` → Open/Bind Script), `Rename`, `Delete` (`AlertDialog`).
  - Odświeżanie sterowane zasobem `useSessionFilesResource` podpiętym pod WS `session_files` (zero pollingu).

### 10.4 Pełna tabela migracji istniejących wywołań (11 obszarów z #6 i #17)

| # | Obszar / Pliki źródłowe | Obecny defekt | Docelowe zachowanie (Podejście A) |
|---|---|---|---|
| 1 | **Save / Save As / Open Project (cienki klient)** (`ProjectDocumentController.ts`, `shellCommands.ts`, `appMenuModel.tsx`, `projectWorkspaceCommandPolicy.ts`, `ScriptProjectActivation.ts`) | Niejednoznaczny `hostPath`; `ProjectDocumentController` wymaga `archive_base64` w RAM dla `canSave()`/`synchronizeAuthoring()`/`save()`; brak `Save As`; Tauri zapisuje na laptopie zamiast PCSS; `ScriptProjectActivation.ts:71-94` przekazuje obce ścieżki `output_storage` z innego OS. | Rozróżnialny `storageLocation: { kind: "server"; path; workspaceItemId? } \| { kind: "local_host"; path } \| null`. Dla `storageLocation.kind === "server"` i `archive_base64 === null`: `canSave()` jest aktywne (gdy `mode === "read_write"`), `synchronizeAuthoring()` trzyma brudne `scene_document`/`applied_source` po stronie klienta (pomijając roundtrip base64 `/v2/persistence/projects/authoring`), a `save`/`saveAs` wysyłają je bezpośrednio do `POST /v2/persistence/projects/save` z `source_path`, `expected_project_id`, `expected_revision`. Nowa komenda `workspace.save-project-as` (`Ctrl+Shift+S`). `open` używa `ServerFileBrowserDialog(mode="open-project")` + `open-path` (a przy `422` + `staged_import_token` oferuje 1-klikowe „Import as Session”). Niepoprawne ścieżki `output_storage` w otwartym `.fms` spadają z ostrzeżeniem (toast) do `outputStorageDefaults()` serwera. |
| 2 | **Record Run Outcome** (`ProjectDocumentController.ts:633-735`, `RunOutcomeConnector.tsx`) | Pomijane w Web / zdalnie; wymaga Tauri `project_record_outcome` i `archive_base64`. | Dla `storageLocation.kind === "server"` wywołuje `POST /v2/persistence/projects/record-outcome` z pełnym `preview: { png_base64, colouring }` (parzystość z Tauri, nawet gdy `archive_base64 === null`); Tauri tylko gdy `canUseLocalDesktopFs && local_host`. |
| 3 | **Start Screen Recent & Inspectors** (`StartScreen.tsx:363-369`, `RecentProjects.tsx:956-1038`, `ProjectDetails.tsx:118-146`, `ResultInspector.tsx:172-220`) | `openRecent` próbuje czytać ścieżki PCSS lokalnie przez Tauri; `Open script…` ukryte w Web; `reveal_in_file_manager` próbuje otworzyć ścieżkę PCSS na laptopie. | `openRecent` dla `origin === "api"` wywołuje `open-path` po `workspace_item_id`/`path`. `Browse…`, `Add file by path…` i `Open script…` używają `ServerFileBrowserDialog`. W trybie zdalnym zamiast `Reveal in file manager` wyświetlamy `Browse folder on server` + `Copy path` + uwierzytelniony `Download`. |
| 4 | **New Problem Dialog** (`NewProblemDialog.tsx:105,446-465,949-1045`) | `Browse…` wywołuje lokalny Tauri `pick_output_directory` (lub znika w Web). | `Browse…` aktywne gdy `server_file_browser === true`; otwiera `ServerFileBrowserDialog(mode="pick-directory")`. |
| 5 | **Indexed Locations** (`IndexedLocations.tsx:44,65-72,205-210`) | Używa lokalnego `pick_output_directory`. | Zastąpione przez `ServerFileBrowserDialog(mode="pick-directory")` we wszystkich topologiach. |
| 6 | **Skrypty na Start Screen i w Script Editorze** (`useWorkspaceSource.ts:132-193`, `scriptOpen.ts`, `ScriptInspector.tsx`, `scriptAuthoringBridgeActions.ts:324-394`, `shellCommands.ts:629-695`) | Czytanie/zapis `.py` wyłącznie przez Tauri; `scriptRunHost` uruchamia lokalny proces CLI. | Odczyt przez `GET /v2/workspace/items/:id/content` / `GET /v2/fs/read`; wybór i zapis przez `ServerFileBrowserDialog` + `POST .../model/script/save-as` / `bind`; `from-script` po `workspace_item_id`/`server_path`; `scriptRunHost` ściśle pod `canUseLocalDesktopFs`. |
| 7 | **Analyze Studio** (`DirectoryBrowserDialog.tsx`, `RunsSweepsLeftPanel.tsx`, `RunsCenterWorkspace.tsx`, `OpenSavedRunForm.tsx:161-208`, `PostprocessRightToolPanels.tsx:274-286`) | `DirectoryBrowserDialog` odizolowane i wycieka `Native Picker` Tauri; `OpenSavedRunForm` i `reference_m0_path` to gołe pola tekstowe. | `DirectoryBrowserDialog` jako cienki wrapper nad `ServerFileBrowserDialog` (bez natywnego pickera gdy `!canUseLocalDesktopFs`, recenty per `apiBaseUrl`); dodać przycisk `Browse…` do `OpenSavedRunForm` i `reference_m0_path`. |
| 8 | **Import/Export STL, Field States, Runtime States, CSV** (`geometry.import-stl`, `GeometryShapeSections.tsx:567-575`, `MagneticTextureCoreSections.tsx:1812-1895`, `StudyInspectorDialogs.tsx`, `StudyRecoverySpec.tsx:465-529`, `ReferenceImportSection.tsx`, `AbsorptionSpectrumSurface.tsx`) | Brak dialogu dla `geometry.import-stl` bez `input` (błąd z Ribbon/Explorer); base64 JSON ≤96 MiB; brak `.ovf` w pickerze field-state; błędny picker `.fms` w `StudyRecoverySpec`; brak wyboru plików z serwera/sesji. | Nowy `ImportStlDialog` (zakładki `Server / Session File` + `Upload from Computer` multipart + unit/scale); dodać `Browse / Upload…` obok `meshAssetPath`, `fieldSourcePath` (z `.ovf`) i `ImportStateDialog`; naprawić niespójność `.ovf`/`.npz` w `StudyRecoverySpec`; dla `export-state` / `save-field-state` dać wybór `Save to server…` lub `Download`; dla CSV dodać wtórny przycisk `Pick from server / session…`. |
| 9 | **Uwierzytelnione pobrania i miniaturki** (`downloadUrl.ts:7-15`, `ProjectThumb.tsx`, `apiPaths.ts:1418-1425`) | `<a href>` i `<img src>` nie przesyłają `Authorization: Bearer` → `401`. | `api.downloadBinaryToDevice` + `useAuthenticatedBlobUrl` z cache i `revokeObjectURL`. |
| 10 | **Remote Tab Lobby i bezsesyjny `project-workspace`** (`RemoteBackendWorkspaceHost.tsx:264-649`, `WorkspaceShellClient.tsx:599`) | Brak podglądu `server_mode`/`data_root`; brak otwierania projektów ani wyboru katalogów zapisu; `RemoteBackendWorkspaceHost` przełącza wyłącznie między `lobby` a `live-session` (brak bezsesyjnego widoku projektu). | Rozszerzyć stan `RemoteBackendConnection`, `RemoteBackendWorkspaceHost` i `ActiveWorkspaceShell` o 3-stanową maszynę widoków: **`lobby \| project-workspace \| live-session`**. Otwarcie projektu `.fms` z `RemoteBackendLobby` (`Open Project (.fms)…` lub kliknięcie wpisu w `Recent Projects & Results`) montuje bezsesyjny `UnifiedWorkspaceShell` (`mode="project-workspace"`) podpięty do `ControlRoomApi` i `ProjectDocumentController` tej zdalnej karty **bez** tworzenia sesji runtime ani startowania solvera (ścisła zgodność z ADR 0033 i ADR 0039). W `RemoteBackendLobby` dodać plakietkę `server_mode`/`data_root`, `Browse Server Files…`, picker `output_dir` w Create Simulation i listę `Recent Projects & Results` z `useWorkspaceItems()`. |
| 11 | **Tauri CSP i proxy DEV** (`apps/desktop/src-tauri/tauri.conf.json:13`, `apps/control-room/next.config.ts:416`, `window_bridge.rs:70`) | `connect-src 'self' http://localhost:* ws://localhost:*` blokuje HTTPS/WSS do PCSS w Tauri; proxy/bridge przycinają upload przy 128 MiB. | Zaktualizować CSP w `tauri.conf.json:13` na `default-src 'self'; connect-src 'self' http: https: ws: wss:; img-src 'self' data: blob:; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-eval'`; wyrównać limity proxy i mostka do `max_upload_bytes` (domyślnie 512 MiB). |

---

## 11. Architektura modułów (utrzymanie małych plików) i strategia weryfikacji

### 11.1 Podział na dedykowane moduły (zgodny z `contracts.md:317-321`)

**Backend Rust (`crates/fullmag-application`, `crates/fullmag-workspace-inspect`, `crates/fullmag-api`, `crates/fullmag-cli`, `crates/fullmag-runtime-control`):**
- `crates/fullmag-application/src/{repository.rs,file_repository.rs,application.rs}` — dodanie `CommitOverwritePolicy` (w tym bezpieczne `ReplaceExistingWritableProject` odmawiające nadpisania `can_write == false`, symlinków i plików niebędących projektami `.fms`) oraz rozszerzenie `ProjectApplication::save_as`.
- `crates/fullmag-workspace-inspect/src/provenance.rs` — przeniesienie strony zapisującej provenance (`record_save`, `record_run`, `record_preview`, `validate_preview`, `stamp_envelope`, `carry_thumbnail`, stałe miniaturki PNG) współdzielonej przez `fullmag-api` i `apps/desktop/src-tauri/src/provenance.rs`.
- `crates/fullmag-api/src/server_mode.rs` — parsowanie i walidacja `ServerDeploymentMode`, `FULLMAG_SERVER_MODE`, `FULLMAG_ALLOW_INSECURE_NO_AUTH`, `FULLMAG_MAX_UPLOAD_BYTES`, `FULLMAG_AUTHOR_IDENTITY` oraz strażnik fail-closed przy starcie `fullmag-api`.
- `crates/fullmag-api/src/data_root.rs` — `DataRootPolicy` (kanoniczny domyślny `$PWD` z fallbackiem `$HOME`), auto-detekcja HPC FS dla `state_root` + seeding/skan `workspace.db` przy starcie `fullmag-api`, zakotwiczona weryfikacja ścieżek (`resolve_existing_entry`, `resolve_new_target`, `resolve_relative_in_dir`) oraz reguły `output_storage` (`<data_root>/results` + `<state_root>/tmp`).
- `crates/fullmag-api/src/router_v2/middleware/{auth.rs,cors.rs}` — zwolnienie statycznego WebUI i `/v2/platform/public-context` z Bearer auth w trybie `remote`, dodanie `x-api-contract-version` do `explicit_headers`, wyłączenie fallbacku `AllowOrigin::Any` w trybach `remote*` oraz strażnik CSRF `Origin`/`Sec-Fetch-Site` dla trybu `remote` + `FULLMAG_ALLOW_INSECURE_NO_AUTH=1`.
- `crates/fullmag-api/src/session_files.rs` — przydział i układ dedykowanego `<session_dir>` dla wszystkich typów sesji, strumieniowy zapis `.part` z `Sha256` i politykami kolizji (`fail | overwrite | auto_rename`).
- `crates/fullmag-api/src/schemas/runtime_context.rs`, `schemas/server_fs.rs`, `schemas/session_files.rs` — czyste DTO + `utoipa::ToSchema` (w tym `PublicRuntimeContextResource` i `RuntimeContextResource`).
- `crates/fullmag-api/src/router_v2/handlers/platform/runtime_context.rs` — `GET /v2/platform/public-context` i `GET /v2/platform/runtime-context`.
- `crates/fullmag-api/src/router_v2/handlers/server_fs.rs` — `/v2/fs/{roots,browse,mkdir,rename,entry,read,download,upload}`.
- `crates/fullmag-api/src/router_v2/handlers/sessions/files.rs` — `/v2/sessions/current/files/{,upload,mkdir,rename,download,read}`.
- `crates/fullmag-api/src/router_v2/handlers/persistence/project_server_io.rs` — `/v2/persistence/projects/{open-path,save,record-outcome,upload,download}`, `/v2/persistence/imports/upload` oraz `imports/{inspections/,}from-path` z obsługą `staged_import_token` (osobny plik, bez rozbudowy 3567-liniowego `persistence/projects.rs`!).
- `crates/fullmag-cli/src/serve.rs` — podkomenda `fullmag serve` z domyślnym nadzorem `fullmag-runtime-service` (`--no-runtime-service` opt-out) i generowaniem tokena `--generate-auth-token`.

**Frontend (`apps/control-room`):**
- `src/kernel/runtime/runtimeContext.ts` + `useRuntimeContext.ts` + `RemoteAuthGate.tsx` (bramka Bearer `sessionStorage` dla same-origin `remote`)
- `src/kernel/api/serverFsApi.ts`, `src/kernel/api/sessionFilesApi.ts`, `src/kernel/api/authenticatedMedia.ts` (podpięte jako pola w jednym `ControlRoomApi`)
- `src/shared/files/ServerFileBrowserDialog.tsx` (+ `.model.ts`, `useServerDirectoryResource.ts`, `src/design/styles/file-browser.css`)
- `src/modules/explorer/session-files/SessionFilesPanel.tsx` (+ `SessionFilesUploadQueue.tsx`, `useSessionFilesResource.ts`)
- `src/modules/inspector/dialogs/ImportStlDialog.tsx`
- Aktualizacja `RemoteBackendWorkspaceHost.tsx` i `WorkspaceShellClient.tsx` o bezsesyjny widok `project-workspace` w Remote Tab (`lobby | project-workspace | live-session`).

### 11.2 Strategia weryfikacji (zgodna z zakazem `cargo test` z `CLAUDE.md:21`)

1. **Generacja kontraktów i bramki źródeł (bez hostowego `cargo test`):**
   - `just docker-dev-codegen` (regeneracja OpenAPI v2 + wygenerowanego klienta TypeScript w kontenerze `backend` worktree).
   - `just check-api-source` oraz `just check-cli-source` (kompilacja i weryfikacja źródeł Rust w kontenerze Docker worktree `fullmag-worktree-remote-mode-files-and-projects-1590cdf703c7e8df`).
   - `just lint-control-room-source` oraz `just check-control-room-production-source` (typecheck, ESLint, produkcyjny build Next.js w `apps/control-room`).
2. **Weryfikacja runtime HTTP / API (w uruchomionym kontenerze Docker worktree w trybach `local`, `remote` i `remote-controlled`):**
   - Testy scenariuszy bezpieczeństwa (curl / skrypt Python w środowisku kontenera):
     - Próba wyjścia poza `data_root` (`/etc/passwd`, `../`, symlink wskazujący na `/etc/hosts`) na `/v2/fs/*`, `/v2/workspace/browse`, `PUT /v2/analysis/persistence/sidecar`, `PUT /v2/platform/output-storage`, wpisach `workspace.db` spoza jaila oraz `POST /v2/persistence/projects/{open-path,save}` → deterministyczne `403 path_outside_data_root`.
     - Optimistic concurrency i nadpisanie Save As: zapis z nieaktualną `expected_revision` → `409 project_revision_conflict`; Save As na istniejący plik bez `overwrite` → `409 file_already_exists`; `force_replace_different_project: true` na projekt `read_only` lub plik niebędący projektem `.fms` → `409 project_read_only` / `409 target_not_writable_project`; czyste archiwum sesji przez `open-path`/`projects/upload` → `422 session_archive_requires_import` (z `staged_import_token` przy uploadzie i 1-klikowym importem przez `imports/from-path`), podczas gdy legacy projekt (`manifest/session.json` + `manifest/workspace.json`) migruje się poprawnie przez `parse_legacy_archive`.
     - Strumieniowy upload multipart pliku >128 MiB (np. 160 MiB) do `/v2/sessions/{id}/files/upload` i `/v2/persistence/imports/upload` → `201`/`200`, weryfikacja zachowanej nazwy pliku i sumy SHA-256; plik >`max_upload_bytes` → `413 upload_too_large` i brak osieroconego `.part`; preflight CORS przepuszcza `x-api-contract-version`, a brak `FULLMAG_CORS_ALLOW_ORIGINS` w `remote*` nie zwraca `Access-Control-Allow-Origin: *`.
     - Sesja scratch (`POST /v2/sessions`) i ze skryptu: dedykowany `<session_dir>` odrębny od katalogu skryptu (`?purge_files=true` nie narusza skryptu użytkownika); wgranie `disk.stl` + `run.py` odwołującego się do `"disk.stl"` → `POST .../model/script/apply` poprawnie ładuje geometrię z katalogu sesji; dwie równoległe sesje nie widzą nawzajem swoich plików; `GET .../data/artifacts/...` zwraca `200` (koniec `404`); domyślny `output_parent` w `remote*` = `<data_root>/results`, `temp_parent` = `<state_root>/tmp`.
     - Symulacja `remote` i `remote-controlled` z `FULLMAG_API_AUTH_TOKEN`: w `remote` `/` i `/v2/platform/public-context` zwracają `200` (bez ujawniania `hostname`/`data_root`), `/v2/platform/runtime-context` i pozostałe `/v2/*` zwracają `401` bez tokena i `200` z Bearer; w `remote` z `FULLMAG_ALLOW_INSECURE_NO_AUTH=1` mutacje skryptów przepuszczają same-origin i odrzucają cross-site (`403 csrf_origin_rejected`).
     - Bezpośredni start `fullmag-api` oraz `fullmag serve --mode remote-controlled --bind 0.0.0.0` bez tokena i bez `FULLMAG_ALLOW_INSECURE_NO_AUTH=1` → odmawiają startu; z `--generate-auth-token` → startuje z `static_ui_enabled: false` i nadzorowanym `fullmag-runtime-service`.
3. **Weryfikacja E2E w przeglądarce (Playwright / Control Room przeciwko Docker worktree):**
   - Topologia `remote` (same-origin Web z Bearer auth): wejście na `/` → `RemoteAuthGate` (token w `sessionStorage`) → Start Screen → `Open Project` przez `ServerFileBrowserDialog` → edycja sceny (z `archive_base64 === null` w `ProjectDocumentController`) → `Save` (in-place z provenance + `record-outcome` z `preview: { png_base64, colouring }`) → `Save As` (nowy folder przez `mkdir` + potwierdzenie nadpisania `AlertDialog`) → odświeżenie Start Screen i ponowne otwarcie z `Recent Projects` (z widoczną miniaturką przez `blob:` URL przy aktywnym Bearer tokenie).
   - Topologia `remote-controlled` (Remote Tab): połączenie przez `ConnectRemoteBackendDialog` z tokenem Bearer → otwarcie `.fms` z Remote Tab Lobby w bezsesyjnym `project-workspace` (zero wywołań tworzenia sesji!) → następnie utworzenie sesji z Remote Tab Lobby (z wyborem katalogu przez `ServerFileBrowserDialog`) → zakładka Explorer `Files` → Drag & Drop upload pliku `.stl` i `.ovf` (pasek postępu, test kolizji `409` → `Keep both`, `Copy relative path`, `Download`, `Delete`) → import wgranego `.stl` w scenie.
   - Weryfikacja stanu bezsesyjnego (ADR 0039): zakładka `Files` pokazuje `EmptyState` i nie emituje żadnych żądań `/v2/sessions/current/*`.
   - Czyste zamknięcie worktree po zakończeniu prac (`just worktree-close`).

---

## 12. Jawne decyzje projektowe i co pozostaje implementatorowi

### 12.1 Jawne decyzje projektowe podjęte przez autora specyfikacji (do ewentualnej korekty przez użytkownika)

1. **Domyślny limit uploadu `FULLMAG_MAX_UPLOAD_BYTES = 512 MiB` (zakres `1 MiB ..= 16 GiB`):** wystarczająco duży dla gęstych siatek `.stl`/`.msh`, `.ovf`, `.h5` i projektów `.fms`, a jednocześnie bezpieczny dla kontenerów/reverse proxy (Next.js `proxyClientMaxBodySize` wyrównany domyślnie do `512mb`).
2. **Podział pamięci PCSS (Split Local State vs Shared HPC `data_root`) i trwałe `output_storage`:** `SessionStore` i `workspace.db` pozostają na lokalnym POSIX FS węzła (zero ryzyka korupcji SQLite WAL i locków na Lustre/NFS), `data_root` leży na współdzielonym HPC FS; w `remote*` domyślny `output_parent` to trwałe `<data_root>/results` (nigdy efemeryczne `$SLURM_TMPDIR`), a domyślny `temp_parent` to szybki lokalny `<state_root>/tmp`.
3. **Kanoniczny domyślny `data_root` oraz niezmienniki startowe w `fullmag-api`:** gdy `FULLMAG_DATA_ROOT` nie jest ustawione, w trybach `remote*` domyślnym `data_root` jest `$PWD` (z fallbackiem na `$HOME` tylko gdy `$PWD` to `/` lub katalog systemowy/niezapisywalny). Strażnik fail-closed auth (`FULLMAG_ALLOW_INSECURE_NO_AUTH=1`), auto-detekcja HPC FS i seeding/skan `workspace.db` żyją w samym `fullmag-api` (nie tylko w `fullmag serve`), a `fullmag serve` domyślnie nadzoruje także `fullmag-runtime-service` (z opt-out `--no-runtime-service`).
4. **Rozdzielenie `public-context` / `runtime-context` i brak zakleszczenia auth w `remote`:** statyczne zasoby WebUI (nigdy `/v2/*`) oraz minimalny `GET /v2/platform/public-context` (tylko `server_mode`, `auth_required`, `static_ui_enabled`, bez ścieżek i `hostname`) omijają `bearer_auth_middleware` w trybie `remote`; pełny `GET /v2/platform/runtime-context` wymaga Bearer auth; Control Room dodaje lekki `RemoteAuthGate` z tokenem wyłącznie w `sessionStorage`.
5. **Fail-closed CORS i CSRF dla mutacji skryptów:** dodajemy `x-api-contract-version` do `cors.rs`; w trybach `remote*` wyłączamy fallback `AllowOrigin::Any`; w trybie `remote` z `FULLMAG_ALLOW_INSECURE_NO_AUTH=1` (proxy OAuth MicroLab) mutacje skryptów są dopuszczone przy nieustawionym PIN-ie wyłącznie po przejściu ścisłej weryfikacji `Origin`/`Sec-Fetch-Site` (same-origin lub `FULLMAG_CORS_ALLOW_ORIGINS`) i przy zachowaniu zgody ADR 0091 R3.
6. **Rozszerzenie `crates/fullmag-application` dla Save As i zachowanie `parse_legacy_archive`:** rozszerzamy `RepositoryCommitRequest`/`FileProjectRepository::commit`/`ProjectApplication::save_as` o jawny `CommitOverwritePolicy::ReplaceExistingWritableProject` (który pod lockiem odrzuca symlinki, projekty `can_write == false` i pliki niebędące projektami `.fms`). `422 session_archive_requires_import` odrzuca wyłącznie czyste archiwa sesji (`manifest/session.json` bez `manifest/project.json` i bez `manifest/workspace.json`), zachowując migrację `parse_legacy_archive`.
7. **Cienki klient projektów, współdzielony writer provenance i bezsesyjny `project-workspace` w Remote Tab:** `ProjectDocumentController` obsługuje `storageLocation.kind === "server"` z `archive_base64 === null` (pomijając `/authoring`), strona zapisująca `provenance.rs` trafia do współdzielonego `fullmag-workspace-inspect::provenance` z pełną parzystością `preview: { png_base64, colouring }` i serwerowym `author_identity` (`FULLMAG_AUTHOR_IDENTITY` / `<user>@<hostname>`), a `RemoteBackendWorkspaceHost` obsługuje 3 stany `lobby | project-workspace | live-session` zgodnie z ADR 0033/0039.
8. **Tymczasowe uploady `.fms` i 1-klikowe odzyskiwanie `422` dla dużych (`>96 MiB`) archiwów sesji:** upload projektu bez `target_dir` trafia do `<state_root>/tmp/project-uploads/<uuid>/` i otwiera się jako odłączony (`storageLocation: null`); czyste archiwum sesji wykryte w `projects/upload` jest zatrzymywane jako `staged_import_token` pod `<state_root>/tmp/staged-imports/<token>.fms` (obok dedykowanego `POST /v2/persistence/imports/upload`), aby umożliwić 1-klikowy import sesji bez ponownego przesyłania dużego pliku.
9. **Dedykowany `session_dir` dla wszystkich sesji i retencja plików:** `<session_dir>` to zawsze odizolowane `<data_root>/.fullmag-sessions/<session_folder_key>/` (nigdy katalog skryptu użytkownika, więc `?purge_files=true` nigdy nie kasuje źródeł użytkownika); domyślnie pliki sesji są zachowywane po `DELETE /v2/sessions/{id}`.
10. **⚠️ Do potwierdzenia przez użytkownika — pakowanie dowolnych plików z `<session_dir>` przy eksporcie sesyjnego `.fms`:** w v1 eksport archiwum sesji (`crates/fullmag-session/src/fms.rs`) nadal pakuje **wyłącznie zasoby powiązane ze sceną i magazynem sesji** (bez zmiany binarnego formatu archiwum i bez ryzyka napuchnięcia `.fms` o setki MB plików pomocniczych), podczas gdy dowolne pliki wgrane przez użytkownika w `<session_dir>` pozostają dostępne przez panel `Session Files` oraz bezpośrednio w `<data_root>/.fullmag-sessions/<key>/`. *Jeśli użytkownik chce, aby eksport sesyjnego `.fms` pakował i odtwarzał również dowolne niepowiązane pliki z `<session_dir>` (np. `.csv`, `helper.py`), rozszerzymy `fms.rs` o opcjonalny, limitowany rozmiarowo wpis `session_files/`.*
11. **Parametry query `?path=...` zamiast `%2F` w ścieżce URL** dla `/v2/fs/{read,download,entry}` i `/v2/sessions/current/files/{download,read}` — pełna odporność na reverse proxy PCSS/MicroLab.
12. **Domyślny `ServerFileBrowserDialog` we wszystkich 4 topologiach:** w lokalnym Tauri przycisk `System dialog…` pozostaje dostępny w stopce dialogu (gdy `canUseLocalDesktopFs === true`), natomiast domyślny przepływ jest jednolity w całej aplikacji.

### 12.2 Co pozostaje implementatorowi („What's left to the builder”)

- Dokładny podział implementacji na etapy/PR-y (np. Faza 1: `server_mode` + `DataRootPolicy` + `runtime-context` + `fullmag serve`; Faza 2: `/v2/fs/*` + serwerowe Open/Save/Save As/Record Outcome `.fms`; Faza 3: izolowany `session_dir` + `axum/multipart` `/v2/sessions/current/files/*` + fix `artifacts/*` + proxy/bridge limits; Faza 4: `useRuntimeContext` + `ServerFileBrowserDialog` + `Session Files` Explorer + migracja 11 wywołań + CSP Tauri + E2E).
- Szczegóły ergonomii CSS (dokładne szerokości kolumn tabeli, breakpointy container queries w `file-browser.css`, ikony per rozszerzenie pliku z `lucide-react`).
- Wewnętrzne struktury pomocnicze (np. strumieniowy licznik bajtów, generowanie nazw `auto_rename` dla złożonych rozszerzeń, strategia czyszczenia starych plików `.part` przy starcie).
- Rozszerzenie `apps/control-room` o opcjonalne wsparcie dla otwierania/edycji plików tekstowych (`.py`, `.json`, `.csv`) bezpośrednio z `Session Files` w istniejącym Script Editorze lub lekkim podglądzie read-only.
