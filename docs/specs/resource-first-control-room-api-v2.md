# Resource-first Control Room API v2

- Status: canonical control-room API contract
- Last updated: 2026-07-19
- Compatibility reference: `docs/specs/control-room-api-endpoint-reference-v1.md`
- Runtime model: `docs/specs/session-run-api-v1.md`
- Governing ADR: `docs/adr/0011-resource-first-api.md`

## 1. Purpose

This spec defines the canonical v2 browser contract for Fullmag's control room.

New frontend and backend API work targets:

- `GET /v2/platform/openapi.json`
- `GET /v2/platform/docs/swagger/`
- `/v2/sessions/current/...`

Version vocabulary has two deliberately separate axes:

- OpenAPI `info.version` is the Swagger document/catalog version and is currently `2.0.0`.
- Runtime compatibility uses `x-api-contract-version: 1.0.0` on HTTP responses and
  `contract_version: "1.0.0"` in realtime envelopes. Browser clients validate this runtime
  contract version, not the Swagger `info.version`.

The older public `/v1/live/current/...` tree has been removed. Only
`/v1/internal/live/current/...` may remain as a backend-only runtime bridge; it is not browser API.

### Równoległy podgląd sesji

`GET /v2/sessions` zwraca workspace wykonawczy (`current: true`) oraz
otwarte podglądy (`current: false`, `status: "preview"`). Control Room
otwiera podglądy w kartach identyfikowanych przez `session_id`.

`POST /v2/sessions/previews` przyjmuje przechwycony `scene.v2` w polu
`scene_document`. `GET /v2/sessions/previews/{session_id}` udostępnia
istniejącą projekcję `SceneResource`. `DELETE` pod tym adresem zwalnia
wyłącznie dany podgląd. Podgląd trwa do zamknięcia lub restartu API.
Jedna scena ma limit 8 MiB, a proces może zachować do 16 scen i do 32 MiB
ich projekcji JSON. Po osiągnięciu limitu API zwraca 429, a istniejące
podglądy pozostają dostępne.

Podgląd pokazuje geometrię autorską tworzoną parametrycznie. Powierzchnie STL
są dostępne w workspace’ie autorskim. Endpointy `/v2/sessions/current`
pozostają przypisane do workspace’u wykonawczego. Podgląd nie tworzy runu,
zadania, siatki solvera ani rezerwacji zasobów. Walidacja gotowości solvera
odbywa się przy pracy w sesji wykonawczej. Import Pythona w Control
Roomie korzysta z `POST /v2/sessions/previews/from-script`, wymaga jawnej
zgody na ewaluację i przechwytuje scenę w katalogu tymczasowym. API obsługuje
do dwóch równoczesnych przechwyceń Pythona i sygnalizuje zajęte miejsca kodem 429.

## 2. Canonical route families

### Dostępność API po błędzie wykonania (2026-10-22)

Błąd zadania zachowuje terminalny wynik i diagnostykę zadania; nie oznacza
zatrzymania API. Po zakończeniu pracy DEV pozostaje dostępny dla kolejnego
skryptu. Zakończony model i wyniki mogą pozostać widoczne do następnej aktywacji.

Zakończenie zadania (`completed`, `failed`, `cancelled`) zachowuje zasób
bieżącej sesji jako `active` oraz stabilny `session_epoch`. Dopiero jawne
`closed` tworzy tombstone. Nie wolno wyprowadzać zamknięcia sesji ani nowej
epoki z samego końca solvera lub jego `finished_at`. Import/wymiana sesji
nadal zmienia inkarnację i unieważnia stary request scope. Dopuszczenie
komend pozostaje osobną decyzją admission; zachowany workspace nie oznacza
automatycznego wznowienia ani uruchomienia solvera. Decyzja: ADR 0039.

Terminalna projekcja accepted run kończy zarówno komendę zapisaną w jego
RunIntent, jak i aktywną komendę Run/Relax/Solve/Resume zwalniającą dokładnie
ten run przez jawny target. Późniejsze Solve nie przepisuje niezmiennego
RunIntent. Komendy obserwacji i komendy innego runu nie są kończone przez
takie dopasowanie. Zasób readiness Solve używa tego samego warunku
gotowości przygotowania co admission; oczekiwanie na natywny receipt
nie może być jednocześnie prezentowane jako dostępne Compute.

Przejściowy, typowany `StoreWriterBusy` w pętli odświeżania próbki zasobów lub
odczytu admission odracza tę operację; liczba kolizji ani czas samego konfliktu
nie kończą właściciela runtime. Żywy serwis nadal sprawdza pule i publikuje
heartbeat. Nowe rezerwacje niezależnie wymagają świeżej, zgodnej próbki i
transakcji ledgera; brak odczytu nie jest zgodą na przydział. Pozostałe błędy
oraz rzeczywiście odczytana utrata świeżości/tożsamości zachowują własne bramki.

Terminalny błąd komendy accepted Study przekazuje istniejący szczegół
nieudanego etapu tej samej, zweryfikowanej projekcji runu: identyfikator etapu,
przyczynę, stan failed i wskazówkę sprawdzenia diagnostyki przed kolejnym runem.
Receipt błędu procesu zachowuje status zakończenia, także sygnał Unix, dla którego
sam liczbowy exit code jest pusty. Utrata odpowiedzi Submit nie dowodzi odrzucenia:
klient uzgadnia stan odczytami journalu po dokładnym `client_intent_id`, rodzaju
i zakresie sesji, bez ponownego POST. Do czasu uzgodnienia pokazuje oczekiwanie,
zamiast zgłaszać niepotwierdzone niepowodzenie lub sukces.

Obserwacje procesu `GET/HEAD /v2/platform/health`, `/runtime-service`,
`/openapi.json` oraz odczyt katalogu `/compute/profiles` nie podlegają
zwykłemu workspace freeze. Supervisor używa ich do sprawdzania tożsamości;
przejściowe zamknięcie mutacji sesji nie może udawać awarii API ani zmiany
kontraktu liveness. Tworzenie profili i wszystkie polecenia wykonania nadal
podlegają admission.

Po runtime failure diagnostyczne odczyty obejmują listę sesji, zapisane pola
(z typowanymi parametrami komponentu/scope/generacji), layout/maskę FDM,
stan etapu, wizualizacji i komunikacji oraz read-only WebSocket z `after_seq`.
Cached scene/universe mogą być odczytane bez ponownego wykonania Pythona;
brak zachowanej sceny zwraca `retained_scene_unavailable`. Odczyty te nie
otwierają mutacji ani nie uprawniają do rekonstrukcji brakujących wyników.

Gdy inicjalizacja lub nadzór wykonania zawiodą, `GET /v2/platform/health`
zwraca `degraded`. Istniejący `GET /v2/platform/runtime-service` uwzględnia
blokadę bieżącej instancji API: obserwowane `ready` zastępuje stanem
`not_ready`, `reason.code=runtime_unavailable` oraz stałym komunikatem
określającym etap, jeśli zawiódł wewnątrz API. Pozostałe stany i kody przyczyn
natywnego runtime pozostają zachowane, a komunikat zawiera dodatkowo informację
o blokadzie API. Starszy rekord właściciela `ready` nie może przesłonić tej blokady. Surowe błędy
i ścieżki pozostają w logu backendu; zasób nie ujawnia prywatnych danych ownera.
Zablokowane operacje otrzymują HTTP 503 z kodem `runtime_unavailable`.
Nie jest to nakaz recovery, restartu ani ponowienia Solve. Recovery jest
odłożone; niepewny worker nie zostaje oznaczony jako zakończony lub bezczynny.
Kształt zasobu, typ `reason.code: string` i istniejące resource hooks pozostają
bez zmian; zmiana nie wymaga regeneracji OpenAPI.

W trybie Docker API-only gotowość połączenia sesji i dopuszczenie komend
korzystają z tej samej obserwacji natywnego runtime co `runtime-service`:
zgodna konfiguracja, właściciel i aktywna próba połączenia muszą potwierdzić
`ready`. Oczekiwanie przygotowanego Study na Compute nie wymaga heartbeatów
starego runnera. `unknown` pozostaje zdegradowane i nie dopuszcza obliczeń;
błąd lub blokada runtime pozostają niedostępne. Pozostałe tryby zachowują
dotychczasowy heartbeat publikacji runnera. Sam odczyt HTTP nie publikuje
fałszywego heartbeat ani nie zwalnia Compute.

Odczyty `status` i `simulation/preparation` korzystają z zatwierdzonego
snapshotu bez oczekiwania na mutacyjny commit RunIntent/CAS. Tożsamość sesji,
runu i epoka są sprawdzane względem odczytanego snapshotu; publikacja pary
snapshot/epoka jest chroniona tym samym write guardem. Mutacje zachowują
serializację przejść sesji.

Na granicy accepted-live zwykłe włączone kroki Run/Relax bez jawnych portów
otrzymują `final_state: State` i `total_energy: Scalar`. Porty trafiają do
niezmiennego Study przed walidacją i materializacją, aby wspólni konsumenci
FDM/FEM mogli opublikować stan końcowy oraz obserwacje. Jawne porty i inne
rodzaje kroków zachowują zadany kształt; domyślna projekcja authoring nie
otrzymuje dodatkowych portów.

### Pomocniczy inventory grafu fizyki

`GET /v2/sessions/current/model/physics-graph` udostępnia opcjonalne
`objects` w formacie `physics_object.v1`: immutable `object_id`, autorską
nazwę, prezentacyjny `type` oraz dokładny `geometry_id` używany przez
kanoniczny eksport sceny. Ta tabela obejmuje wyłącznie obiekty pomocnicze,
nie magnetyki; przy pustej kolekcji pole jest pomijane, zgodnie z Python DSL.
Nie aktywuje solvera na podstawie nazwy/typu i nie zawiera danych siatki lub
pól. Opcjonalne `label` oraz `material_assignment_ids` nie są uzupełniane
z domysłu. Nieznana rola lub konflikt właścicieli kończy się odmową
normalizacji, nie cichym remapowaniem ID. `scene_revision` i existing
request-context guard pozostają granicą aktualności zasobu. Stan wykonania
i ograniczenia odbioru opisuje nota 0950, anchor
`antenna-auxiliary-graph-resource`.

### Warunek oczekiwanej sesji HTTP (P3a)

Żądania powiązane z sesją mogą przekazać `x-fullmag-session-scope`:
`session=<encodeURIComponent(session_id)>&epoch=<encodeURIComponent(session_epoch)>&request_scope_epoch=<encodeURIComponent(request_scope_epoch)>`.
Wszystkie trzy wartości pochodzą z tego samego odczytu statusu. `session_epoch`
zachowuje tożsamość naukową, a `request_scope_epoch` oznacza instancję API i
monotoniczną zmianę bieżącej sesji. Fasada przenosi
`RequestOptions.sessionScopeKey` do nagłówka dla JSON i binary; nie dodaje
go do URL. Niezgodność celu skutkuje `409 request_context_stale` przed
mutacją. Niepoprawny format jest błędem żądania.

Backend wiąże oczekiwaną tożsamość z immutable request context pod blokadą
transition. Ponowne otwarcie tego samego `session_id` i `session_epoch` otrzymuje
inny `request_scope_epoch`; stary nagłówek dostaje 409. Klucze cache, decode
i generacja viewportu używają tej samej inkarnacji. Dla odczytów i publicznej
ścieżki browser bootstrap brak nagłówka zachowuje adapter migracyjny;
nie jest dowodem ochrony wieloetapowej operacji. Wewnętrzna publikacja solvera
ma obowiązkowy kontrakt opisany poniżej. Szczegóły ograniczeń adaptera
browser: ADR 0011, uzupełnienie P3a z 22.09.2026.

Pierwsza zaakceptowana publikacja sesji przez wewnętrzny publisher solvera
również zwiększa licznik inkarnacji API (`current_live_session_epoch`), nawet
gdy sesja nie powstała przez komendę Create v2. Licznik jest publikowany pod
blokadą transition razem z pierwszym snapshotem. Kolejne klatki tej samej
sesji nie zwiększają licznika; odrzucona pierwsza klatka ani wyczerpanie
licznika nie publikują sesji. Nie zmienia to naukowego `session_epoch`
zapisanego w metadanych sesji ani kształtu zasobów OpenAPI.

### Wewnętrzny publisher: potwierdzona inkarnacja sesji

Zmiana z 11.10.2026 wymaga spójnego nowego pakietu API/CLI. Wewnętrzne
kanały snapshot, session, runtime, scalar, fields i heartbeat wymagają
`x-fullmag-session-scope`, gdy sesja jest już aktywna. Kontrola wszystkich
trzech pól odbywa się pod blokadą transition przed zastosowaniem klatki,
zapisem journalu lub aktualizacją liveness. Brak nagłówka albo obca inkarnacja
kończy się 409; starszy publisher nie otrzymuje cichego trybu zgodności.

Jedyny bootstrap bez nagłówka to pełny snapshot z kanonicznym `session`,
z zgodnym `session_id`, przy braku aktywnej sesji. Delta i heartbeat nie
mogą utworzyć sesji. Zaakceptowana publikacja zwraca
`{accepted: true, session_scope: {session_id, session_epoch, request_scope_epoch}, revision}`.
Scope i revision pochodzą z zaakceptowanego stanu tej samej transakcji.
CLI współdzieli jedno powiązanie między kanałami, serializuje wysyłanie
i przyjmuje kolejne potwierdzenia. Naukowy `session_epoch` może zmienić się
wraz z lifecycle; potwierdzenie nie może zmienić inkarnacji API/sesji
`request_scope_epoch`. Brak lub niezgodne potwierdzenie blokuje dalszą
publikację tego ownera; nie wolno pobrać nowego tokenu z GET i przepiąć
starego publishera do odtworzonej sesji.

Scratch runtime otrzymuje scope w nagłówku odpowiedzi
`POST /v2/sessions/current/model/syncs` i przekazuje go do dziecka jako
`FULLMAG_ATTACHED_SESSION_SCOPE`. Kształt JSON ScriptSyncResponse pozostaje
bez zmian. Import lub zmiana sesji pomiędzy ACK i publikacją dziecka powoduje
odmowę starego scope. To kontrakt wewnętrznego bridge; przeglądarka nadal
korzysta z istniejącego API v2, facady i resource hooks.

Właściciele implementacji: `crates/fullmag-api/src/main.rs`
(`require_current_live_publisher_scope`, `sync_current_live_frame_update`),
`crates/fullmag-api/src/router_v2/middleware/session_scope.rs`
(`session_scope_middleware`), `crates/fullmag-cli/src/control_room/live_publisher_scope.rs`
(`LivePublisherScope::send`) oraz `crates/fullmag-cli/src/scratch_runtime.rs`.
Kod i kontrole źródłowe nie zastępują dowodu zgodnego buildu API/CLI,
rzeczywistego HTTP ani archive → cold-load → HTTP; te bramki E5 pozostają
NOT VERIFIED do wykonania na pakiecie o zapisanej tożsamości.

WebSocket nie przenosi scope w URL. Pierwszy `hello.payload.request_scope_epoch`
jest wymagany i odpowiada inkarnacji przechwyconej przy upgrade. Klient ze
znanym statusem nie przetwarza kolejnych zdarzeń przed zgodnym `hello`; przy
niezgodności zamyka połączenie i ponownie pobiera status przez HTTP. Serwer
zamyka strumień po przejściu do innej inkarnacji. Zdarzenia po `hello` są
związane z tym połączeniem, a nie osobnym tokenem w każdym rekordzie.

The API is organized by platform concepts, not by frontend screens:

| Family | Responsibility |
|---|---|
| `platform` | Process health, capabilities, OpenAPI, AsyncAPI |
| `sessions` | Session discovery, current session, thin status, realtime events |
| `model` | Scene, materials, interactions, study, script sync, transactions |
| `meshing` | Meshing capabilities, policies, builds, realized mesh resources |
| `simulation` | Commands, runs, stages, solver status, energies |
| `data` | Quantities, materialized fields, scalar histories, artifacts |
| `visualization` | Canonical renderer display/view state |
| `workspace` | UI shell state: layout, ribbon, selection, active tree node |
| `analysis` | Analysis products such as eigenmodes and dispersion |
| `persistence` | Checkpoints, exports, imports, recovery |
| `diagnostics` | GPU/CPU telemetry, engine logs, and revisioned solver/publisher performance diagnostics |

The default frontend base path is `/v2/sessions/current`.

### Status kompilacji backendu developerskiego (P8-53)

Transport kontrolowanego zastosowania wersji obejmuje
`POST /v2/platform/development-restart-requests` i
`GET /v2/platform/development-restart-requests/{request_id}`. Jest domyślnie
niedostępny, dopóki launcher nie podłączy pełnego koordynatora. POST wymaga
bieżącego `x-fullmag-api-instance`, dokładnego Origin lokalnego UI i
`Authorization: Bearer <token>`; token statusu powstaje przed żądaniem.
Storage zapisuje tylko jego hash. Strict request przenosi osobno `editor`,
`workspace` i `project_document`, wymagane nullable `session_id` i epoch;
autorytatywną scenę pobiera prywatny owner. Limit zakodowanego request/result
wynosi 32 MiB. Żądanie nie zawiera ścieżek hosta ani parametrów procesów.

Token-bound GET działa bez starego pina HTTP, aby odczyt był możliwy po
wymianie API; podanie niezgodnego pina nadal powoduje zwykłą odmowę.
Zasób ma stany `pending`, `ready`, `failed`, `unknown` i `Cache-Control:
no-store`. Dopiero `ready` zawiera świeży UUID API i dane odtworzenia UI.
Nowy klient i scope cache powstają wyłącznie po sprawdzonym handoffie.
Sam ACK 202, zapis requestu ani stan kompilacji nie oznaczają restartu.

`GET /v2/platform/development-backend` obserwuje prywatny status natywnego
watchera. Konfiguracja jest przechwytywana raz przy starcie API z launchera
Windows dev. Bez niej zasób zwraca `disabled`; częściowa lub błędna konfiguracja
zwraca `unknown`. Release nie uzyskuje konfiguracji dev.

Zasób zawiera `schema_version`, `configured`, `revision`, `state`,
`current_build`, `ready_build`, `restart_available` i zamknięty kod `reason`.
Tożsamości buildów obejmują `id` i `source_sha256`: bieżący identyfikator to
wersja zapieczętowanego procesu, gotowy to SHA256 zweryfikowanego manifestu.
Nie są identyfikatorami sesji ani dowodem kwalifikacji solvera.

Status prywatny musi mieć zgodny worktree i generację launchera, poprawny
schemat oraz heartbeat młodszy niż 10 sekund. Brak, niezgodność, zbyt duży
plik, niebezpieczna ścieżka lub stary heartbeat nie stają się `ready`.
Heartbeat odświeża obserwację co około 2 sekundy również podczas kompilacji;
sam nie zmienia publicznej rewizji ani ETag. GET wspiera `If-None-Match`/304.

Publiczny zasób nie zawiera ścieżek hosta, generacji procesu, PID ani modelu.
`ready` oznacza tylko ukończoną kompilację. Do integracji komendy handoffu
`restart_available=false` oraz `reason=restart_integration_pending` przy
gotowym buildzie. Ten odczyt nie wywołuje restartu, zapisu projektu ani
przerwania symulacji. Kontrakt docelowego restartu określa ADR 0050.

Jawne operacje `POST /v2/persistence/projects/{project_id}/runs` i
`POST /v2/persistence/projects/{project_id}/runs/{run_id}/materialization`
zwracają `409` z kodem `run_store_busy`, jeżeli magazyn ma aktywnego pisarza.
Klient może ponowić to samo żądanie po zakończeniu konkurencyjnej operacji;
Submit zachowuje ten sam klucz idempotencji. Konflikt blokady nie oznacza
błędnego payloadu ani przyjęcia nowego runu. Nie wolno omijać blokady,
zmieniać klucza ani tworzyć zastępczego magazynu w ramach takiego ponowienia.

Przygotowanie tożsamości przed Submit:
`POST /v2/persistence/projects/{project_id}/run-intent` przyjmuje dokładne
archiwum `.fms`, `expected_revision`, jawne `RunIntentAuthoring`, skompilowany
StudyPlan/katalog oraz wiązania asset ID→ścieżka. Zwraca kanoniczny RunIntent
i fingerprint specyfikacji. Klucz idempotencji nie jest częścią tego
fingerprintu; oba jawne identyfikatory są zachowane, nie generowane przez API.
Rewizja jest porównywana wyłącznie z dostarczonym archiwum, nie z najnowszą
sceną, aktywną sesją ani stanem projektu na dysku. Nieznane pola authoring,
brak assetu, niespójny Study i konflikt żądanego wykonania powodują odmowę.
Archiwum ma limit 64 MiB po dekodowaniu oraz odpowiadający limit base64
sprawdzany przed dekodowaniem; obowiązuje też globalny limit body API.

Operacja nie otwiera accepted-run store, nie zapisuje CAS/journal, nie
uruchamia meshing/solvera i nie wykonuje admission ani rozpoznania hosta.
Nie poświadcza istnienia opublikowanego profilu. Submit musi otrzymać ten sam
zestaw wejść i ponownie sprawdza kontrakty oraz opublikowane wersje profili.
Sukces przygotowania nie oznacza przyjęcia runu ani naukowej kwalifikacji.
Stan wdrożenia 2026-10-11: handler/router/OpenAPI zapisane źródłowo; build,
regeneracja typowanego klienta, integracja UI i prepare→Submit runtime
pozostają **NOT VERIFIED**.

Produkcyjny konsument CLI przygotowania jest podłączony źródłowo przez
`fullmag prepare-run-json authored.json --project-id <id> --api-url <origin>`.
Wejście ma dokładnie kształt ProjectRunIntentRequest, bez gotowego RunIntent.
Stdout zawiera pięciopolowy ProjectRunSubmitRequest przeznaczony dla jawnego
późniejszego `fullmag run-json prepared.json --api-url <origin>`. Komenda nie
zapisuje pliku wyjściowego ani nie wykonuje Submit automatycznie. Kontroluje
zwrotny project/revision, wszystkie pola RunIntentAuthoring i fingerprint.
Odczyt pliku oraz poprawnej odpowiedzi HTTP ma limit 96 MiB, odczyt błędu
HTTP limit 2 KiB. To transport skompilowanych wejść, nie kompilator sceny
lub skryptu do Study/ProblemIR. Build i wykonanie nowej komendy pozostają
**NOT VERIFIED**; snapshot joba 66 nie obejmuje tej późniejszej zmiany CLI.

Recovery bieżącej sesji: `GET` i `DELETE /v2/sessions/current/persistence/recovery`
obejmują wyłącznie snapshot o `session_id` przechwyconej aktywnej sesji.
Walidacja kontekstu i operacja pozostają pod blokadą zmiany sesji. Usuwanie
waliduje tożsamość dokumentu pod blokadą pisarza; niezgodna tożsamość lub schemat
powodują błąd bez usunięcia. Pole `cleared` liczy rzeczywiście usunięty snapshot
(0 lub 1). Globalne operacje magazynu używane poza tym endpointem zachowują
oddzielny zakres. Kształt odpowiedzi OpenAPI pozostaje bez zmian.

## 3. Contract rules

