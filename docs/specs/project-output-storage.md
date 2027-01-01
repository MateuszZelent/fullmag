# Katalogi i format danych projektu

Data: 04.10.2026. Kontrakt wspólny dla Control Room i publicznego Python DSL.
Stan dowodów: implementacja w toku; bramki wymienione poniżej muszą mieć aktualne wyniki.

## Ustawienia kanoniczne

`OutputStorage` jest polityką zapisu, a nie modułem fizyki. `study.storage(...)` zapisuje ją
w `SceneDocument.study.output_storage` oraz `ProblemIR.problem_meta.runtime_metadata.output_storage`.
Eksport skryptu i ponowny import zachowują wszystkie pola.

| Pole | Znaczenie | Domyślna wartość |
|---|---|---|
| `output_dir` | Katalog wyników, względny do skryptu albo absolutny | Obok skryptu: `skrypt.zarr` |
| `temp_dir` | Katalog nadrzędny prywatnych danych tymczasowych | `.fullmag-tmp` obok katalogu wyników |
| `data_format` | Format tablic pól i tabel etapów | `zarr`; `h5` normalizowane do `hdf5` |
| `cleanup` | Usuwanie prywatnego tmp po zakończonym wykonaniu | `on_success`; również `always`, `never` |
| `existing_output` | Policy for an existing result | `timestamp` (default), `error`, or `continue` (headless FEM only) |

Ścieżki nie mogą być puste, zawierać NUL ani komponentu `..`. UI wymaga ścieżek absolutnych
na hoście backendu. Runtime dodatkowo odmawia dowiązań i Windows junction/reparse points
w ścieżkach objętych własnością i sprzątaniem. Wybrany przez użytkownika katalog nadrzędny
nigdy nie jest celem rekursywnego usunięcia.

## UI i baza ustawień

`GET /v2/platform/output-storage` zwraca `output_parent`, nullable `temp_parent`, format,
cleanup, collision policy oraz rzeczywiste `supported_formats` i przyczynę braku HDF5.
`PUT` zapisuje defaults w istniejącym SQLite workspace (`output_storage.defaults.v1`).
Brak wcześniejszego wpisu daje projekty pod skonfigurowanym storage hosta, a w instalacji
samodzielnej pod użytkownikowym katalogiem stanu Fullmag. Błąd lub read-only bazy jest
jawnym błędem; nie zastępuje się zapisu pamięcią procesu ani localStorage.

Nowa symulacja otrzymuje edytowalną nazwę, folder z nazwą i czasem utworzenia,
konkretny katalog wyników i temp. Podgląd pokazuje skuteczne ścieżki.
Formularz przekazuje politykę w `POST /v2/sessions`; opcjonalnie zapamiętuje defaults
po ACK. Błąd późniejszego zapisu defaults/archiwum nie uruchamia ponownego tworzenia sesji.
Zastąpienie aktywnej symulacji albo dirty dokumentu wymaga jawnego zaznaczenia potwierdzenia.
Natywny wybór katalogu jest osobnym adapterem desktopu; przeglądarka wpisuje ścieżkę hosta.

### Run z UI bez podanego katalogu i historia wyników

Pojedynczy Solve i batch stosują tę samą regułę. Gdy projekt nie ma `OutputStorage` albo
`output_dir`, API przed przyjęciem runu wpisuje do `ProblemIR` ścieżkę
`<output_parent>/<nazwa>.zarr` (`.results` dla HDF5). Nazwą jest basename skryptu, a bez
skryptu nazwa sceny. Ścieżka względna bez katalogu źródłowego jest liczona od `output_parent`.
Worker i odzyskiwanie czytają ścieżkę z przyjętego wejścia, więc późniejsza zmiana defaults
jej nie przesuwa. Wyniki nowych runów nie trafiają do magazynu sesji. Fallback
`<store>/project-results` pozostaje wyłącznie dla runów przyjętych wcześniej. Etap z zapisem
`txt` bez polityki projektu zachowuje dotychczasową trasę, bo katalog wyników nie ma tego formatu.
Gdy bazy użytkownika nie da się odczytać, używany jest wbudowany `output_parent` z ostrzeżeniem w logu.

Po zapisaniu końcowego `fullmag-run.json` worker dopisuje katalog do `workspace.db` jako
`result`, także dla runu nieudanego lub anulowanego. API dodaje miniaturę: zrzut widoku 3D
z przeglądarki albo render geometrii. Późniejszy zrzut zastępuje ją tylko dla tego samego runu
i niezmienionej geometrii. Oba zapisy są pomocnicze: ich błąd trafia do logu i nie zmienia
statusu runu ani opublikowanych danych.

