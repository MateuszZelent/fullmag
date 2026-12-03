# Projekt wielowarstwowego wyboru i rezerwacji GPU w Fullmag

- **Data:** 2026-12-02
- **ADR:** [`docs/adr/0090-multi-gpu-selection-and-session-reservation.md`](../../adr/0090-multi-gpu-selection-and-session-reservation.md)
- **Branch:** `codex/multi-gpu-selection`

## 1. Intencja i cel produktu

Użytkownicy Fullmag pracują na stacjach z wieloma kartami graficznymi (np. 3 GPU na bieżącym hoście: GPU 0 RTX 3080 `sm_86` 10 GiB + GPU 1 i 2 RTX 2080 Ti `sm_75` 11 GiB) oraz planują produkcyjne obliczenia na wielokartowych rigach (5–10 GPU). System ma umożliwić inteligentny, przejrzysty i bezpieczny wybór GPU we wszystkich warstwach (Python DSL, CLI, IR, planner, runner, scheduler hosta, API v2 i Control Room UI) w dwóch naturalnych trybach cyklu życia:

1. **Przydział na etapie `Compute` (`on_compute`, domyślny):** podczas budowania geometrii, materiałów i siatki sesja nie blokuje GPU. Dopiero w momencie wywołania obliczeń (`solve`/`run`/`relax`) silnik rozmieszczania wybiera najlepszą zgodną i wolną kartę GPU (albo egzekwuje jawnie przypiętą kartę / pulę kart / jednorazowe nadpisanie etapu Compute) i zwalnia ją po zakończeniu obliczeń.
2. **Tryb rezerwacji sesyjnej (`session_reserved`):** przy tworzeniu nowej symulacji/sesji (lub w dowolnym momencie w `Study > Execution` / Compute Popover / Python `fm.connect()` / `fm.reserve_gpu()`) sesja uzyskuje trwałą, dzierżawioną rezerwację fizycznego GPU (konkretnego lub automatycznie dobranego najlepszego wolnego GPU). Inne sesje i skrypty widzą kartę jako zarezerwowaną i automatycznie wybierają inne wolne GPU; własny Compute sesji bezkolizyjnie wykorzystuje tę rezerwację.

## 2. Cele, nie-cele i anty-cele

### Cele
- Jedna kanoniczna reprezentacja intencji wyboru GPU w `ProblemIR` (`compute_resources.gpu`) z pełnym round-tripem Python ↔ `SceneDocument` ↔ IR ↔ eksport skryptu.
- Inteligentny, deterministyczny i wyjaśnialny silnik rekomendacji i wyboru GPU (`Auto / Balanced`, `Most Free VRAM`, `Least Utilized`, `Highest Compute Capability`) uwzględniający: aktywne rezerwacje międzyprocesowe, aktywne zadania `HostResourceLedger`, zgodność architektury CUDA (`sm_XX`), politykę węzła, wolny VRAM i zewnętrzne obciążenie GPU.
- Międzyprocesowy rejestr rezerwacji GPU (`gpu-reservations.v1.json`) z atomową blokadą plikową, TTL/heartbeat i sprzątaniem martwych PID — działający zarówno między wieloma instancjami/zakładkami Control Room (ADR 0069), jak i dla samodzielnych skryptów Python/CLI.
- Pierwszoklasowy, dopracowany UX w Control Room (`NewProblemDialog`, `Study > Execution`, Compute GPU Popover w Topbarze, Status Bar, Engine Dock, Start Screen) oparty o jeden wspólny komponent, tokeny `--fm-*`, wzorce Modern Web Guidance (karty wyboru `<label>` + `:has(:checked)` + `@container`, dostępna walidacja `aria-invalid` + polite live region) i wyłącznie wygenerowany klient OpenAPI v2.

### Nie-cele
- Multi-GPU dla pojedynczego zadania (`devices_per_task > 1`, rozproszony MPI/NCCL) — pozostaje jawnie odrzucany fail-closed w plannerze.
- Przebudowa obrazu bazowego `docker/fem-gpu/Dockerfile` (libCEED multi-arch) w tej zmianie — zachowujemy cache toolchaina, natomiast karty innej architektury są uczciwie raportowane jako `incompatible_architecture`.
- Przebudowa modelu sesji z „Tab = instancja” (ADR 0069) na wiele sesji wykonawczych w jednym API.

### Anty-cele (czego nie wolno zepsuć)
- Zero cichego fallbacku z wymuszonego GPU na CPU lub z przypiętego UUID na inną kartę.
- Zero bezkrytycznego wybierania niekompatybilnej architektury `sm_XX` kończącego się crash'em kernela CUDA.
- Zero osieroconych, wiecznych blokad GPU po awarii procesu lub zamknięciu sesji.
- Zero bezpośrednich wywołań `fetch()` w komponentach React i zero ręcznej edycji wygenerowanych plików OpenAPI.