- `GET /v2/sessions/current/status` stays thin: summary, capabilities, and revision pointers only.
- `resources.simulation_preparation_revision` points to the current preparation resource and is `0` when no preparation is published. Clearing the preparation does not reset the private monotonic revision counter used by realtime invalidation; that invalidation may carry the retained positive revision so clients clear/refetch the resource, whose HTTP route can then return `404`.
- Heavy numerical payloads stay on resource data-plane routes, never in `status`.
- All simulation-control operations go through `POST /v2/sessions/current/simulation/commands`.
- `compute_fields` is a simulation command, not a preview/display mutation. It evaluates active field quantities for the current magnetization, refreshes `data/fields`, and must not advance time, run LLG/relaxation, or mutate magnetization.
- Authoring operations that mutate the canonical scene go through the `model` family, not simulation commands.
- `completion_status` is command outcome, not queue state; public command states are `queued`, `accepted`, `dispatched`, `running`, `completed`, `rejected`, and `failed`.
- `data/quantities` describes supported quantities and preview capability.
- `data/fields` describes materialized field resources; an empty field catalog does not make a quantity unsupported.
- `data/tables/{table_id}/rows` owns table-shaped scalar histories for charts.
  The default chart table is `data/tables/default/rows`; `data/scalars` is a
  compatibility projection until all scalar-history consumers migrate.
  Opcjonalne `current_observation` identyfikuje wyłącznie pojedynczy bieżący
  wiersz zaakceptowanej obserwacji: session/run, `request_scope_epoch`, krok
  i rewizję skalarów. Scope wiąże instancję API i jej wewnętrzną epokę;
  nie jest to publiczny token sesji `session_id@started_at_unix_ms`.
  Binding powstaje przy zaakceptowanej publikacji, nie podczas odczytu historii.
  Wielowierszowe, importowane i niepowiązane okna nie otrzymują tego pola.
  Stopka może użyć odpowiedzi HTTP po odświeżeniu tylko przy zgodności tego
  bindingu z bieżącym statusem; nie przypisuje sama run_id historycznej próbce.
- `visualization/display` owns the legacy display-selection projection.
- `visualization/state` owns canonical session-wide renderer state. Its schema version 4 exposes `quantity`, independent `layers`, `domains`, `sampling`, FDM/FEM view policy, trim/clip state, global camera state, vector glyph style, object/part `overrides`, a complete effective target registry for current scene objects/mesh parts, and diagnostics while retaining flat display fields as a compatibility projection.
- `visualization/client-acks` owns bounded, diagnostic frontend feedback for renderer state revisions. Clients `POST` `applied`, `rendered`, or `failed` acknowledgements after consuming `visualization/state`; operators and scripts can `GET` the resource to confirm whether a visible browser applied a requested mode such as `surface` versus `wireframe`.
- FEM target overrides may independently set `display.wireframe_geometry_scope` to `surface` or `full`; the target registry exposes the optional resolved `settings.wireframe_geometry_scope`. Missing legacy values mean surface wireframe. Object/part defaults explicitly publish `surface`; explicit wireframe `full` overrides round-trip normally. This optional additive field does not change `display.geometry_scope`, vector or point sampling, vector budgets, or the Airbox/FDM extent contract.
- `workspace/*` owns shell state only and must not mutate physics semantics.
- `status.capabilities` is the UI gating source of truth; discretization details may drive adapters but must not synthesize capabilities.

### Korelacja wyników komend obserwacji i importu — 2026-10-05

Spójna migracja producentów CLI i odbiorców API jest zapisana w commicie
`48e8f622427856b70a044bc1a8e18cf09f4b27dd` (2026-10-06). Niezależne
source checks na dokładnym indexie: 8/8 PASS; Rust/runtime NOT VERIFIED.
Nie jest to dowód fizycznego obliczenia: HEAD commita korelacji
`crates/fullmag-cli/src/interactive_runtime_host.rs::compute_current_energies`
może zwrócić Ok bez runtime po błędzie przygotowania. Ten odrębny błąd
wymaga naprawy propagacji i regresji wykonania przed kwalifikacją completion.

Źródłową naprawę zapisuje commit `46daf528dc529f02888a09e6e2746e406082f2a5`:
`ensure_base_runtime_ready` jest fallible, fields/energies/import propagują
błąd, a energia odmawia braku runtime. Import przygotowuje runtime przed
publikacją continuation/generation; idle warning zachowuje polling.
INDEX source 5/5 oraz dotychczasowe 8/8 PASS; wykonanie Rust/runtime nadal
NOT VERIFIED. Błąd resync usuwa runtime, nie jest to gwarancja rollbacku.
Rozwiązywanie i dołączanie baz anten w obserwacji pozostaje zależnym WIP.

Przejściowy bridge CLI → API wymaga dokładnego `command_id` w terminalnym
wpisie logu dla `compute_fields`, `compute_energies` i `load_state`, wraz z
markerem wyniku i czasem nie wcześniejszym niż dispatch. Brak ID albo wynik
innej komendy nie potwierdza wykonania, również w tej samej milisekundzie.
Sukces `compute_fields` wymaga ponadto gotowości wszystkich żądanych quantity,
scope, generation i carrier; sam wcześniej dostępny cache nie wystarcza.
Energia nie używa starych scalar rows ani idle jako dowodu ukończenia.
Failure ma pierwszeństwo przed success. Pozostałe komendy nie wymagają jeszcze
obecności ID, ale jawnie zapisane ID zawsze ogranicza wpis do tej dokładnej
komendy: log innego Run/Relax/Solve, obliczenia pola lub dowolnej innej komendy
nie może być ich terminalnym dowodem. Test świeżości nadal obowiązuje, także
w tej samej milisekundzie. Wpis bez ID zachowuje dotychczasowe zachowanie dla
niezmigrowanych rodzajów; ta korekta nie kwalifikuje ich pełnego completion.
Starszy producent bez ID pozostawi te trzy komendy pending zamiast
uruchamiać niejawny fallback. Kształt OpenAPI nie zmienia się: pole ID jest
już opcjonalne w `crates/fullmag-api/src/types.rs::EngineLogEntry`.

Właściciele: `crates/fullmag-cli/src/live_workspace.rs::push_command_log`
zapisuje ID atomowo z wpisem pod lockiem; API konsumuje wynik przez
`crates/fullmag-api/src/session.rs::command_has_terminal_log` i
`infer_dispatched_command_completion`. Zwykły tail upsert nie zmienia wpisów
z ID (`crates/fullmag-cli/src/formatting.rs::upsert_engine_log_tail`).
Nie jest to trwały protokół completion: limit 256 logów i scalanie wakeups
mogą wyprzeć wynik przed jego odbiorem i pozostawić `dispatched`.
Warunek usunięcia bridge: trwały typed command outcome z replay/recovery
oraz wykonana regresja burst/eviction. Zakres bieżących source/type checks,
nieuruchomione testy Rust i otwarte bramki runtime zapisano w T12
[planu anten](../superpowers/plans/2026-09-08-microwave-antenna-refactoring-plan.md).

### Planned M0–M3 spin-transport projections

The spin-transport runtime contract reserves typed projections over the one
canonical `SceneDocument`:

```text
/v2/sessions/current/model/current-transports
/v2/sessions/current/model/spin-transports
/v2/sessions/current/model/spin-interfaces
/v2/sessions/current/model/spin-torques
/v2/sessions/current/model/oersted-fields
```

These routes are **planned**, not asserted as implemented by this spec update.
When implemented, collection routes use `GET`/`POST`, item routes use
`GET`/`PATCH`/`DELETE`, mutations require `base_revision`, and responses return
the committed scene plus `scene_revision`. A stale revision returns
`409 revision_conflict`. The projections must not create a second physics
model or permit a raw merge patch to lose tagged-union variants.

Stable quantity ids remain `V_electric`, `J_charge`, `H_oe`, `torque_stt`, and
`torque_sot`. Planned detailed ids include `spin_potential`,
`spin_current_tensor`, `spin_flux_normal`, `torque_zhang_li`,
`torque_slonczewski`, `torque_transport`, and `torque_spin_total`. A rank-2
spin current uses the existing FMVP data plane with `n_comp=9` and versioned
`row_major_Q_ia` metadata; it is never flattened semantically into a vector.
Solver residuals, balance errors, refresh counts, and requested/resolved lane
belong in thin diagnostics/manifests, while numerical arrays stay under
`data/fields`.


### Jawne projekcje quantities tensorowych

Katalog quantities rozdziela dostępność surowego tensora i jego jawnych widoków.
Dla opisanego deskryptorem flow-major tensora3×3 surowe dziewięć komponentów
zachowuje render=unsupported_shape oraz publication=export_only. Sam deskryptor
lub możliwość pobrania payloadu nie upoważnia UI do renderowania.

Opcjonalna lista resolved_capability.projections zawiera token, components,
output_shape, render i publication. Pusta lista jest pomijana w JSON;
starszy klient nadal odrzuca surowy tensor. c0…c8 i frobenius dają
spatial_scalar/1, a spin_flow_x/y/z dają vector_field/3. components opisuje
wynik projekcji, nie zmienia indeksowania zachowanego źródłowego nośnika9.
Norma po interpolacji wymaga zachowania wszystkich składowych do interpolacji;
nie wolno interpolować samych norm węzłowych.

Listę rozstrzyga wspólny resolver runnera na podstawie kanonicznego opisu,
rzeczywistego providera i stanu materializacji. Dla materialized wymagany jest
zgodny nielegacy nośnik9komponentów z tożsamością i rewizją; unmaterialized
lub pending dopuszczają żądanie tylko przy rzeczywistym providerze.
Unavailable, legacy_unverified, brak deskryptora, full i nieznany token
nie dają zgody na interaktywną projekcję. Katalog nie tworzy brakującego pola.

Wspólne helpery klienta sprawdzają dokładny wybrany token, kształt wyniku
i render/publication. Object, Airbox oraz FieldMap korzystają z tej samej
polityki; wybór quantity i pierwszej dozwolonej projekcji jest jedną
transakcją. Zmiana widoku nie uruchamia nowego Solve.

## 3.1 Realtime invalidation rules

The canonical websocket remains an invalidation bus, not a payload stream. That
contract has stricter ownership rules than the HTTP routes:

- `resource.batch_changed` may only announce resources whose underlying payload
  freshness actually changed.
- Simulation preparation changes use resource family `simulation` with
  `resource_id = "preparation"` and carry only the preparation revision plus
  the canonical HTTP fetch hint. The
  websocket never carries the preparation stage list, execution summaries,
  bounded log tail, or failure body.
- UI-plane revisions and data-plane revisions must stay independent even when
  they share one websocket envelope.
- `visualization/display`, `visualization/state`, and `workspace/*` are
  UI-plane resources. Their mutations must not advance `field_revision`,
  `fields_revision`, `scalars_revision`, `mesh_revision`, `mesh_build_revision`,
  or `domain_generation_id`.
- `fields_revision` is a field-family freshness signal, not a generic snapshot
  counter. It must advance only when materialized field payloads can change.
- `field_revision` owns binary field sample freshness
  (`/data/fields/{quantity_id}/samples/vector`, slice, projection, and related
  derivative resources). A camera-only patch must never cause a
  `field_revision`-equivalent invalidation.
- `scalars_revision` owns scalar-history/table freshness only during the
  transition to named table resources. Scalar appends may trigger downstream
  field invalidation only when the backend also proves that the materialized
  field payload changed.
- `recommended_fetch` must be derived from resources that actually changed. The
  backend must not emit blanket fetch hints for every possible viewport field
  vector just because a session snapshot was rebuilt.
- `recommended_fetch` must preserve the real query identity of the resource,
  including scope and component. If the backend cannot name the exact affected
  field query, it must omit the fetch hint rather than over-invalidate with a
  made-up full-domain/full-vector request.
- `data/fields/*` HTTP freshness validators such as `revision`, `field_revision`,
  and response ETags must be derived from field payload freshness plus query
  scope, not from generic publish counters such as `snapshot.state_version`.
- Family-level field sample invalidation must remain distinct from field catalog
  invalidation. When the backend knows only that some field payload changed, it
  should emit a semantic field-samples change instead of fabricating an exact
  catalog fetch or blanket full-vector fetch list.
- Realtime coalescing may merge many changes into one envelope, but coalescing
  must not widen scope. A coalesced camera/display update must still remain a
  camera/display update.
- Authoring script updates (ADR 0091) use resource family
  `script` (`RealtimeResourceName::Script`) with monotonic `script_revision`
  and optional `resource_id` / `recommended_fetch` hints (including lightweight
  1–2 s `disk_changed` stat-poll notifications for the single active
  `script_path`). The websocket never carries Python script source text, CST
  bindings, diff patches, or `SceneDocument` payloads.

## 3.1 Single-owner read-model rules

Each field must have one owning resource. Other resources may expose ids, revision pointers, links,
or short dashboard summaries, but must not copy full read-model payloads from another family.

| Resource | Owns |
|---|---|
| `platform/dsl-schema` | generated single-source `dsl_schema.v1` catalog (`ETag`, `schema_sha256`, commands, attributes, enums, `param_groups`, and canonical `QuantitySpec` entries; no active session required; ADR 0091) |
| `sessions/current/status` | session/run/solver/display/domain summaries, current-session UI capabilities (including `capabilities.script_authoring`), resource revisions (including optional `script_revision`) |
| `model/scene` | canonical authoring `SceneDocument` snapshot |
| `model/script` | server-owned `S2_applied` script snapshot, `script_revision`, `scene_revision`, `source_sha256`, `disk_sha256`, `disk_write_policy`, `unsaved_to_disk`, `disk_drift`, and dual-provenance `bindings` (ADR 0091) |
| `model/transactions` | explicit semantic authoring mutations and committed scene revision |
| `model/objects/*` | object create/patch/delete mutation routes; current object state is read back through `model/scene` |
| `model/geometry/*` | geometry capability, validation, realization, and diagnostic projections derived from the current scene |
| `simulation/runs/current` and `simulation/runs/{run_id}` | run metadata, requested/resolved execution, artifact location, run-level totals |
| `simulation/preparation` | bounded startup preparation aggregate: canonical stage order/status, current progress, stage timing, requested/resolved execution summaries, safe log tail, and safe failure correlation |
| `simulation/stages/execution` | full stage tree and stage state, including tolerance-qualified completion duration and optional stage-owned mesh generation, topology fingerprint, and mesh revision identity; missing legacy identity remains unknown and is never synthesized from mesh names or element counts |
| `simulation/solver/status` | live solver state: runtime state, algorithm, step, algorithm-appropriate `dt`, exact torque, separate RHS norm, convergence, stop reason/metric/unit, warnings |
| `diagnostics/solver-profile` | opt-in bounded phase profile plus explicit solver, end-to-end, and successful-publication rate objects |
| `simulation/solver/energies/*` | current and historical energy samples; `current` returns 204 without a body when a valid workspace has no qualified current sample, 200 for an available sample (including exact zero), and 404 when no workspace exists |
| `data/tables/default/rows` | table-shaped scalar history for ECharts windows, including `cursor`, `from_row`/`to_row`, `from_t`/`to_t`, `limit`, `target_points`, `decimation`, and `include_tail` query identity; JSON rows are the control-plane/debug view, while `rows.bin` is the production data-plane payload for chart values. Both views may identify the exact accepted scalar series when available; `rows.bin` binds that identity to its own payload through the exposed `x-fullmag-table-series` response header (`none` or `v1.` plus base64url JSON) so a client cannot combine cursor deltas from different stages or attempts. Older servers may omit this optional identity. |
| `data/scalars` | compatibility projection of the default scalar table, not a second scalar-history owner |
| `data/artifacts` | artifact index entries; entries may expose optional region-owned authoring provenance summaries (`scene_revision`, authored region count, material field count, coupling count, blocked/deferred diagnostic counts) but must not inline heavy artifact payloads |
| `data/material-fields` and `data/material-fields/{field_id}` | material-parameter field data catalog and per-assignment realized sample payloads for authored material fields; detail resources may include typed realized material-field asset metadata (`asset_id`, `artifact_path`, mesh identity, location, component count, source kind, algorithm, timing), while `model/material-fields` remains the summary/status resource |
| `data/mesh-region-membership/{region_id}` and `data/mesh-region-memberships` | realized-region membership indices for current FEM mesh parts, with explicit `object_segments` fallback when no mesh-part entry exists and typed Box/Cylinder/Sphere plus Union/Intersection/Difference/Translate geometry projection for authored regions without mesh parts; object-frame projection applies the full authored translation, quaternion, nonuniform scale, and pivot transform, while world-frame projection remains independent of the owner transform; topology remains owned by mesh topology resources, and the list resource exposes only identity-unresolved memberships in owner-qualified `unresolved_regions[]` entries without moving heavy topology into status |
| `data/fdm-region-memberships` and `data/fdm-region-membership[/{region_id}]` | thin realized FDM membership descriptor plus full or region-scoped binary FMRM payloads. The descriptor owns grid/legend identity and an optional exact `magnetic_support` summary derived from the realized active and region masks: cell-edge support bounds and active, inactive, and active-unassigned cell counts. Legacy artifacts may omit the summary; consumers then fail closed instead of inferring support from authored or domain bounds. The binary payload remains the owner of per-cell membership. |
| `meshing/summary` | lightweight mesh dashboard summary and revision pointers |
| `meshing/builds` | mesh build history collection |
| `meshing/builds/current` | current build/pipeline state, current resolved build target, and mesh provenance (`source_scene_revision`, `geometry_realization_revision`) |
| `meshing/builds/latest-successful` | last successful build reference or artifact summary plus mesh provenance (`source_scene_revision`, `geometry_realization_revision`) |
| `meshing/semantics` | solver-domain mesh semantics: universe/shared-domain/object configs and solver mesh identity |
| `meshing/meshes/shared-domain/manifest` | mesh identity, mesh provenance, object segments, mesh parts, and tree/selection metadata |
| `meshing/meshes/*/quality`, `meshing/meshes/*/quality/per-element`, `meshing/meshes/*/report`, and `meshing/meshes/*/size-field` | detailed shared-domain, object-scoped, and airbox-scoped quality summaries, binary per-element quality data, reports, and realized size-field diagnostics |
| `visualization/client-acks` | latest client-side acknowledgement per browser viewport for observed visualization-state revisions |

`LiveStatus.solver_energy_current_available` is a thin availability hint computed by the same qualified-source selector as the current-energy resource. It may change between the status read and the resource request. Clients must accept an empty 204 response as no current sample, retain request-scope and API-instance checks, and hide data from an earlier run or stage. The hint does not authorize a historical fallback during active Docker execution or synthesize a zero-energy sample.

Analytic mesh-region projection is fail-closed. Singular or non-finite affine
transforms, imported solids without a qualified analytic occupancy evaluator,
and unsupported geometry variants return HTTP `422` with their stable
`selection_*` error code. The single-membership endpoint, the collection
endpoint, and mesh-region quality preserve that typed failure; they must not
convert evaluation errors into `404`, an unresolved identity, or an empty
membership. `404` remains reserved for missing session, mesh, scene, owner, or
region identity.

### Simulation preparation contract

`GET /v2/sessions/current/simulation/preparation` returns the current
`SimulationPreparationResource`, or `404` while no preparation snapshot is
available. The aggregate exposes the canonical nine preparation stage ids,
explicit aggregate/stage/log enums, optional backend-reported progress in the
inclusive range `0..100`, monotonic-derived stage durations, requested and
resolved execution summaries, at most 200 bounded safe log entries, and an
optional safe failure with a diagnostics correlation id.

Stage ordering is defined by the aggregate `revision` and canonical stage
sequence, not by Unix wall-clock ordering. If the system wall clock moves
backward while a stage is active, the transition continues, `duration_ms`
remains monotonic-derived, the raw observed Unix timestamp is preserved, and
the stage exposes `clock_adjustment` with the observed timestamp, stage-start
timestamp, and backward delta. The runtime must not silently clamp or retry a
preparation transition after a wall-clock adjustment.

`GET /v2/sessions/current/status` exposes only
`resources.simulation_preparation_revision`; it does not copy preparation
content. Detailed mesh state remains owned by `meshing/builds/current`, and
full engine logs remain owned by `diagnostics/engine-log`.

Preparation snapshot updates emit the existing `resource.batch_changed`
envelope with `resource = "simulation"`, `resource_id = "preparation"`, the
new revision, and the canonical
`recommended_fetch = "/v2/sessions/current/simulation/preparation"`. HTTP v2
remains authoritative; the event is cache invalidation only.

### Recovery after an accepted Study stage fails

`GET /v2/sessions/current/simulation/stage-recovery` returns the failure for
one exact attempt of the current accepted Study when durable evidence is
available. It reports the stage, the failure message, the catalog revision,
and the most recent preceding completed stage. The failed attempt stays in
the catalog. Control Room leaves the workspace open for an operator decision
and shows retry availability from the backend.

A native preparation exit can be recorded without advancing the run or
artifact catalog. The live projection also checks the preparation attempt,
exit receipt, released lease and retry decisions. A verified failure updates
the stage and preparation resources and the solver warning. The command
remains accepted while its task can be retried. A retry invalidates this
observation for the previous attempt. Status and recovery reads do not
publish a writer heartbeat. Retry submission still acquires the writer
and revalidates the run, catalog revision and attempt before committing.

`POST /v2/sessions/current/simulation/stage-recovery/retry` authorizes one new
attempt for the selected stage. It requires the current run ID, the failure
ID, and the catalog revision seen by the operator. Execution retry requires a
reconciled process exit and the exact released lease. Native preparation
retry uses its own durable authorization and prepares that stage without
opening a held Solve gate. A matching replay acknowledges the original
operation. Changed inputs, a replacement run, or a stale failure reject the
request with `409`.

Earlier completed stages and their outputs remain bound to the accepted run.
A retry reads current workspace resource policy and uses the immutable Study
inputs. Continuing within a stage requires the full solver state described
in [ADR 0025](../adr/0025-persistent-runtime-and-observation-sources.md).

For a retryable execution failure, the notice may include `checkpoint_step`,
`checkpoint_time_s` and `checkpoint_sha256` together. The step is the absolute
number of accepted steps and time is in seconds. The server inspects both
generations of the exact failed attempt and offers the latest valid record.
No paths or lease credentials cross the API.

The optional `resume_checkpoint_sha256` in the retry request selects the
advertised record. Omitting it restarts this stage. A different digest or a
change between restart and resume on replay returns `409`. A preparation
retry never accepts a checkpoint. The worker rechecks the selected bytes,
the materialized input, solver implementation, mesh, device and time
horizon before advancing. A rejected restore leaves the study stopped.
It never substitutes a different step, restarts automatically or treats a
display frame as solver state.

### Document open, runtime restore and Compute preparation

`OpenDocument` belongs to the project/persistence application use case. It
reads and validates a CAE document or draft and does not execute a script,
build a mesh, start `Compute`, or mutate `LiveRuntime`. The current-session
routes remain adapters during migration; this section does not introduce a
second project API or a second writer.

The first transport adapter for this use case is deliberately bytes-only:
`POST /v2/persistence/projects` creates a new draft and returns a validated
`.fms` archive, while `POST /v2/persistence/projects/open` reads an archive
and returns its document projection plus canonical or source-preserving bytes.
Both operations use the single `fullmag-application`/`FileProjectRepository`
codec, do not publish a filesystem target, and report `memory_only` durability.
An unknown schema remains read-only and is returned byte-for-byte. These
endpoints are not runtime-session import or restore aliases; durable Save,
host file selection, and the UI document lifecycle remain separate follow-up
work.

