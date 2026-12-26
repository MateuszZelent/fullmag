# ADR 0090 — Wielowarstwowy wybór GPU, inteligentne rozmieszczanie i rezerwacja sesyjna

- **Status:** przyjęty do wdrożenia w worktree `multi-gpu-selection`
- **Data:** 2026-12-02
- **Uzupełnia:** [ADR 0011](0011-resource-first-api.md), [ADR 0067](0067-docker-dev-group-isolation.md), [ADR 0068](0068-python-live-session-client.md), [ADR 0069](0069-control-room-instance-tabs.md)
- **Powiązane kontrakty:** [`docs/specs/capability-matrix-v0.md`](../specs/capability-matrix-v0.md), [`docs/specs/resource-first-control-room-api-v2.md`](../specs/resource-first-control-room-api-v2.md), [`docs/architecture/backend-golden-masterplan.md`](../architecture/backend-golden-masterplan.md), [`docs/audits/2026-11-26-rig-one-core-per-gpu-job.md`](../audits/2026-11-26-rig-one-core-per-gpu-job.md)

## Kontekst

Stacje robocze badaczy (np. heterogeniczne konfiguracje z 3 kartami: RTX 3080 `sm_86` 10 GiB + 2× RTX 2080 Ti `sm_75` 11 GiB) oraz wielokartowe rigi produkcyjne (5–10 GPU na jednego hosta) wymagają pierwszoklasowego, bezpiecznego i spójnego wyboru konkretnej karty GPU we wszystkich warstwach Fullmag — od Python DSL i CLI, przez `ProblemIR`, planner, `fullmag-runner`, `HostResourceLedger` i API v2, po Control Room UI.

Dotychczasowy stan kodu posiadał kilka luk i rozjazdów:

1. **Fragmentacja selekcji GPU:** Python DSL posiadał `fm.device("cuda:<N>")` (niestabilny ordynał zależny od `CUDA_VISIBLE_DEVICES`) oraz typowane `GpuResources(selector, device_uuids, devices_per_task, vram_per_device_bytes)` w `ComputeResources`, jednak:
   - `crates/fullmag-plan/src/compute_resources.rs` przejściowo odrzucał każde `resources.gpu.is_some()` (`compute_resources_requires_allocation`);
   - `crates/fullmag-plan/src/fem.rs` wpisywał na sztywno `gpu_device_index: None`, a `FdmPlanIR` w ogóle nie przenosił indeksu ani UUID GPU;
   - brakowało polityki inteligentnego doboru karty (`selection_policy`) oraz modelu cyklu życia przydziału (`on_compute` vs `session_reserved`).
2. **Brak wyboru GPU i trybu rezerwacji w UI i przy tworzeniu sesji:**
   - `POST /v2/sessions` oraz `NewProblemDialog` akceptowały wyłącznie `cpu`/`gpu` bez `auto`, bez `fem gpu double` i bez wyboru/rezerwacji GPU;
   - `Study > Execution` oraz Topbar Compute udostępniały tylko 3-stanowy przełącznik `auto | gpu | cpu`, bez podglądu dostępnych GPU, ich VRAM/obciążenia, zgodności architektury CUDA (`sm_XX`) ani aktywnych rezerwacji innych sesji;
   - `fm.connect()` zawsze tworzył sesję z domyślnym `device="cpu"` bez możliwości konfiguracji lub rezerwacji GPU.
3. **Brak międzyprocesowej koordynacji rezerwacji sesyjnych i sztuczne ograniczenia 1-GPU:**
   - W architekturze „Tab = instancja” (ADR 0069) wiele równoległych sesji działa w oddzielnych procesach `fullmag-api` (oraz obok skryptów Python/CLI). Sam stan w pamięci jednego procesu nie chronił GPU przed kolizją z inną zakładką lub skryptem.
   - Kilka ścieżek runtime (`entrypoint.py::_pin_dev_cuda_device`, `compute_node_probe.rs`, `runtime_service_main.rs`, `FemGpuMinimizerExecutionReceipt::validate_identity`) twardo zakładało dokładnie 1 widoczne GPU (`count == 1`, `device_ordinal == 0`), blokując konfiguracje wielokartowe (nawet z dwiema identycznymi kartami tej samej architektury).