Dokument projektu `.fms` zachowuje scenę, skrypt i politykę, a nie zastępuje katalogu
wyników. Nowy dokument jest przygotowywany w pamięci po utworzeniu sesji; jego trwały Save
pozostaje osobną czynnością użytkownika.

## Python i CLI

```python
import fullmag as fm

study = fm.study()
study.storage(fm.OutputStorage(
    output_dir="wyniki.zarr",
    temp_dir="tmp",
    data_format="zarr",
    cleanup="on_success",
    existing_output="timestamp",
))
```

Skrypt, który żąda zapisu, umieszcza pierwsze wykonanie w `skrypt.zarr`
w katalogu skryptu. Ponowne wykonanie nie kasuje poprzednich danych: wybiera świeżą nazwę
z identyfikatorem wykonania albo zatrzymuje się przy `existing_output="error"`.
Dla HDF5 bez jawnej ścieżki używa katalogu `skrypt.results`; faktyczne pliki etapów mają
rozszerzenie `.h5`. Flagi `--output-dir`, `--temp-dir`, `--data-format`, `--temp-cleanup`
i `--existing-output` mają pierwszeństwo przed polityką skryptu, a ta przed defaults.
W notebooku/REPL bez pliku źródłowego punktem odniesienia jest bieżący katalog.

Bezpośrednie obniżanie dokumentu sceny do ProblemIR nie ma oryginalnego pliku
źródłowego. Techniczny `scene_document.py` używany do odtworzenia DSL nie może
ustalać nazwy katalogu wyników. Ta trasa zachowuje `output_storage_source_dir`,
lecz pomija `output_storage_source_stem`; istniejący konsument Python-core
wybiera wtedy bezpieczny komponent z nazwy modelu przez `storage_slug`. Jawne
`output_storage.output_dir` zachowuje pierwszeństwo. Skrypt wczytany z pliku
nadal zachowuje własny basename. Kontrole porównujące fizyczne IR wyłączają
różnice źródłowego basename dopiero po osobnym sprawdzeniu tego kontraktu.

Requested policy pozostaje niezmieniona w `output_storage`. `resolved_output_storage`
rejestruje pełne skuteczne ścieżki, prywatny tmp, format i identyfikator wykonania;
`output_storage_source_dir` wyjaśnia bazę ścieżek względnych. Nie używa się zmiany globalnych
zmiennych `TMPDIR`/`TEMP` do sterowania równoległymi wykonaniami w procesie Pythona.

### Continue a headless FEM script

Set the policy **before the first run**. Use the same result path on each launch.

```python
study.storage(data_format="zarr", existing_output="continue")
```

The native CLI also accepts `--headless --existing-output continue`. In Docker
DEV, use a single rank and pass a stable `--output-dir` on the writable result
mount. Do not combine it with `--output-group`. That option reserves a fresh
directory for each launch and sets `--existing-output error`. A launch with
more than one MPI process is refused. The UI, the Python execution helper and
`--checkpoint-only` do not start a continuation.

The inputs that must not change include the shared mesh or geometry and the
values in the `--initial-magnetization-state` file.

Use one P1 FP64 LLG time stage with physical-time Zarr tables or magnetization
fields. LLB does not support continuation. A completed uncoupled FEM
relaxation without currents can precede the LLG stage. It must use P1
magnetization and any method except `tangent_newton`. If the relaxation has an
autosave policy, set `format="zarr"` and `layout="separate"` in it; the default
`continuous` layout is refused. Use separate targets for the two stages. Both
stages save to `results` if the script names no target, and the
CLI refuses that before the first stage starts. Vortex diagnostics cannot resume. See [the state and solver limits](../physics/interactive-observation-and-restart-semantics.md).

The runner saves the first nonterminal accepted step and then checks for
a new checkpoint every 60 seconds of wall time. A managed stop request
during the time stage asks the runner to save at an accepted step. After
a crash, the runner uses a verified checkpoint. It can repeat work after
that step. If no checkpoint exists yet, it starts again. It reuses a
verified completed relaxation. When a retry reuses this state, the equilibrium
certificate for antenna analysis stays in `artifacts/antenna/accepted_equilibria/`
of the attempt that ran the relaxation.

If the CLI refuses the first launch before it saves a checkpoint or a
completed relaxation, correct the inputs and use the same output path.
The next launch starts in a new sibling directory. The CLI keeps the
previous files. It checks both the latest attempt and its fallback for
saved state before it accepts a different request.

