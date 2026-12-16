# Specyfikacja: MicroLab Remote Engine (sesje hybrydowe Local-UI + Remote PCSS Compute) v1

**Status:** wdrożenie v1 (`antigravity/remote-engine-hybrid-20261216`)  
**Powiązane kontrakty:** [microlab-account-v1.md](microlab-account-v1.md), [resource-first-control-room-api-v2.md](resource-first-control-room-api-v2.md), [capability-matrix-v0.md](capability-matrix-v0.md)

## 1. Cel i model pracy

Tryb **Remote Engine** oddziela lokalną pracę interaktywną w Control Room (viewport 3D, budowa geometrii, materiały, fizyka, analiza wykresów, projekt `.fms`) od ciężkich obliczeń uruchamianych w PCSS/MicroLab w trybie headless (`mode: "remote-controlled"`).

- Lokalny UI nigdy nie blokuje się w oczekiwaniu na kolejkę Slurm.
- Wszystkie funkcje zdalne są ściśle **opt-in**: są ukryte i zablokowane (fail-closed), dopóki użytkownik nie włączy `Enable MicroLab` w Settings i nie zaloguje się na swoje konto MicroLab.
- Konfiguracja silnika obliczeniowego znajduje się w dedykowanym modalu **`Simulation → Compute Engine…`** (`Ctrl+Shift+E`), a nie jako rozbudowane kontrolki w głównym pasku narzędzi; w nagłówku pozostaje wyłącznie kompaktowy wskaźnik stanu otwierający ten modal.

## 2. Dwa tryby alokacji zdalnej PCSS

1. **PCSS Reserved Engine (`30 min – 7 dni`, `00:30:00` – `168:00:00`)**
   - Rezerwuje stały, ciepły worker headless (`mode: "remote-controlled"`) na wybrany przedział czasu (od 30 minut do 7 dni / 10080 minut).
   - Może być podpięty do aktywnego projektu `.fms`, odpięty (`detach`) i przepięty do innego projektu (`attach`) bez zwalniania alokacji Slurm (z izolacją danych per `project_id` / `run_id`).
   - Utrzymuje pamięć podręczną plików wejściowych po `SHA-256` (delta-sync — pliki już obecne na workerze nie są ponownie wysyłane).
   - Obsługuje bezpiecznik bezczynności (`idle_auto_release_minutes`) oraz natychmiastowe zwolnienie (`release`) w celu oszczędzania godzin grantowych.
   - Dla rezerwacji wielogodzinnych/wielodniowych (`> 8 h`) wspiera ciche odświeżanie JWT z lokalnego zaszyfrowanego skarbca hosta (`cli-token-v1.enc` w `device.rs`); brak zapisanego tokenu hosta generuje jawne ostrzeżenie preflight.
2. **PCSS Per-Compute / Pool**
   - Każde uruchomienie tworzy niemutowalny snapshot etapu, dzięki czemu lokalny edytor pozostaje natychmiast wolny do dalszej pracy i kolejkowania kolejnych wariantów.
   - Zwalnia zasób Slurm natychmiast po zakończeniu etapu (zero marnowanych godzin grantowych między obliczeniami).
   - Dla etapów oznaczonych `supports_pool: true` obsługuje równoległą pulę `N` workerów (`1..=32`) przez współdzielony sterownik `PoolControlDriver`.

## 3. Kanoniczny katalog 19 typów etapów (`ComputeStageRoutingCatalog`)

Macierz routingu etapów jest sterowana schematem z jednego źródła prawdy w Rust (`GET /v2/platform/microlab/remote-engine/catalog`), eksportowanego przez OpenAPI v2 do TypeScript oraz odwzorowanego w Python DSL (`packages/fullmag-py/src/fullmag/live/remote_engine.py`).

### 3.1. 19 typów etapów obliczeniowych (4 rodziny)