`POST /v2/persistence/projects/from-script` tworzy projekt ze skryptu Python i
WYKONUJE ten skrypt w pomocniku Pythona (ten sam model zaufania co uruchomienie
skryptu), dlatego żądanie musi zawierać `consent.executed_by_user: true`
(inaczej 400 `consent_required`, bez uruchomienia). Treść `source.text` ma co
najwyżej 1 MiB UTF-8 (413 `script_too_large`); `script_item_id` jest odrzucane
(400 `script_item_unsupported`). Skrypt trafia do prywatnego katalogu w
`current_workspace_root`, jest eksportowany przez `export-scene-document`
(limit 30 s) i katalog jest usuwany. Błąd eksportu to 422
(`script_export_failed`, `script_export_timeout`, `script_export_too_large`)
z komunikatem pomocnika; nic nie jest zachowane. Sukces (201) zwraca kształt
`ProjectDocumentResource` oraz `script_import { name, sha256, origin,
exported_at, script_path, fidelity }`; archiwum zawiera wyeksportowany
`scene.v2`, oryginalny skrypt jako opaque `project/source/script.py`,
`project/source/script.json` i `project/provenance.json` (wpis historii
`import`). `fidelity.round_trip` (`verified`, `failed`, `not_checked`) wynika z
porównania ProblemIR oryginału z ProblemIR sceny wyrenderowanej z powrotem do
Pythona (geometria, materiały, komórka FDM, dynamika i etapy badania);
`verified` nie oznacza, że scena jest skryptem. Aktualizacja authoring, open i
save nie zmieniają osadzonego skryptu. Odpowiedź ma `memory_only` durability.
Nowy producent zwraca również `scene_document`: dokładnie ten sam dokument
`scene.v2`, który zapisał w archiwum. Pole jest opcjonalne na granicy transportu,
ale aktywacja UI odmawia odpowiedzi bez niego. Import nie aktywuje sesji sam:
UI wymaga pustego workspace, tworzy sesję z `replace_current: false`, potwierdza
jej tożsamość i wykonuje istniejącą transakcję `replace_scene` z aktualnym
`base_revision` i nagłówkiem `x-fullmag-session-scope`. Zachowuje jawnie wybrane
`study.output_storage` przy pełnym zastąpieniu sceny oraz archive/fidelity importu.
Podczas importu UI tworzy pustą sesję authoring w trybie CPU double
(FEM dla jawnego `fem`, FDM dla pozostałych). Pełny `replace_scene` zachowuje authored
backend (`auto|fdm|fem|hybrid`), device (`auto|cpu|gpu`) i precision (`single|double`);
niepoprawne wartości są odrzucane przed create. Przygotowanie obliczeń odczytuje
intencję z `scene.study` i podlega istniejącym bramkom możliwości, bez gwarancji
wykonalności każdej kombinacji. Źródła: `crates/fullmag-api/src/router_v2/handlers/sessions/create.rs::validated_execution`
oraz `crates/fullmag-application/src/run_spec.rs::RequestedExecution::validate`.
Nie uruchamia Compute. Zapis projektu później korzysta z bindingu potwierdzonej
sesji. Nieznany wynik create lub transakcji nie jest automatycznie ponawiany.
Latch create jest związany z generacją operacji; potwierdzony ACK lub odmowa
400/409 przed publikacją zamykają próbę, unknown jej nie resetuje. Jeden
guard PendingFormRegistry obejmuje create, replace_scene i finalizację bindingu
oraz historii. Nowy draft po create jest zachowany i blokuje dalszą aktywację.


`POST /v2/persistence/projects/authoring` aktualizuje dostarczone archiwum
przez ten sam use case dokumentu. Wymaga oczekiwanego ProjectId i rewizji oraz
pełnego `scene.v2`; konflikt i read-only dają odmowę. Zapisuje surową scenę
po walidacji typowanej, zachowuje dodatkowe pola i istniejące assets, generuje
kanoniczny Python kompletnej sceny bez wykonania źródła użytkownika ani Compute
i zachowuje poprzednie źródło jako
opaque history. Zmiana zwiększa rewizję raz; identyczna scena i źródło są no-op.
Odpowiedź nadal ma `memory_only` durability. Operacja nie wybiera sesji,
nie importuje nowych plików hosta i nie uruchamia przygotowania ani Compute.
Niekompletny szkic pozostaje zapisywalny z brakiem bieżącego źródła; stary
Python zostaje w historii. Eksport Python szkicu wymaga odrębnej bramki.

The durable run read model is `GET
/v2/persistence/projects/{project_id}/runs/{run_id}`. It reads the accepted
RunIntent and optional task catalog from managed project storage, verifies the
pinned project/run identity, and exposes requested execution plus a typed,
revisioned task summary. `catalog_state=pending_materialization` means no task
catalog exists; `materialized` means task identities are durable, not that a
worker has started. Dla ukończonego attemptu `tasks[].accepted_state_ref`
projektuje dokładny wspólny kontrakt z CAS-backed `study_output_manifest.v3`.
Historyczny manifest v1 albo lane bez kompletnego refa zwraca `null`; v2 nadal
projektuje swój `accepted_state_ref`, lecz nie deklaruje źródła obserwacji. Zły
scope, brak obiektu CAS albo więcej niż jeden manifest bieżącego attemptu daje błąd.
Handler nie czyta prywatnego katalogu workera. Nie odczytuje ani nie zmienia
bieżącej sesji runtime.

`POST /v2/persistence/projects/{project_id}/runs` accepts the exact project
archive, `run_intent.v1`, current `study_plan.v2` (with compatible
`study_plan.v1` reads), and `study_problem_catalog.v1` JSON objects plus an
explicit asset path map. Rust validates each versioned payload before it enters
durable storage. Lowering rejects TimeEvolution without an explicit positive
`until_seconds`. OpenAPI constrains each payload root to an
object and generated TypeScript represents it as `Record<string, unknown>`;
the detailed nested `ProblemIR` schema is not yet expanded by the API contract.

`GET /v2/persistence/projects/{project_id}/runs` lists accepted run intents for
that project, newest first. `limit` is 1–100 (default 50), and `next_cursor`
is the last `run_id` returned; passing it as `cursor` reads the next page.
An unknown cursor is a request error. The list exposes catalog state and task
count without implying execution. Control Room reads it as a project-keyed
resource in Study after a project document is opened; switching projects
changes the resource identity. This source-level read path still needs HTTP
and restart verification, and the current store scans intents before paging.

`RestoreRuntime` is an explicit operation over a compatible checkpoint. It
builds a candidate runtime, validates primary carriers and runtime identity,
then performs one atomic swap or leaves the active runtime unchanged. Opening a
document never implies `RestoreRuntime`; `LogicalResume` and `ExactResume`
retain their distinct semantics from ADR 0025.

`Compute` consumes a current mesh artifact or an explicitly accepted
`PreparationPlan`. A stale or missing mesh is a typed precondition failure; the
Compute command does not silently dispatch `mesh_build`. The existing explicit
`mesh_build` command remains the authorizing preparation operation, and its
published result must carry the committed scene revision, resolved target and
mesh identity before a dependent Compute can run. Preparation content is
revisioned through `simulation/preparation`; it is not copied into `status`.

FDM membership realization has an independent
`region_membership_revision`; neither `mesh_revision` nor
`domain_generation_id` substitutes for it. A revision change emits a
`resource.batch_changed` entry with `resource = "domain"`,
`resource_id = "fdm-region-memberships"`, the current domain generation, and
`recommended_fetch = "/v2/sessions/current/data/fdm-region-memberships"`.
The event carries no descriptor or mask data. HTTP v2 remains authoritative,
and the recommended fetch invalidates the descriptor and its revision-scoped
binary membership consumers.

(checkpoint-restore-admission)=
### Checkpoint restore admission — źródłowa odmowa transportu A

Status A: **`IMPLEMENTED_SOURCE_ONLY`, `NOT_COMPILED`, `NOT_EXECUTED`**.
`crates/fullmag-session/src/types.rs::RestoreClass` zawiera jawne `Unsupported`
(wire `unsupported`). To odmowa continuation, bez automatycznego przejścia do
`InitialConditionImport`, `LogicalResume`, portable importu lub innego restore.

Wspólny owner `crates/fullmag-runner/src/lib.rs::validate_fdm_transport_checkpoint_resume_support`
odmawia dla rzeczywistego typed CPU M1/M2/M3 spin workflow, również z frozen.
`Ok(())` oznacza tylko, że ten konkretny CPU guard nie dotyczy planu; dalsze
schema/identity/backend gates nadal obowiązują. Brak wymaganej transportowej
metadata/identity daje odmowę. Sam schema M3 v1/v2, study-kind string ani
prywatny codec v2/original-stage helper B nie nadają ExactResume.

`crates/fullmag-api/src/session_persistence.rs::checkpoint_resume_unsupported_reason`
i `supported_checkpoint_restore_class` stosują tę odmowę w create/list/detail;
`restore_checkpoint_with_context` odmawia 409 przed odczytem common state oraz
mutacją snapshotu. Wpis `CheckpointEntry` nie ma nowego pola ze szczegółowym
powodem; endpoint zachowuje powód w odpowiedzi błędu, UI pokazuje klasę.
Dla pozostałych przypadków catalog nadal używa wcześniejszego
self-compatibility; ta zmiana nie dowodzi zgodności katalogu z aktualną runtime
identity ani pełnego pozytywnego admission innych checkpointów.

`crates/fullmag-cli/src/main.rs::main` stosuje ten sam support preflight w ResumeJson
przed odczytem payloadu/schema. `crates/fullmag-cli/src/orchestrator.rs::capture_pause_checkpoint`
odmawia pause capture przed store; `run_script_mode` odmawia resume/frozen hot-apply przed `take()`,
zachowując paused state po odmowie. UI
`apps/control-room/src/kernel/runtime/studyRuntimeCommandContributions.ts::restoreCheckpointDisabledReason`
dopuszcza restore wyłącznie dla `exact_resume`;
`apps/control-room/src/modules/start/model/continueModel.ts::REASON_NOT_EXACT` opisuje `unsupported`
bez własnego solverowego walidatora. Nie dodano globalnego guard dla pure
magnetic/frozen/ABM3 bez spin workflow; GPU/FEM ownerzy pozostają odrębni.

