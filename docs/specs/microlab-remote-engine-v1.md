# Compute Engine w lokalnej symulacji Fullmaga

[Logowanie do MicroLaba](microlab-account-v1.md) · [API v2](resource-first-control-room-api-v2.md) · [Dostępność solverów](capability-matrix-v0.md)

## 1. Wybór miejsca obliczeń

Model, podgląd i plik projektu pozostają w lokalnym Control Room. Opcje zdalne
pojawiają się po włączeniu MicroLaba w ustawieniach. Do zajęcia zasobów trzeba
się zalogować i samodzielnie wybrać projekt. Pole wyszukiwania obsługuje
filtrowanie klawiaturą.

W oknie **Simulation → Compute Engine** wybierz miejsce obliczeń.

- **Local** uruchamia zwykłe obliczenie interaktywne na tym komputerze.
- **PCSS** przekazuje całe aktywne badanie do jednego procesu Fullmaga.
- **Hybrid** pozwala przypisać bieżące etapy do komputera lub PCSS. Wybór
  dotyczy identyfikatorów etapów tej sesji. Zmiana sesji nie przenosi
  przypisania do innego modelu o podobnych nazwach.

**Apply** zapisuje konfigurację. **Compute** i **F5** uruchamiają tę samą
komendę. Fullmag odczytuje identyfikator sesji, rewizję sceny i zapisane
ustawienia. Przy zmianie sceny lub ustawień w trakcie zgłaszania trzeba
odświeżyć wybór. Jedno zgłoszenie ma jeden UUID, również przy ponowieniu
po utracie odpowiedzi. Stan kolejki, wyniki, błąd oraz dostępne działania
widać w oknie Compute Engine. W Home proces widnieje w Remote Tasks jako
**Compute Engine**. Otwieranie karty Remote pozostaje funkcją sesji z API.

## 2. Przydział w MicroLabie

Wybierz procesor lub kartę, liczbę CPU, pamięć i czas. Dostępne partycje
zależą od odpowiedzi MicroLaba. Na `standard` i `proxima-cpu` pracuje obraz
CPU, na `proxima` obraz GPU. Wymuszenie GPU wyklucza wykonanie na CPU.
Przy `auto` manifest zachowuje preferencję i faktyczne urządzenie.

| Wybór | Kiedy zajmuje zasoby | Zakończenie |
|---|---|---|
| **On demand** | Po Compute, gdy wykonanie dochodzi do części zdalnej | Po odbiorze i potwierdzeniu wyników Fullmag zwalnia przydział. |
| **Keep reserved** | Po **Apply & reserve** | Użytkownik może zwolnić rezerwację, ustawić limit bezczynności lub poczekać na limit Slurma. |

Rezerwacja trwa od 30 minut do 7 dni. Licznik bezczynności pomija wykonywane
obliczenie. Wartość 0 wyłącza ten licznik. Przyłączenie wymaga zgodności
konta, projektu MicroLaba, partycji, urządzenia, CPU i pamięci. Przy kilku
pasujących przydziałach wybierz jeden. Po restarcie API poprzednią
rezerwację z potwierdzonym właścicielem trzeba ponownie podłączyć. Fullmag
weryfikuje połączenie z tym samym zadaniem. Sam zapis na dysku nie
potwierdza gotowości procesu.

Przed przydziałem Fullmag wymaga `temporary_engine_protocol=1` i wybiera
partycje obecne zarówno w `partitions`, jak i w `temporary_engine_partitions`.
MicroLab potwierdza CPU i GPU osobno, po teście przesłania skryptu, obliczeń,
pobrania i weryfikacji wyników oraz usunięcia potwierdzonej kopii tymczasowej.
Starszy serwer nadal obsłuży zwykłe pule. Brak potwierdzenia dla danego obrazu
blokuje tylko przydziały Compute Engine na odpowiadających mu partycjach.

MicroLab otrzymuje `POST /api/v1/tasks/fullmag` z `operation=enqueue`,
`mode=remote-controlled`, `workspace=temporary`, `scripts=[]` i UUID żądania.
Brama tego przydziału udostępnia wyłącznie uwierzytelniony protokół silnika.
Każdy proces obliczeniowy uruchamia się z `--headless` i kończy po wykonaniu
skryptu. Zwykła sesja Remote z przestrzenią `project`, WebUI na PCSS oraz
jednorazowy skrypt w trybie `headless` zachowują własne reguły.