Keep the original directory, its hidden recovery files and its sibling
attempts together. A retry writes a new sibling. The CLI prints its path.
A completed result returns without another solve. To reuse saved state,
keep the same build, solver, mesh, physical inputs, sampling, end time and
device, including the GPU UUID. To extend the run, select a new output and supply an explicit
initial state. A live writer, incompatible inputs or damaged required
data stop the retry.

In `artifacts/metadata.json`, `solver_resume.step` identifies the last
accepted step from the previous attempt. On repeated restarts,
`earlier_restart_steps` lists the older boundaries. The native transfer
and representation counters start again after each boundary. An empty
device cache can require another field evaluation on the first new step.
The trace includes that cost. For CPU Robin and Dirichlet solves, each
checkpoint also stores the full scalar potential and a reusable RK23
derivative when available. Budget one FP64 value per potential degree
of freedom and up to three more per magnetization node.

Before device selection, the CLI checks space for two slots and a temporary
replacement. Each slot allows 8 MiB for control data and 24 bytes per P1
magnetization node. For Poisson, add 8 bytes per potential degree of freedom
and, for RK23, 24 bytes per magnetization node. On tetrahedral meshes the P2
potential count includes all vertices and edges, also in air. The estimate
can count shared edges and faces more than once on mixed meshes. Keep extra
space for the new result and the replay of the saved data.

### Zapis tylko magnetyzacji z wybranego etapu

Skrypt FDM z etapami Run/Relax może zapisać jeden pełny stan magnetyzacji po
zakończeniu etapu. Umieść `study.stages.add_save_state(artifact_name="pre-pulse",
format="zarr", dataset="values")` między ostatnim etapem bez prądu a włączeniem
impulsu. Włącz tryb zapisu przy uruchomieniu.

```sh
fullmag skrypt.py --headless --checkpoint-only --existing-output error
```

Katalog wyników zawiera `artifacts/states/pre-pulse.zarr.zip` i metadane przebiegu.
Pola czasowe, tabele i automatyczne eksporty stanu początkowego i końcowego są
wyłączone. Tryb odrzuca jawne harmonogramy zapisu. Lokalizację można ustawić
flagą `--output-dir`. Zapisany stan można wczytać przy użyciu
`fm.init.load_magnetization(path, dataset="values")`. Plik zawiera wektory
magnetyzacji i nie zawiera historii integratora.

### Skrypt bez żądania zapisu

Zwykły Run/Relax bez `save`, `tableautosave`, `autosave`, zapisu stanu ani
analizy niczego nie zostawia na dysku, także gdy skrypt ustawia katalog przez
`study.storage(output_dir=...)`. Uruchomienie `--headless` bez flag
`--output-dir` i `--temp-dir` dostaje prywatny katalog roboczy: w `/dev/shm`
albo w systemowym katalogu tymczasowym, gdy jest tam co najmniej 8 GiB wolnego
miejsca, w innym razie obok skryptu. Fullmag usuwa go po zakończeniu, także po
błędzie, i wypisuje, że wyniki nie zostały zapisane. Zabicie procesu (`SIGKILL`) może
zostawić katalog `fullmag-unsaved-*`. Uruchomienie z Control Room zachowuje
katalog wyników, bo użytkownik może zażądać zapisu w trakcie sesji. Badania
modalne, odpowiedź częstotliwościowa, histereza i analizy anten same są
żądaniem wyniku i zapisują go jak dotąd.

## Format i próbkowanie

Wybrany format steruje istniejącymi writerami `StageAutosaveIR`: Zarr zapisuje tablice
Zarr v2, HDF5 zapisuje rzeczywiste datasety HDF5. HDF5 wymaga skompilowanej możliwości
`stage-autosave-hdf5`; backend bez tej funkcji odmawia przed wykonaniem, a UI wyłącza opcję.
Nie interpretuje się rozszerzenia katalogu jako dowodu formatu danych.

Jawna polityka autosave zachowuje schemat, cadence i target. Konflikt jej formatu
z formatem projektu jest błędem. Etap time evolution/relaxation dostaje primary writer
tylko wtedy, gdy skrypt żąda pola albo tabeli; zachowuje on ich cadence. Fullmag nie
dodaje własnych pól, tabel ani cadence. Samo `study.storage(...)` wybiera format
i katalog, lecz niczego nie zapisuje. Relaksacja nie ma zegara fizycznego, więc pola
żądane przez `save` zapisuje co 100 przyjętych kroków. Nie zmienia to
kroku integratora, warunku stop ani jednostek obserwabli. Domyślny format danych nie
ustanawia nowego zegara próbkowania dla eigensolve, frequency response ani hysteresis;
pozostają ich odrębne kontrakty. Metadane, logi i zgodnościowe JSON/CSV nadal mogą
współistnieć z tablicami naukowymi.