## Decyzja

### 1. Jeden kanoniczny model intencji GPU w `ProblemIR` (`GpuResourcesIR`)

Zamiast wprowadzać równoległe pola specyficzne dla UI lub backendu, rozszerzamy istniejące `GpuResourcesIR` (`crates/fullmag-ir/src/compute_resources.rs`, wstecznie kompatybilne z `compute_resources.v1` przez `#[serde(default)]`) o dwie jawne osie:

- **`selection_policy: GpuSelectionPolicyIR`** (domyślnie `auto`):
  - `auto` — zbalansowany, deterministyczny scoring: brak obcej rezerwacji > zgodność architektury CUDA > zapas wolnego VRAM > niskie zewnętrzne obciążenie GPU/pamięci > wyższy compute capability > kanoniczne sortowanie po UUID;
  - `most_free_vram` — priorytet największej wolnej pamięci VRAM (kluczowe dla FEM cuDSS);
  - `least_utilized` — priorytet najniższego obciążenia GPU i użytej pamięci (stacje z kartą wyświetlającą);
  - `highest_compute_capability` — priorytet najnowszej architektury `sm_XX` wśród kwalifikujących się kart.
- **`allocation_mode: GpuAllocationModeIR`** (domyślnie `on_compute`):
  - `on_compute` — opóźniony przydział dopiero na etapie `Compute` (brak blokowania GPU podczas edycji geometrii, materiałów i siatkowania; zwolnienie natychmiast po zakończeniu zadania);
  - `session_reserved` — rezerwacja sesyjna (ekskluzywna dzierżawa GPU od momentu utworzenia sesji lub jawnego żądania rezerwacji aż do zwolnienia, przełączenia na CPU, zastąpienia albo zamknięcia sesji).

Istniejące pola `selector` (`any_compatible | allow_list | required`), `device_uuids`, `devices_per_task` (`== 1` dla pojedynczego procesu) i `vram_per_device_bytes` pozostają kanonicznym słownikiem we wszystkich warstwach (Python, IR, `SceneDocument`, OpenAPI v2, UI).

### 2. Niezmiennik identyfikacji, uczciwości i braku cichego fallbacku

- **Fizyczna tożsamość = kanoniczny UUID (`GPU-...`).** Ordynały CUDA (`0, 1, 2`) są pomocniczą metadaną widoczności w bieżącym procesie; jawne `cuda:<N>` lub `study.gpu(N)` rozwiązuje się do fizycznego UUID przez CUDA Driver API (`legacy_cuda_binding.v1`).
- **Zgodność architektury CUDA (`sm_XX`) sprawdzana jawnie przed wyborem.** Inwentarz GPU zwraca wszystkie fizyczne karty widoczne przez `nvidia-smi` wraz z ich widocznością w `CUDA_VISIBLE_DEVICES` oraz zgodnością z wkompilowanymi celami CUDA (np. `86-real` w DEV). Karty niezgodne architektonicznie (np. `sm_75` przy buildzie `86-real`) są widoczne w UI i Pythonie ze statusem `incompatible_architecture` i czytelnym powodem — silnik `auto` nigdy nie wybiera ich ślepo, a jawne wymuszenie niezgodnej karty kończy się czytelnym błędem fail-closed.
- **Brak cichego fallbacku na CPU.** Wymuszone `device="gpu"` (oraz jawny selektor `required`/`allow_list`) nigdy nie degraduje po cichu do CPU. `auto` zachowuje żądaną intencję oraz powód rozstrzygnięcia w provenance (`GpuSelectionProvenanceIR`).

### 3. Międzyprocesowy rejestr rezerwacji GPU (`GpuReservationRegistry`)