Gdy odpowiedź na zgłoszenie przydziału zaginie, Fullmag pyta MicroLab
o potwierdzenie przez `resolve_engine` z pierwotnym zgłoszeniem.
Do wyjaśnienia stanu przydziału na żądanie kolejne Compute w tej sesji
pozostaje zablokowane. **Resume** najpierw sprawdza poprzedni UUID
i używa znalezionego zadania. Tylko gdy MicroLab nie odnalazł zgłoszenia,
może je powtórzyć z tym samym UUID. **Stop** jedynie sprawdza stan
i anuluje odnalezione zadanie. Gdy nie da się potwierdzić zatrzymania,
użytkownik widzi **Retry stop**.

### Granice obsługi Hybrid

Serwer zamraża zapisaną scenę i eksportuje ją do kanonicznego skryptu.
Sąsiednie etapy na tym samym urządzeniu docelowym wykonują się razem.
Podział na osobne procesy obsługuje liniowe sekwencje Relax i Run z
przekazaniem magnetyzacji końcowej. Pipeline zawierający grupy, makra lub
węzły konfiguracji wymagające wspólnego stanu trzeba wysłać w całości.
Katalog poniżej opisuje rodzaje etapów w modelu. Sama obecność w katalogu
nie potwierdza możliwości podziału konkretnego badania.

Każda granica procesów wymaga pliku `results.zarr/artifacts/m_final.json`
o zgodnej sumie SHA-256. Kolejny proces odczytuje go przez
`--initial-magnetization-state`. Ma własny czas, licznik kroków i historię
integratora. Przed zatwierdzeniem wyniku Fullmag porównuje backend, liczbę
próbek i SHA-256 układu stanu końcowego z danymi początkowymi następnego
etapu. Przy zmianie układu zatrzymuje obliczenia bez potwierdzania odbioru.
Jeżeli badanie wymaga ciągłości czasu, historii integratora lub dodatkowych
zmiennych dynamicznych, uruchom je w całości na jednym silniku. Brak pliku
albo niezgodność sumy blokuje następny etap. Surowy skrypt wysłany przez
klienta API nie może uruchomić się jako lokalny etap hybrydowy.

Podgląd `POST /plan` odrzuca zduplikowane identyfikatory, nieobsługiwane typy
etapów i niepoprawne skróty SHA-256. Do oszacowania transferów wykorzystuje
podane rozmiary wyników. Gdy zna tylko sumy kontrolne plików wejściowych,
ostrzega, że ich rozmiarów brakuje w podsumowaniu. Nie zakłada oszczędności
z pamięci podręcznej. Szczegóły uruchomienia pokazują przekazania
`results.zarr/artifacts/m_final.json` wyłącznie między segmentami tej samej
symulacji. Skrypty przesłane oddzielnie wykonują niezależne obliczenia.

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

Węzły konfiguracji, wejścia i wyjścia oraz zmiany urządzenia (`set_field`, `set_current`, `set_transport_current`, `set_spin_torque_enabled`, `add_field_drive`, `add_mask_field_drive`, `update_mask_field_drive`, `remove_field_drive`, `table_autosave`, `autosave`, `change_device`, `save_state`, `load_state`, `export`) nie są samodzielnymi zadaniami obliczeniowymi. Zachowuje je wspólny eksport całego badania. Testy jednostkowe Rust wymuszają 100% pokrycia `StudyPrimitiveStageKind::ALL`.

## 4. Przechowywanie i zwalnianie danych

Weryfikacja projektu i działający scratch są wymagane. MicroLab tworzy
pod scratch projektu osobny katalog
`fullmag_temp/tasks/<task_id>/<attempt_id>.<slurm_job_id>/`.
W obrębie tego przydziału wyniki trafiają do `results/<id_próby>/`.
Profil tymczasowy i baza robocza powstają na węźle. Zwykłe katalogi
projektów i profil użytkownika pozostają poza operacją sprzątania.