1. **Domena, siatka i solvery pomocnicze (`domain_mesh_aux`)**:
   - `mesh` — budowa siatki FEM (Gmsh/TET) lub siatki FDM (`supports_pool: false`)
   - `antenna_field_solve` — solver pól przewodników V/J/H (`supports_pool: false`)
   - `compute_fields` — materializacja pól efektywnych i wielkości obserwowalnych (`supports_pool: false`)
   - `compute_energies` — ewaluacja składników energii (`supports_pool: false`)
2. **Równowaga i dynamika czasowa (`equilibrium_time`)**:
   - `relax` — relaksacja magnetyzacji (`supports_pool: false`)
   - `run` — ewolucja czasowa LLG / STT / SOT / impulsy RF (`supports_pool: false`)
   - `fft_response` — analiza odpowiedzi FFT z trajektorii czasowej (`supports_pool: false`)
3. **Analiza widmowa, modalna i nieliniowa (`spectral_modal_nonlinear`)**:
   - `eigenmodes` — solver modów własnych (`supports_pool: true`)
   - `frequency_response` — liniowa odpowiedź częstotliwościowa / FMR (`supports_pool: true`)
   - `nonlinear_frequency_response` — nieliniowa odpowiedź częstotliwościowa / PALC (`supports_pool: true`)
   - `nonlinear_dispersion` — nieliniowa dyspersja fal spinowych (`supports_pool: true`)
   - `floquet_stability` — analiza stabilności Floqueta (`supports_pool: true`)
   - `dispersive_nep` — nieliniowy problem własny z dyspersją (`supports_pool: true`)
   - `nonlinear_auto_oscillator` — nieliniowy auto-oscylator (`supports_pool: true`)
4. **Pętle parametryczne i makra (`sweeps_macro`)**:
   - `hysteresis` — pętla histerezy / sekwencyjny sweep pola (`supports_pool: false`, sekwencyjny)
   - `iv_sweep` — charakterystyka I–V (`supports_pool: true`)
   - `bias_current_sweep` — sweep prądu polaryzacji (`supports_pool: true`)
   - `rf_frequency_sweep` — sweep częstotliwości RF (`supports_pool: true`)
   - `parameter_sweep` — ogólny sweep wieloparametrowy (`supports_pool: true`)

### 3.2. 14 węzłów konfiguracyjnych / I/O pipeline'u

Węzły z `StudyPrimitiveStageKind::is_pipeline_input_configuration()` oraz węzły I/O/urządzenia (`set_field`, `set_current`, `set_transport_current`, `set_spin_torque_enabled`, `add_field_drive`, `add_mask_field_drive`, `update_mask_field_drive`, `remove_field_drive`, `table_autosave`, `autosave`, `change_device`, `save_state`, `load_state`, `export`) nie są samodzielnymi zadaniami obliczeniowymi — automatycznie podążają za etapem obliczeniowym, który konfigurują. Testy jednostkowe Rust wymuszają 100% pokrycia `StudyPrimitiveStageKind::ALL`.

## 4. Przekazywanie danych, spójność i bezpieczeństwo