## 3. Rozważone podejścia architektoniczne

### Podejście A: Prosty indeks `cuda_device_index: int` w sesji i w UI (odrzucone)
- **Wady:** Ordynały CUDA zmieniają się przy `CUDA_VISIBLE_DEVICES` i między procesami; nie pozwala wyrazić puli kart (`allow_list`) ani strategii doboru (`most_free_vram`); dubluje istniejący już w repozytorium `GpuResourcesIR`; nie chroni przed kolizją między instancjami Control Room i skryptami Pythona.

### Podejście B: Pełny centralny daemon GPU jako osobny kontener / usługa sieciowa (odrzucone)
- **Wady:** Łamie kontrakt dokładnie dwóch stałych usług Docker DEV (`backend`, `frontend`) z `AGENTS.md`, komplikuje lokalne skrypty CLI/Python i wprowadza nowy punkt awarii sieciowej.

### Podejście C (wybrane): Kanoniczne `GpuResourcesIR` + wspólny silnik scoringowy w `fullmag-runner` + plikowo-blokowany rejestr rezerwacji w storage + API v2 / Python / UI
- **Zalety:** Buduje dokładnie na istniejących fundamentach Fullmag (`GpuResourcesIR`, `HostResourceLedger`, `cuda_device_identity`, `SceneStudyState.compute_resources`, `script_builder.py`); działa w jednym procesie, między wieloma instancjami Docker DEV (wspólny `/state` / storage) i między samodzielnymi skryptami Pythona; nie dodaje żadnego nowego kontenera; zapewnia jedno deterministyczne źródło prawdy dla rekomendacji i provenance.

## 4. Kontrakt poszczególnych warstw

### 4.1 IR, Authoring i Planner (`crates/fullmag-ir`, `fullmag-authoring`, `fullmag-plan`)
- Rozszerzenie `GpuResourcesIR` o wstecznie kompatybilne pola z `#[serde(default)]`:
  - `selection_policy: GpuSelectionPolicyIR` (`auto | most_free_vram | least_utilized | highest_compute_capability`)
  - `allocation_mode: GpuAllocationModeIR` (`on_compute | session_reserved`)
- Nowa struktura `GpuSelectionProvenanceIR` w `ProvenancePlanIR` oraz pola `gpu_device_index: Option<i32>` i `gpu_device_uuid: Option<String>` w `FdmPlanIR` i `FemPlanIR`.
- `crates/fullmag-plan/src/compute_resources.rs`: dopuszczenie pojedynczego GPU (`devices_per_task == 1`) z walidacją zgodności `device != cpu`; utrzymanie fail-closed dla `target != Local`, `parallelism != SingleProcess`, `devices_per_task > 1`, rezerwacji RAM/scratch, `placement != Balanced` oraz nieegzekwowanej polityki affinity CPU.
- `crates/fullmag-runner/src/capabilities.rs`: rozszerzenie `scratch_authoring_capabilities` o `("fem", "gpu", "double")` oraz `("fdm"|"fem", "auto", "double")`.

### 4.2 Inwentarz, inteligentny selektor i rejestr rezerwacji (`crates/fullmag-runner`, `fullmag-runtime-control`)
- `gpu_inventory.rs`: łączy `nvidia-smi` (wszystkie fizyczne karty hosta), CUDA Driver API (widoczność ordynałów i UUID w procesie), wkompilowane cele architektur CUDA (`FULLMAG_DEV_CUDA_ARCHITECTURES` / `FULLMAG_CUDA_ARCHITECTURES` / build info), politykę `NodePolicy` i aktywne rezerwacje.
- `gpu_selector.rs`: czysta, deterministyczna funkcja `select_gpu()` i `evaluate_gpu_candidates()` oceniająca każdą kartę (twarde filtry + punktacja strategii + deterministyczny tie-break + ludzki `selection_reason`).
- `gpu_reservations.rs`: atomowy plikowo-blokowany rejestr `gpu-reservations.v1.json` z operacjami `list_active`, `reserve`, `renew`, `release`, `release_by_owner`, `prune_expired` oraz strażnikiem RAII `ScopedGpuReservation` dla biegów in-process.
- Integracja w `solver_runtime/selection.rs`, `dispatch.rs`, `types.rs` (`ExecutionProvenance`, fix `FemGpuMinimizerExecutionReceipt`), `host_runtime.rs` (`gpu_request_matches_placement` obsługuje `GpuResourcesIR` + sprawdza rezerwacje obcych sesji), `accepted_scheduler_main.rs` (ranking ofert GPU wg scoringu), `compute_node_probe.rs`, `runtime_service_main.rs` oraz `docker/all-in-one/entrypoint.py` (zdjęcie sztucznego błędu `len(matches) != 1`).