### Liczba plików

Liczba plików nie rośnie z liczbą zapisanych próbek:

- Pole trafia do jednej tablicy etapu. Zarr grupuje próbki w chunkach do 16 MiB
  (najwyżej 4096 próbek), HDF5 trzyma cały etap w jednym pliku `.h5`. Osobny plik
  na próbkę powstaje tylko po jawnym `FULLMAG_ARTIFACT_FIELD_STORAGE=json|zarr`
  oraz dla formatów i pól, których tablica etapu nie obsługuje: tekst, finite-k,
  quasistatyczne `u`, pola transportu i pola o różnych cadence.
- Końcowy stan etapu trafia do tablicy żądanego pola także wtedy, gdy czas końca nie
  leży na siatce cadence. Dotyczy to jawnego `save`, a nie etapów bez żądań zapisu.
- Bufory trafiają na dysk co 30 s, po zapełnieniu chunka i na końcu etapu.
  Nagłe zabicie procesu traci najwyżej ostatni nieopróżniony bufor.
- Checkpoint odzyskiwania solvera powstaje najwyżej co 60 s i zastępuje poprzedni.
  Heartbeat workera trafia do dziennika najwyżej co 60 s.
- Pola zaakceptowanych badań UI mają obiekty CAS po 8 MiB, a historia skalarów
  strony po 4096 wierszy. Czytniki przyjmują też mniejsze, starsze porcje.
- Pliki `accepted-observable-*.f64le` znikają po opublikowaniu pól w CAS.

## Worker, publikacja i sprzątanie

CLI/Python rezerwuje nowy katalog wyników atomowo. Worker zaakceptowanego badania UI
zachowuje prywatny katalog attempt, immutable receipts i CAS jako źródło prawdy.
W wybranym katalogu projektu grupuje wyniki według `run_id` i etapu/ownership epoch.
Writer zapisuje do prywatnego tmp; po zakończeniu i dołączeniu writerów publikuje
finalne pliki przez create-new i sync, przed trwałym potwierdzeniem ukończenia workera.
Odłożone lub utracone potwierdzenie nie upoważnia do ponownego uruchomienia solvera. Błąd przygotowania storage po rezerwacji prywatnej próby zapisuje immutable `worker_prelaunch_failed.v1.json` z dokładną identity; recovery rozpoznaje go jako znany błąd przed uruchomieniem solvera.

Prywatny tmp ma nieprzewidywalny token, marker własności i ograniczony dostęp: Unix mode `0700`, a na Windows chroniony DACL dla właściciela oraz SYSTEM. Preflight nie tworzy katalogów i porównuje ścieżki po normalizacji komponentów oraz istniejących prefiksów. Sprzątanie sprawdza pełną
kanoniczną ścieżkę, bezpośredniego parenta, run ID, marker, active reservation oraz brak
reparse points w całym drzewie. `on_success` zachowuje tmp po błędzie/anulowaniu;
`always` usuwa go po obserwowanym zakończeniu również z błędem; `never` zachowuje.
Przerwany lub niejednoznaczny proces pozostawia tmp do rozpoznania, także przy `always`.
Wyniki, logi, CAS i katalog nadrzędny nigdy nie są usuwane przez cleanup tmp.

## Mapa implementacji i bramki

- `packages/fullmag-py/src/fullmag/model/output_storage.py`, `world.py` oraz runtime
  projection: publiczny model, skrypt i Python/SceneDocument/IR round-trip.
- `crates/fullmag-ir/src/output_storage.rs` i `fullmag-authoring`: typowana polityka i walidacja.
- `crates/fullmag-runner/src/project_storage.rs`: rezerwacja, resolved receipt, lifecycle tmp,
  format i publikacja. `fullmag-cli` i `fullmag-py-core`: właściciele wykonania.
- `crates/fullmag-api/src/router_v2/handlers/platform/output_storage.rs`: SQLite defaults;
  `accepted_project_storage.rs`: wyjście workera z zachowaniem immutable attempt.
- `apps/control-room/src/kernel/layout/NewProblemDialog.tsx`, typed facade i resource hook:
  formularz, podgląd i stany ACK/błędów. `apps/desktop`: picker katalogu.

Wymagane dowody: interpreted Python contract round-trip, produkcyjna kontrola typów
bez testów jednostkowych, lint, produkcyjna fixture przeglądarkowa (motywy, wąskie okno,
klawiatura, ścieżki, defaults i pojedyncze tworzenie po ACK), managed Rust source/codegen
oraz bezpieczna próba runtime zapisu/sprzątania. Nie kwalifikuje to fizyki, GPU, natywnego
FEM ani wydania HDF5. Kompilowanie testów jednostkowych pozostaje zabronione przez użytkownika.