1. **Spójność numeracji węzłów FEM (`Local Mesh → Remote Solve`)**: wymagany kontrakt automatycznego handoffu to gotowy plik `.msh` wraz z `mesh_content_sha256` oraz `node_indexing_sha256`; solver ma użyć tej siatki bez ponownego uruchamiania Gmsha. **Tego handoffu jeszcze nie ma w koordynatorze Remote Engine.** Plan z etapem `local` jest zablokowany, a uruchomienie zwraca `remote_engine_local_stage_unavailable` przed wysłaniem jakiegokolwiek etapu do PCSS. Sam `checkpoint.json` nie dowodzi wykonania meshera. Tymczasowo wykonaj etap w lokalnym workspace i zgłoś wyłącznie etapy zdalne, deklarując potrzebne pliki jako wejścia i wskazując je jawnie w skrypcie zdalnym. Koordynator nie weryfikuje w tej ścieżce, czy skrypt rzeczywiście użył zadeklarowanej siatki.
2. **Brak „bouncingu” przez łącze domowe (`Remote k → Remote k+1`)**: dwa kolejne etapy na tej samej rezerwacji `pcss_reserved` mają `0 B` transferu przez host lokalny; między różnymi workerami `pcss_per_compute` w tym samym projekcie PCSS plan używa wspólnego CAS na PCSS Lustre scratch (`.fullmag_cas/<sha256>`).
3. **Fail-closed dla linii GPU**: wymuszone `requested_device = "gpu"` odrzuca partycje CPU (`proxima-cpu`, `standard`) bez cichego fallbacku; `auto` zachowuje jawnie `requested` i `resolved` w provenance.
4. **Granica trwałości (`.fms` vs stan lokalny hosta)**:
   - Przenośny `.fms` i kanoniczny eksport Python zawierają wyłącznie abstrakcyjny routing etapów (`StageRoutingPolicy`) i skróty `SHA-256` zasobów wejściowych — zero tokenów, Slurm ID ani ID grantów. Otwarcie `.fms` bez włączonego MicroLaba degraduje czysto do wykonania lokalnego.
   - Stan maszynowy (aktywne rezerwacje, lokalne ścieżki wyjściowe, manifest cache `SHA-256`, dziennik runów i checkpointów etapów) jest zapisywany atomowo w katalogu stanu użytkownika (`FULLMAG_WORKSPACE_STATE_DIR` / `fullmag_workspace::state_dir()`) z uprawnieniami `0o600`, bez tokenów bearer workerów.
5. **Polityki pobierania wyników (`.zarr`)**:
   - `smart_sync` (domyślna): automatycznie pobiera lekkie tabele, widma, krzywe, logi oraz stan wymagany przez kolejny etap lokalny; ciężkie snapshoty pól 3D dociągane są na żądanie lub w tle.
   - `full_mirror`: pełna kopia wszystkich artefaktów `.zarr` do `<output_directory>/<run_id>/stage_<k>/`.
   - `metadata_only`: tylko metadane, logi i manifesty plików z pełnym pobieraniem na żądanie.
6. **Checkpointy na granicach etapów**: każdy ukończony etap zapisuje `checkpoint.json` + zweryfikowane pliki w `<output_directory>/<run_id>/stage_<k>/`; błąd etapu $k$ (`TIMEOUT`, `NODE_FAIL`, przerwanie połączenia) pozwala na wznowienie (`resume_from_failed_stage`) od etapu $k$ bez powtarzania wcześniejszych etapów.

## 5. Kontrakt API v2 (OpenAPI)

Wszystkie trasy działają pod `/v2/platform/microlab/remote-engine/*` z nagłówkiem `Cache-Control: no-store` i confinementem ścieżek lokalnych do dozwolonych katalogów danych użytkownika:

- `GET /v2/platform/microlab/remote-engine/catalog` — kanoniczny katalog 19 typów etapów + 14 węzłów konfiguracji pipeline'u (dostępny również w trybie lokalnym).
- `GET /v2/platform/microlab/remote-engine/state` — stan koordynatora: aktywna polityka, aktywne rezerwacje, historia runów hybrydowych, statystyki cache `SHA-256`, wynik preflight JWT oraz kanoniczny snippet Python DSL.
- `PUT /v2/platform/microlab/remote-engine/policy` — walidacja i zapis `RemoteEnginePolicy`.
- `POST /v2/platform/microlab/remote-engine/reservations` — utworzenie rezerwacji `Reserved Engine` (`30 min – 7 dni`).
- `POST /v2/platform/microlab/remote-engine/reservations/{reservation_id}/control` — operacje `attach`, `detach`, `release`, `sync_assets`.
- `POST /v2/platform/microlab/remote-engine/plan` — wyliczenie planu wykonania DAG, handoffów między etapami, estymacji transferu i ostrzeżeń preflight.
- `POST /v2/platform/microlab/remote-engine/runs` — uruchomienie wieloetapowego runu hybrydowego.
- `GET /v2/platform/microlab/remote-engine/runs/{run_id}` — szczegóły runu hybrydowego (etapy, handoffy, wyniki, provenance).
- `POST /v2/platform/microlab/remote-engine/runs/{run_id}/control` — operacje `cancel` oraz `resume_from_failed_stage`.