### 4.3 API v2 i OpenAPI (`crates/fullmag-api`)
- `GET /v2/platform/gpus`
- `POST /v2/platform/gpus/recommend`
- `GET /v2/sessions/current/gpu-reservation`, `PUT /v2/sessions/current/gpu-reservation`, `DELETE /v2/sessions/current/gpu-reservation`
- Rozszerzenie `POST /v2/sessions`, `GET/PATCH /v2/sessions/current/model/study`, `POST /v2/sessions/current/simulation/commands` (`gpu_override`), cienki `GET /v2/sessions/current/status` (`gpu_reservation` + `run.resolved_gpu_*`).
- Automatyczne zwalnianie rezerwacji sesyjnej przy `replace_current` / `reset_current_live_session_resources` oraz okresowy heartbeat dla aktywnej sesji.

### 4.4 Python DSL, Live Client, Script Export i CLI (`packages/fullmag-py`, `crates/fullmag-cli`)
- Nowy moduł `packages/fullmag-py/src/fullmag/gpu.py` (eksportowany w `fullmag.__init__`): `GpuDeviceInfo`, `GpuRecommendation`, `GpuReservationLease`, `list_gpus()`, `recommend_gpu()`, `reserve_gpu()`.
- Rozszerzenie `GpuResources` o `selection_policy` i `allocation_mode`.
- Nowa metoda `StudyBuilder.gpu(...)` oraz `fm.gpu(...)` zapisująca kanoniczne `ComputeResources(gpu=GpuResources(...))` i odtwarzana w `scene_document.py` + `script_builder.py`.
- Rozszerzenie `fm.connect(...)`, `LiveSession` i wygenerowanego `Client` o opcje GPU i rezerwacji.
- Rozszerzenie `fullmag-cli`: `--device`, `--gpu`, `--gpu-policy` oraz `fullmag runtime gpus [--json]`.

### 4.5 Control Room UI (`apps/control-room`)
- Regeneracja OpenAPI v2 (`pnpm generate:api` / `just docker-dev-codegen`), aktualizacja fasad `ControlRoomApi` (`platform.gpus`, `platform.recommendGpu`, `sessions.create`, `sessions.current.gpuReservation` / `reserveGpu` / `releaseGpu`), resource hooks (`usePlatformGpuInventoryResource`, `useSessionGpuReservationResource`) i inwalidacji WS.
- Współdzielone komponenty w `src/shared/compute/`: `GpuTargetPicker` (tryby `Auto (Smart)` / `Specific GPU` / `GPU Pool`, wybór strategii, karty wyboru z paskiem VRAM, obciążeniem, `sm_XX`, zgodnością i statusem rezerwacji) oraz `GpuAllocationModeControl` (`On Compute` vs `Reserve for Session`).
- Integracja w: `NewProblemDialog`, `StudyExecutionSpec` (w jednym szablonie `InspectorTemplate`), Topbar `ComputeGpuPopover` (szybki wybór/nadpisanie na etapie Compute + podgląd/toggle rezerwacji), `StatusBarModule`, `FooterDiagnostics` (Engine Dock) i `StartScreen` (`ComputeEnvironmentWidget`).

## 5. Przypadki brzegowe i wymagane testy
1. Heterogeniczny host (np. `sm_86` + 2× `sm_75` przy buildzie `86-real`): `auto` wybiera wyłącznie zgodną `sm_86`, karty `sm_75` mają jasny status `incompatible_architecture`, jawne wymuszenie `sm_75` zawodzi fail-closed bez fallbacku CPU.
2. Konflikt rezerwacji między dwiema sesjami: Sesja A rezerwuje GPU 0; Sesja B z `auto` automatycznie dostaje GPU 1; Sesja B z jawnym `required(GPU 0)` dostaje `409 gpu_reservation_conflict` z nazwą właściciela; zastąpienie/zamknięcie Sesji A natychmiast zwalnia GPU 0.
3. Wygasła rezerwacja lub martwy PID procesu Python: automatycznie sprzątana pod lockiem plikowym, karta wraca do puli.
4. Promocja własnej rezerwacji: Sesja A posiadająca rezerwację GPU 0 uruchamia Compute bez konfliktu z własną rezerwacją.
5. Round-trip Python ↔ `SceneDocument` ↔ `ProblemIR` ↔ eksport skryptu dla wszystkich trybów (`any_compatible`, `allow_list`, `required`, `selection_policy`, `allocation_mode`, `min_vram_gib`).