## Poświadczenie metadanych zakończonego runa

Prywatny plik `.fullmag-run-artifacts.v1.json` używa schematu
`fullmag.run_artifact_attestation.v1`. Wymaga dokładnie pól `schema`,
`status`, `exit_code`, `run_id`, `session_id`, `source_sha256`,
`metadata_relative_path`, `metadata_sha256`, `manifest_sha256`. Stała ścieżka
metadanych to `artifacts/metadata.json`; hashe dotyczą surowych bajtów tego
pliku oraz dokładnej serializacji `fullmag-run.json`, nie przepisanej struktury JSON.

Wydanie dotyczy manifestu completed z integer exit_code równym zero,
niepustymi run/session ID, źródłowym SHA-256 zapisanym jako 64 małe znaki hex
i jednym zadeklarowanym wyjściem metadata o tej ścieżce. Niekompletne identity
nie jest uzupełniane heurystycznie. Obecny producent CLI dostarcza te dane;
API bez session_id/exit_code pozostaje poza tą bramką.

Nowy run lub istniejący zapis running publikuje poświadczenie przed terminalnym
manifestem. Błąd odczytu metadanych kwalifikowalnego runa musi przerwać
finalizację przed publikacją completed. Retry identycznego zakończonego runa
jest bez zapisu tylko przy zgodności istniejącego poświadczenia i aktualnych
bajtów. Zmiana terminalnego manifestu albo metadanych nie upoważnia do
ponownego poświadczenia. Historycznego terminalnego zapisu bez sidecara
nie uzupełniamy wstecz. Częściowy zapis nie kwalifikuje ukończenia.

Cała transakcja producenta wymaga systemowej blokady pliku
`.fullmag-run-manifest.writer.lock`, obejmującej odczyt poprzedniego zapisu,
wydanie poświadczenia i publikację manifestu. Plik blokady pozostaje w katalogu;
nie jest kasowany, żeby różne procesy nie blokowały różnych inode. Śmierć
procesu zwalnia blokadę systemową. Kolizja writerów nie jest potwierdzeniem
sukcesu. Pierwszy zapis manifestu używa publikacji bez nadpisywania.
Wymagane API `File::try_lock` jest dostępne od Rust 1.89; repo wybiera stable.
Na Windows odczyt regularnego pliku musi uniemożliwić write/delete/replace
przez cały czas bounded read i końcowej kontroli ścieżki. SOURCE review tych zabezpieczeń przeszło; ich wykonanie pozostaje
NOT VERIFIED przed CI na tej platformie.

Odczyty są ograniczone rozmiarem: metadane 16 MiB, poświadczenie 64 KiB;
linki i reparse points są odrzucane. Konsument odrzuca duplikaty kluczy JSON,
nieznane/brakujące pola i każdą niezgodność identity lub raw hash. Ten dowód
nie jest autentykacją ani kwalifikacją solvera, fizyki czy CAS workera.

Mapowanie: `crates/fullmag-workspace-inspect/src/manifest.rs::write_run_manifest`,
`scripts/managed_runtime_artifact_root.py::resolve_runtime_artifact_root`
oraz regresje w `scripts/test_managed_runtime_artifact_root.py`,
`scripts/test_plot_signed_de_campaign.py`, `scripts/test_validate_serial_adaptive_probe.py`.
Wymagana bramka Rust: `cargo test --locked -p fullmag-workspace-inspect --lib`
wyłącznie w GitHub Actions na Ubuntu i Windows w jobie
`terminal-artifact-attestation`. Kontrole konsumentów wykonuje workflow
`dispersion-artifact-consumers`; POSIX FIFO ma osobną regresję z watchdogiem. Wdrożenie pozostaje NOT VERIFIED do
rzeczywistego CI dla dokładnego commita; niezależne SOURCE review przeszło.


Potwierdzenie 10.10.2026: [GHA38061668386](https://github.com/MateuszZelent/fullmag/actions/runs/38061668386)
na SHA `2dd8d2187d964a13cf0f6f42c700db5d69557cf5` zakończyło trzy joby
SUCCESS. Producent: Ubuntu 44 i Windows 43 testy Rust bez błędów. Czytnik:
Ubuntu 16 testów; Windows 15 i jeden jawny POSIX-only skip. Named regresje
contention/retry, interrupted stamp, Windows replacement oraz FIFO na
Ubuntu przeszły. Kontrole konsumentów także przeszły. To zastępuje wcześniejszy
pending status tych bramek; pełny solver runtime i nauka pozostają NOT VERIFIED.