Full v2 common/primary carriers/generation, activation/spin history, immutable
original context, committed output/CAS prefix i atomic restore pozostają OPEN;
[§13 frozen spec](frozen-spins-v1.md#frozen-v2-composite-checkpoint) nie stanowi
publicznego admission. Aktualny #80 nie zawiera A. Nowy wariant wire wymaga
oficjalnej generacji OpenAPI oraz TS typów/klienta z udanego przyszłego managed
pakietu zawierającego piny A, z jego source/snapshot receipt; plików generowanych
nie aktualizowano ręcznie. HTTP/native/browser i pełne ExactResume są nadal
NOT VERIFIED. Source freeze A:
`77afed0bb488f115d3692e27044d5209daa876e33eceafbe34e78566c8267844`.

### Relaxation solver contract

The simulation resources expose one algorithm-specific relaxation contract:

- defaults are `torque_tolerance_apm=1e-4` (`A/m`) and `max_steps=50000`;
- only `llg_overdamped` carries integrator, `dt`, damping override, and
  `max_relaxation_time_s`; PG-BB/NCG hide and reject those fields, and their
  accepted line-search step has unit `m/A`;
- `tangent_plane_implicit` is unavailable in strict mode and on forced GPU;
  extended mode may show the CPU/MFEM development resolution and warning;
- `max_torque_Apm` is the exact fresh accepted-state `max |m x H_eff|` in
  `A/m`; `max_torque_T` is its equivalent in `T`, while
  `max_rhs_norm_per_s` is separate and has unit `1/s`;
- stage execution owns `status`, `converged`, reason, typed metric/value/unit,
  threshold, and diagnostics. Budget exhaustion is completed/non-converged;
  numerical stagnation is failed/non-converged. Table rows and artifacts do
  not infer completion.
  Ścieżka accepted przenosi oryginalny `RunResult.completion` przez receipt
  `fullmag.accepted_worker_execution.v4` i osobny, wersjonowany dowód CAS
  `accepted_terminal_completion.v1`. Projekcja przyjmuje go wyłącznie dla
  zakończonego zadania `Succeeded`, po weryfikacji run/task/step/attempt/epoch,
  referencji accepted state, digestu końcowego stanu oraz jego zegara.
  Ten jawny dowód przenosi istniejący wynik solvera; nie wyprowadza zbieżności
  ze statusu zadania, tabeli ani ostatniego torque. Odczyt starszych receiptów
  V1–V3 pozostaje dozwolony, ale brak dowodu nie promuje `converged=true`.
- `time_to_tolerance_seconds` uses stage start/completion timestamps only
  when `status=completed`, `converged=true`, the reason and canonical metric
  kind/name form a coherent torque or energy tolerance, both value and
  threshold are finite and non-negative, and `value <= threshold`; it is absent
  for gradient/numerical stagnation, `max_steps`, time budgets, cancellation,
  skipped, stopped, failed, missing, mismatched, or non-finite records.
- solver and end-to-end rates share the same closed profiler window and source
  revision. Successful-publication rate is the accepted-step delta between
  ordered same-run successful HTTP endpoints divided by their completion span;
  duplicates and out-of-order endpoints are ignored, while a run change resets
  the zero-count boundary. Each rate is
  `{ value, window_step_count, window_wall_time_ns, source_revision }`.
- deprecated `status.metrics.steps_per_second` is only an end-to-end scalar
  alias. Without a closed monotonic profiler span it is null; status never
  carries the full rate objects.

The named `diagnostics/solver-profile` resource also preserves the native
transaction and demag timing counters for each sampled step. RK transaction
fields distinguish host enqueue/capture/restore wall time, device elapsed time,
captured bytes, and rollback/commit counts. HYPRE fields distinguish host API
wall time, dependency-event enqueue time, device elapsed solve time, event-wait
count, and timed-solve count. `timing_semantics` labels each counter as
`exclusive`, `inclusive`, `overlapped`, `enqueue_only`, or `device_elapsed`;
clients must not add counters with different semantics to reconstruct a wall
time. The profile resource is opt-in and bounded; missing timing samples are
represented by zero counters plus an empty semantic list and are not evidence
that a zero-time operation was measured.

#### Opcjonalny profil zaakceptowanej operacji anteny

Istniejące `set_solver_profile` oraz `diagnostics/solver-profile` obejmują
również jednorazowe obliczenie zamkniętego obwodu z operatorem analytic RT0
surface. Jest to diagnostyka, nie zmiana `ProblemIR`, fizyki, tolerancji,
polityki pola ani naukowego bundla V/J/H. Brak konfiguracji zachowuje OFF:
nie powstaje próbka operacji ani dodatkowy pomiar zegara natywnego profilera.
Istniejący protokół poleceń workera v4 pozostaje niezmieniony.

W runtime API-only polecenie konfiguruje **następne admission**, nigdy przyjęty
już RunIntent. Znormalizowana konfiguracja jest utrwalana w istniejącym
command journal. Przy admission kopiowana jest do niezmiennego
`RunSpecification.parameters.solver_profile`:

```json
{"schema_version":"accepted_solver_profile.v1","config":{"enabled":true,"sample_every":1,"sample_interval_wall_ms":0,"max_samples":128,"emit_engine_log":false,"persist_artifact":true}}
```

Obsługiwane klucze konfiguracji są dokładnie kluczami `SolverProfileConfig`.
Nieznane klucze lub wersja są odrzucane. Pierwsza realizacja accepted ON
wymaga jawnego `persist_artifact=true` i odrzuca `emit_engine_log=true`.
Obecność tego parametru jest dozwolona wyłącznie dla Study z aktywnymi etapami
closed-loop inspection; dla LLG/FEM Run/Relax oraz external-lead należy
usunąć parametr. Brak parametru nie zmienia ich dotychczasowego profilowania.

`SolverProfileState` zachowuje osobny, ograniczony bufor `operation_samples`.
Nie tworzy fikcyjnego kroku LLG, nie zmienia `latest_samples`, agregatów ani
liczników szybkości LLG. Jedna zakończona operacja daje jedną próbkę, niezależnie
od bramek `sample_every` i `sample_interval_wall_ms` dla kroków czasowych.
Wynik operacji to `completed`, `failed` lub `cancelled`; kontrolowana odmowa
operatora może zachować częściowe czasy diagnostyczne, bez publikacji
częściowego wyniku naukowego.

Próbka `antenna.closed_loop.inspect` zawiera całkowity czas monotoniczny
w ns, opcjonalny czas natywnego operatora oraz wyłączne fazy:
`antenna.surface.source_prepare`, `exact_geometry`, `binary64`, `precision80`,
`precision120`, `consistency`, `reduction`, `serialization`, `unattributed`
(każda nazwa po pierwszej ma ten sam prefiks `antenna.surface.`).
`unattributed` obejmuje resztę całej operacji runnera, w tym transport i
opakowanie artefaktów poza mierzonym jądrem. Brak natywnego pomiaru oznacza
`native_operator_wall_ns=null`, nie pomiar zerowego czasu. Flaga
`accounting_issue` ujawnia niespójność zegara/sumy zamiast ukrywać ją.

Osobny `worker_operation_profile.v1.json` jest niezmiennym receiptem
próby: wiąże Run/task/attempt/ownership epoch, tożsamość wykonania oraz digest
znormalizowanej konfiguracji. Odczyt sprawdza te powiązania, kształt próbki,
kolejność faz, sumę i procenty. Zapis następuje przed obsługą wyniku operacji;
błąd zapisu jawnie włączonej diagnostyki blokuje publikację i zachowuje
pierwotny typowany błąd native jako przyczynę, jeśli taki wystąpił.
Do bieżącej sesji trafia wyłącznie profil jej własnej zaakceptowanej próby;
nie wolno podstawiać wyniku obcego headless runu. Aktualna konfiguracja
następnego admission i konfiguracja wykonanego pomiaru muszą pozostać
rozróżnialne. Późniejsze Disable nie jest cofane przez projekcję historii.

Właściciele: `accepted_study_worker::accepted_solver_profile::{config,validate_study_profile,persist,load_projection}`
w `crates/fullmag-api/src/accepted_solver_profile.rs`,
`execute_antenna_closed_loop_inspection_profiled_typed` w runnerze,
`SolverProfileState` w `crates/fullmag-runner/src/solver_profile.rs`,
`SurfaceRt0PhaseReport` w prywatnym jądrze
`backends/fem/cpu/mfem/interactions/oersted/surface_rt0.hpp`.
Dodatkowy C ABI `fullmag_fem_solve_prepared_closed_loop_rt0_surface_profiled_v1`
przyjmuje osobny bufor profilu; stare struktury i stare wywołanie OFF zachowują
układ. Alias bufora profilu z wejściem lub innym wyjściem jest odrzucany
przed mutacją. Sam opis i przegląd kodu nie zastępują buildu oraz rzeczywistych
porównań OFF/ON i pozytywnych/negatywnych sprawdzeń HTTP.

The Study Explorer node and its Inspector consume these typed v2 resources
through the generated transport, handwritten facade, and resource hooks. They
do not construct endpoints or reinterpret torque units. HTTP v2 remains the
snapshot source of truth; websocket events only invalidate the affected
status, stage-execution, or solver-status resource.

Transitional duplicate fields in meshing schemas are allowed only for current frontend adapters and
must be documented as transitional in OpenAPI schema descriptions. New consumers should read from the
owning resource above.

Realtime invalidation follows the same single-owner rule. `visualization/state`
may project the current active quantity, camera, and layer policy, but it does
not own field payload freshness; `data/fields/*` does. Conversely,
`data/fields/*` does not own camera or workspace-shell freshness.

### Field materialization freshness

Odczyt już opublikowanego początkowego `m` jest niezależny od dostępności
producenta obliczeniowego. Dla `prepared_initial_state` API wymaga zgodności
preparation/plan, obserwacji, generacji domeny, rewizji topologii i layoutu.
Może wtedy udostępnić `request=field_vector`, `materialization=materialized`
i `render=renderable`, zachowując `provider=unavailable` i `lane=unresolved`.
Nie uprawnia to do Compute, obliczania H ani wnioskowania o wykonaniu GPU.
Brak lub niezgodność tych dowodów zachowuje odmowę; nie odtwarza się pola
z samej deklaracji geometrii. To polityka odczytu danych, bez zmiany fizyki
początkowego `m` opisanej w `docs/physics/0150-exchange-only-geometry-and-magnetization-bootstrap.md`.
Weryfikacja runtime tej ścieżki jest zapisywana osobno od sukcesu buildu.

Field catalog descriptors and `data/fields/{quantity_id}/meta` own the
materialization state for each quantity. Both resources expose
`source_step`, `source_revision`, `materialized_at_unix_ms`,
`stale_by_steps`, `materialization_wall_time_ns`, and `state`, where `state`
is one of `complete`, `stale_complete`, `pending`, or `error`.

- `complete` means the materialized payload was produced from the current
  solver step.
- `stale_complete` means a complete payload remains available, but its
  `source_step` precedes the current solver step by `stale_by_steps`.
- `pending` means the selected quantity is being materialized and no complete
  payload for that quantity is available yet.
- `error` is reserved for an explicit materialization failure; it must not be
  inferred from ordinary staleness.

A client must retain and render `stale_complete` data while its topology
generation remains compatible. A quantity switch resolves to the last
complete frame for that quantity or to explicit `pending`; waiting must not
clear an otherwise compatible viewport payload. The thin session status owns
only field-family revision pointers and never copies these per-quantity
freshness fields.

### Target-scoped field availability

`GET /v2/sessions/current/data/fields/{quantity_id}/availability` is the
control-plane read model for deciding whether one concrete viewport target can
use a field carrier. It accepts optional `target_id`, `scope_kind`, `scope_id`,
and `owner_object_id` query parameters. `scope_kind` defaults to `full` and
supports `full`, `object`, `region`, `part`, `layer`, and `airbox`.

The response identifies `quantity_id`, `target_id`, `scope_kind`, the optional
scope and carrier identities, `generation`, and an optional field `revision`.
Its boolean fields describe backend facts: `supported`, `materialized`, and
`pending`. `state` is one of `supported`, `materializing`, `ready`, `stale`,
or `unavailable`; `reason_code` is optional and machine-readable. A missing
carrier is not replaced by a common-grid carrier for a dedicated multilayer
Airbox target. The resource never contains `adopted`: renderer adoption is a
frontend fact and must remain outside the backend availability contract.

This resource is a thin readiness query, not a field payload. HTTP v2 remains
the source of truth; realtime events may invalidate this resource, but must
not carry its full snapshot or any field samples.

Podczas przebiegu FDM CUDA FP64 z aktywnym solverem SHE M1 Control Room
może żądać `V_electric`, `J_charge`, `spin_potential` i
`spin_current_tensor` dla obiektu przewodnika. Dane pochodzą z tej samej
zaakceptowanej próbki co magnetyzacja i korzystają z ograniczonej kadencji
podglądu. Tensor zachowuje dziewięć komponentów i dotychczasowe projekcje.

## 3.2 Capability ownership

Capability resources have distinct scopes:

- `platform/capabilities`: process/runtime/server-level capability matrix.
- `platform/gpus` & `platform/gpus/recommend` (ADR 0090): live host physical GPU inventory (canonical UUID, CUDA visibility ordinal, compute capability, compiled CUDA architecture compatibility, VRAM/utilization/temperature telemetry, active reservations) and stateless deterministic placement recommendation preview.
- `sessions/current/gpu-reservation` (`GET`, `PUT`, `DELETE`, ADR 0090): active session GPU reservation resource (acquire/update/release exclusive session GPU lease, invalidating subscribers via WebSocket `resource.batch_changed`). `GET /v2/sessions/current/status` carries only a thin `gpu_reservation` summary and `run.resolved_gpu_*` fields, keeping full GPU telemetry and candidate evaluations in `platform/gpus`.
- `sessions/current/status.capabilities`: the only UI gating source for the active session.
- `meshing/capabilities`: meshing policy/build feature matrix only; it must not drive global UI gating.

The GPU summary in session status is optional. Reading status for a scene
without a session reservation skips the GPU ledger. Other status reads try
the file lock once, outside the session snapshot lock. A missing summary
does not establish that the device is free. The dedicated reservation
resource owns recovery and renewal. It may report a lease as active only
after confirming the observed reservation, owner generation and API instance.
If the reservation registry is unavailable, the platform inventory reports
`unavailable` and offers no devices. A reservation request waits up to 250 ms
per file lock acquisition, including session teardown and its retry. If
release cannot be confirmed or queued durably, the session stays open for
retry. Only an absent ledger is initialized as empty. A truncated ledger is
preserved and reported as unavailable. The lock budget excludes the rest of
the HTTP exchange and solver admission. A disconnected GPU reservation
request is cancelled while waiting to enter a session transition. An
admitted transition keeps the original session target and both epochs
until its update or rollback finishes, including blocking ledger work.
After a lost response, read the session reservation before retrying.

For a same-GPU `PUT` in the same session generation, the old deadline stays
in effect while the scene is published. A scene failure returns its original
error without a lease rollback. After publication, or if no scene write is
needed, the registry renews only an exact match for the active record it
observed before publication. A separate read must confirm exactly one active
record in scope, equal to the full result including heartbeat and expiry.
A missing or changed lease returns HTTP 409 (`gpu_reservation_conflict`).
The message distinguishes a saved scene from an unchanged or absent scene.
The API does not retry another device after publication. Read the current
reservation before issuing a new request.

`status.capabilities.active_lane` is the planner-owned operation snapshot for
the current session. It carries authored ProblemIR intent, the effective
execution request after managed-launcher/environment overrides, an optional
resolved lane only when backend, discretization, device, precision, and mode
were explicitly resolved, provenance for both intent layers, planner source identity, qualification as a separate
non-claim, and stable operation entries with `state`, `reason_code`, `reason`,
and `requires`. `reason_code` is machine-readable and version-stable;
human-readable `reason` text may evolve. The active-lane snapshot schema is
`active-lane-capabilities.v2`.
The operation state vocabulary is `supported | semantic_only | deferred |
unsupported | stale`. Missing planner capabilities produce `source.kind =
unavailable`, `resolved = null`, and `stale` for every operation; clients must
not reconstruct support from `domain.discretization`, engine-name heuristics,
or platform/meshing capabilities.

`active_lane.authored`, `active_lane.requested`, and `active_lane.resolved`
must be labelled in the UI as **Authored request**, **Effective request**, and
**Resolved**. In particular, `FULLMAG_FDM_EXECUTION=gpu` may produce authored
`device=cpu`, effective `device=gpu`, and resolved `device=gpu`; collapsing
those values destroys launcher-override provenance.

## 3.3 Model authoring and Geometry object lifecycle

### Planar monitor model and field resources

`PlanarMonitor` is canonical model state, not a visualization-only draft. It
round-trips through `SceneDocument`, `ProblemIR`, and canonical Python:

```text
GET    /v2/sessions/current/model/planar-monitors
POST   /v2/sessions/current/model/planar-monitors
GET    /v2/sessions/current/model/planar-monitors/{monitor_id}
PATCH  /v2/sessions/current/model/planar-monitors/{monitor_id}
DELETE /v2/sessions/current/model/planar-monitors/{monitor_id}
POST   /v2/sessions/current/model/planar-monitors/{monitor_id}/duplicate
```

The full `model/scene` and `committed_scene` resources preserve the enclosing
`SceneDocument.monitors.planar` collection and `study.table_autosave` value.
Dedicated monitor routes are projections over that same scene state; converting
the complete scene to an API resource must not drop either field. Scene v2
deserialization rejects unknown top-level and study fields so newer physical
authoring data cannot be accepted and silently erased by an older server.

The planar visualization source is a separate session resource and never uses
`monitor_id = "default"` as a sentinel:

```json
{
  "source": {"kind": "default"},
  "default_slice": {
    "plane": "xy",
    "position_fraction": 0.5,
    "operator": {"kind": "plane_sample"}
  }
}
```

`source.kind = "default"` is resolved from the current published domain at
data-plane request time. It is not persisted in `SceneDocument`, `ProblemIR`,
or canonical Python. `source.kind = "monitor"` contains the authored monitor
ID and is resolved through the model resource. Public v9 patches validate a
finite `position_fraction` in `[0,1]` and a positive finite slab thickness;
legacy v8 persistence input is migrated privately and is never dual-written
as `active_monitor_id`.

`visualization/state.planar.field_overlays` is an additive presentation list
(default `[]` for persisted documents without the property), with at most four
entries and unique non-empty `id` values. Each entry owns `quantity_id`,
`component`, `view_scope`, `colormap`, `range`, `raster_opacity`,
`raster_visible`, `vectors_visible`, and `vector_style`, using the existing
planar types and validation. `view_scope: {"kind":"object","scope_id":"<object_id>"}`
selects a canonical scene object for FDM or FEM, intersected with the source
target. Object ids are validated against the current visualization target
registry; membership is resolved by the existing object-target machinery.
An omitted PATCH property preserves the list; a
supplied list replaces it atomically, including `[]` to clear it. Source,
default slice/operator, resolution, quality, and camera/interaction remain
shared by the single planar view. Profiles do not modify the scene, Python,
ProblemIR, or solver fields.

Default-source planar reads accept either `position_fraction` (existing
carrier-relative layer/node snapping) or `position_m` (finite SI world
coordinate on the selected plane's normal axis), never both. `position_m`
samples the exact physical plane without per-carrier FDM/FEM snapping; the
other two frame coordinates retain the source's origin. The request is not
clamped to a carrier's extent: occupancy describes missing intersections.
Section metadata publishes the exact requested/resolved coordinate and its
carrier-relative fraction (which may lie outside `[0,1]`). Absolute position
is part of source/sample identity and is preserved in scalar, vector, mask,
mesh, probe, profile and PNG request replay. Probe and profile queries also
preserve fractional position overrides. Authored-monitor reads reject either
override and retain their authored physical frame. Composition clients align
samples using physical frames and verify shared plane/operator and resource
revisions; equal pixel indices or equal fractions across scopes are insufficient.

Planar metadata exposes nullable `observation_frame` using the existing
`AcceptedObservationFrameRef`. Two quantities prove temporal coherence when
both references are present and `observation_frame_id` matches. Quantity and
carrier revisions are local identities and need not match across quantities.
The reference comes from the exact selected publication; accepted target-only
Airbox layouts inherit their publication's frame. Historical Airbox artifacts
and persisted snapshots without this proof publish null. Clients must report
unknown coherence instead of substituting the current session step.

Default-source target resolution is quantity-domain aware: `magnetic_only`
quantities such as `m` select `magnetic_domain`, while full-domain quantities
retain `domain`. FEM nodal carriers accept native Tet4 and Prism6 P1 topology;
Prism6 uses its six-node isoparametric basis and native triangular/quadrilateral
faces. Pyramid5 and Hex8 remain explicit `422` cases. No public path, query,
binary codec, or generated transport type changes for this topology extension.

Mutations carry `expected_scene_revision`, use the canonical scene transaction
owner, update script export, and emit invalidation. Monitor JSON contains only
physical target, frame, extent, and operator. Quantity and presentation state
are not model fields.

Spatial data uses separate revisioned resources:

```text
GET /v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/meta
GET /v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/scalar
GET /v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/vectors
GET /v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/empty-mask
GET /v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/mesh-overlay
GET /v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/probe
GET /v2/sessions/current/data/fields/{quantity_id}/planar-monitors/{monitor_id}/render.png
```

`meta` is fetched before heavy payloads and supplies resolved frame/operator,
shape, canonical URLs/ETags, revisions, occupancy, source/sampling execution,
basis/integration order, and diagnostics. Scalar/vector/mask/overlay resources
are bounded binary payloads using existing codecs where semantically valid.
`mesh_overlay_descriptor` rozróżnia `geometry_source=fem_topology` z
`codec=fmcs.v4` od `geometry_source=fdm_structured_grid` z `codec=fmfg.v1`.
FDM publikuje proceduralny centralny przekrój nośnika dla legalnego
`monitor_target`, ale nie publikuje target boundaries. ETag overlay wiąże
sample identity z konkretnym codec; zmiana warstwy prezentacji nie zmienia
`sample_token`.
Resolution is limited to `16..2048` per axis and vector budget to
`0..10000` before allocation.

The query may select a live field or a validated stage/snapshot pair. A
runtime-only `monitor_target | mesh_part | airbox` scope only narrows the
physical target and is keyed by current mesh revision. Stable error reasons
distinguish missing materialization, unsupported quantity/basis/scope,
non-injective surface projection, stale monitor/mesh/field revisions, and
sampling budget exhaustion.

Existing `/samples/slice` and `/projection` resources remain compatibility
adapters to the same `PlanarSamplingEngine` until a separately approved removal.
They are not a second numerical implementation.

The canonical source-specific data-plane families are the target contract for
Task 3 of the active default-slice implementation plan. They are **planned,
not executable at this document revision**: until the typed backend handlers,
OpenAPI generation, and resource hooks land, only the existing
`planar-monitors/{monitor_id}` family is a live implementation. A client must
not synthesize or request these paths before that task's route tests pass.

The planned families are:

```text
GET /v2/sessions/current/data/fields/{quantity_id}/planar-default/meta
GET /v2/sessions/current/data/fields/{quantity_id}/planar-default/scalar
GET /v2/sessions/current/data/fields/{quantity_id}/planar-default/vectors
GET /v2/sessions/current/data/fields/{quantity_id}/planar-default/empty-mask
GET /v2/sessions/current/data/fields/{quantity_id}/planar-default/mesh-overlay
GET /v2/sessions/current/data/fields/{quantity_id}/planar-default/probe
GET /v2/sessions/current/data/fields/{quantity_id}/planar-default/render.png
```

These routes and the existing `planar-monitors/{monitor_id}` family dispatch
to one typed source resolver and one sampler. Metadata publishes source kind,
resolved frame/operator, domain generation, and canonical child links; it does
not invent monitor hash/revision fields for `Default`.

The session-scoped `visualization/state.planar` resource owns range and raster
opacity. Its schema-7 range is `{ mode: auto|manual|symmetric, min, max }`;
manual limits are finite ordered SI values and the other modes carry null
limits. Display-unit conversion is a client presentation transform. Schema-6
`auto_contrast` and `contrast_*` are persisted migration input only and never
new browser/OpenAPI write aliases. `mesh-overlay` remains the existing data
route: `FMCS v4` adds parallel segment-kind bytes (`mesh_interior`, exact
`target_boundary`, or `unclassified_degenerate`) and a representation-specific
ETag. `FMCS v3` has no boundary proof and is degraded; FDM returns `204` with
an unavailable descriptor. The sample token and canonical query identity do
not change.

Visualization schema 10 additively introduces
`visualization/state.planar.target_overrides` as a list of
`PlanarTargetPresentationOverride` records. Each record contains `scope`,
`scope_id`, and a complete `wireframe_style`; permitted scopes are exactly
`airbox | object | part`. IDs are non-empty, `(scope, scope_id)` pairs are
unique, and wireframe color/opacity use the same validation as the global
planar fallback. Every submitted identity must exist in the current canonical
target registry. Region, FDM-domain, native-layer, full, magnetic, selection,
and unknown identities fail closed.

The PATCH field is optional. Omission preserves the list; a supplied list
replaces it atomically under the normal expected-revision transaction, and
removing an entry restores the global planar wireframe fallback. Existing
schema-9 persisted input without the field migrates as an empty list and is not
dual-written. If a later scene or mesh revision removes a registered target,
its entry is retained as dormant with a diagnostic and is not applied. The same
canonical identity may reactivate its previously explicit preference; no
label/suffix remap and no silent prune are legal.

These entries are presentation-only: they do not enter planar data queries,
`sample_token`, or scalar/vector/mask/mesh-overlay ETags, and they do not mutate
authored monitors or 3D target overrides. The `visualization/state` revision and
ETag must change after a successful override mutation. The ETag of a styled
`render.png` export must include the effective target wireframe style.

The `model` family owns canonical authoring state. Geometry object creation is a model transaction first and a mesh build only after the scene commit succeeds.

The control-room Model explorer is object-first. Ferromagnetic objects own the primary navigation path for geometry, regions, magnetic parameters, magnetic texture, mesh, and visualization. Material and magnetization entries may remain reusable assets in `SceneDocument`, but browser modules focus them through the selected object instead of exposing standalone top-level Model branches.

Current object-authoring routes:

| Route | Method | Meaning |
|---|---|---|
| `/v2/sessions/current/model/scene` | `GET` | Read current canonical `SceneDocument`. |
| `/v2/sessions/current/model/scene` | `PUT` | Replace current canonical `SceneDocument`. |
| `/v2/sessions/current/model/scene` | `PATCH` | Apply scene merge patch. |
| `/v2/sessions/current/model/objects` | `POST` | Create a scene object and return the committed scene. |
| `/v2/sessions/current/model/objects/{object_id}` | `PATCH` | Patch object identity, visibility, material/region/magnetization refs, geometry, or transform and return the committed scene. |
| `/v2/sessions/current/model/objects/{object_id}` | `DELETE` | Delete object and return the committed scene. |
| `/v2/sessions/current/model/objects/{object_id}/geometry` | `PATCH` | Patch object geometry and optional transform. |
| `/v2/sessions/current/model/objects/{object_id}/interactions/{interaction_kind}` | `GET` | Read one required or optional interaction entry for the selected object. |
| `/v2/sessions/current/model/objects/{object_id}/interactions/{interaction_kind}` | `PATCH` | Patch one selected-object interaction entry. |
| `/v2/sessions/current/model/materials/{material_id}` | `GET` | Read a material asset referenced by an object. |
| `/v2/sessions/current/model/materials/{material_id}` | `PATCH` | Patch a material asset referenced by an object. Shared-asset semantics are explicit until object-private material assets are introduced. |
| `/v2/sessions/current/model/regions` | `GET` | Read authored object-region resources from the canonical scene. |
| `/v2/sessions/current/model/realized-regions` | `GET` | Read geometry-realized body-region resources derived from the current scene realization. |
| `/v2/sessions/current/model/couplings` | `GET` | Read authored couplings, runtime capability/blocker status, and mesh-backed source/target endpoint resolution diagnostics, including FEM `boundary_face_indices`/`boundary_marker_ids` when a surface selector resolves to marker-backed faces. Surface resolution is a preview and does not imply that the selected backend implements the coupling operator; markerless surface previews report `missing_boundary_markers`. |
| `/v2/sessions/current/model/couplings` | `POST` | Create an authored coupling with `base_revision` precondition and return the committed scene. |
| `/v2/sessions/current/model/couplings/{coupling_id}` | `PATCH` | Patch an authored coupling with `base_revision` precondition and return the committed scene. Coupling identity is path-owned and not patchable. |
| `/v2/sessions/current/model/couplings/{coupling_id}` | `DELETE` | Delete an authored coupling with `base_revision` precondition and return the committed scene. |
| `/v2/sessions/current/model/regions/{region_id}` | `PATCH` | Patch an object-derived region name/visibility and return the committed scene. |
| `/v2/sessions/current/model/transactions` | `POST` | Commit an explicit semantic authoring transaction. |
| `/v2/sessions/current/model/geometry/capabilities` | `GET` | Read backend-owned primitive/CSG capability matrix. |
| `/v2/sessions/current/model/geometry/validation` | `GET` | Read validation diagnostics for the current scene. |
| `/v2/sessions/current/model/geometry/realizations` | `POST` | Create a derived geometry realization snapshot for a requested backend target. |
| `/v2/sessions/current/model/geometry/realizations/current` | `GET` | Read the current derived geometry realization snapshot. |
| `/v2/sessions/current/model/geometry/diagnostics` | `GET` | Read geometry diagnostics for the current scene. |
| `/v2/sessions/current/model/geometry/diagnostics/{diagnostic_id}` | `GET` | Read one geometry diagnostic detail when the backend exposes a stable diagnostic id. |

`POST /model/transactions` supports these authoring transaction kinds:

- `replace_scene`;
- `merge_patch`;
- `patch_object_geometry`;
- `create_object`;
- `delete_object`;
- `rename_object`;
- `commit_object_transform`;
- `patch_universe`.

`delete_object` also removes authored couplings whose object, surface, or
region endpoint references the deleted object, so the committed scene cannot
retain dangling coupling endpoints. The response includes `transaction_kind`,
`scene_revision`, and `committed_scene`. Direct object and region mutation
routes also return the committed scene.

Pole `committed_scene` jest typowanym `SceneResource`, identycznym z projekcją
`GET model/scene` dla tej samej rewizji; `scene_revision` musi odpowiadać
`committed_scene.revision`. Nie zastępuje prywatnego `SceneDocument` w storage.
Klient może opublikować ten zasób przez centralnego właściciela cache przed
unieważnieniem zależności, pod warunkiem związania z sesją, klientem i rewizją.
Starszy ACK nie może zastąpić nowszego zasobu ani przerwać jego odczytu.
Odczyt sceny przed mutacją potrzebny do historii pozostaje wymagany.
Material mutation returns the committed
material asset and must invalidate `model/scene` because material changes can
synchronize interaction state such as interfacial DMI. There is currently no
`GET /v2/sessions/current/model/objects/{object_id}` read route; browser
consumers refresh object state from `model/scene` and derive object panels from
that snapshot.

Solver/runtime endpoints stay global study/run resources. Per-object physics and mesh authoring uses `model/objects/*`, `model/regions/*`, `model/materials/*`, `model/objects/*/interactions/*`, and `meshing/policies/objects/*`; it must not create screen-shaped solver endpoints for Explorer rows.

Global active effective-field term switches are study authoring state, not object interaction
resources. The control room commits `study.exchange_enabled` and `study.demag_enabled` through
`model/transactions` merge patches; object interaction routes remain for object-local entries such
as interfacial DMI and anisotropy.

Mesh-affecting model changes mark affected objects or the scene as mesh-stale. A frontend may show primitive authoring geometry immediately after a create/edit commit, but solver topology remains owned by `meshing` resources and is current only after mesh-build provenance matches the committed scene revision.

### Production mesh build management

Mesh build management distinguishes policy intent, accepted command, active build, latest successful build, and rendered viewport revision. Policy resources store requested authoring intent. Build resources expose resolved execution reality and published mesh revisions. Viewport acknowledgements are diagnostics and must not become the source of mesh truth.

Mesh rebuild uses the existing command path:

```json
{
  "kind": "mesh_build",
  "mesh_target": { "kind": "object_mesh", "object_id": "object-id" },
  "mesh_reason": "geometry_object_edited"
}
```

This request is submitted to `POST /v2/sessions/current/simulation/commands`. Do not document or implement `/v2/sessions/current/meshing/builds/commands` unless the backend adds that route.

### Hysteresis Workflow Resources

Hysteresis workflows expose endpoints for planning, execution progress, points data, and loop metrics:

| Route | Method | Meaning |
|---|---|---|
| `/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/plan` | `GET` | Read planned schedule of field values, segments, and targets |
| `/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/protocol` | `GET` | Read initial protocol (saturation, zero-field) and sweep mode |
| `/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/orientation` | `GET` | Read field orientation vector, angle, and coordinate frame |
| `/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/saturation` | `GET` | Read auto-saturation probe results, thresholds, and override decisions |
| `/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/settle-pipeline` | `GET` | Read planned settle pipeline step sequence and conditional branches |
| `/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/progress` | `GET` | Read overall point progress and status counters |
| `/v2/sessions/current/simulation/stages/{stage_id}/hysteresis/execution-tree` | `GET` | Read live window of completed, active, and queued points in the explorer |
| `/v2/sessions/current/analysis/hysteresis/{stage_id}/points` | `GET` | Read revisioned resource envelope for resolved point averages, field projections, and convergence status |
| `/v2/sessions/current/analysis/hysteresis/{stage_id}/metrics` | `GET` | Read revisioned loop metrics resource (remanence, coercivity, bias, energy loss area) |
| `/v2/sessions/current/analysis/hysteresis/{stage_id}/saturation` | `GET` | Read revisioned auto-saturation analysis resource with executed probe points, thresholds, status, and decision reason |
| `/v2/sessions/current/analysis/hysteresis/{stage_id}/adaptive-refinement` | `GET` | Read revisioned adaptive-refinement resource with candidates, inserted points, and settle trace |
| `/v2/sessions/current/analysis/hysteresis/{stage_id}/branches` | `GET` | Read revisioned branch metadata resource indexing forward, return, recoil, and minor branch relations |
| `/v2/sessions/current/analysis/hysteresis/{stage_id}/minor-loops` | `GET` | Read revisioned minor loop resource with specifications, closure status, and recoil metrics |
| `/v2/sessions/current/analysis/hysteresis/{stage_id}/reversal-fields` | `GET` | Read revisioned reversal-fields resource with recoil start indices |
| `/v2/sessions/current/analysis/hysteresis/{stage_id}/bookmarks` | `GET`, `POST` | Read and create session-owned bookmarked hysteresis points for Explorer/Inspector navigation |
| `/v2/sessions/current/analysis/hysteresis/{stage_id}/settle-trace` | `GET` | Read revisioned stage-level settle trace, including preparation and saturation-probe rows without measured point ids |
| `/v2/sessions/current/analysis/hysteresis/{stage_id}/steps/{point_id}` | `GET` | Read detailed result summary for a single point and its snapshot ref |
| `/v2/sessions/current/analysis/hysteresis/{stage_id}/steps/{point_id}/settle-trace` | `GET` | Read step-by-step trace of solver algorithms run for relaxation of this point |

### Microwave antenna field-basis resources

The canonical antenna workflow is defined by physics note 0950 and ADR 0017.
It keeps authoring, stage lifecycle, field solutions, numerical fields, and
analysis products in their existing resource families.

Single-owner rules:

| Resource | Owns |
|---|---|
| `model/scene` | canonical antenna layouts, port modes, solved drives, regional drives, and study-stage authoring |
| `model/antennas` and `model/field-drives` | typed projections and semantic mutations over the same scene revision; not independent stores |
| `simulation/stages/execution` | full `AntennaFieldSolve` stage state in the common stage tree |
| `simulation/stages/{stage_id}/antenna-field-solve/*` | antenna-specific plan, progress, and diagnostics |
| `data/antenna-field-solutions/{solution_id}` | immutable solution manifest, signatures, provenance, and links to heavy fields |
| `data/fields` | `V_electric`, `J_charge`, `H_ant_basis`, instantaneous `H_ant`, and derived `h_perp` field resources |
| `analysis/antenna-excitation/{solution_id}/*` | source and local k-spectrum products |
| `analysis/spin-wave-response/{run_id}/*` | time-domain magnetization response products such as the dynamic structure factor |

Typed model projections:

```text
GET    /v2/sessions/current/model/antennas
POST   /v2/sessions/current/model/antennas
PATCH  /v2/sessions/current/model/antennas/{antenna_id}
DELETE /v2/sessions/current/model/antennas/{antenna_id}
GET    /v2/sessions/current/model/field-drives
POST   /v2/sessions/current/model/field-drives
PATCH  /v2/sessions/current/model/field-drives/{drive_id}
DELETE /v2/sessions/current/model/field-drives/{drive_id}
GET    /v2/sessions/current/model/mask-field-drives
POST   /v2/sessions/current/model/mask-field-drives
PUT    /v2/sessions/current/model/mask-field-drives/{drive_id}
DELETE /v2/sessions/current/model/mask-field-drives/{drive_id}
GET    /v2/sessions/current/model/ready-antennas
POST   /v2/sessions/current/model/ready-antennas/terms
```

A mask antenna (`mask_field_drive.v1`, ADR 0081) is one resource: target,
support shape, position, frame and the list of terms with their equations. A
replacement sends the whole antenna; the server compiles every equation and
answers 400 with the code and path of each error
(`docs/specs/mask-function-v1.md`). `ready-antennas` lists the functions of
`fullmag.antennas`; `ready-antennas/terms` calls one with numeric arguments and
returns its terms with their origin, which the client then stores in an antenna.
The scene resource carries the antennas in `field_drives.mask_drives`.

Every model mutation uses `base_revision` and returns the new
`scene_revision`. New control-room code does not rewrite the loose
`current_modules.modules` array through a raw merge patch.

An antenna field solve is submitted through the existing simulation command
route with `kind="solve"` and a stage target. The API does not add a separate
antenna command family.

Stage details:

```text
GET /v2/sessions/current/simulation/stages/{stage_id}/antenna-field-solve/plan
GET /v2/sessions/current/simulation/stages/{stage_id}/antenna-field-solve/progress
GET /v2/sessions/current/simulation/stages/{stage_id}/antenna-field-solve/diagnostics
```

Solution and analysis resources:

```text
GET /v2/sessions/current/data/antenna-field-solutions
GET /v2/sessions/current/data/antenna-field-solutions/{solution_id}
GET /v2/sessions/current/data/antenna-field-solutions/{solution_id}/projections
GET /v2/sessions/current/analysis/antenna-excitation/{solution_id}/source-spectrum
GET /v2/sessions/current/analysis/antenna-excitation/{solution_id}/local-k-spectrum
GET /v2/sessions/current/analysis/spin-wave-response/{run_id}/dynamic-structure-factor
```

Heavy conductor, field, and spectrum arrays stay out of JSON manifests and
status. V/J/H fields use the existing field vector, slice, and projection data
plane. Large source-spectrum and k-omega matrices use a versioned tiled raster
codec with thin JSON axis/unit metadata. The existing
`projection/profile` remains a depth profile through one raster pixel and is
not reused as an arbitrary spatial line cut; line cuts are revisioned analysis
products under `analysis/field-line-cuts`.

Obecna sesyjna trasa binarna dla opublikowanego rozwiązania to
`GET /v2/sessions/current/data/antenna/field-solutions/{solution_id}/payloads/{payload_kind}`.
Udostępnia `conductor_positions`, `sample_positions`, opcjonalne
`sample_topology` oraz `electric_potential_per_ampere`,
`current_density_per_ampere` i `magnetic_field_per_ampere`; trzy ostatnie
wymagają query `port_mode_id`. Odpowiedź używa `application/octet-stream`,
silnego ETag z tożsamością sesji, manifestu, portu i payloadu oraz zakresów
bajtowych. Serwer weryfikuje digest manifestu, wszystkie referencje binarne
oraz zgodność liczności próbek, układów, typów skalarów i jednostek V/J/H
z nośnikami, skończoność wszystkich wartości `float64_le` oraz zakres indeksów
opcjonalnej topologii tet4, także gdy manifest i payload zostały ponownie
zahashowane. Referencje V/J/H różnych portów nie mogą aliasować tego samego
pliku payloadu. Sprawdzenie
poprzedza `304` lub zwrócenie bajtów. To dostęp do niezmiennej bazy na amper,
nie katalog chwilowych pól LLG ani gotowa warstwa wizualizacji.

Zasób metadanych rozwiązania przenosi opcjonalne `sample_carrier`:
`domain`, `carrier_kind`, `location="node"` i `topology_digest` pełnej siatki
próbkowania z planu. Nowy producent zapisuje te dane obowiązkowo. Historyczny
manifest bez nich daje `null`. Serwer sprawdza niepuste identyfikatory domeny,
rodzaj nośnika, lokalizację i kanoniczny digest SHA-256 przed odpowiedzią lub
`304`. Digest siatki pochodzi z planu i nie jest wyliczany ponownie z samych
payloadów współrzędnych/tet4. Adopcja do viewportu wymaga dodatkowej zgodności
z bieżącą domeną, topologią i transformacją; sama obecność metadanych nie
uprawnia do przypisania bazy do aktualnego obiektu lub airboxu.
Pole `target_projection_signature` tego zasobu jest `null`: baza źródłowa
nie posiada jeszcze certyfikatu projekcji na docelową siatkę. Sama liczba
deklarowanych targetów, także równa jeden, nie zmienia tego stanu. Mapa
podpisów targetów wewnątrz `signatures` pozostaje metadanymi zależności
planowania i nie może być użyta jako dowód materializacji projekcji.

Wspólny `ArtifactFieldLocatorResource` przenosi również opcjonalny
`sample_carrier` zweryfikowanego wyniku zamkniętego obwodu. Dla `H_ant`
wiąże on `domain`, `carrier_kind`, `location` i `topology_digest` producenta
z własnymi próbkami wyniku. `Global` wymaga `fem_domain_mesh_asset` i scope
`full`; `Object` wymaga `fem_mesh_asset:<geometry key>` i scope właściwego
`object_id`. Klucz geometrii nie musi być identyfikatorem obiektu. V i J nie
otrzymują opisu siatki H. Starszy locator bez tego pola pozostaje czytelny,
ale nie stanowi dowodu domeny Universe.

Inspekcja historycznego Universe może wyświetlać własną niezmienną siatkę
zaakceptowanego wyniku, z jawną tożsamością runu, etapu i źródła. Wymaga
zgodnych ownerów, sesji, próbek i topologii FMVP/FMMT tego samego carriera;
nie przypisuje tych wartości do bieżącej, edytowalnej siatki. Zwykły
`carrier_scope_kind=full`, liczba punktów ani nazwa nie potwierdzają Universe.
`topology_digest` pełnego MeshIR producenta i `topology_fingerprint` bieżącej
siatki mają różne definicje i nie mogą być porównywane jak ten sam hash.
Adopcja do bieżącej geometrii nadal wymaga osobnego dowodu zgodności.

Every field advertises a `domain_ref`: V and J live on conductor topology,
field bases may live on an antenna inspection grid, and LLG projections live
on a concrete magnetic target topology. Matching point counts do not make
different domains compatible.

The websocket announces exact command lifecycle and changed resource
revisions. Geometry, port, mesh, and target changes may invalidate solution
resources. A waveform-only edit invalidates model/drive state but does not
advance the antenna field-solution or field-basis revision.

### Odrębny wynik inspekcji anteny z zewnętrznymi leadami

Kontrakt naukowy jest własnością noty 0950. Przyrost T14 przewiduje osobne
zasoby, bez rozszerzania legacy katalogu qualified field basis:

```text
GET /v2/sessions/current/data/antenna/stages/{stage_id}/external-lead-inspection
GET /v2/sessions/current/data/antenna/stages/{stage_id}/external-lead-inspection/payloads/{payload_kind}?content_digest=sha256:...
```

`stage_id` w URL jest dokładnym runtime stage ID z zasobu wykonania, np.
`stage-000`. Koperta odpowiedzi zachowuje `runtime_stage_id` oraz authored
`stage_id` odczytany z `antenna_external_lead_stage_output.v1.json`.
Nie ma skanowania innych etapów, aliasów indeksowych ani fallbacku do
ostatniego etapu. Tylko zarejestrowany artifact ref pod
`antenna/external_lead_stage_outputs/<runtime_stage_id>/` w jawnym artifact root
może wskazać rekord. Ten sam owner obsługuje etapy pośrednie i końcowe,
również z `--output-dir`; API nie rekonstruuje ani nie poszerza katalogu sesji.
Presentation `entrypoint_kind` nie jest kryterium aktywacji fizyki.
Tożsamość sesji, epoch, run, revision, root i refs pobierane są
razem; zmiana właściciela podczas odczytu daje `409`.

Jawne powiązanie autorskiej definicji z wykonaniem niesie
`StageExecutionRecordResource.antenna_solve_stage_id`. To opcjonalne ID
`ExternalLeadInspection.input.stage.id` albo `FieldSolve.stage_id`, nie ID
węzła pipeline, nazwa, indeks ani `active_stage_id`. `stage_id` tego zasobu
pozostaje runtime ID. Koperta `StageExecutionResource` zwraca wymagane
`session_id`, `session_epoch`, `request_scope_epoch` i `run_id` z tej samej
sprawdzonej migawki. Brak historycznego powiązania pozostaje nieznany.
Inspector wymaga zgodności ownera i jawnego powiązania z definicją anteny.
Zero oznacza brak wykonania; przy jednym powiązaniu wynik może być wskazany
jednoznacznie, a przy wielu użytkownik wybiera dokładny runtime ID przez
wspólny komponent Select. Nie ma automatycznego wyboru pierwszego/ostatniego
wyniku ani selekcji po etykiecie/indeksie. Wybór jest niewielkim, nieutrwalanym
stanem UI przypiętym do definicji, runu i trzech pól tożsamości sesji.
Rewizja w tym samym kontekście go zachowuje; zmiana kontekstu usuwa go przed
zatwierdzeniem renderu, także przy sekwencji A→B→A. Zniknięcie wybranego ID
w tym samym runie wymaga ponownego jawnego wyboru, bez fallbacku do innego
wyniku. Puste lub zduplikowane runtime ID blokują selekcję. Następnie
porównuje trzy pola sesji,
run oraz oba ID etapu z odpowiedzią inspection przed odczytem payloadów.

Wszystkie siedem odczytów rodziny anten — stage catalog, metadane i payloady
field solution/source spectrum oraz dwa zasoby inspection — sprawdza
kanoniczny `x-fullmag-session-scope` przed odczytem plików oraz przed
odpowiedzią warunkową lub binarną. Stary zakres daje `409` z komunikatem
`request_context_stale`, także przy `If-None-Match: *` i `Range`.
Brak nagłówka zachowuje ścieżkę bootstrap/legacy, ale wewnętrzny kontekst
żądania nadal wiąże odczyt z inkarnacją aktywnej sesji.
`request_scope_epoch` jest niezależny od naukowego `session_epoch`:
ponowny import identycznej sesji/run musi unieważnić stary zakres.
Naukowy epoch metadanych pochodzi z tego samego `current_live_session_epoch`
co zasób statusu i walidacja nagłówka, z uwzględnieniem efektywnego lifecycle
etapu; samo `session.status` nie wystarcza do odróżnienia tombstone.
Odczyt root/refs i końcowa kontrola tożsamości używają kolejności blokad
`current_live_session_transition -> current_live_state`; nie mogą widzieć
nowej migawki importu ze starym licznikiem inkarnacji. Blokady są zwalniane
przed kosztownym odczytem plików. ETag każdego zasobu i payloadu antenowego
uwzględnia inkarnację. Wszystkie cztery koperty metadanych antenowych
(field solution, source spectrum, stage catalog i inspection) jawnie zwracają
wymagane `request_scope_epoch`; owner recheck obejmuje go również po pracy I/O.

Metadane source spectrum zachowują `sampling.transform` i `sampling.window`
z opublikowanego manifestu. Inspector porównuje je z bieżącym requestem,
wraz z komponentem, normalizacją, portem, targetem i parametrami płaszczyzny
próbkowania. Zachowanie tych samych request/output ID po edycji nie oznacza,
że wcześniejszy wynik odpowiada nowej konfiguracji. Rozbieżność blokuje
montowanie payload view i eksport; dokładne przywrócenie konfiguracji może
ponownie udostępnić zgodny wynik bez uruchamiania obliczeń. Brak wymaganych
metadanych nie jest dowodem zgodności. Kontrola nie zastępuje naukowej
kwalifikacji solvera ani zgodności źródłowego rozwiązania.

Control Room odczytuje tę rodzinę wyłącznie przez typowaną fasadę
`ControlRoomApi.data.antenna` i wspólne resource hooks. Siedem hooków
używa `useSessionScopedResourceKey`: bez potwierdzonej tożsamości sesji
odczyt jest wyłączony, a scope z kontekstu loadera trafia do nagłówka HTTP,
nie do URL. Klucz cache obejmuje inkarnację; ponowne otwarcie identycznej
sesji nie może odziedziczyć poprzedniego wyniku. Helpery ETag field/spectrum
uwzględniają `request_scope_epoch`, zgodnie z serwerem. Porównanie katalogu
z bazą lub widmem sprawdza również tę inkarnację.

Inspection ma osobne metody `externalLeadInspection` i
`externalLeadInspectionPayload` oraz hooki metadanych/payloadu. Payload
wymaga dokładnego `runtime_stage_id`, digestu jedynego `inspection_ref`
zgodnego z manifestem oraz zgodności trzech pól tożsamości sesji.
`failed|cancelled`, brak manifestu lub stary właściciel wyłączają pobieranie;
metadane terminalnego wyniku nadal są dostępne. Klucz payloadu obejmuje
digest, rewizję/digest rekordu i wybrany Range. Fasada ogranicza body do
128 MiB przed dekodowaniem, również gdy caller zażąda większego limitu.
Nie przelicza wartości SI ani nie rekonstruuje hashowanego ETag inspekcji
na podstawie ETag bazy pola. Konflikty i błędy integralności nie stają się
„brakiem wyniku”; tylko zwykłe `404`, z wyjątkiem `missing_payload`, może
dać pusty zasób metadanych. Zmiana katalogu artefaktów lub wykonania etapu
unieważnia wspólny prefiks antenowych stage resources, także scoped keys
inspekcji i jej payloadów; nie unieważnia przy tym topologii viewportu.

Osobna sekcja `AntennaExternalLeadInspectionPanel` w Inspectorze solve
prezentuje status, kwalifikację, zakres pola, diagnostykę, port/output,
rewizję/digest rekordu, sampling carrier, requested/resolved execution
i pięć descriptorów z jednostkami. Nigdy nie zamienia `inspection_only`
na `ready` ani na quantity/bazę do LLG. Podgląd pobiera najwyżej pierwsze
osiem próbek przez dwa digest-pinned Range GET (pozycje w m, H w A/m),
po sprawdzeniu jednostek, układu, count/byte count, manifest-only i output
reference. Dekoder wymaga dokładnego `Content-Range`, długości, ETag
i skończonych wartości `float64_le`. Nie normalizuje przez prąd ani nie
przelicza H na B. Bundle, device IDs i potencjał są opisane metadanymi,
nie pobierane automatycznie. `failed|cancelled`, błędna tożsamość,
niejednoznaczność i stale/loading nie wyzwalają podglądu starego wyniku.
Sekcja pozostaje zamontowana podczas odświeżania; nie mutuje sceny.
Metadane tego samego ownera mogą pozostać widoczne z oznaczeniem oczekiwania,
ale liczbowe próbki są zastępowane stabilnymi placeholderami do chwili
uzyskania aktualnego payloadu. Stałe miejsca komunikatów nie zmieniają
bottom-scroll ani fokusu przy invalidation/ACK. Brak nowego lokalnego cache
danych serwerowych; właścicielem pozostaje wspólna warstwa resource.

JSON niesie wierny record, `record_content_digest` i cienki opcjonalny manifest:
`inspection_only` z jednym `inspection_ref` albo `failed|cancelled` bez
outputs. Qualification pozostaje `NOT VERIFIED`, scope
`external_electrode_truncation`. Nie występują legacy `asset_id`,
`solution_ref`, `ready`, quantity catalog ani pola na amper. Manifest ma
`validation_scope="manifest_only"`; poprawne metadane nie dowodzą
integralności binary payloadów ani aktualności wobec zmienionej sceny.
Kontrola JSON nie czyta dużych tablic. Manifest i stage record mają limit
1 MiB, są regularnymi plikami bez symlink descendants.

| `payload_kind` | Typ / układ | Jednostka | Właściciel danych |
|---|---|---|---|
| `bundle` | `ordered_binary_v1`, `accepted_external_lead_bundle.ordered.v1` | kontener `1`; wewnątrz V, A i A/m | autorytatywny retained V/RT0/geometry/ledger/H |
| `sample_positions` | `float64_le`, `sample_xyz_interleaved` | m | exact sample ordering bundle |
| `magnetic_field` | `float64_le`, `sample_xyz_interleaved` | A/m | exact H bundle, bez rescale |
| `device_vertex_ids` | `uint64_le`, `authored_device_vertex_order` | 1 | pełny device partition |
| `device_potential` | `float64_le`, `authored_device_vertex_order` | V | V dla tego samego ordered device ID |

Binary GET wymaga `content_digest` zgodnego z `inspection_ref.content_digest`,
nie digestu rekordu etapu. Weryfikuje cały
canonical pakiet przez runner, a następnie hash/size wybranego payloadu,
przed obsługą conditional GET/Range. ETag wiąże session/epoch/request scope/run/revision,
runtime/authored stage, output, manifest digest, payload kind i SHA.
Każdy plik jest ograniczony do 128 MiB. Pełna weryfikacja wszystkich pięciu
plików na żądanie jest świadomym kosztem obecnego verifiera; cache lub
częściowy verifier wymagają osobnego kontraktu. Odczyt nie wykonuje solve,
projekcji ani FFT i nie nadaje kwalifikacji LLG. Nie zastępuje go ogólny
endpoint artefaktów.

Warunki zamknięcia T14 obejmują build bieżących źródeł, regenerację OpenAPI i
typowanego klienta, facade/resource hooks, runtime HTTP oraz UI. Sama obecność
tras i niewykonanych regresji Rust pozostaje `source_only`, nie dowodzi
działającej powierzchni użytkownika.

### Odczyt zaakceptowanej inspekcji anteny po restarcie

Istniejąca rodzina `persistence/projects/{project_id}/runs/{run_id}/antenna-inspections`
obsługuje inspekcję z zewnętrznymi leadami oraz jawną operację Study
`ClosedLoopInspection`. Katalog zwraca tożsamości publikacji, bez dekodowania
pakietów liczbowych. ID w ścieżce wybranego wyniku jest ID kroku Study;
`owner.native_stage_id` pozostaje osobnym ID etapu anteny.

Metadane `/{step_id}` i bajty `/{step_id}/payloads/{payload_kind}` wymagają
przypiętych parametrów `attempt_id`, `ownership_epoch`, `package_object_ref`.
Próba musi być bieżąca i zakończona sukcesem, a manifest oraz CAS zgodne
z zaakceptowanym krokiem i dokładnym kodekiem jego rodziny. Zmienione
katalogi lub nieaktualne piny dają konflikt przed odpowiedzią warunkową.
Przejściowe zajęcie natywnej blokady zapisu daje `409` z kodem
`antenna_store_busy`; można ponowić wyłącznie odczyt, z ograniczoną liczbą prób. Uszkodzony
deskryptor i pozostałe błędy integralności nadal są błędami, bez fallbacku.
Odczyt pełnej pętli dodatkowo korzysta z istniejącego `load_saved_inspection`:
sprawdza przygotowanie, fingerprint wejścia, trwałe `Completed`, journal,
zaakceptowany problem i cały pakiet pod blokadą odczytu. Metadane i payloady
współdzielą ograniczone dopuszczenie z istniejącym czytnikiem pól inspekcji.

Dotychczasowy JSON `accepted_antenna_inspection.v1` pozostaje bez zmian.
Pełna pętla ma wariant `accepted_antenna_inspection.closed_loop.v1`, wspólne
`owner`, `port_mode_id`, `output_id` oraz bounded `closed_loop_display`
z deskryptorami istniejącego pakietu. Nie powstają fikcyjne identyfikatory
sesji live. Liczbowe `v_raw`, `j_local_raw`, `h_raw` są odczytywane binarnie
wraz z geometrią przez nazwy payloadów właściwe dla tej rodziny. ETag wiąże
publikację i zawartość; GET obsługuje warunkowe `304` i pojedynczy Range.
Nieaktualny owner nie może otrzymać `304` ani fragmentu starego wyniku.

`validation_scope=full_cold_bundle` potwierdza integralność odczytu.
`qualification=NOT VERIFIED`, `per_ampere_basis=false` i `llg_drive=false`
pozostają jawne: odczyt archiwum nie kwalifikuje bazy pola, nie uruchamia
Solve ani nie zastępuje istniejącej sceny użytkownika.

### Planar topological-charge analysis resource

The canonical physical and numerical contract is
`docs/physics/0940-topological-charge-observable.md`. The browser resource is:

```text
GET /v2/sessions/current/analysis/extensions/objects/{object_id}/topological-charge
```

This is an object-scoped analysis resource over materialized magnetization and
mesh/domain resources. It is not an object metric, visualization state, shader
output, or authoring mutation.

The production query is typed and closed:

| Parameter | Values | Rule |
|---|---|---|
| `plane` | `auto`, `xy`, `xz`, `yz` | `auto` resolves the thinnest magnetic-object extent; ties use `xy`, then `xz`, then `yz`; the response returns requested and resolved plane plus the canonical ordered support frame |
| `support` | `midplane`, `layer_profile` | `midplane` is the default; profile evaluation is explicit |
| `profile_samples` | `auto` or integer `3..257` | optional; legal only for `layer_profile`; omission resolves to `auto` for a profile; ignored parameters are a `400`, not a silent fallback |
| `snapshot_id` | canonical snapshot id | selects the same magnetization snapshot as the field data-plane resolver |
| `stage_id` | canonical stage id | optional scope validation for `snapshot_id` |
| `method` | `berg_luescher_oriented_triangles_v2` | the only production method in this resource version |

`quantity_id` is not user-selectable in the production contract: this
observable consumes canonical `m`. A future dimensional-`M` method needs a
separate versioned normalization contract.

`stage_id` without `snapshot_id` is a `400`. With no snapshot id, the source is
the captured current materialized `m` revision. The endpoint never substitutes
a preview field or an arbitrary latest persisted snapshot.

The response is versioned as `topological_charge.v2` and separates:

- computation `status` from scientific `trust`;
- requested support from resolved support and ordered frame;
- scalar charge from the full physical-coordinate layer profile;
- integral validity from nearest-integer qualification;
- source provenance from cache identity.

Scientific `status` is one of `ready`, `no_current_magnetization`,
`empty_support`, `invalid_magnetization`, `degenerate_support`,
`under_resolved`, `unsupported_geometry`, or `unsupported_discretization`.
`idle`, `loading`, `stale`, and `error` belong to the frontend resource
lifecycle, not to this successful HTTP payload. Invalid queries return `400`,
missing object/snapshot/stage identities return `404`, provenance races return
`409`, and unexpected failures return `500`.

Status and trust precedence follow physics note 0940 exactly. In particular,
`under_resolved` retains a diagnostic charge with
`trust=diagnostic_resolution`; missing, invalid, empty, degenerate, and
unsupported results have no charge and use `trust=unavailable`.

The response must include object id, requested/resolved plane and support,
ordered axes and normal, field revision and storage domain, field-node mapping
identity, mesh revision and generation, domain generation, scene revision,
snapshot/stage identity, discretization and FEM order, method version, resource
revision digest, actual computation timestamp, support topology diagnostics,
boundary diagnostics, resolution diagnostics, warnings, and every requested
profile sample with `coordinate_m` and `integration_weight_m`.

`nearest_integer` and `integer_error` are present only when `trust=qualified`.
The resource does not expose `polarity`; polarity and vorticity require their
own texture classifiers.

Only planar FDM supports and tetrahedral FEM P1 supports are legal. Curved
surfaces, high-order FEM, full 3D topological flux, and Hopf index return typed
unsupported status. The backend must not use global FDM data for an object
request, match compact FEM fields by array length, use arbitrary coplanar tetra
faces as an implicit layer, or use renderer/preview topology as a production
support.

The cache lookup precedes support construction and computation. Cache identity
includes object, field, mesh, domain, scene, exact current-or-snapshot source
identity, requested and resolved support, and method version. The live-session
read lock is released before cache lookup and numerical work.

HTTP v2 remains authoritative. Both exact `m` sample changes and broad field
sample invalidations invalidate this analysis family. Mesh, domain, object
scope, and snapshot changes do the same. WebSocket events carry only invalidation
identity and revision; they never carry `Q`, profiles, or support triangles.

## 4. Scoped data access

Mesh and field resources must support scoped fetching so the frontend does not need to download the
full shared-domain mesh or full field arrays for isolation workflows.

Required mesh topology access patterns:

- full shared-domain topology,
- per-object topology,
- per-part topology,
- airbox as a mesh part.

Current mesh build and object-mesh resource routes:

| Route | Method | Meaning |
|---|---|---|
| `/v2/sessions/current/meshing/builds` | `GET` | Read mesh build history. |
| `/v2/sessions/current/meshing/builds/current` | `GET` | Read the active/current mesh build projection. |
| `/v2/sessions/current/meshing/builds/latest-successful` | `GET` | Read the latest successful mesh build projection. |
| `/v2/sessions/current/meshing/cad-entities.bin?revision=…` | `GET` | Read [FMCE v1 CAD entities](mesh-roundtrip-semantics-v1.md#cad-entity-selection) from the current geometric model for preview and selection before building a mesh. A superseded revision is unusable. |
| `/v2/sessions/current/meshing/meshes/shared-domain/realized-size-fields` | `GET` | Reguły i pomiary bieżącej generacji. Pola opcjonalne `pair_components` oraz `pair_component_basis` określają liczbę składowych i sposób jej wyznaczenia przez wspólne trójkąty (`shared_triangles`) albo centroidy elementów Tet4 w szczelinie (`gap_tet4_centroids`). Brak pomiaru nie oznacza zera. |
| `/v2/sessions/current/meshing/meshes/shared-domain/quality-gates` | `GET` | Read revision-bound generic mesh gates plus typed mixed-certificate quality evidence. |
| `/v2/sessions/current/meshing/meshes/shared-domain/quality/per-element` | `GET` | Read binary `FMMQ` per-element quality arrays for heatmap overlays. |
| `/v2/sessions/current/meshing/meshes/shared-domain/cross-section` | `GET` | Read binary `FMCS` shared-domain cross-section geometry for statistics and advanced inspection. |
| `/v2/sessions/current/meshing/meshes/shared-domain/cross-section/quality` | `GET` | Read binary `FMQS` quality values for a shared-domain cross-section. |
| `/v2/sessions/current/meshing/meshes/shared-domain/cross-section/image` | `GET` | Read a server-rendered PNG preview/export for a shared-domain cross-section. |
| `/v2/sessions/current/meshing/meshes/universe/quality` | `GET` | Read universe/airbox mesh quality diagnostics; when the airbox scope exists, `quality.global` is the airbox quality scope. |
| `/v2/sessions/current/meshing/meshes/objects/{object_id}/topology` | `GET` | Read object-scoped binary topology when available. |
| `/v2/sessions/current/meshing/meshes/objects/{object_id}/report` | `GET` | Read object mesh report diagnostics. |
| `/v2/sessions/current/meshing/meshes/objects/{object_id}/quality` | `GET` | Read object mesh quality diagnostics; when the object marker is known, `quality.global` is the object's mesh-quality scope. |
| `/v2/sessions/current/meshing/meshes/objects/{object_id}/size-field` | `GET` | Read object realized size-field projection. |

The three cross-section resources are currently tet4-only. When the active FEM
mesh contains prism, pyramid, or another non-tetrahedral cell, they return HTTP
`409` with the typed `ApiErrorResponse.code` value
`mixed_topology_not_supported`. Clients must present that state explicitly and
must not reinterpret the first four nodes as a tetrahedron or repeatedly retry
the unsupported request at the same mesh revision.

Zasób `realized-size-fields` opisuje opublikowaną generację. Odpowiedź
podaje `revision`, opcjonalne `mesh_generation_id` oraz `input_sha256`,
jeżeli zapisane wejście należy do tej generacji. W obiekcie
`realized_size_fields` wartość `source="unavailable"` i `reason` wskazują
brak wiarygodnego raportu. Przy jawnie pustym wyniku serializator pomija
`fields`, zachowując `source="shared_domain_build_report"` albo
`source="workspace"`. Liczba reguł w edytowanej polityce nie określa
liczby zastosowanych pól. Jedna reguła może objąć wiele skrzyżowań.
Każdy wynik należy powiązać z właścicielem, regułą i trafieniem. Pole
`coverage` opisuje kompletność, a `measurement` pomiar w ustalonym oknie.
Brak pomiaru wymaga oddzielnego stanu także dla zastosowanego pola.
Po zmianie generacji klient unieważnia powiązania grup słabych elementów.

Zasób `universe/quality` opisuje marker `0`, a nie całą domenę. Pole
`quality.airbox_quality_gates` zawiera `status` (`pass`, `fail`, `unknown`),
`reason`, zakres `airbox`, źródło, liczbę elementów i listę `checks`
(`id`, `status`, `value`, `threshold`, `comparison`, `unit`). Bramka wymaga
zgodności liczby elementów z opublikowaną siatką oraz pochodzenia Gmsh;
brak miary lub niezgodne pokrycie nie oznaczają akceptacji. Gamma nie
kwalifikuje piramid ani heksaedrów. Ten wynik nie zastępuje pełnej kwalifikacji
naukowej ani dowodów certyfikatu mixed-P1.

`universe/report` publikuje `report.shared_interface_node_count`: liczbę
unikalnych węzłów należących jednocześnie do komórek markera `0` oraz
co najmniej jednego markera materiałowego. Źródłem jest kanoniczna
konektywność, nie przybliżone zakresy segmentów. Niepełne członkostwo lub
nieprawidłowe indeksy dają `null`. Parametry efektywne są odczytywane także
z raportu opublikowanej siatki; `null` na wyższym poziomie nie przesłania
istniejącego raportu. Parametry efektywne opisują ustawienia generatora,
a nie osiągnięty rozmiar każdego elementu.

Inspector może wyświetlać zgodny artefakt FEM przy nierozstrzygniętym
wykonaniu solvera. Samo istnienie artefaktu nie rozstrzyga aktywnego backendu
i nie odblokowuje poleceń wykonawczych. Zasoby zachowują kontrolę aktualności
rewizji, a stan nieopublikowany, ładowanie i błąd są prezentowane oddzielnie.

Certyfikat rozłącznych ciał mixed-P1 v2 jest addytywnym, opcjonalnym polem
`mixed_layer_topology_certificate_v2` w raporcie i manifeście shared-domain.
Podsumowanie zawiera wersję, status, fingerprint, wersję Gmsh oraz
`magnetic_regions`: `object_id`, body/material marker, liczniki rodzin komórek
i opcjonalny `exact_sweep` z żądaną/zrealizowaną osią, liczbą warstw i liczbą
płaszczyzn węzłów. Dowód warstw dotyczy wyłącznie wskazanego regionu; API nie
promuje go do globalnego `requested_layered_policy` ani nie przypisuje go
niesweptemu pierścieniowi. Tablice współczynników materiałowych, współrzędne
płaszczyzn oraz topologia nie należą do tego podsumowania. Wersja v1 zachowuje
dotychczasową semantykę. Dwie wersje certyfikatu w jednym raporcie są konfliktem.
Jakość v2 korzysta z tego samego zasobu quality-gates i wymaga pełnego wspólnego
dowodu jakości oraz walidacji certyfikatu względem bieżącej siatki; brakujące
dowody nie są odtwarzane ze statystyk ogólnych. Zmiana pozostaje NOT VERIFIED
na poziomie runtime do wykonania aktualnego buildu i HTTP.

The shared-domain quality-gates resource retains its generic `gates`
projection for compatibility and separately owns a typed `mixed_certificate`
sidecar. That sidecar is derived only from the accepted mixed-layer topology
certificate and binds its evidence to the current mesh `revision` and live
`topology_fingerprint`. Each family row names the certificate metric, family,
fifth percentile, acceptance threshold, pass/fail result, minimum order-2
Jacobian in cubic metres, and positive-Jacobian result. The API must not derive
or synthesize missing per-family values from generic mesh statistics.

Mixed-certificate evidence is `valid` only when the certificate is accepted,
its fingerprint matches the live topology, every published family has complete
finite evidence, and all current mixed-cell families are represented. Missing,
rejected, malformed, or fingerprint-mismatched evidence returns an explicit
`unavailable`, `rejected`, or `stale` sidecar with no family rows. Consumers
must fail closed and must not reuse evidence from an earlier mesh revision.

`meshing/builds/current.mixed_layer_topology_rejection` is the typed failure
surface for the latest mixed-P1 attempt. It always preserves the rejection
category and reason when published and may additionally carry backend-supplied
missing capability IDs, requested/resolved execution tuples, explicit
no-fallback evidence, and the explicit `free_tetrahedral` alternative. Those
optional fields are pass-through evidence: the API and frontend must not infer
them from prose or promote an unsupported execution lane. A rejected build is
not a solver-accepted topology certificate.

Wymagane zakresy próbek pola:

| Domena backendu | `scope_kind` | `scope_id` | Rozwiązany nośnik |
|---|---|---|---|
| FEM | `full` | Pominięty | Pełna domena węzłowa |
| FEM | `object` | Wymagany identyfikator obiektu | Podzbiór węzłów kwalifikowany właścicielem; zgodność samej geometrii nie wystarcza |
| FEM | `part` | Wymagany identyfikator części siatki | Podzbiór węzłów części siatki |
| FEM | `airbox` | Opcjonalny identyfikator części powietrznej | Brak identyfikatora: agregat wszystkich części `role=air`; identyfikator: dokładnie wskazana część |
| FEM | `selection` | Pominięty | Bieżące zaznaczenie workspace rozwiązane przez backend |
| Jednosiatkowy FDM | `full` | Pominięty | Pełna siatka komórek |
| Jednosiatkowy FDM | `object` | Wymagany identyfikator obiektu | Komórki należące do bieżących wpisów legendy FMRM obiektu |
| Jednosiatkowy FDM | `region` | Wymagany identyfikator regionu | Komórki zgodne z wpisem bieżącej legendy regionów FMRM |
| Jednosiatkowy FDM | `airbox` | Opcjonalny | Komórki oznaczone jako powietrze przez bieżące członkostwo FMRM |
| Wielowarstwowy FDM | `full` | Pominięty | Połączony payload warstw natywnych w kolejności artefaktu |
| Wielowarstwowy FDM | `object` | Wymagany identyfikator magnesu/obiektu | Natywny payload warstwy obiektu bez projekcji na siatkę wspólną |
| Wielowarstwowy FDM | `layer` | Wymagany identyfikator warstwy natywnej | Payload nazwanej warstwy natywnej bez projekcji na siatkę wspólną |

Pozostałe kombinacje kończą się błędem bez niejawnego fallbacku. Jednosiatkowy
FDM nie przyjmuje `part`, `layer` ani `selection`, a wielowarstwowy FDM nie
przyjmuje `region`, `part`, `airbox` ani `selection`. Bieżący artefakt
wielowarstwowy nazywa każdą warstwę natywną przez `magnet_name` jej właściciela,
więc `object` i `layer` mogą wybrać ten sam natywny payload. Rozwiązany
`scope_kind` zachowuje jednak dokładnie żądaną tożsamość i nie może być
przepisywany z `object` na `layer`.

Scope resolution is a backend contract. The frontend may request a selected scope, but it must not
download full-domain data just to filter large FEM payloads client-side.

Payloady wektorowego pola w FMVP v3 używają 48-bajtowego nagłówka zewnętrznego,
po którym występuje wyrównany blok metadanych `FMMI`. Metadane w wersji 2 mają
następujący układ little-endian:

| Offset metadanych | Typ | Znaczenie |
|---:|---|---|
| 0 | 4 bajty | Magic `FMMI` |
| 4 | `u16` | Wersja metadanych, dokładnie `2` |
| 6 | `u16` | Pole zastrzeżone, zero |
| 8 | `u16` | Długość `domain_generation_id` w bajtach UTF-8 |
| 10 | 6 bajtów | Pole zastrzeżone, zera |
| 16 | `u64` | Rewizja topologii siatki albo nośnika |
| 24 | 32 bajty | Hash topologii siatki albo nośnika FDM |
| 56 | `u32` | Kod indeksowania pola |
| 60 | `u32` | Liczba zakodowanych indeksów węzłów/komórek |
| 64 | `u16` | Długość `scope_kind` w bajtach UTF-8 |
| 66 | `u16` | Długość `scope_id` w bajtach UTF-8 |
| 68 | zmienny | `scope_kind`, `scope_id`, dokładny `domain_generation_id`, następnie indeksy `u32` little-endian; dopełnienie zerami do wielokrotności 8 bajtów |

`domain_generation_id` jest nieprzezroczystym tekstem, a nie rewizją liczbową.
Jego bajty UTF-8 w FMVP metadata v2 muszą dokładnie odpowiadać zasobowi JSON i
nagłówkowi `x-fullmag-domain-generation-id`. Klient zachowuje ten tekst bez
parsowania, normalizacji i konwersji liczbowej. Liczbowa rewizja topologii nadal
ma typ `u64`; klient JavaScript musi dekodować ją bez utraty precyzji, na
przykład do tekstu dziesiętnego albo `bigint`, ponieważ może przekroczyć
`Number.MAX_SAFE_INTEGER`.

FMVP v3 przenosi również rodzaj/identyfikator zakresu, tryb indeksowania oraz
`node_indices` dla jawnych lub próbkowanych payloadów niepełnej domeny. Dla
nośników FDM są to numery porządkowe komórek; dla natywnego payloadu
wielowarstwowego są lokalne względem siatki wybranej warstwy.
`sampled_node_indices` payloads with a complete `node_indices` mapping and
matching mesh topology are valid for vector glyph placement and the
`surface_faces`/`thickness_average_z` surface projection modes. Raw nodal
surface coloring still requires complete field coverage. FMVP v2 remains a
legacy full-domain compatibility format and must not be treated as proof for
scoped FEM surface mapping.

FMVP v4 zachowuje ten sam 48-bajtowy nagłówek i rozszerza blok `FMMI` do
wersji metadanych 3. Stała część ma 80 bajtów. Offsety 8, 10, 12 i 14 zawierają
odpowiednio długości `domain_generation_id`, `source_kind`, `source_id` i
`field_generation_id`; offset 68 zawiera `source_revision` jako `u64`, a bajty
76..80 są zerami. Po części stałej występują kolejno `scope_kind`, `scope_id`,
`domain_generation_id`, `source_kind`, `source_id`, `field_generation_id` oraz
indeksy. Wszystkie teksty są UTF-8, a blok pozostaje wyrównany do 8 bajtów.

`source_kind` przyjmuje `live` albo `observation_frame`. Dla historycznej ramki
`source_id` jest immutable `frame_id`, a `source_revision` jest dokładną
accepted revision. Klient musi porównać te wartości oraz
`field_generation_id` z nagłówkami odpowiedzi. Rozbieżność dyskwalifikuje
payload. FMVP v4 rozszerza kanoniczny data plane; nie tworzy drugiego formatu
snapshotów ani prawa do użycia danych z innego source.

The same rule applies to realtime fetch hints. If the active viewport consumes
`component=magnitude&scope_kind=airbox&scope_id=airbox`, the invalidation
system must prefer that aggregate query. It must not fall back to
`component=full&scope_kind=full` unless that exact resource changed and the
frontend explicitly depends on it.

Primitive geometry displayed before a mesh build is not scoped mesh topology. Object topology routes may return no content or not found until a mesh exists for the requested object. The frontend must distinguish primitive authoring display, stale previous topology, and current solver topology.

### Mody Blocha z zapisanej równowagi FDM

Analyze uruchamia [analizę Blocha](../physics/0856-fdm-masked-bloch.md)
w osobnym procesie CPU FP64. Zadanie działa bez aktywnej sesji, bieżącego
runu i trajektorii czasowej. Nie zmienia wykonania źródłowej relaksacji.
Zasoby HTTP mają wspólną podstawę `/v2/analysis/postprocessing/fdm-bloch/jobs`.

| Metoda i ścieżka względem podstawy | Odpowiedź |
|---|---|
| `POST` na adres podstawowy | `202` i `FdmBlochJob` z nowym `job_id` |
| `GET /{job_id}` | `200` i bieżący stan zadania. Tylko stan `succeeded` zawiera `result` |
| `POST /{job_id}/cancel` | `200` i stan po żądaniu anulowania. Zakończone zadanie zachowuje swój wynik |
| `GET /{job_id}/modes/{sample_index}/{mode_index}` | `200` i jeden wektor FMVP v2 lub `304` dla pasującego `If-None-Match` |

Żądanie `FdmBlochRequest` zawiera cztery pola.

- `path` wskazuje bezwzględną ścieżkę serwera do katalogu równowagi
  `.zarr`. Obowiązują zasady `DataRootPolicy` i ten sam dostęp do zapisanych
  uruchomień co w Analyze. Katalog może mieć do 65 536 wpisów łącznie
  z podkatalogami. Dowiązania i pliki specjalne wewnątrz są niedozwolone.
  Lokalny serwer z odblokowanym katalogiem danych przyjmuje również
  `results.zarr` z pojedynczą zbieżną relaksacją, jeśli nadal ma dostęp do
  odpowiedniej próby w swoim magazynie i potwierdzi zgodność końcowego pola.
  Serwer zdalny lub z blokadą wymaga samowystarczalnego katalogu `artifacts/`.
- `route` wybiera `G`, `GX`, `GY`, `GXMG` lub `GXMYG`. Litera `G` oznacza Γ.
- `intervals` określa liczbę przedziałów na odcinek od 1 do 16. UI proponuje 2.
- `count` określa liczbę modów na próbkę od 1 do 32. UI proponuje 4.

Ścieżka ma jedną próbkę początkową i po `intervals` kolejnych próbek na
odcinek. Każda wizyta w Γ ma osobny indeks. Limit wynosi 256 wektorów
na zadanie i 65 536 komórek na siatkę. Jeden proces API dopuszcza jedno
równoległe zadanie. Zwraca `429 fdm_bloch_busy` do chwili wyjścia procesu
roboczego, również po anulowaniu. Maksymalny czas obliczeń wynosi 24 godziny.

Klient odświeża `GET /{job_id}` tylko w stanie `running`. Stan i komunikat
postępu należą do zadania. Nie są kopiowane do statusu symulacji ani do
WebSocket. API przechowuje w pamięci 64 ostatnie zadania zakończone stanem
`cancelled` lub `failed`. Nieznany identyfikator zwraca `404`.
`job_id` składa się z 32 małych cyfr szesnastkowych. API publikuje ukończone
zadanie przez zmianę nazwy katalogu w tym samym systemie plików. Katalog
`fdm-bloch/{job_id}/` znajduje się pod `workspace_state_dir` w trybie lokalnym
i pod `primary_data_root` w trybie zdalnym lub z blokadą katalogu danych.
Zawiera `request.json`, `provenance.json`, `manifest.json` i binaria modów.
Po restarcie API ten sam identyfikator otwiera opublikowany wynik.

`FdmBlochResult` zawiera wymiary siatki, rozmiary komórek w metrach, kierunek
średniej magnetyzacji, identyfikator źródła, maksymalne residuum oraz
próbki z wektorami falowymi w rad/m, częstotliwościami w Hz, identyfikatorami
gałęzi i miarą nakładania. Indeksy próbek i modów zaczynają się od zera.
O ciągłości gałęzi decyduje `branch_id`. Odczyt pola wymaga trójki
`(job_id, sample_index, mode_index)`. Klient porównuje `quantity_id`
w nagłówku FMVP z `bloch-{sample_index}-{mode_index}` w manifeście.
Pole ma układ `[nz,ny,nx,6]` w kolejności C. Każda komórka przechowuje
`[ReX,ImX,ReY,ImY,ReZ,ImZ]` jako liczby f64 little-endian. Komórki
poza maską mają wartości zerowe. Silny ETag jest skrótem SHA-256 całej
odpowiedzi FMVP. Zmienione lub uszkodzone rozmiary pliku powodują `409`.

W **Analyze Studio → Empty session → Dispersion → FDM Bloch modes** wybierz
`Calculate`, podaj ścieżkę w `Equilibrium Zarr path` i wybierz drogę w
`Wavevector path`. Dla Γ–X–M–Y–Γ wpisanie `3` w `Intervals per segment`
oraz `10` w `Modes per point` daje 13 punktów i 130 pól. Uruchom
`Compute bands`. Zachowaj `Job ID`. W innej karcie lub po zakończeniu
obliczeń wybierz `Open job`, wklej identyfikator i użyj `Load job`.
Kliknięcie punktu pasma lub wybór z listy `Spatial mode` otwiera mapę.

Przekrój 2D i profil liniowy pomijają próbki, dla których wszystkie sześć
wartości wektora wynosi dokładnie zero. Pozwala to zachować przerwę w otworze
i pominąć nieokreśloną fazę w węźle całego wektora. Ta reguła dotyczy
wyświetlania. Operator korzysta z maski materiału zapisanej w relaksacji.

## 5. Frontend client policy

OpenAPI v2 and generated TypeScript types are the transport contract.

The frontend should use:

- generated OpenAPI types/client for low-level transport,
- `ControlRoomApi` as the session-scoped API facade,
- resource hooks for caching and invalidation,
- realtime invalidations as hints that preserve resource ownership boundaries,
  not as permission to refetch unrelated heavy resources,
- domain adapters for FDM/FEM interpretation,
- binary codecs for FMVP/FMMT payloads.

React components must not call `fetch()` directly and must not hand-roll `/v1` or `/v2` endpoint
strings outside the central API client/facade layer.

Server-rendered image resources, including shared-domain cross-section PNGs, are still v2 resources. Components consume them through `ControlRoomApi` and resource hooks that own ETag handling, object URL creation, and object URL revocation.

Visualization client acknowledgement writes also go through the central facade. The realtime websocket
may invalidate `visualization/client-acks`, but it remains an invalidation stream; the ACK payload
itself is an HTTP resource and is diagnostic feedback, not the source of renderer truth.

For Geometry object authoring, the frontend facade must provide typed handwritten adapters around the current loose `Value` payloads. Generated OpenAPI transport owns path/request/response plumbing only; object forms should use narrow domain models and validators before sending model transactions.

## 6. Compatibility

Post-cutover rules:

- public `/v1/live/current/...` must stay removed,
- OpenAPI v2 is the only browser transport contract,
- frontend direct API allowlists are limited to the central transport/facade boundary,
- contract gates fail on new direct `/v1/live/current` usage in frontend code.

## 7. Persistent observation source contract

HTTP v2 pozostaje źródłem prawdy dla bieżących i historycznych obserwacji;
websocket przenosi tylko lifecycle, completion i invalidation. WebSocket nie
niesie pól, topologii, ramek ani pełnego stanu sesji.

Jeden koordynator `ComputeQuantities` tworzy atomowy wynik dla pól i skalarów,
lecz nie zmienia ich kanonicznych ownerów transportowych. Cienki manifest,
statusy quantity i skalary są dostępne przez:

```text
GET /v2/sessions/current/data/observation-results/{observation_id}
GET /v2/sessions/current/data/observation-results/{observation_id}/scalars
```

Skalary należą do zasobu observation-results; manifest nie inline'uje ciężkich
tablic. Pola korzystają z kanonicznego field data plane i istniejących,
source-qualified zasobów `data/fields/{quantity_id}/availability`,
`data/fields/{quantity_id}/meta` oraz
`data/fields/{quantity_id}/samples/vector` (i istniejących wariantów slice lub
projection). `Current` i `Frame` współdzielą codec, scope, ETag oraz typed error
vocabulary. Nie powstaje drugi snapshot field API, drugi katalog pól ani drugi
binary codec.

Każde żądanie `ComputeQuantities` wskazuje `ObservationSource` i listę
`quantity_ids`. `Current` używa pełnego `AcceptedStateRef`, czyli trwałego
content-bound `AcceptedStateId` oraz lokalnej `AcceptedStateGeneration`;
`Frame` używa immutable frame ID i trwałego accepted-state ID. Clock jest
częścią digestu. Stale generation odrzuca komendę przed compute.

Historyczne compute jest obsługiwane przez odrębny `ObservationRuntime` bez
step/run/publisher API i nigdy nie swapuje `LiveRuntime`. Availability jest
niezależne od cache/materialization. Brak primary carriera zwraca typed
`unsupported_missing_primary_state`. `ComputeFields` i `ComputeEnergies`
mogą być przejściowymi command aliases, ale wywołują ten sam koordynator
`ComputeQuantities`; nie ustanawiają alternatywnego ownera pól lub skalarów.

Trwała publikacja prostego FDM CPU używa `study_output_manifest.v3` z opcjonalnym
`observation_source.v1`. Descriptor wiąże ten sam pełny `AcceptedStateRef` z
dwoma systemowymi obiektami CAS: strict snapshotem primary carriers i terminalną
magnetyzacją w zarejestrowanym codec. Zawiera także grid, adapter i allow-listę
quantity. Obiekty nie są deklarowanymi portami study, ale są publikowane w tym
samym fenced batchu i po manifeście dopuszczają wyłącznie exact replay.
Manifesty v1/v2 nie są reinterpretowane jako źródła obserwacji.

Autosave frame jest observation source, nie resume checkpointem. `.fms`
powstaje wyłącznie po jawnym Save/Save As/Export; import waliduje kandydacki
runtime i wykonuje jeden atomowy swap albo nie zmienia aktywnej sesji. Task 0
nie zmienia OpenAPI ani generowanych typów/transportu: opisuje obowiązek
późniejszej implementacji, więc żadna runtime capability nie jest promowana.

## Fragmenty trwałych pól MaterializedDataset

`GET /v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/materialized-dataset/slice`
czyta wyłącznie istniejący, przypięty wynik. Nie zależy od `sessions/current`
i nie uruchamia materializacji, solvera ani mutacji projektu.

Query wymaga `schema_version=1.0.0`, `dataset_id`, `dataset_revision`,
`sample_id`, `item_id`, `field_id`, `expected_manifest_object_ref`,
`element_offset`, `element_count` i `max_response_bytes`. Rewizje i liczniki
są kanonicznymi stringami u64; offset może być zerem, count i budżet muszą być
dodatnie. Limit count to 8 Mi elementów, limit payloadu to 64 MiB. Oczekiwany
manifest jest bare lowercase SHA-256. Scope projektu/runu jest sprawdzany
przez durable RunIntent/RunSpec, następnie dokładny SolutionSet i manifest.
Nie ma wyszukiwania „latest”, aliasu current, automatycznego retry compute
ani translacji indeksów. Nieobsługiwany lub uszkodzony rekord daje błąd.

Body `application/octet-stream` używa FMDS v1: magic `FMDS`, u16 LE version=1,
u16 LE flags=0, u32 LE metadata length; dalej JSON
`MaterializedDatasetSliceEnvelopeResource` do 1 MiB i raw part bytes.
Descriptor przenosi jednostki i całą semantykę pola; `slice.parts` określa
kolejność bytes, pozycje CAS, względne offsety płaszczyzny i range SHA-256.
Wszystkie u64 metadata pozostają stringami. Całe body może przekroczyć
payload budget wyłącznie o metadata i 12-bajtowy header. Klient kontroluje
budżet podczas odczytu body, potem exact source/descriptor, długość, kompletność
zakresów i checksumy przed udostępnieniem wartości.
Jeżeli legalna liczba chunków albo descriptor powodują metadata większe niż
1 MiB, odpowiedź ma HTTP 422 `DATASET_SLICE_METADATA_BYTE_LIMIT`; mniejszy
wycinek może zmieścić się w kontrakcie. Nie oznacza to uszkodzonego manifestu.
Backend i klient odrzucają NaN/Infinity również przy prawidłowym checksum.

`integrity=verified_returned_ranges` obejmuje metadane i dotknięte obiekty CAS,
nie całe pole ani naukową kwalifikację. Sprawdzenie hasha może wymagać odczytu
całego dotkniętego chunku. Istniejący metadata endpoint nadal weryfikuje pełny
payload; nowy slice nie osłabia tego kontraktu. Brakujące, uszkodzone lub
niezgodne dane nie są zastępowane zerami. Cache-Control to `private, no-store`;
etag/HTTP Range nie należą do tego przyrostu.

Manifest v1 dopuszcza wyłącznie rzeczywiste `Values`, little-endian F32/F64.
Pary real/imag wymagają nowego jawnego manifestu plane sources. Geometria i
mapowanie indeksów także wymagają przypiętych artefaktów; bieżąca topologia
sesji nie jest zamiennikiem. Bounded transport nie oznacza jeszcze montowanego
resource hooka lub renderera w workspace. Decyzję i dalsze bramki opisuje
[ADR 0040](../adr/0040-bounded-materialized-dataset-binary-slices.md).

### Historyczna geometria i support zapisanego pola

`GET .../artifacts/{artifact_id}/saved-field-geometry` jest adresem geometrii
wybranego MaterializedDataset. Pełna ścieżka zawiera project/run/SolutionSet,
containing revision i member. Odpowiedź rozróżnia containing i exact owner
revision, podaje source, descriptor, geometry binding/payload CAS refs,
topology/support fingerprints, liczności oraz hashe i długości projekcji.
Nie zawiera arrays topologii ani wartości pola. Brak geometrii daje 404;
obcy lub zmieniony binding daje konflikt, uszkodzenie CAS błąd integralności.

Dla zapisanego raw H-only `fullmag.retained-current-field@1` metadane mogą
na jawne żądanie zawierać `antenna_source_context`. Parametr
`include_antenna_source_context` jest opcjonalny i domyślnie równy `false`.
Bez parametru lub przy `false` JSON i koszt podstawowego odczytu geometrii
pozostają bez zmian; nie następuje odczyt zależności rodzica.

Przy `true` API uwierzytelnia pakiet dziecka, jego dokładnego historycznego
właściciela oraz zachowane dowody rodzica. Odpowiedź zawiera wyłącznie
`purpose=historical_geometry_only`, artifact/CAS/byte count pakietu dziecka
i dokładne piny project/run/task/attempt/epoch/stage oraz pakietu rodzica.
Nie zawiera V/J/H ani topologii przewodnika. To nie jest uprawnienie do
wykonania, baza na amper ani kwalifikacja źródła. Zachowany wynik H z próby
`Failed` może mieć ten kontekst, ale jego historia i bramka accepted
inspection wymagająca `Succeeded` pozostają bez zmian.

Loader kontekstu korzysta z tego samego typowanego klienta i osobnego żądania
`true`. Odmowa provenance (409) wyłącza tylko kontekst; domyślny loader H
pozostaje niezależny. Błędy sieci i 5xx pozostają błędami zasobu. Dokładny
przewodnik jest odkrywany przez istniejący Saved Results, z limitem 64 żądań
metadanych i kontrolą kursorów, manifestów, ownerów oraz package CAS.
Pobierana jest geometria i topologia V rodzica, bez jego wartości.
Nie ma dopasowania po nazwie, podmiany sceną live ani kopiowania V/J do dziecka.
Odczyty binary topology/support i przekrojów nie uruchamiają nowej walidacji
rodzica. Pierwsze jawne `true` może strumieniowo hashować historyczne CAS;
nie należy go odpytywać cyklicznie. Potwierdzenie runtime pozostaje wymagane
po każdym wdrożeniu tego kontraktu.

`/saved-field-geometry/topology` przenosi FMMT v2 dla geometrii liniowej
lub FMMT v3 dla kwadratowej geometrii czworościanów.
W obu przypadkach
`/saved-field-geometry/support` zwraca FMSP v1 w canonical-node order.
FMSP ma 24-bajtowy header: magic, u16 LE wersja 1, u16 LE flags 0,
u64 LE liczba węzłów i u64 LE liczba bajtów bitsetu. Dalej znajdują się
bity LSB-first, z zerowym paddingiem. Support pozostaje oddzielony od
frozen-spin constraints i nie jest wywodzony z nazw ani markerów materiałów.

Query wymaga `expected_dataset_manifest_object_ref`,
`expected_geometry_manifest_object_ref`, `expected_geometry_object_ref`
(bare lowercase SHA-256) oraz `max_response_bytes` (canonical decimal u64).
Zapisany payload JSON geometrii w CAS ma osobny limit 256 MiB, a jego
manifest 1 MiB. Limit ten dotyczy obiektu archiwalnego wskazanego przez hash;
nie jest limitem body FMMT ani rozmiarem przesyłanym do przeglądarki.
Liczniki kształtu nadal zachowują dotychczasowe granice wyprowadzone z 64 MiB.

Limit pełnego body wynosi 64 MiB dla FMMT i 1 MiB dla FMSP. API wspiera
single byte Range i immutable ETag, bez zmiany ownership source.
Klient domyślnie odbiera pełne bounded body i kontroluje jego SHA-256,
długość, zakres headera i liczności przed publikacją zasobu.

FMMT jest projekcją MeshIR, bez pełnej semantyki periodic pairs. Nie wolno
łączyć tego zasobu z geometry/data-plane aktywnej sesji. Status naukowy
oraz `representation_evidence=not_verified` pozostają jawne. Kontrakt,
ograniczenia cold decode i wymagane dalsze bramki opisuje
[ADR 0041](../adr/0041-saved-field-geometry-root.md#transport-przypiętej-geometrii).

### Geometria kwadratowa w FMMT v3

Dla siatki z `MeshIR.quadratic_geometry` ten sam zasób topologii zwraca
wersję 3. Zmiana samego położenia punktu krawędziowego zmienia tożsamość
geometrii i ETag. Dotyczy to odczytu pełnego, pojedynczych zakresów,
podglądu wyników zapisanych i topologii dołączonej do jednego modu.
Import powierzchni bez komórek pozostaje przy v2. Wersja v1 nie potrafi
przenieść zakrzywionego elementu i w takim przypadku zwraca błąd.

Nagłówek ma 64 bajty. Bajt o indeksie 4 zawiera 3, a od indeksu 48
znajduje się liczba krawędzi E zapisana jako u32 LE. Po dotychczasowych
sekcjach CSR, od granicy 8 bajtów, następują wiersze dwóch tablic LE.

| Tablica | Liczba bajtów | Zawartość |
|---|---:|---|
| `edges` | 8 E | pary u32 (i, j), i < j, leksykograficznie |
| `points_m` | 24 E | trójki f64 (x, y, z) w metrach, w porządku par |

Każda krawędź wszystkich komórek Tet4 ma jeden punkt, także na prostych
odcinkach i granicach wspólnych materiałów. Ściany mają łączność Tri3.
Nie dopuszcza się niepełnych tablic, powtórzeń, wartości NaN lub nieskończonych
ani łączenia części z różnymi ETagami. Budżet obejmuje obie tablice.

Punkty są danymi odwzorowania. Liczniki i identyfikatory węzłów, komórek
i ścian pozostają w źródłowym układzie CSR. Pole w FMVP i maska FMSP
zachowują swoją numerację. Dla każdej ściany podgląd tworzy cztery
trójkąty z sześciu punktów i zachowuje identyfikator oryginalnej ściany.
Wartość w połowie krawędzi pola wierzchołkowego pochodzi z interpolacji.
Dla liczb zespolonych interpolujemy części rzeczywiste i urojone przed
obliczeniem fazy. Sam odczyt FMMT v3 nie dostarcza próbek pola P2.

#### Opcjonalne próbki Bernsteina P2

Przy odczycie magnetyzacji końcowej Study i pojedynczego punktu odpowiedzi
wymuszonej klient może przesłać `Prefer: fullmag-p2-midpoints-v1`. Serwer
dodaje `Vary: Prefer` także do odpowiedzi wierzchołkowej. Wariant z próbkami
ma własny ETag i `Preference-Applied: fullmag-p2-midpoints-v1`. Korzysta
z dotychczasowego układu FMVP v3 dla Study i v5 dla RF. Wersje FMMT,
FMSP i JSON się nie zmieniają.

- `scope_kind = bernstein_p2_midpoints_v1` i `scope_id = sha256:<hex>`
  deklarują zweryfikowaną numerację MFEM źródła. Kontrola wymaga
  rekonstrukcji mapy na tej samej siatce i zgodności z zapisanym skrótem.
- `explicit_node_indices` podaje ściśle rosnące indeksy aktywnych próbek.
  Indeksy poniżej `V` oznaczają wierzchołki. `V+i` wskazuje wiersz `i`
  w tabeli FMMT v3. Siatka FMVP ma rozmiar `[liczba próbek, 1, 1]`.
- API oblicza wartość na krawędzi z wagami 1/4, 1/2, 1/4. Dla RF
  najpierw oblicza wartości zespolone. Klient pobiera oba składniki
  w jednym odczycie, sprawdza tożsamość domeny i kompletność elementów.
  Próbki służą do wyświetlania i eksportu.
- Standardowy odczyt zachowuje nośnik wierzchołkowy. Brak wersji
  kwadratowej geometrii albo potwierdzonego pola P2 nie aktywuje
  wariantu rozszerzonego. Niezgodny skrót MFEM podczas rekonstrukcji
  jest konfliktem. Walidacja właściciela, generacji i nośnika dotyczy
  również odczytu bez tej preferencji.

### Trwały skalar SolutionSet

`GET /v2/persistence/projects/{project_id}/runs/{run_id}/solution-sets/{solution_set_id}/revisions/{revision}/members/{member_id}/artifacts/{artifact_id}/scalar`
zwraca `SolutionScalarResource` (`fullmag.analysis.solution_scalar.v1`).
Projekt jest sprawdzany przez niezmienny RunSpec; run, rewizja, member i
artefakt przez zapisany SolutionSet. Odczyt akceptuje wyłącznie Table o
schemacie artefaktu `fullmag.study.scalar_json@v1` (payload `study_scalar.v1`), kontroluje CAS SHA-256, dokładną długość i
limit 64 KiB przed dekodowaniem. Kanoniczny dekoder aplikacji zachowuje
quantity_id, unit, value_si, step i time_s; step oraz revision są decimal
u64 strings. Aktywna sesja nie jest źródłem tego odczytu.

Odpowiedź zachowuje osobno stany wykonania i oceny naukowe SolutionSet
oraz member, provenance i oryginalny accepted_state. Poprawny hash nie
ustanawia akceptowanego stanu ani kwalifikacji naukowej. Brak właściciela
lub artefaktu daje 404, obcy projekt/run lub inny rodzaj/schema 409,
uszkodzony CAS albo niepoprawny scalar 500.

Status implementacji: backend source i rejestracja OpenAPI. Managed export,
generated transport, facade/hook i UI pozostają NOT VERIFIED; nie edytujemy
ręcznie wygenerowanego kontraktu przed odbiorem buildu.


## Proponowane rozszerzenie FMVP v5: pelna tozsamosc pola

Status: implementacja w toku, runtime/browser NOT VERIFIED. Decyzja i dokladny
layout: [ADR0053](../adr/0053-fmvp-full-field-identity.md). FMVPv5/FMMIv4
zachowuje48-bajtowy header oraztopology/indexing/scope;88-bajtowa stala czesc
metadata rozszerza FMMIv3 o dlugosc pelnego UTF-8quantityID podoffsetem80.
Pelne ID pochodzi z binarnego payloadu;prefix16bajtow zheadera jest sprawdzany
bajtowo, nie nadpisywany HTTP. Reader v2/v3/v4 pozostaje zgodny.

Brak topologii dla headless artifact reads jest jawny: LegacyCountOnly,
puste indices, revision0/hashzero, decoder null topologyidentity. Taki payload
nie spelnia wymagania full_domain dla overlay. Sourcequalification pozostaje
odrebna: calkowicie nieobecna albo kompletna jak w v4; nigdy fikcyjne live.

Rollout producer/codec/overlay jest jednym etapem; standardowe modalne i
response field IDs musza przejsc API orazbrowserproof bezskracania nazw.


### R2: wybor magnetyzacji razem z fizycznym zrodlem

Dla `m` bieżąca kwalifikowana magnetyzacja live ma pierwszenstwo nad
Latest/Preview tylko wtedy, gdy jej rzeczywisty payload source step jest
scisle nowszy. Rowne lub nowsze cached source zachowuje pierwszenstwo.
Regula nie zmienia pozostalych quantities ani provenance/domain guards.
Wartosci, meta/catalog freshness, observation frame, bundle i command
readiness musza odnosic sie do tego samego wybranego zrodla. Nie laczymy
wartosci kroku 8 z frame kroku 7. Quantity/resource revision i source
request revision pozostaja odrebnymi znaczeniami; brak scientific identity
nie moze byc uzupelniony resource counterem.

Bare magnetization poprzedniego physical step nie jest kopiowana do nowego
kroku bez payloadu. Przed zmiana state/mesh mozna zachowac ja w istniejacym
cache Latest, przez canonical binder i accepted-source registry, z oryginalnym
step/time/frame oraz historyczna projekcja revision/timestamp. Snapshotujemy
wylacznie wybrane qualified live values; istniejący wybrany cache pozostaje.
Nowy progress nie staje sie scientific observation. Nie dodajemy publicznego
schematu ani drugiego store. Zachowanie dotyczy atomowego runtime candidate;
przy zmianie run/session epoch nie przenosimy bare payloadu do nowej pracy.
Stary bufor moze byc current field wylacznie przy zgodnej frame epoch, domain
generation i topology revision. Sama liczba wezlow/komorek nie wystarcza.

Materializer pending/error dotyczacy scisle starszego source step nie moze
degradowac wybranej nowszej kwalifikowanej fizycznej magnetyzacji, także zachowanej
w Latest/Preview. Brak accepted frame nie pozwala pominąć statusu. Status dotyczacy tego samego
lub nowszego zrodla zachowuje dotychczasowe ograniczenia. Exact scope,
generation i carrier guards nadal obowiazuja. Bundle jest tworzone tylko
gdy wybrana frame odpowiada przyjetej physical scalar row i carrierowi;
w przeciwnym razie pozostaje unavailable.

Wymagana regresja obejmuje vector/meta/catalog/frame/bundle/readiness,
Latest i Preview precedence, rowne/nowsze cached step, brak live payloadu,
progress/nonfinite/bad cardinality, same-cardinality mesh change oraz status
pending/error starszego i tego samego kroku. Source code nie jest dowodem
wykonania; testy wykonujemy tylko w GHA.


Doprecyzowanie R2 po review: w tej samej session/run i niezmienionej
siatce zachowujemy także wybraną magnetyzację live przed nadejściem
ściśle starszego fizycznego payloadu. Runtime frame nie zmienia run;
nie przenosimy tej reguły na reset epoch lub zmianę ownership.
Registered m frame jest sprawdzana również w actual binderach, zanim
nowy current step mógłby ponownie certyfikować stare dane. Stary m preview
nie jest kopiowany przez zmianę domain/topology. Dowód bundle wymaga
obowiązkowego nonnull carrier/frame/physical-row match w positive fixture;
warunkowe sprawdzenie tylko gdy bundle istnieje jest niewystarczające.

## Inspekcja artefaktów anteny: FMVP v6 z mapowaniem u64

Status: producent, codec i dopuszczenie nośnika są zaimplementowane w źródłach.
Build po integracji, wygenerowany kontrakt OpenAPI, rzeczywiste HTTP/cold-load
oraz browser/WebGL pozostają **NOT VERIFIED**. Opis formatu nie kwalifikuje
źródła do bazy per-A, FFT ani LLG.

Ten wariant korzysta z istniejącego zasobu
`/v2/sessions/current/data/fields/{quantity_id}/samples/vector` i jego
wspólnego klienta. `FMVP v5` opisany w ADR0053 nadal obsługuje pełne quantity
IDs. `FMVP v6` oznacza odrębny układ immutable artifact inspection, którego
natywne identyfikatory próbek wymagają `u64`. O wyborze układu decyduje wyłącznie
zewnętrzny bajt wersji FMVP. Samo `FMMI version=4` nie rozróżnia tych układów;
decoder nie zgaduje schematu na podstawie długości lub zawartości.

### Nagłówek i metadane v6

Nagłówek ma 48 bajtów. Liczby wielobajtowe są little-endian. Magic to `FMVP`,
wersja na offsecie4 wynosi6, kind na offsecie5 wynosi1 (`float64`), offset6
zawiera liczbę komponentów, a offset7 jest zerem. Offset8 zawiera długość
metadanych `u32`, offset12 liczbę skalarnych wartości `u32`, zaś offsety16/20/24
grid `u32`: `[sample_count, 1, 1]`. Quantity ID zajmuje16 bajtów UTF-8 od
offsetu28 i jest dopełniony zerami; zastrzeżone bajty44–47 są zerami.
Obsługiwane tu kanoniczne `V_electric`, `J_charge` i `H_ant` mieszczą się
w tym polu. V6 nie przejmuje rozszerzenia pełnego ID z v5.

Metadane zaczynają się bezpośrednio po nagłówku. Ich część stała ma88 bajtów:

| Offset względem FMMI | Typ | Znaczenie |
|---:|---|---|
| 0 | 4 bajty | Magic `FMMI` |
| 4 | `u16` | Wersja metadanych4 |
| 6 | `u16` | Flags, zero |
| 8 / 10 / 12 / 14 | 4 × `u16` | Długości UTF-8: domain generation, source kind, source ID, field generation |
| 16 | `u64` | Rewizja nośnika, niezerowa |
| 24 | 32 bajty | SHA256 nośnika |
| 56 | `u32` | Kod indeksowania |
| 60 | `u32` | Liczba rekordów mapowania, równa sample_count |
| 64 / 66 | 2 × `u16` | Długości UTF-8: scope kind i scope ID |
| 68 | `u64` | Rewizja źródła |
| 76 | `u32` | Rozmiar rekordu mapowania:8 lub24 bajty |
| 80 | `u32` | Powtórzony kod indeksowania |
| 84 | `u32` | Pole zastrzeżone, zero |

Po części stałej występują kolejno napisy: scope kind, scope ID, domain
generation, source kind, source ID, field generation. Następnie zapisane
jest mapowanie próbek, zerowe dopełnienie do wielokrotności8 bajtów i wartości
`float64`. Długość odpowiedzi musi być dokładnie
`48 + metadata_length + 8 * value_count`; wszystkie długości i iloczyny
podlegają kontroli zakresu. Klient odrzuca bufory przekraczające128 MiB,
niepoprawne UTF-8/NUL, zastrzeżone pola, padding i wartości nieskończone lub NaN.
API ma dodatkowe niezależne budżety materializacji i zatrzymanych nośników;
limit frontendowy nie jest zgodą na większe payloady w pozostałych warstwach.

### Tożsamość i reprezentacja próbek

| Kod | Indeksowanie | Rekord |
|---:|---|---|
| 4 | `source_nodes` | Stabilny identyfikator wierzchołka `u64` |
| 5 | `sample_nodes` | Numer porządkowy próbki `u64`, równy pozycji rekordu |
| 6 | `point_samples` | Numer porządkowy próbki `u64`, równy pozycji rekordu |
| 7 | `tet4_cell_local_nodes` | Element `u64`, lokalny wierzchołek `u8`, siedem zerowych bajtów, stabilny identyfikator wierzchołka `u64` |
| 8 | `cell_centers` | Stabilny identyfikator elementu `u64` |

Dla kodu7 cztery kolejne rekordy mają wspólny element, lokalne indeksy
0,1,2,3 i cztery różne identyfikatory wierzchołków. Mapowanie nie może mieć
duplikatów tożsamości próbki. Ten nośnik zachowuje lokalne ślady prądu;
nie dopuszcza współdzielenia/średniowania geometrii między komórkami RT0.
Identyfikatory i rewizje nie przechodzą przez JavaScript `Number`.

`source_kind` wynosi `artifact_inspection`. `domain_generation_id` jest
bare lowercase SHA256 nośnika i odpowiada32 bajtom jego digestu. Rewizja
nośnika jest interpretacją pierwszych8 bajtów tego digestu jako little-endian
`u64`; zgodność nadal wymaga całego digestu, nie tylko jego prefiksu.
`source_id` zachowuje dokładne `owner.source_digest`, zaś
`field_generation_id` dokładne `owner.content_digest` z prefiksem `sha256:`.
Nie zastępuje się tych tożsamości bieżącym krokiem magnetyzacji ani licznikiem
zasobu. V pozostaje na węzłach przewodnika, J na swoim nośniku lokalnym albo
centrach, a H na rzeczywistym nośniku próbkowania. Ich jednostki pochodzą
z kanonicznego katalogu quantities; inspekcja nie tworzy fikcyjnego m/Ms/Aex.

### HTTP, dopuszczenie i odtworzenie

Nagłówek `x-fullmag-encoding` ma postać `FMVP;version=6`, natomiast
`resolved_capability.carriers[].payload_version` wynosi `FMVP.v6`.
Nagłówki `x-fullmag-carrier-id`, `x-fullmag-carrier-revision` oraz
`x-fullmag-carrier-digest` wskazują dokładny nośnik z JSON locatora.
Rewizje są dziesiętnymi napisami bez utraty precyzji. Nagłówki źródła i field
generation muszą zgadzać się z binarnym payloadem. Klient porównuje również
locator, session/epoch, request scope, run/stage, źródło, quantity i własną
geometrię FMMT.v2. Dla zaakceptowanych zadań zachowuje dodatkowo przypięte
project/task/attempt/ownership epoch i CAS. Brak zgodnego nośnika daje odmowę,
a nie fallback do bieżącej domeny magnetycznej.

ETag reprezentacji v6 ma oddzielny prefiks `artifact-field-v6` i uwzględnia
owner/content, nośnik, rewizję quantity, ID oraz projekcję komponentów.
Walidacja właściciela i zawartości poprzedza warunkową odpowiedź304.
Archiwum przechowuje dotychczasowe schematy CAS/tensorów/geometrii; FMVP jest
transportową reprezentacją odczytu. Odtworzenie nie może przyjąć starego
framingu artefaktowego v5 jako wariantu v5 z pełnym ID ani odgadywać jego
wersji po rozmiarze. Rollout wymaga zgodnego nowego pakietu API i frontendu.

Bramki odbioru obejmują rzeczywiste200/304/409, obce owner/session/carrier,
zmianę bajtów o tej samej długości, zmianę generation w trakcie odczytu,
uszkodzony payload, archive/cold-load i widoczny canvas bez utraty WebGL.
Kontrole źródeł i syntetyczne bufory pozostają dowodami wyłącznie swojego
zakresu. OpenAPI i generated transport/types należy odtworzyć z nowego
produkcyjnego eksportera; nie edytuje się ich ręcznie.


### Dostępność energii obiektu

`simulation/objects/{object_id}/metrics` zachowuje sześć kluczy `energies`.
Każdy ma wartość liczbową albo `null`: brak próbki, brak konkretnej składowej
lub wartość nieskończona/NaN nie oznacza energii zerowej. Obliczone `0` pozostaje
liczbą. Częściowego wiersza obiektowego nie uzupełnia się globalnymi energiami;
konsument może jawnie pokazać globalne podsumowanie z odrębnym oznaczeniem zakresu.
`has_solver_sample` opisuje obecność próbki, a nie kompletność wszystkich energii.
Starsze klienty wymagające wyłącznie liczb muszą zostać zaktualizowane razem z API.

### Zachowanie realizacji FDM przy ponownym wykonaniu sceny

Konwersja Python → typowany SceneDocument → kanoniczny skrypt wykonawczy
zachowuje pełną politykę `fdm.demag`: `strategy`, `mode`, `fft_backend`,
`common_cells`, `common_cells_xy`, `common_cell_size` i `explain`, włącznie
z jawnym `False` oraz rozróżnieniem braku wartości i `auto`. Pominięcie hintu
nie może zmienić klasy transferu warstw ani uruchamiać domyślnej realizacji
zamiast zadanej. W szczególności nie naprawia się takiego rozjazdu przez
tolerancyjne uznawanie dwóch różnych siatek za identyczne lub fallback CPU.

Po publikacji zaakceptowanego stanu kompletna tożsamość `resolved` obejmuje
backend, device, precision i mode z tego samego zweryfikowanego planu.
Dostępność pól oraz planera nie zastępuje tej tożsamości. Ukończenie zadania
nie usuwa jej ze statusu sesji ani nie blokuje odczytu wyników.


### Archiwalny wynik anteny w istniejącym FMS

Istniejący `POST /v2/sessions/current/persistence/exports` przyjmuje opcjonalne
`accepted_run` z `project_id`, `run_id`, `run_catalog_revision` i
`artifact_catalog_revision`. Jest to jawny wybór źródła historycznego dla
pobrania profilu `solved`; zapis obok źródła, dodatkowa ścieżka i nadpisanie UI
są w tym trybie odrzucane. Pominięcie selektora zachowuje dotychczasowy eksport
bieżącej sesji. Żądanie nadal podlega kontekstowi bieżącej sesji, ale nie
zastępuje jej ani nie uruchamia obliczeń.

Źródło historyczne musi być zakończonym, zaakceptowanym Study z typowanym
`ClosedLoopInspection`. Eksporter kontroluje przypięte rewizje katalogów,
niezmienne wejścia, oryginalną tożsamość sesji i sceny oraz rzeczywisty zapis
ukończenia przez wspólną bramkę cold-read. Do dokumentów archiwum trafia scena
zaakceptowanego runu, bez skopiowanych pól, siatki i ustawień bieżącego
workspace. Oryginalny skrypt pochodzi z zaakceptowanego capture CAS; nie jest
wykonywany podczas eksportu ani importu. Rozstrzygnięte wykonanie pozostaje
w receiptach i pakiecie wyniku; eksport nie dopisuje nieznanego runtime.

Po istniejącym imporcie `visualization_only` katalog ilości, pola i topologia
czytają dane z prywatnego magazynu importu. Importer przypina zweryfikowany
`closure_sha256` w metadanych obserwacji; nie przyjmuje znacznika dostarczonego
przez archiwum. Czytnik kontroluje domknięcie, długości i hashe CAS,
RunSpec/Study/ProblemIR, przygotowanie i dokładne powiązanie
run/task/attempt/epoch/port/codec/artifact. Nie rekonstruuje claimów, lease'ów
ani journala i nie korzysta awaryjnie z pierwotnego magazynu zaakceptowanych
runów. Dane nadal mają status `inspection_only` i nie przyznają kwalifikacji
bazy pola ani prawa do Compute/LLG. Starsze archiwa bez tego domknięcia
zachowują dotychczasowy odczyt zarejestrowanych artefaktów.

Odkrywanie i materializacja pól korzystają z tej samej ograniczonej kolejki
czytników. Metadane domknięcia mają łącznie limit 64 MiB, pojedynczy rekord
zachowuje istniejący limit 16 MiB, a pakiet wyniku używa istniejącego limitu
kodeka. Ta obsługa dotyczy dostępnych punktów próbkowania; nie tworzy pola H
na pełnej siatce Universe i nie potwierdza kwalifikacji naukowej obliczenia.


Historyczna scena ma jawny znacznik
`accepted_definition_readonly_projection.v1`: `project_id`, `run_id`,
`definition_sha256`, `projection_sha256` i zachowane bez zmian
`authored_execution_input`. Nie oznacza dokładnego odtworzenia dawnego
workspace authoring. Definicja zaakceptowanego wykonania może zawierać już
rozstrzygnięte ustawienia wyjścia lub projekcję zgodną ze schematem czytnika;
jej hash nie zastępuje oryginalnego hasha authored input. Zwykły eksport
bieżącej sesji nadal wymaga niezmienionej kontroli `validate_input_binding`.

Historyczny Python czyta osobny, wewnętrzny helper dopiero po walidacji
zaakceptowanego Study/Catalog i captured source assets. Nie ma fallbacku do
aktualnego skryptu. Zarówno inspekcja, jak i commit importu sprawdzają
znacznik względem RunSpec oraz definicji w przenośnym CAS i odrzucają inną
scenę, hash albo przypisanie projektu/runu. Obie odpowiedzi wyraźnie
sygnalizują projekcję tylko do odczytu; nie deklarują zgodności z dawnym
stanem authoring ani kwalifikacji naukowej. Dane wynikowe pozostają związane
z niezmiennymi wejściami przyjętego obliczenia.

### Rewizja optymistyczna poleceń po zakończeniu Solve

`precondition.command_revision` porównuje tę samą rewizję, którą publikują
`status.resources.commands_revision` i zasób `simulation/commands`. Dla trwałego
journalu jest to jego monotoniczna rewizja, także po zmianach lifecycle; liczba
wpisów ograniczonej historii nie zastępuje tej rewizji. Legacy bez trwałego
journalu zachowuje dotychczasowy licznik. Niezgodność odmawia przed przyjęciem
polecenia i nie uruchamia Solve ani materializacji.

### Urządzenie i precyzja pustej sesji

`POST /v2/sessions` przyjmuje FDM CPU double, FEM CPU double i FDM GPU
w precyzji single albo double. Pozostałe kombinacje otrzymują HTTP 400 przed
utworzeniem sesji. Capabilities pustej sesji opisują żądaną konfigurację.
Pierwsze przygotowanie sprawdza możliwości topologii, solvera i urządzenia.
Jawne żądanie GPU zachowuje tryb strict i nie przełącza wykonania na CPU.
Dołączany runtime CLI odczytuje precyzję z kanonicznego skryptu sesji.

## Gotowość świeżo autorowanej anteny bez stanu magnetycznego

`GET /v2/sessions/current/model/readiness` może addytywnie zwrócić opcjonalne
`preparation_owns_mesh: true`. Oznacza to, że istniejące przygotowanie przy
`Solve` ma utworzyć siatkę przewodnika i domeny próbkowania. Nie oznacza
istnienia siatki ani gotowego wyniku. Pole dotyczy wyłącznie rewizji wskazanej
przez `scene_revision`; klient wymaga także `ready_to_run: true`.

Backend publikuje tę decyzję wyłącznie dla poprawnej sceny FEM bez obiektów
rozwiązywanych magnetycznie i bez wcześniejszych siatek, przygotowania ani
planu wykonania. Kanoniczny pipeline musi zawierać co najmniej jeden aktywny
`antenna_field_solve`; wszystkie aktywne liście muszą być takimi etapami,
powiązanymi z istniejącym źródłem, portami i transportem zamkniętego obwodu
`structured_current_closure.v2`. Nazwa i prezentacyjny typ obiektu nie
aktywują fizyki. Etap LLG/relaksacji, aktywne makro, błędne wiązanie lub
częściowe wcześniejsze przygotowanie zachowują dotychczasowe odmowy.

Frontend pomija wymaganie istniejącej wspólnej siatki tylko w wykonawcy
`study.run`/`Solve` po tej jawnej, aktualnej decyzji. Nadal odczytuje bieżącą
scenę i przygotowanie, sprawdza rewizję oraz zakres sesji. Niegotowe
przygotowanie blokuje komendę. Brak pola, wartość inna niż logiczne `true`,
stara rewizja lub brak gotowości zachowują wcześniejszą bramkę FEM.
`Compute Fields` i `Compute Energies` zachowują własne wymagania siatki.

Jest to rozszerzenie odpowiedzi, bez nowego endpointu ani alternatywnego
przygotowania. Starszy klient ignoruje dodatkowe pole, lecz może nadal
blokować ten przypadek; pełna naprawa wymaga spójnego nowego API i frontendu.
Generowany OpenAPI, typy i klienci powstają przez `just docker-dev-codegen`
z rzeczywiście zbudowanego API; nie wolno dopisywać pola ręcznie wyłącznie
w wygenerowanym schemacie.


### Historia błędów aktywnej sesji

`GET /v2/sessions/current/diagnostics/session-errors` odczytuje historię
z bazy workspace backendu. Identyfikator sesji pochodzi z aktywnej sesji oraz
wymaganego nagłówka `X-Fullmag-Session-Scope`. Zmiana sesji nie przenosi jej
historii do nowej. W obrębie tej samej sesji historia jest dostępna po odświeżeniu
strony i z innej karty.

`POST` przyjmuje do 20 zdarzeń diagnostycznych z identyfikatorami ponowień.
Backend scala powtarzające się problemy i przechowuje 150 najnowszych wpisów
oraz identyfikatory 4096 ostatnich zdarzeń do rozpoznawania ponowień.
`DELETE` aktualizuje generację czyszczenia. Opóźniony zapis oparty na
poprzedniej generacji zwraca `409 session_error_history_cleared`.
Odczyt zwraca czas ostatniego czyszczenia według backendu, więc druga karta
może ponowić zapis zdarzeń zarejestrowanych po tym czasie.
Zapiski z przeglądarki sprzed migracji są przesyłane jako zdarzenia importu.
Przeglądarka zachowuje lokalnie oczekujące zdarzenia do potwierdzenia zapisu.

---

## 8. Bidirectional Python script authoring and surgical sync (ADR 0091)

- Governing ADR: [`docs/adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md`](../adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md)
- Implementation status (2026-12-02): **implemented across Plans A–D** in `packages/fullmag-py`, `crates/fullmag-script-cst`, `crates/fullmag-api`, generated OpenAPI v2 client/Python models, `apps/desktop/src-tauri`, and `apps/control-room`. Native desktop `src-tauri` build/tests and live browser/WebGL QA are tracked separately from unit/contract verification.

### 8.1 Canonical script authoring routes

| Route | Method | Semantics & Security Rules |
|---|---|---|
| `/v2/platform/dsl-schema` | `GET` | Serves the single-source `dsl_schema.v1` JSON catalog (`ETag`, `schema_sha256`, commands, attributes, enums, `param_groups`, and canonical `QuantitySpec` entries). Does not require an active session and is exempt from workspace session freeze (permitted in development admission alongside `/v2/platform/openapi.json`). |
| `/v2/sessions/current/model/script` | `GET` | Returns the extended `ScriptSourceResponse`: server-owned `S2_applied` source, `script_revision`, `scene_revision`, server-owned active file identity (`script_binding_id`, corresponding to canonical `path_key` without exposing renderer-controlled paths) and `binding_revision`, `source_sha256`, `disk_sha256`, `disk_source` (bounded `<= 8 MiB` UTF-8 text of the backing disk file populated only when `disk_drift == true` so Compare Diff `vs-disk` and Reload operate on actual disk bytes), `disk_write_policy`, `unsaved_to_disk`, `disk_drift`, `unpatched_scene_drift`, and dual-provenance `bindings`. For scratch sessions (`origin: "none"`), lazily renders a clean starter script via modular `script_builder/` (`origin: "generated"`) instead of returning `400`. |
| `/v2/sessions/current/model/script/analyze` | `POST` | Runs non-executing Rust CST analysis (`crates/fullmag-script-cst`, `tree-sitter-python`, `<5 ms`) returning `# %%` cells, constants with usage counts, cursor context (`command`, `incomplete`, `constant`, `cell`, `document`), Option-A `EditabilityClass`, and syntax diagnostics. Strictly non-executing (R1) and allowed while `RUN_LOCKED`. |
| `/v2/sessions/current/model/script/patch` | `POST` | Computes format-preserving surgical `TextEdit` patches (`mode: "preview" | "rebase_check"`). Accepts `target_scene_revision` (diffed against the session's 32-revision `SceneDocument` ring buffer) or `proposed_target_scene` / `proposed_target_paths`, plus optional `commit?: boolean` (default `false`). When `commit: true` on a clean `IN_SYNC` server-computed `preview` diff (requiring `x-fullmag-session-scope`, rejecting active runs with `409 accepted_execution_input_locked`), atomically persists the patched `S2_applied` snapshot at `target_scene_revision` (R1 non-executing, without bumping `scene_revision`), or records `unpatched_scene_drift = true`, returning `committed` and `unpatched_scene_drift`. In-place scalar/unit/kwarg/transform/alias edits run purely in Rust CST (`<5 ms`, R1 non-executing); structural insertions across 100% of Fullmag domains pull typed fragments from `script_builder/render.py` (`render-domain-fragment`); entity deletions return a 10-surface `DeleteImpactPreview`. Read-only `preview`/`rebase_check` (`commit: false`) remains allowed while `RUN_LOCKED`. |
| `/v2/sessions/current/model/script/apply` | `POST` | Applies user-edited script buffer bytes to the active session. Requires 3-part `x-fullmag-session-scope`, explicit R3 `consent: { executed_by_user: true, script_sha256, script_binding_id, binding_revision }` bound to `sha256(source)` AND server-owned active file identity & binding revision (`path_key` + `binding_revision`, aligning with `08-script-open.md` so two different files with identical bytes or re-binding another file in the same session always require fresh explicit consent), and Tauri session pin (`prepare_for_authoring`) when running in desktop mode. Executes fast `export-scene-document --source-snapshot --with-provenance` preserving original `source_path.parent` for relative imports/STLs, commits `SceneDocument` (S3) and `S2_applied` + `bindings` + `runtime_dependencies` atomically through the shared scene-mutation transaction, advances `script_revision`, and emits thin WS `script` invalidation. Returns `400` on missing/mismatched consent, `409` on stale `base_scene_revision` or `binding_revision`, and `409 accepted_execution_input_locked` on active runs (ADR 0053 F8). |
| `/v2/sessions/current/model/script/save` | `POST` | Saves the script without accepting any renderer-supplied filesystem path (R2). Accepts `target: "session_script" | "managed_copy"` and `expected_disk_sha256`. Enforces `disk_write_policy` (`direct`, `explicit_save_only`, `export_copy_only`, `host_dialog_required`), returns `409 script_disk_conflict { actual_disk_sha256, disk_source }` on external modification, creates backups under `script-backups/`, writes UTF-8 without BOM preserving CRLF/LF atomically, and returns `403 script_path_read_only_in_container` in Docker DEV when the session script lies outside `FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR` (or attempts `../` traversal outside `/opt/fullmag/script-output`). |
| `/v2/sessions/current/model/script/restore` | `POST` | Atomic server-side paired Undo/Redo restore (`R1` non-executing). Accepts `{ expected_scene_revision, expected_script_revision, target_scene_revision | scene_document, applied_source, applied_source_sha256, bindings? }` with 3-part `x-fullmag-session-scope` and desktop authoring pin. Verifies `sha256(applied_source) == applied_source_sha256` (`400` on mismatch), optimistic concurrency against current `scene_revision` and `script_revision` (`409` on revision mismatch), active run lock (`409 accepted_execution_input_locked`), and membership in the active session's verified 32-entry server-owned paired restore history (`409 script_restore_history_expired` if expired, mismatched, or rebound). Atomically restores BOTH `SceneDocument` (`S3`) and the verified historical `S2_applied` snapshot on the server WITHOUT re-executing Python, bumps `scene_revision` and `script_revision`, and emits thin WS invalidation for both `SceneDocument` and `Script`. |
| `/v2/sessions/current/model/script/bind` | `POST` | R2-safe path-free active-session script binding (`R1` non-executing). Accepts `{ workspace_item_id }` with 3-part `x-fullmag-session-scope` and desktop authoring pin (`x-fullmag-authoring-pin` / `Authorization`). Resolves the opaque workspace item server-side from `workspace.db`, rejects non-script / non-`.py` / symlink / missing paths and active runs (`409 accepted_execution_input_locked`), atomically updates active session `script_path`, `script_binding_id`, `binding_revision`, `script_revision`, `disk_sha256`, and `disk_write_policy` without executing Python, and emits thin WS `script` invalidation. |

### 8.2 Removal of undocumented `PUT /v2/sessions/current/model/script`

- `PUT /v2/sessions/current/model/script` is removed (`405 Method Not Allowed`).
- `POST /v2/sessions/current/model/syncs` remains the canonical script-export copy route.

### 8.3 Authoritative `Compute` on `S2_applied` and `.fms` immutability

- When `S2_applied` exists and is `IN_SYNC` with `S3` (including after clean surgical UI patches into `S2_applied`), `Compute` (`prepare_live_accepted`) executes exact `S2_applied` bytes through `live_accepted_execution.rs` and `accepted_source_capture.py` with full asset-closure pinning and `sha256` provenance.
- When a UI mutation hits an Option-A-protected construct (`unpatched_scene_drift == true`, state `SCENE_AHEAD_UNPATCHED`), `Compute` fails closed with `409 script_scene_unpatched_conflict` unless the caller explicitly sets `allow_canonical_scene_fallback: true` (recorded explicitly in run provenance).
- On `.fms` project save, `project/source/script.py` remains strictly immutable archival provenance; script authoring updates working `project/source.py` and archives previous versions to `project/source-history/{sha256}.py`.

### 8.4 Frontend transport & No-Divergence Fence

- `ControlRoomApi` consumes only generated OpenAPI v2 types produced by `just docker-dev-codegen` (never hand-edited generated files) and registers a central `beforeModelMutation` guard covering all mutating `/v2/sessions/current/model/...` and `/meshing/...` calls (excluding `/model/script/*`) so `BUFFER_AHEAD` cannot silently diverge from `SceneDocument`.
- Thin status exposes `status.capabilities.script_authoring` and `resources.script_revision`; WebSocket invalidation uses `RealtimeResourceName::Script` (`"script"`) with zero script body payloads.

---

## 9. Separacja protokołu MCP Observer (`POST /v2/mcp`, ADR 0098)

- **Decyzja architektoniczna:** [ADR 0098](../adr/0098-fullmag-mcp-observer-v1.md)
- **Kontrakt protokołu i narzędzi:** [Specyfikacja Fullmag MCP `observer.v1`](fullmag-mcp-observer-v1.md)
- **Instrukcja operatora i klientów:** [Przewodnik Fullmag MCP Observer](../guides/fullmag-mcp-observer.md)

Dokładna trasa `POST /v2/mcp` udostępnia lokalny, bezstanowy protokół **JSON-RPC 2.0 Streamable HTTP** dla klientów MCP (`fullmag.mcp.observer.v1`, aktywowany wyłącznie jawnym `FULLMAG_MCP_PROFILE=observer.v1` w wybranej grupie Docker DEV; wartość domyślna `off` zwraca JSON `404`, nigdy stronę HTML z frontendu Next). Domyślny profil protokołu to `FULLMAG_MCP_WIRE_PROFILE=modern-2026` (MCP `2026-07-28`); starsze klienty (`2025-11-25` / `2025-06-18`) wymagają jawnego opt-in `FULLMAG_MCP_WIRE_PROFILE=dual-legacy-2025` bez cichego downgrade'u. Jest to świadomy, jednorazowy wyjątek separacji protokołów poza kontraktem przeglądarkowym Control Room:

- **Poza routerem zasobów i OpenAPI v2:** usługa MCP jest montowana bezpośrednio przez dokładne `Router::route_service("/v2/mcp", ...)` w `crates/fullmag-api/src/main.rs` poza `router_v2::build_v2_router()` oraz poza `openapi_v2::ApiDoc`. Zmiany wyłącznie w warstwie MCP nie mogą generować żadnego diffu w `GET /v2/platform/openapi.json`, w wygenerowanym kliencie TypeScript/Python (`just docker-dev-codegen`) ani w warstwie `ControlRoomApi` i resource hooks Control Room.
- **Zachowanie dyscypliny prefiksu `/v2`:** inwentaryzacja tras nadal wymusza prefiks `/v2` i odrzuca nieudokumentowane ścieżki; wyjątek obejmuje wyłącznie dokładne dopasowanie `/v2/mcp` (brak wildcardowego wyłączenia `/v2/mcp/*`, brak obsługi WebSocket `Upgrade`, uwierzytelnione `GET /v2/mcp` zwraca `405 Method Not Allowed` z `Allow: POST`).
- **Rozdzielenie poświadczeń i warstwy brzegowej:** `/v2/mcp` akceptuje wyłącznie krótkotrwałe tokeny Bearer odbiorcy `fullmag-mcp-observer` (`fmmcp_obs1_*`) i nigdy nie przyjmuje tokenu REST/WS; odwrotnie, token MCP jest odrzucany (`401`) na wszystkich trasach Control Room REST/WS. Bramka DEV (`apps/control-room/scripts/docker-dev-gateway.mjs`) sprawdza oryginalne nagłówki `Host` i `Origin` przed `changeOrigin`, blokuje `Upgrade`, usuwa nieufne nagłówki `x-forwarded-*`/`forwarded`/atestacji i wstrzykuje zweryfikowany `x-fullmag-dev-gateway-attestation`. Backend nakłada zewnętrzną warstwę wejścia `/v2/mcp` **przed** globalnym `Local` CORS (`AllowOrigin::Any`), generując i propagując pojedynczy spójny identyfikator `x-request-id` przez zewnętrzny guard, middleware, nagłówek HTTP, odpowiedź JSON i dziennik audytu (z osobną klasyfikacją błędów narzędziowych `isError: true`), oraz zachowując pin instancji, uwierzytelnienie MCP i `mutation_admission_middleware` (odmowa fail-closed przy blokadzie aktualizacji i w trybie `runtime_diagnostic_only`).
- **Wzajemne wykluczanie bramek kompilowanych z admission obliczeń (`R21`):** w profilu Linux/Docker DEV zarządzane bramki kompilowane (`just docker-dev-mcp-check` dla `P01`–`P08`) zajmują współdzieloną blokadę `flock(LOCK_EX | LOCK_NB)` na prywatnym `/tmp/fullmag-dev-locks/compiled-verification.lock` po sprawdzeniu quiescence; endpointy przyjęcia obliczeń/Solve/siatki/retry/projektu zajmują `flock(LOCK_SH | LOCK_NB)` i odmawiają fail-closed HTTP `409` (`code: "compiled_verification_in_progress"`), gdy trwa kompilacja bramki (bez blokowania `pause_admission`/`cancel_admission`, odczytów `/v2/mcp` ani bramek interpretowanych/odbiorowych `P00`/`P09`).
- **Izolacja celu sesji od aktywnej karty:** odczyty MCP rozwiązują wyłącznie jedną żywą sesję przypiętą w grancie przez `AppState::get_live_session(session_id)`. Nigdy nie dziedziczą ani nie przełączają zmiennego kontekstu aktywnej karty przeglądarki `/v2/sessions/current`.