- Rezerwacje sesyjne i biegowe są zapisywane atomowo pod blokadą plikową (`flock` / wyłączny lock systemowy) w kanonicznym storage projektu (`<storage_root>/runtime/gpu-reservations.v1.json`, z bezpiecznym fallbackiem w pamięci w izolowanych testach bez katalogu storage).
- Każdy wpis zawiera: `reservation_id`, `gpu_uuid`, `gpu_name`, `gpu_ordinal_hint`, `owner_kind` (`session | compute_run | python_script`), `owner_id`, `owner_label`, `api_instance_id`, `host_pid`, `boot_id`, `created_at_unix_ms`, `heartbeat_at_unix_ms`, `expires_at_unix_ms`.
- Wygasłe wpisy oraz wpisy potwierdzonych martwych procesów w tej samej przestrzeni PID i po tym samym rozruchu podlegają usunięciu pod blokadą. Przy zastąpieniu lub zamknięciu sesji zwalniamy rezerwację tylko w zakresie jej właściciela, generacji i jawnie przejętych rekordów.
- Rezerwacje z `HostResourceLedger` (aktywne zadania workerów) są łączone w jednym spójnym obrazie z `GpuReservationRegistry`. Kiedy sesja posiadająca własną rezerwację uruchamia `Compute`, jej własna rezerwacja jest bezkolizyjnie promowana/używana (bez konfliktu z samą sobą).

#### Odzyskiwanie po błędzie dostępu do pliku

Zamknięcie sesji i zwolnienie samej rezerwacji są odrębnymi operacjami.
Zamknięcie wymaga potwierdzenia zwolnienia albo trwałego zapisania dokładnych
celów. Jeśli nie uda się wykonać żadnej z tych czynności, sesja pozostaje
otwarta. Zajęta blokada przy ponowieniu dla zamkniętej sesji nie dowodzi
braku wpisu. API zwraca błąd, a sprawdzanie pliku odbywa się poza wątkiem
obsługi żądań. Limit wynosi 250 ms na próbę przejęcia blokady plikowej
zasobu sesji. Lokalny klient Python czeka do 5 s. Harmonogram obliczeń
zachowuje własne ograniczenia czasu.

Żądania GET, PUT i DELETE rezerwacji zachowują wskazaną sesję oraz
obie wersje jej kontekstu również w zadaniu wykonującym operację.
Rozłączenie klienta przed przejęciem blokady przejścia sesji anuluje
oczekiwanie. Po wejściu w sekcję krytyczną to zadanie zachowuje blokadę
do zakończenia zapisu, wycofania lub oznaczenia zaległej operacji.
Kolejna rezerwacja tej samej sesji czeka, aż poprzedni zapis zostanie
rozstrzygnięty. Utrata odpowiedzi wymaga odczytu bieżącego stanu.

Przy `PUT` na tę samą kartę w tej samej generacji sesji rejestr zachowuje
dotychczasowy termin ważności podczas zapisu sceny. Błąd zapisu kończy
żądanie z pierwotnym błędem bez wycofywania odnowienia. Po zatwierdzeniu
sceny lub gdy zapis jest zbędny, rejestr pod blokadą porównuje cały aktywny
rekord z wpisem sprzed zapisu i dopiero wtedy ustawia nowy TTL. Przed
potwierdzeniem API osobno odczytuje aktywne rekordy w zakresie tej sesji
i wymaga dokładnie jednego zgodnego wpisu. Utrata lub zmiana rezerwacji,
także przez odnowienie tego samego identyfikatora, skutkuje HTTP 409.
Komunikat wskazuje, czy zapisano scenę. API nie wybiera wtedy innej karty.