1. Brama potwierdza protokół v1 i urządzenie. Fullmag przesyła wejścia
   każdej próby z ich SHA-256. Zmiana przydziału wymaga ponownego
   potwierdzenia tożsamości i plików.
2. Po wyjściu solvera brama sprawdza kod wyjścia, manifest
   `fullmag.run_manifest.v1`, stan `completed`, identyfikator wykonania,
   skrót skryptu i urządzenie. Zwraca pełny wykaz plików łącznie z
   metadanymi Zarr, po 512 pozycji na stronę. Przekroczenie limitów
   kończy transfer błędem.
3. Pliki większe niż 16 MiB wędrują w częściach. Klient sprawdza długość,
   sumę SHA-256 każdego pliku i całego wykazu. W katalogu wyników tworzy
   `hybrid-<run_id>/stage_<numer>_<etap>/` z osobnymi próbami. Plik końcowy
   pojawia się po weryfikacji i synchronizacji danych. Dla tej przestrzeni
   wymagane jest pełne pobranie. Tryb `metadata_only` jest odrzucany.
4. Po zapisie `checkpoint.json` klient ponownie sprawdza pliki lokalne
   i wysyła potwierdzenie z sumą wykazu. Brama sprawdza całą próbę
   ponownie. Usuwa tylko pliki z potwierdzonego wykazu i puste katalogi
   tej próby. Nowy plik, dowiązanie lub zmieniona suma blokują usunięcie.
   Powtórzenie potwierdzenia w tej samej bramie jest bezpieczne.
5. Przy przerwie w transferze wybierz wznowienie. Klient oczekuje tego
   samego przydziału i próby, pomija zweryfikowane pliki i pobiera
   niedokończony plik od początku. Anulowanie wymaga potwierdzenia.
   Jeśli pozostaje nierozliczona próba, kolejne Compute w tej samej sesji
   jest zablokowane. Wybierz **Resume** lub **Stop**. Po niepotwierdzonym
   zatrzymaniu **Retry stop** sprawdzi to samo zadanie. Jeśli brakuje
   identyfikatora przydziału, sprawdź kolejkę MicroLaba przed nowym
   zgłoszeniem. Zamknięcie okna nie potwierdza odbioru ani anulowania.

Ustawienia i metadane rezerwacji są zapisywane lokalnie bez tokenów bramy.
Dziennik aktywnych wykonań i identyfikatory ponowień są w pamięci procesu
API. Po jego restarcie pozostają utrwalone pliki i punkty kontrolne.
Jeżeli brama zakończyła pracę bez potwierdzenia, odzyskaj dane z katalogu
konkretnej próby przed upływem retencji scratch. Automatyczne wznowienie
takiego transferu po wygaśnięciu przydziału nie jest dostępne.

## 5. Zasoby API v2

Wspólny prefiks to `/v2/platform/microlab/remote-engine`.

| Metoda i ścieżka | Zastosowanie |
|---|---|
| `GET /catalog` | Katalog rodzajów etapów i węzłów konfiguracji. |
| `GET /state` | Ustawienia, logowanie, dostępne rezerwacje i bieżące wykonania właściciela. |
| `PUT /policy` | Walidacja i zapis polityki wykonania. |
| `POST /reservations` | Zamówienie rezerwacji z UUID żądania. |
| `POST /reservations/{id}/control` | `attach`, `detach` lub `release`. |
| `POST /plan` | Zaplanowane miejsca wykonania i przekazania wyników. |
| `POST /runs` | Zgłoszenie bieżącej sceny przez `current_study` i `expected_policy` albo jawnych skryptów zdalnych. |
| `GET /runs/{id}` | Stan etapów, błędy, wyniki i informacje o urządzeniu. |
| `POST /runs/{id}/control` | `cancel` lub `resume_from_failed_stage`. |

Przed włączeniem funkcji w danym środowisku sprawdź zgodność klienta,
API i procesu kolejki MicroLaba, bramy oraz szablonu Slurma. Wykonaj
próbę na oddzielnym przydziale CPU. Sprawdź scenariusz przerwy w
pobieraniu, zgodność wyników lokalnych oraz zawartość katalogu próby
po potwierdzeniu odbioru. Osobno sprawdź rzeczywiste wykonanie na GPU.