Przy `DELETE /v2/sessions/current/gpu-reservation` ze stanem na dysku
rejestr najpierw identyfikuje dokładne rezerwacje przypisane do danej
generacji oraz jawnie przejęte starsze wpisy. Błąd na tym etapie zachowuje
scenę. Po zatwierdzeniu trybu `on_compute` zwolnienie może się nie udać.
Zwykła ścieżka rejestru zapisuje wtedy listę oczekujących zwolnień v1.
Jeśli nie można nawet pobrać pierwszej próbki transakcji zwalniającej,
proces zapisuje zaobserwowane rekordy do osobnego pliku o unikalnej nazwie
w `<ledger>.session-releases-v1/`. Błąd zapisu tego pliku ma oznaczenie
`gpu_release_not_durable`. API nie potwierdza wówczas zwolnienia.

Tylko transakcja rejestru w Rust pod blokadą może wykonać zwolnienie.
Musi potwierdzić całą tożsamość każdego rekordu wraz z czasem odnowienia.
Chroni to nowszą rezerwację oraz odnowienie tej samej karty. Sam odczyt
statusu sesji nie konsumuje oczekujących operacji. Po błędzie rejestru
inwentarz ma stan `unavailable`. Pusty plik jest uszkodzony. Nowy rejestr
powstaje tylko w razie braku pliku.

Format głównego pliku pozostaje zgodny z v1. Python i starszy Rust nadal
widzą zajętą kartę do czasu skutecznego zwolnienia albo wygaśnięcia.
Przy wycofaniu wersji trzeba zachować obok rejestru oczekujące pliki
do odtworzenia przez obsługującą je wersję. Zabicie procesu między zapisem
sceny a rozpoczęciem zwolnienia pozostaje oknem awarii. Nie ma wspólnej
transakcji dla sceny i pliku rejestru. Weryfikacja obejmuje testy
`gpu_reservation::observation_tests` i `test_gpu_reservation_ledger.py`.

### 4. Kontrakt Resource-First API v2 i Control Room UI

Nowe i rozszerzone trasy API v2 (wszystkie w OpenAPI v2, bez bezpośredniego `fetch()` w komponentach):

- `GET /v2/platform/gpus` (`PlatformGpuInventoryResource`) — pełny inwentarz fizycznych GPU hosta z telemetrią VRAM/utylizacji/temperatury, `compute_capability`, zgodnością wkompilowanych celów CUDA, statusem polityki węzła, aktywnymi rezerwacjami oraz aktualną rekomendacją Smart Auto;
- `POST /v2/platform/gpus/recommend` (`GpuRecommendationRequest` → `GpuRecommendationResource`) — bezstanowy podgląd decyzji silnika wyboru GPU z wyjaśnieniem per karta (wspólne źródło prawdy dla UI i Pythona);
- `GET / PUT / DELETE /v2/sessions/current/gpu-reservation` — odczyt, założenie/zmiana (w tym tryb auto-reserve) i zwolnienie rezerwacji GPU bieżącej sesji, emitujące `resource.batch_changed` przez WebSocket;
- Rozszerzenie `POST /v2/sessions` (`CreateSessionRequest`): wspiera `device: "auto" | "cpu" | "gpu"`, `fem gpu double`, opcjonalne `gpu_selection` (zapisywane w `scene.study.compute_resources` i opcjonalnie rezerwujące GPU przy `allocation_mode: "session_reserved"`);
- Rozszerzenie `GET/PATCH /v2/sessions/current/model/study` o pole `gpu_selection`;
- Rozszerzenie `POST /v2/sessions/current/simulation/commands` (`run | relax | solve`) o opcjonalne jednorazowe nadpisanie etapu compute `gpu_override`;
- Cienki `GET /v2/sessions/current/status` dostaje wyłącznie lekki skrót `gpu_reservation` oraz `resolved_gpu_*` w `run` (bez ciężkich tablic).

### 5. Publiczna powierzchnia Python DSL, CLI i round-trip

- `fm.list_gpus(...)`, `fm.recommend_gpu(...)`, `fm.reserve_gpu(...)` (z menedżerem kontekstu `with fm.reserve_gpu(...) as lease:`),
- `study.gpu(target="auto", *, policy="auto", allocation="on_compute", min_vram_gib=None)` oraz alias `fm.gpu(...)`, zapisujące kanoniczne `ComputeResources(gpu=GpuResources(...))` i eksportowane deterministycznie w `script_builder.py`,
- Rozszerzenie `fm.connect(..., device=None, precision=None, gpu=None, gpu_policy=None, gpu_allocation=None)` i metod `LiveSession` (`list_gpus`, `recommend_gpu`, `reserve_gpu`, `release_gpu`, `gpu_reservation`, `submit(..., gpu_override=...)`),
- Flagi CLI `fullmag --device <auto|cpu|gpu> --gpu <auto|UUID|INDEX|LIST> --gpu-policy <...>` oraz `fullmag runtime gpus [--json]`.

### 6. Zniesienie twardych barier 1-GPU w runtime (z zachowaniem uczciwego statusu toolchaina)

- `docker/all-in-one/entrypoint.py`, `crates/fullmag-runtime-control/src/compute_node_probe.rs`, `crates/fullmag-api/src/runtime_service_main.rs` oraz `crates/fullmag-runner/src/types.rs` (`FemGpuMinimizerExecutionReceipt`) znoszą twarde ograniczenie `count == 1` / `device_ordinal == 0`, umożliwiając równoczesną ekspozycję i wybór wielu zgodnych kart GPU (np. 2× RTX 2080 Ti `sm_75` lub buildy wieloarchitekturowe).
- Obraz zależności `docker/fem-gpu/Dockerfile` (libCEED, HYPRE, MFEM, PETSc) oraz launcher DEV (`scripts/docker_build_control.py`, `docker/all-in-one/backend_dev.py`) wspierają zarówno pojedynczy cel rzeczywisty (`86-real`), jak i kanoniczną, średnikową listę celów rzeczywistych dla hostów heterogenicznych (np. `75-real;86-real` automatycznie wyznaczoną jako unia wykrytych architektur hosta). Gdy operator jawnie zawęzi build DEV do podzbioru architektur (np. `FULLMAG_DEV_CUDA_ARCHITECTURES=86-real`), karty spoza tej listy nadal pozostają jawnie i uczciwie oznaczone jako `incompatible_architecture`.

## Konsekwencje

- Pełna spójność między Pythonem, IR, plannerem, runnerem, schedulerem, API v2, OpenAPI i Control Room UI (zero dryfu round-trip).
- Bezpieczna koegzystencja wielu równoległych sesji i skryptów na stacjach wielokartowych (3+ GPU) oraz przyszłych rigach (5–10 GPU).
- Wszystkie istniejące skrypty bez `gpu` / `compute_resources` zachowują 100% wsteczną zgodność (`on_compute` + `any_compatible` + `auto`).
- Jednorazowe `gpu_override` na etapie Compute nie niszczy zapisanego `ProblemIR`, ale jest jawnie zapisywane w provenance wykonania.

## Obowiązki wdrożeniowe i weryfikacja

- Zmiany w: `crates/fullmag-ir`, `crates/fullmag-plan`, `crates/fullmag-authoring`, `crates/fullmag-runner`, `crates/fullmag-runtime-control`, `crates/fullmag-api`, `crates/fullmag-cli`, `docker/all-in-one/entrypoint.py`, `packages/fullmag-py`, `apps/control-room`, `docs/specs/capability-matrix-v0.md`, `docs/specs/resource-first-control-room-api-v2.md`.
- Regeneracja OpenAPI v2 (`openapi-v2.json`, `openapi-v2-types.ts`, `openapi-v2-client.ts`, `openapi-v2-paths.ts`, Python `client/_generated/*`).
- Testy jednostkowe i kontraktowe: Rust (`fullmag-ir`, `fullmag-plan`, `fullmag-authoring`, `fullmag-runner`, `fullmag-runtime-control`, `fullmag-api`), Python (`pytest` dla DSL, round-trip, discovery, rezerwacji, live client), Frontend (`vitest`, `typecheck`, `lint`, `check:api-hygiene`) oraz weryfikacja live w Docker DEV i przeglądarce (jasny i ciemny motyw, wąski panel).
