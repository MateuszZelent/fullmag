# Compute Engine w lokalnej symulacji Fullmaga

[Logowanie do MicroLaba](microlab-account-v1.md) · [API v2](resource-first-control-room-api-v2.md) · [Dostępność solverów](capability-matrix-v0.md)

## 1. Wybór miejsca obliczeń

Model, podgląd i plik projektu pozostają w lokalnym Control Room. Opcje zdalne
pojawiają się po włączeniu MicroLaba w ustawieniach. Do zajęcia zasobów trzeba
się zalogować i samodzielnie wybrać projekt. Pole wyszukiwania obsługuje
filtrowanie klawiaturą.

W oknie **Study → Compute Engine** wybierz miejsce obliczeń.

- **Local** uruchamia zwykłe obliczenie interaktywne na tym komputerze.
- **PCSS** przekazuje całe aktywne badanie do jednego procesu Fullmaga.
- **Hybrid** pozwala przypisać bieżące etapy do komputera lub PCSS. Wybór
  dotyczy identyfikatorów etapów tej sesji. Zmiana sesji nie przenosi
  przypisania do innego modelu o podobnych nazwach.

**Apply** zapisuje konfigurację. Przycisk **Compute** i pozycja **Study → Compute Study**
wywołują tę samą komendę. F5 odświeża stronę.
Fullmag przy zgłoszeniu odczytuje identyfikator sesji, rewizję sceny i zapisane
ustawienia. Przy zmianie sceny lub ustawień w trakcie zgłaszania trzeba
odświeżyć wybór. Jedno zgłoszenie ma jeden UUID, również przy ponowieniu
po utracie odpowiedzi. Stan kolejki, wyniki, błąd oraz dostępne działania
widać w oknie Compute Engine. W Home proces widnieje w Remote Tasks jako
**Compute Engine**. Otwieranie karty Remote pozostaje funkcją sesji z API.

## 2. Przydział w MicroLabie

Każdy nowy przydział Fullmaga na PCSS wymaga co najmniej **10 CPU
i 24 GB RAM**. Minimum dotyczy także zadań GPU. Wartości odnoszą się do
jednego przydziału. Kolejne etapy na tym samym runnerze współdzielą jego
zasoby. Wcześniejsze rezerwacje zachowują swoje parametry. Lokalne obliczenia
korzystają z ustawień komputera.

Wybierz urządzenie, liczbę CPU, pamięć i czas. Dostępne partycje
zależą od odpowiedzi MicroLaba. Na `standard` i `proxima-cpu` pracuje obraz
CPU, na `proxima` obraz GPU. Wymuszenie GPU wyklucza wykonanie na CPU.
Przy `auto` manifest zachowuje preferencję i faktyczne urządzenie.

| Wybór | Kiedy zajmuje zasoby | Zakończenie |
|---|---|---|
| **On demand** | Po Compute, gdy wykonanie dochodzi do części zdalnej | Po odbiorze i potwierdzeniu wyników Fullmag zwalnia przydział. |
| **Keep reserved** | Po **Apply & reserve** | Użytkownik może zwolnić rezerwację, ustawić limit bezczynności lub poczekać na limit Slurma. |
| **Shared runner** | Po **Reserve runner** w HOME. Wybór w symulacji używa tego samego przydziału. | Ręczne **Drain & release**, limit bezczynności lub czasu zadania. |

### Planowanie obliczenia CPU na 1–15 węzłach

W zwykłym Compute Engine można zaplanować zasoby dla całego badania.
Parametr `pcss_defaults.cpu_mpi` zawiera `nodes`, `ranks_per_node`
i `fabric="infiniband_required"`. Przy włączonym MPI `num_cpus` oznacza
liczbę CPU symulacji na węzeł, a `memory_gb` pamięć jednego węzła w GiB.
Przykładowo 5 węzłów z 6 CPU i 24 GiB daje 30 CPU symulacji, 50 CPU
przydziału i 120 GiB. Bez pola `cpu_mpi` pozostaje dotychczasowe znaczenie
parametrów. Jeden węzeł z włączonym MPI to jawny pomiar odniesienia.

Wszystkie liczby węzłów od 1 do 15 dopuszczają jeden proces na węzeł.
Dla 2 i 3 węzłów można też wybrać po dwa procesy. Limit konta może być niższy.
Podział CPU przez liczbę procesów na węzeł musi być całkowity.

### Zwykłe Compute z MPI

W **Study → Compute Engine** wybierz CPU, partycję `standard` lub
`proxima-cpu` i **MPI over InfiniBand**. W sekcji **MPI launch** wskaż tryb.
Ustaw liczbę węzłów, procesów, CPU solvera oraz pamięć na węzeł. Zatwierdź
**Apply** i uruchom **Compute**. Tryby osobiste używają katalogu tymczasowego
MicroLaba. W pozostałych trybach wybierz projekt, do którego masz dostęp.

| Tryb MPI w MicroLabie | Projekt |
| --- | --- |
| `pcss_per_compute`, `pcss_reserved`, `pcss_runner` | bez projektu |
| `headless`, `remote-controlled`, `remote`, `pool` | wymagany |

Fullmag zapisuje wybór w `pcss_defaults.cpu_mpi.mode`. Trasa badania
`pcss_per_compute` przekazuje jedną wersję sceny do wykonawcy MPI.
We wszystkich siedmiu trybach jedno Study korzysta z jednego przydziału
MPI. Limit czasu obejmuje całą sekwencję. Fullmag otwiera własny przydział
przez MicroLaba i sprawdza jego identyfikator, próbę, numer zadania oraz
przyznane węzły przed kolejnym Solve. Każdy etap ma osobny identyfikator
Solve i osobne wyniki. Zmiana przydziału zatrzymuje badanie. Compute nie
przejmuje istniejących sesji interaktywnych ani pracowników.

Między etapami węzły pozostają przydzielone, lecz procesy MPI kończą się.
Fullmag odbiera i sprawdza wynik, następnie przekazuje kolejny model ze
stanem początkowym przez MicroLaba. Po ostatnim etapie zwalnia przydział.
Przy anulowaniu lub błędzie czeka na potwierdzenie stanu rozpoczętego
Solve. Jeśli odpowiedź zaginęła, zachowuje identyfikatory do uzgodnienia
stanu z MicroLabem. Ponowienie nie może utworzyć zastępczej rezerwacji.

Dostępność zależy od `cpu_mpi_study_enabled`, `cpu_mpi_model_v2_enabled`
i limitu węzłów konta. Można uruchomić pojedynczy **Run** albo płaską
sekwencję do 128 etapów **Run** w FEM lub FDM CPU. Wymagane są tryb strict,
podwójna precyzja i RK4 albo RK45. Brama obsługuje wymianę, jednorodne stałe
pole zewnętrzne i opcjonalną demagnetyzację. W FEM używa czworościanów
pierwszego rzędu i dla demagnetyzacji wymaga modelu Poissona z warunkiem
Dirichleta. Pozostałe operatory, grupy, makra, przemiatania parametrów,
dodatkowe akcje i własne harmonogramy zapisu pozostają poza tym zakresem.
Pierwszy model przechodzi sprawdzenie przed rezerwacją, a następne przed
przekazaniem każdego z nich do wykonawcy.
Błąd zatrzymuje sekwencję. Wyniki ukończonych etapów pozostają dostępne.

Przykład dwóch kolejnych etapów w skonfigurowanym badaniu ze stałym polem

```python
study.stages.add_run(stage_id="start", until=2e-13)
study.stages.add_run(stage_id="finish", until=2e-13)
```

Czas każdego etapu liczy się od zera. Drugi etap rozpoczyna się od końcowej
magnetyzacji pierwszego, po sprawdzeniu układu siatki, numeracji, materiałów
i skrótów plików. Każdy etap inicjuje własny integrator. RK45 nie przenosi
historii regulatora kroku. W sekwencji nie można podać ręcznego stanu
początkowego ani zastąpić stanu pomiędzy etapami.

W FEM wykonawca MPI przygotowuje siatkę z zapisanej sceny i jej plików
źródłowych. Nie trzeba wcześniej generować lokalnego podglądu siatki.
Trwająca budowa, nieaktualna wersja sceny i pozostałe błędy modelu nadal
blokują Compute. Jeśli przy zgłoszeniu zmieni się trasa na lokalną lub
bez MPI, obliczenia bez wymaganej siatki lokalnej nie wystartują.

Po weryfikacji Fullmag publikuje osobne `results.zarr` każdego etapu.
Tabela zawiera próbki w zadanym odstępie. Każdy etap zapisuje
`artifacts/m_final.json`. Od drugiego etapu `artifacts/m_initial.json`
zawiera również przekazane pole początkowe, a `mpi.json` identyfikuje
źródło tego pola w sekcji `handoff`.
Dla RK45 liczba przedziałów próbkowania nie określa liczby kroków solvera.
Katalog `artifacts` zawiera również `mpi.json`, dane modelu, tabelę,
zużycie pamięci i czas poszczególnych procesów. Gdy stan przydziału jest
nieznany, zachowaj katalog próby i sprawdź pierwotne zgłoszenie w MicroLabie.
Automatyczne odtwarzanie badania MPI po restarcie API pozostaje niedostępne.

### Zgodność żądania z zasobami

`engine.cpu_mpi_resources(pool_id=...)` zwraca standardowe
`fm.ComputeResources` dla `study.resources(...)`. Przygotowanie żądania
działa lokalnie i nie wymaga logowania. Identyfikator puli musi wskazywać
konkretny cel wykonania. Nie jest numerem projektu ani zadania Slurma.

```python
engine = fm.remote_engine(
    device="cpu", partition="standard", num_cpus=6, memory_gb=24,
    cpu_mpi={"nodes": 5, "ranks_per_node": 1, "fabric": "infiniband_required"},
)
study.resources(engine.cpu_mpi_resources(pool_id="example-cpu-pool"))
```

W `ProblemIR` wątki dotyczą pojedynczego procesu, a rezerwacja pamięci
całego zadania. Geometria, siatka, materiały, integrator i kolejność etapów
pozostają częścią badania. Przed eksportem zdalnym Fullmag odrzuca m.in.
żądanie rozproszone bez planu MPI, konflikt z GPU, niezgodną liczbę procesów
i przekroczenie dostępnej pamięci. Zgodność żądania z zasobami nie oznacza,
że wykonawca obsługuje potrzebne operatory.

Plik wskazany w `study.objects.mesh.defaults(source=...)` pozostaje częścią
modelu przy eksporcie oraz ponownym wczytaniu. W Shared Runnerze klient
odczytuje siatkę z katalogu modelu, sprawdza ograniczenia transferu
i zastępuje ścieżkę lokalną nazwą powiązaną ze skrótem przesyłanej zawartości.
Wymaga to również obsługi tego pola w MicroLabie. Zdalny tryb wysyłający
sam skrypt odrzuca takie badanie przed wysłaniem. Zmiana liczby procesów
nie upoważnia do ponownego wygenerowania siatki.

Funkcja `fm.plan_microlab_cpu_mpi` pozwala policzyć zasoby przed rezerwacją.
Wymaga uruchomionego lokalnego API Fullmaga, sesji MicroLaba w zmiennej
`FULLMAG_MICROLAB_SESSION` albo w argumencie `session_handle` oraz wersji obu
aplikacji obsługującej `plan_cpu_mpi`. Poniższy przykład dotyczy osobistego
Shared Runnera. Identyfikator puli jest przykładowy. Planowanie nie zajmuje
żadnych węzłów i nie nadaje uprawnień do korzystania z puli.

```python
import fullmag as fm

resources = fm.ComputeResources(
    target=fm.ComputeTarget(kind="pool", id="example-cpu-pool"),
    cpu=fm.CpuResources(threads=8),
    parallelism=fm.DistributedResources(ranks=4, ranks_per_node=2, threads_per_rank=8),
)
plan = fm.plan_microlab_cpu_mpi(
    resources, mode="pcss_runner", partition="standard", memory_mib_per_node=65536,
)
print(plan["budget"], plan["can_submit"], plan["reasons"])
```

Dla trzech węzłów należy podać `ranks=6`. Przy dwóch procesach na węzeł
i ośmiu wątkach na proces solver potrzebuje odpowiednio 32 lub 48 CPU.
Wersja v1 rezerwuje ponadto 4 CPU na każdym węźle na obsługę zadania.
Wynik to 40 lub 60 CPU oraz 128 lub 192 GiB pamięci. Rozłożenie procesów
i odseparowanie CPU obsługi trzeba potwierdzić na klastrze.

Lokalne `POST /v2/platform/microlab/queue` przekazuje polecenie planowania
`plan_cpu_mpi` na `POST /api/v1/tasks/fullmag`. Klient i API sprawdzają
identyczność topologii, trybu, partycji, projektu i budżetu. Zobacz dokładne
pary żądanie–odpowiedź dla [dwóch węzłów](fixtures/microlab/cpu_mpi_2x2.json)
oraz [trzech węzłów](fixtures/microlab/cpu_mpi_3x2.json).
Pole `allocation_sha256` to SHA-256 samego obiektu `allocation` w UTF-8
z kluczami posortowanymi alfabetycznie, bez dodatkowych odstępów i końcowego
znaku nowej linii. Wszystkie wartości tekstowe v1 należą do zamkniętego
zbioru ASCII. Skrót służy wyłącznie do porównania kształtu przydziału.

| Tryb | Zakres wyliczenia |
|---|---|
| `pcss_runner` | Jeden Shared Runner. Tylko dla rezerwacji osobistej można pominąć `project_id`. |
| `pcss_reserved`, `pcss_per_compute` | Jeden przydział stały lub na żądanie. |
| `headless`, `remote-controlled`, `remote` | Jeden skrypt, jedna sesja zdalna albo jeden kontener WebUI. |
| `pool` | Jeden solver na pracownika. `concurrent_nodes` uwzględnia wszystkich pracowników. |

Dozwolone są `standard` i `proxima-cpu`, jeden proces na węzeł (dwa tylko
przy 2 lub 3 węzłach) oraz całe
GiB w polu `memory_mib_per_node`. Serwer ogranicza węzeł do 10–128 CPU
i 24–1024 GiB, dla WebUI do 48 CPU i 700 GiB. To limity formularza.
Dostępność rdzeni, pamięci i transport MPI wymagają potwierdzenia dla
konkretnego przydziału. [Próby PCSS z 30.12.2026](https://github.com/MateuszZelent/containers_admin2/blob/01200648dfb6aeeb51fe5e4bd4a98e3dafb5226e/docs/pcss-cpu-mpi-qualification-20261230.md)
potwierdziły InfiniBand RDMA w sondzie z bibliotekami HPC-X na obu partycjach.
Jedna próba na `proxima-cpu` przekroczyła limit czasu. Wyniki sondy nie
wystarczają do włączenia produkcyjnego Solve.
Liczba niezależnych pracowników ma zakres 1–32 wyłącznie w trybie `pool`.

Planowanie zwraca `can_submit=false` i `MPI_RUNTIME_UNQUALIFIED`. Sama
rezerwacja obejmuje zasoby klastra. Uruchomienie produkcyjnego Solve wymaga
osobnego potwierdzenia zgodności obrazu, sieci, operatorów i metody całkowania.
Przy braku obsługi klient nie ponawia obliczenia na jednym węźle.
Dla zwykłych zadań pole `allocation` pozostaje pominięte.

### Rezerwacja węzłów CPU w MicroLabie

W widoku **MicroLab → CPU nodes** wybierz tryb, projekt, partycję i liczbę
węzłów. **Reserve** zajmuje zasoby i obciąża limity konta. Jeden przydział to
jedno zadanie Slurma. Pula rezerwuje osobne zadanie na każdego wykonawcę.
Usługa nie uruchamia w nich automatycznie serwera WWW ani obliczeń. Limit
`cpu_mpi_max_nodes=0` blokuje nowe rezerwacje i umożliwia zwolnienie poprzednich.
Starszy serwer bez tego pola nie wyświetla przycisku rezerwacji.

Poniższy przykład kontynuuje wcześniejsze planowanie, rezerwuje węzły na
maksymalnie 10 minut i zwalnia je po sprawdzeniu stanu. Zachowaj UUID przed
wysłaniem żądania. Ponowienie wymaga tego samego identyfikatora i parametrów.

```python
from uuid import uuid4

request_id = str(uuid4())
print(request_id, flush=True)
reservation = fm.reserve_microlab_cpu_mpi(plan, request_id=request_id, duration_minutes=10)
current = fm.microlab_cpu_mpi_status(request_id)
for worker in current["reservations"]:
    print(worker["status"], worker["control_host"], worker["allocated_hosts"])
    fm.release_microlab_cpu_mpi(request_id, reservation=worker)
```

Klient korzysta z tego samego lokalnego API kolejki dla `reserve_cpu_mpi`,
`status_cpu_mpi` i `release_cpu_mpi`. [Przykładowa odpowiedź](fixtures/microlab/cpu_mpi_reservation.json)
pokazuje zadanie, identyfikator próby i numer Slurma. Zmiana któregokolwiek
z tych pól uniemożliwia zwolnienie przydziału na podstawie starej odpowiedzi.
Odczytaj bieżący stan przed kolejną próbą. Po anulowaniu sprawdź każdy wpis
aż do potwierdzenia zakończenia.

Zamknięcie okna pozostawia zadanie aktywne. **Resume a reservation** pokazuje
identyfikatory konta zwrócone w polu `cpu_mpi_open_requests`. Można też
wprowadzić znany UUID w **Find a previous request**. Widoczne okno sprawdza
stan aktywnego przydziału co 30 sekund i po powrocie na kartę.
`placement_unconfirmed` oznacza brak pełnego potwierdzenia listy węzłów.
Po `submission_unknown` sprawdź ten sam przydział, zanim zgłosisz kolejne
żądanie. Niepewnego wyniku nie należy traktować jako zwolnienia zasobów.
Po utracie odpowiedzi na **Release** następne zwolnienie wymaga udanego
odczytu stanu. Jeżeli rezerwacja nie została potwierdzona, samo HTTP 404
nie wystarczy do rozpoczęcia nowego żądania. Dla brakującego UUID odpowiedź
na `status_cpu_mpi` zawiera kod `microlab_mpi_reservation_not_found`.

W środowisku testowym z Playwright można sprawdzić formularz względem
działającej grupy DEV. Podaj w `CONTROL_ROOM_URL` lokalny adres jej strony
`http://127.0.0.1:<port>/workspace` i wykonaj
`node apps/control-room/scripts/check-microlab-cpu-mpi-browser.mjs`.
Próba używa nowego profilu przeglądarki i symuluje odpowiedzi MicroLaba.
Sprawdza wybór partycji, liczbę węzłów, zakres projektu oraz zwolnienie
przydziału w 14 kombinacjach. Dla każdej przechodzi także przez import modelu,
potwierdzenie Solve i odczyt stanu FDM oraz FEM. Nie składa zadań na PCSS.

### Remote Engine w Pythonie z przydziałem na czas obliczeń

Metoda `compute` w `fm.remote_engine` prowadzi pojedynczy Run od sprawdzenia
modelu i zasobów przez rezerwację do zwolnienia węzłów. Wymaga trybu
`pcss_per_compute` i aktywnej sesji MicroLaba. Model Box RK4 udostępnia
podsumowanie. Dla modelu przestrzennego v2 wybierz `result="fields"`,
aby odebrać także pole końcowe i przebiegi.

Przykład korzysta z istniejącego obiektu `problem` bez projektu.
Wejście do kontekstu zapisuje ustawienia Remote Engine w lokalnym
Fullmagu. Podaj adres tej instancji, w której zalogowano się do MicroLaba.

```python
with fm.remote_engine(
    routing=fm.StageRoutingPolicy(default="pcss_per_compute"),
    local_api_url=local_api_url,
    device="cpu", partition="standard", num_cpus=6, memory_gb=24,
    cpu_mpi={"nodes": 5, "ranks_per_node": 1, "fabric": "infiniband_required"},
    per_compute_time_limit="00:10:00",
) as engine:
    receipt = engine.compute(problem, engine="fem", steps=40,
                             result="summary", checkpoint="fem-trial-1")
    if receipt["state"] == "succeeded":
        print(receipt["summary"]["solve_seconds"])
```

Wybierz osobny prywatny katalog na każdą próbę. Zawiera parametry modelu,
identyfikatory i odpowiedzi MicroLaba. Nie przechowuje tokenu sesji.
Po utracie połączenia użyj ponownie tego samego katalogu i modelu.
Klient sprawdzi konto MicroLaba, adres API i stan zgłoszonej operacji.
Przed rezerwacją i wysłaniem Solve ponownie sprawdzi ustawienia Remote Engine.
Ta kontrola w SDK i wysłanie żądania są osobnymi operacjami. Metoda obsługuje
model przekazany bezpośrednio w Pythonie, bez `workspace_project_id`.

Po utracie odpowiedzi HTTP, także przy błędzie 502, klient domyślnie sprawdza
stan operacji bez ponawiania rezerwacji, Solve ani zwolnienia. Gdy podczas
oczekiwania na węzły upłynie limit czasu klienta, wznowienie korzysta z tej
samej rezerwacji. Przed wysłaniem Solve po przerwie klient potwierdza aktywny
stan zadania, próbę, numer Slurma, zbiór węzłów i host sterujący. Po potwierdzeniu
końca Solve zwolni tę samą próbę zadania i poczeka na potwierdzenie.

Jeżeli wynik zgłoszenia jest nieznany, najpierw sprawdź kolejkę MicroLaba.
Jeżeli proces przerwano między zapisem identyfikatora i wysłaniem, wznów
z `reconcile=True` i tym samym katalogiem. Pozwala to ponowić rezerwację po
potwierdzonym braku jej rekordu, Solve po niedostępności odpowiedzi bramy
albo zwolnienie nadal pracującej próby. MicroLab weryfikuje tożsamość
zgłoszenia i zapobiega powieleniu obliczeń przy tych samych identyfikatorach.
Nie usuwaj plików z katalogu pojedynczej próby. Limit oczekiwania klienta nie
przerywa pracy na klastrze. Katalog służy do wznowienia obsługi zlecenia,
nie zawiera stanu magnetyzacji.

### Solve CPU MPI na zarezerwowanych węzłach

Osobna operacja `solve_cpu_mpi` uruchamia ograniczone badanie RK4 na istniejącej
rezerwacji. Plan i rezerwacja zachowują `can_submit=false`. Ogólne
kierowanie dowolnych etapów Fullmaga na MPI pozostaje niedostępne. Serwer
sprawdza właściciela, identyfikator zadania, próbę i numer Slurma. Klient
przesyła wyłącznie parametry modelu. Brama odrzuca skrypty, ścieżki i polecenia.

Obsługiwany jest jeden osiowy `Box`, jeden jednorodny materiał, jednorodna
magnetyzacja początkowa, wymiana, stałe pole Zeemana i opcjonalne odmagnesowanie.
Wymagane są LLG, `rk4`, stały krok, CPU i podwójna precyzja. Liczbę kroków podaje
się jawnie. Brak dodatkowych etapów, wyjść pól, ograniczeń, anizotropii,
prądów, sprzężeń i własnych siatek. `StudyBuilder` bez zadeklarowanych etapów
może mieć ręczny obszar dokładnie pokrywający pudełko, bez marginesów.
Eksport wyznacza wektor jednostkowy z kierunku `texture.uniform` tak samo
jak lokalny model. Przykładowo kierunek `(3, 4, 0)` daje `m0 = (0.6, 0.8, 0)`.
Zerowy kierunek jest niedozwolony. Liczba wątków i wykonawców wynika z
rezerwacji. Eksport odrzuca jawne `cpu_threads` oraz niestandardowe
`parallel_execution` w modelu.
SDK sprawdza możliwość podziału siatki przed wysłaniem zlecenia. Z pełną
odpowiedzią rezerwacji sprawdza dokładną liczbę rang. Jeżeli zna tylko liczbę
hostów, odrzuca model, gdy nie pasuje żaden obsługiwany podział.
MicroLab sprawdza możliwość podziału przed wywołaniem bramy. Dla FDM musi
istnieć podział liczby rang na iloczyn `px * py` z `px <= nx` i `py <= ny`.
Oś Z pozostaje lokalna. Dla FEM liczba rang nie może przekraczać liczby
komórek magnetycznych. Warunki te sprawdza też panel przed potwierdzeniem.

W widoku CPU nodes przy aktywnej rezerwacji i włączonej bramie panel
może przekazać model JSON do ograniczonej operacji Solve. Eksport korzysta z
tego samego sprawdzania modelu co SDK. Zawiera wyłącznie model, bez
identyfikatorów żądania, rezerwacji i Solve, ścieżek oraz poleceń. Poniższy
przykład uruchom z katalogu głównego repozytorium i wybierz własny plik wynikowy.

~~~python
from pathlib import Path

import fullmag as fm
from examples.microlab_cpu_mpi_box import box_problem

model_json = fm.export_microlab_cpu_mpi_problem(box_problem("fdm"), engine="fdm", steps=10)
Path("box.json").write_text(model_json, encoding="utf-8")
~~~

FDM używa jawnej komórki `FDM.cell` i rozproszonego FFTW dla demag. Dla FEM
`FEM.maximum_element_size` w tym trybie wyznacza dokładną, jednakową długość
krawędzi komórki regularnej siatki. Każda komórka ma sześć tetraedrów liniowych.
Demag FEM używa jednej warstwy powietrza i warunku Dirichleta. Rozmiary pudełka
muszą być całkowitymi wielokrotnościami komórek. Nie można przekazać pliku
siatki. Dla FDM należy użyć `Demag()`, dla FEM
`Demag(model="airbox", variant="dirichlet")`. Pole `Zeeman.B` jest w teslach
i jest przeliczane na `H` w A/m przez `mu0 = 4*pi*1e-7`. Dodatnia stała
żyromagnetyczna jest podana w m/(A s); precesja jest włączona.

Limity: 1–512 komórek na oś, maksymalnie 1 048 576 komórek FDM lub 131 072
FEM, 1–100 000 kroków, odstęp 1e-12–1e-3 m, krok czasu 1e-21–1e-9 s,
`0 < Ms <= 1e8` A/m, `0 <= A <= 1e-6` J/m, `0 <= alpha <= 10`,
`0 < gamma0 <= 1e9` m/(A s), każda składowa pola do 1e9 A/m. Norma `m0`
musi różnić się od 1 najwyżej o 1e-10. Limity nie gwarantują stabilności
numerycznej. Dobierz krok do modelu.

Po rezerwacji pobierz aktualnego wykonawcę i zapisz UUID obliczenia przed
wysłaniem. [Przykładowy skrypt](../../examples/microlab_cpu_mpi_box.py) tworzy
kanoniczny `Problem` dla obu metod. Przed wywołaniem ustaw
`FULLMAG_MICROLAB_SESSION` i uruchom lokalne API.

```bash
python examples/microlab_cpu_mpi_box.py submit REQUEST_ID TASK_ID SOLVE_ID --engine fdm --reservation-snapshot reservation.json
python examples/microlab_cpu_mpi_box.py status REQUEST_ID TASK_ID SOLVE_ID --reservation-snapshot reservation.json
# Dla osobnego obliczenia wybierz nowy SOLVE_ID i --engine fem.
```

Można też przekazać `reservation=worker` i `confirmed_reservation=confirmed`
do `fm.solve_microlab_cpu_mpi` oraz `fm.microlab_cpu_mpi_solve_status`.
`confirmed` jest pełną odpowiedzią `microlab_cpu_mpi_status` zapisaną podczas
pracy wykonawcy z potwierdzonymi hostami. SDK sprawdza identyfikator żądania,
zadanie, próbę, numer Slurma, przydział oraz dokładną liczbę węzłów i rang
wynikającą ze specyfikacji. Po zakończeniu rezerwacji bieżący wykonawca może
nie mieć hostów. Do odczytu stanu Solve można użyć zapisanego wykonawcy i
pełnej odpowiedzi, także po wygaśnięciu przydziału. Zachowaj plik w zaufanej
lokalizacji wraz z identyfikatorem Solve. Nowe obliczenie wymaga potwierdzonych
hostów i stanu `RUNNING`. Dotychczasowe wywołanie ze zweryfikowanym aktywnym
wykonawcą pozostaje dostępne. Bez pełnej odpowiedzi SDK sprawdza dopuszczalny
zakres rang, ponieważ sam wpis wykonawcy nie zawiera liczby rang na węzeł.
Sam pośrednik HTTP w Fullmagu sprawdza tożsamość zlecenia i dopuszczalność
pary `nodes`, `ranks`. Komunikat Solve nie zawiera topologii rezerwacji,
więc porównanie wyniku z konkretnym przydziałem wykonują SDK i panel
na podstawie zachowanego potwierdzenia.
Po utracie odpowiedzi najpierw sprawdź stan tego samego `solve_id`.
Jeżeli ręczne sprawdzenie nie rozstrzyga stanu i nadal masz uprawnienia,
`Retry same solve` ponawia wyłącznie potwierdzone wcześniej żądanie z tym samym
identyfikatorem i modelem. Karta przeglądarki zachowuje identyfikatory
w `sessionStorage`, a pełny model do czasu potwierdzenia. Do weryfikacji
kolejnych odpowiedzi zachowuje metodę, liczbę kroków, krok czasu oraz liczbę
węzłów i rang. Weryfikacja działa także po zamknięciu i ponownym otwarciu okna.
Panel blokuje zwolnienie węzłów dla danej próby, gdy wynik Solve pozostaje
niepotwierdzony lub trwa obliczenie. Użyj **Check solve**, aby odczytać wynik.
Odpowiedź zawiera stan
`running`, `succeeded` lub `failed`. Tylko `succeeded` zawiera podsumowanie
liczby kroków, czasu fizycznego i obliczeń, maksymalnego RSS wykonawcy,
całkowitej energii, średniej magnetyzacji i maksymalnego błędu normy.
Wersja v1 zwraca podsumowanie, bez map pól i checkpointów. Wykonanie wymaga
zgodnego obrazu i kwalifikacji konkretnego przydziału. Samo planowanie lub
rezerwacja nie potwierdza wykonania solvera.

### Wybór solvera na wspólnym węźle

W HOME rezerwujesz zasoby węzła. W każdej symulacji wybierasz metodę
(FDM lub FEM), precyzję i urządzenie. Przykładowo na jednym przydziale
z H100 możesz uruchomić FEM na GPU, potem FDM na CPU, a następnie wrócić
do FEM. W danej chwili runner wykonuje jedno obliczenie. Kolejne gotowe
zadania czekają w jego kolejce, bez dodatkowych rezerwacji Slurma.

- **CPU** wybiera CPU, również na węźle z H100, jeśli MicroLab potwierdził
  daną metodę i precyzję na procesorze.
- **GPU** wymaga karty w przydziale oraz potwierdzonego wykonania wybranego
  solvera na GPU. Przydział `standard` lub `proxima-cpu` odrzuci takie zadanie.
- **Auto** używa GPU na `proxima`, a CPU na `standard` i `proxima-cpu`.
  Jeśli danej kombinacji brakuje, Fullmag wskaże problem przed zleceniem.
  Zmianę urządzenia lub precyzji zatwierdza użytkownik w ustawieniach symulacji.

**Check availability** pokazuje możliwości nowej rezerwacji. Przydział
już istniejący zachowuje obraz i listę możliwości z chwili rezerwacji.
Użyj listy przy wybranym runnerze, szczególnie po aktualizacji MicroLaba.
Obsługa metody i precyzji nie gwarantuje obsługi każdej geometrii, fizyki
lub sekwencji etapów. Obowiązuje również walidacja konkretnego modelu.

### Jeden runner dla kilku lokalnych sesji

1. Wejdź w **HOME → MicroLab → Shared runners**. Wybierz partycję, zasoby,
   czas i limit bezczynności. Projekt PCSS jest opcjonalny. Wybierz projekt
   z dostępnym scratch, aby wyniki sesji trafiły do niego, albo **No PCSS project**,
   aby wyniki po zakończeniu zostały automatycznie zsynchronizowane z lokalnym
   Fullmagiem. W obu przypadkach klient weryfikuje manifest i pliki, zapisuje
   wyniki lokalnie i dopiero potem wysyła ACK. Naciśnij
   **Check availability**. Przy pierwszym odczycie obrazu MicroLab sprawdza
   jego sumę SHA-256. Fullmag odświeża wtedy dostępność co 10 sekund przez
   maksymalnie 15 minut. Zmiana projektu lub partycji przerywa sprawdzanie
   dla poprzedniego wyboru. Przy **Ready to reserve** porównaj identyfikator
   wydania i SHA-256 pliku SIF z obrazem aktywowanym przez administratora.
   **Reserve runner** przekazuje oba identyfikatory do MicroLaba. Jeśli obraz
   zmienił się w międzyczasie, ponownie sprawdź dostępność i potwierdź wybór. Kolejka MicroLaba przyjmie jedno zgłoszenie.
   Identyfikator Slurma pojawi się
   po wysłaniu zadania na klaster. Po utracie odpowiedzi ponów zapisane
   zgłoszenie z tym samym UUID.
2. Otwórz lokalną symulację A. W **Study → Compute Engine** wybierz
   **PCSS → Shared runner** i odpowiedni przydział. **Apply** przypisze go
   tylko do A. Powtórz wybór w symulacji B. Obie sesje mają osobne identyfikatory
   i własne katalogi wyników.
3. Uruchom **Compute** w A i B. Gdy węzeł liczy A, gotowe wejście B czeka
   w kolejce tego samego przydziału. W HOME wybierz **Queue & details**.
   Pozycja dotyczy gotowych obliczeń. Osobno widać przygotowanie wejść
   i wyniki oczekujące na odbiór.
4. Wróć do A. Następne obliczenie domyślnie startuje z bieżącego modelu.
   Aby kontynuować poprzednie obliczenie, wybierz jego wynik w
   **Continue from a previous result**, zatwierdź i naciśnij **Compute**.
   Wybór obowiązuje dla jednego zgłoszenia. Fullmag sprawdza właściciela,
   sesję, runnera i sumę SHA-256 końcowej magnetyzacji. Wynik B nie pojawi
   się jako punkt startowy A.
5. **Stop** dotyczy obliczenia tej sesji. Zmiana na **Local** i **Apply**
   odłącza sesję. Zamknięcie okna klienta zachowuje przydział. Aby zakończyć
   pracę na węźle, wybierz w HOME **Drain & release** lub poczekaj na limit.

Limit czasu oznacza maksymalną długość przydziału. Domyślna wartość
**Release when idle (seconds)** to 1800, czyli 30 minut bezczynności.
Wartość 0 wyłącza wcześniejsze zwolnienie z powodu bezczynności.
Po wymuszonym zakończeniu zadania przez Slurm limit nie przedłuża przydziału.

Link do HOME może zawierać ustawienia sprzętowe, np.
`/home/microlab#shared-runner?partition=proxima&cpus=24&memory=128&hours=72`.
Fullmag sprawdza je względem katalogu partycji i zakresów formularza.
Projekt (lub jego brak), dostęp do konta i limit bezczynności pozostają pod kontrolą użytkownika.
Otwarcie takiego linku nie wysyła rezerwacji.

Wymagany jest lokalny backend linuksowy (również Docker w WSL) i MicroLab
z obsługą protokołu runnera v2. Dostępne metody i precyzje zależą od
kwalifikacji obrazu wskazanego przez MicroLab. Sama obecność partycji w
katalogu nie wystarcza do rezerwacji. Gdy usługa runnerów jest wyłączona,
Fullmag pokazuje przyczynę i nie zamawia zastępczego zadania.

Dla nowych zgłoszeń Shared Runnera Fullmag pomija w przesyłanej geometrii
`Woodpile` domyślne `shell_thickness=0`. Pełne pręty zachowują kształt,
również jako składniki różnicy brył. Dodatnia grubość pozostaje w zgłoszeniu
i wymaga zgodnej wersji walidatora oraz agenta MicroLaba. Skrypt, zapisany
projekt i wejście używane przy wznowieniu wcześniejszej próby zachowują
oryginalne wartości.

Jeżeli MicroLab zwraca błąd HTTP z treścią powyżej 64 KiB, klient odrzuca
treść i zachowuje status HTTP. Przy zgłaszaniu etapu kody 400, 413 i 422
oznaczają odmowę przyjęcia. Brak odpowiedzi albo nieczytelne potwierdzenie
sukcesu nadal wymagają sprawdzenia zadania przed kolejnym Compute.

Podczas obliczeń (`running`) Fullmag sprawdza stan przyjętego zadania co 12 s.
Po utracie połączenia lub błędzie HTTP 408, 429 albo 5xx bez szczegółowego
kodu runnera ponawia wyłącznie odczyt. Czeka kolejno 5, 10, 20, 40 i 60 s,
przy łącznym limicie 180 s na odczyt z powtórzeniami. Jeśli zadanie z
potwierdzeniem jeszcze nie pojawiło się w kolejce, sprawdza je ponownie po
2, 4 i 6 s. Stop przerywa oczekiwanie. Błąd logowania, niezgodność danych
zadania lub nieczytelna odpowiedź przerywają odczyt bez ponowień.

**Status unconfirmed** oznacza, że zadanie lub odbiór wyników nadal wymaga
potwierdzenia. Wybierz **Resume**, aby sprawdzić to samo zgłoszenie.
**Stop unconfirmed** wymaga sprawdzenia zatrzymania przez **Retry stop**.
W obu przypadkach nowe Compute pozostaje zablokowane. **Run failed** oznacza
błąd bez oczekującego potwierdzenia. Licznik w Compute Engine pokazuje liczbę
ukończonych odcinków. Relaksacja i odpowiedź częstotliwościowa mogą tworzyć
jeden odcinek. Samo 0/1 nie wskazuje etapu obliczeń.

Jeśli w trakcie pracy panel dostanie anonimowy stan z zablokowaną sesją
i nadal ma lokalny identyfikator logowania, ukrywa dane konta i sprawdza
stan jeszcze dwukrotnie co 15 s. Wylogowanie przerywa sprawdzanie.
Po potwierdzonym błędzie na runnerze bez oczekujących wyników panel
nie proponuje wznowienia ani zatrzymania zakończonego zadania.

W trybie **Hybrid** pierwszy odcinek kontynuacji musi trafić na wybrany
runner. Etapy zdalne korzystają z jednego przydziału. Wejście stanowi
utrwalony opis sceny w trybie `strict` do 2 MiB. Całe badanie może obejmować
różne rodzaje obliczeń, w tym mody własne, odpowiedź częstotliwościową,
histerezę i analizę nieliniową. Grupy rozwijają się w kolejności wykonania.
Wyłączone węzły są pomijane. Do identyfikatorów obliczeń nie wlicza się
operacji konfigurujących pole, prąd ani próbkowanie. Dostępność konkretnej
metody zależy od renderera sceny, solvera oraz kwalifikacji obrazu.

Pliki siatki FEM zapisz obok modelu lub w jego podkatalogu. Fullmag kopiuje
je przed wysłaniem i sprawdza SHA-256 przy wznowieniu. Obsługiwane formaty
to .fullmag-mesh, .mesh.json, .npz, .msh i .mphtxt. Dwa ostatnie wymagają
sąsiedniego pliku z przyrostkiem .fullmag.json. Geometria importowana może
też zawierać powierzchnię .stl. Jeżeli projekt zapisał skrót powierzchni,
Fullmag sprawdza go przed wysłaniem. Łączny limit wynosi 32 pliki
i 128 MiB. Poprzedni stan magnetyzacji ma oddzielny limit 128 MiB.

Dla archiwum .fullmag-mesh o potwierdzonej sumie SHA-256 zmiana lokalizacji
źródła geometrii jest dozwolona, jeśli zgadza się też SHA-256 tego źródła.
Pozostałe parametry modelu nadal muszą odpowiadać danym zapisanym w siatce.
Archiwum trafia do wyników bez zmian i może zawierać pierwotne ścieżki
w metadanych pochodzenia.

Runner nie przyjmuje kodu użytkownika, dowolnych ścieżek, zmiany urządzenia
w trakcie badania ani dyrektyw zapisu, odczytu stanu i eksportu.
Makra wymagają rozwinięcia do etapów, a pętle parametryczne obsługuje
osobny mechanizm Study Sweep DAG.

Odpowiedź `GET /v2/platform/microlab/runners/readiness` z
`can_reserve=true` zawiera `release` i `sif_sha256`. Dla nowego żądania
`POST /v2/platform/microlab/runners` klient kopiuje je do
`expected_release` i `expected_sif_sha256`. Błąd HTTP 409
`RUNNER_RELEASE_CHANGED` oznacza, że trzeba odświeżyć wybór. Żądanie
z poprzedniej wersji aplikacji bez obu pól może wyłącznie odczytać istniejące
potwierdzenie pod tym samym UUID. Karta przydziału i okno Compute Engine
pokazują wersję zarezerwowaną dla tego zadania, także po kolejnej aktywacji.

W profilu Docker DEV `linux-native-v1` operator WSL ma dostęp do
zweryfikowanego katalogu etapu, danych Zarr, skryptu, manifestu i dziennika
wykonania. Maska ACL przywraca uprawnienia operatora na otwartych plikach
i katalogach przed potwierdzeniem odbioru. Nie przyznaje dostępu grupie ani
innym użytkownikom. Prywatny stan koordynatora i części pobieranych plików
pozostają oddzielone od wyników.

### Przydziały na żądanie i indywidualne rezerwacje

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

### Odbiór wyników wspólnego runnera

W osobnym katalogu `hybrid-<run_id>` Fullmag zapisuje dziennik
`.fullmag-runner.json` z opisem wejścia i identyfikatorami żądania.
Token i uchwyt logowania nie trafiają do dziennika. Po przerwaniu odbioru
**Resume** wraca do tej samej próby z uwierzytelnionym kontem właściciela.
Klient sprawdza sumy części, sumy plików oraz kompletność katalogu.
Weryfikuje tożsamość obliczenia, urządzenie i magnetyzację. Publikuje
wyniki w nowym katalogu bez nadpisywania zawartości. Dopiero wtedy
potwierdza odbiór MicroLabowi, który może posprzątać dane tej próby.

### Odbiór z bramy indywidualnego przydziału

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

Panel HOME używa lokalnego prefiksu `/v2/platform/microlab/runners`.

| Metoda i ścieżka | Zastosowanie |
|---|---|
| `GET` | Przydziały zalogowanego użytkownika. |
| `GET /readiness` | Sprawdzenie projektu, partycji i istniejącego przydziału. |
| `POST` | Rezerwacja z UUID żądania. |
| `GET /{runner_id}` | Sesje, licznik pracy i kolejka z podziałem na strony. |
| `GET /{runner_id}/log` | Log skojarzonego zadania Slurm. |
| `POST /{runner_id}/control` | Wznowienie wstrzymanego zgłoszenia lub zwolnienie węzła. |

W protokole v2 wpisy `metoda:precyzja` w `lanes` dotyczą podstawowego
urządzenia partycji. Na `proxima` tylko jawne wpisy `cpu:fdm:double`
i `cpu:fem:double` rozszerzają tę listę o obliczenia na CPU. Starsze
przydziały nie zyskują dodatkowych możliwości. Dla `pcss_runner` wartość
`pcss_defaults.requested_device` jest zapisywana jako `auto`. Urządzenie
dla obliczenia pochodzi z `scene.study.requested_device`. MicroLab
sprawdza je względem przypiętych możliwości. Fullmag porównuje otrzymany
wynik z żądaniem i urządzeniem ustalonym przy zapisie wejścia. Zachowuje
również pierwotny wybór `auto`, jeśli podał go użytkownik.

Ustawienia i wykonania mają prefiks `/v2/platform/microlab/remote-engine`.
Tryb `pcss_runner` zapisuje w polityce `runner_id` oraz opcjonalne
`continue_run_id`. Odpowiedź `/state` rozdziela polityki według identyfikatora
sesji w `session_policies`. Po zmianie konta klient nie może użyć powiązania
poprzedniego użytkownika. Wspólne konto Slurm nie identyfikuje użytkownika
MicroLaba. Kontrolę właściciela po stronie usługi uzupełniają kontrole
tożsamości przydziału, sesji i próby podczas wysyłania i odbierania danych.
Ograniczenia tego rozwiązania wynikają m.in. z praw procesów działających
na PCSS pod tym samym identyfikatorem systemowym. Użytkownicy mający
bezpośredni dostęp do wspólnego konta muszą być zaufani.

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

### Przygotowanie samodzielnych operacji w kliencie Python

Przed obliczeniem skrótu wejścia i wywołaniem `POST /steps` klient Python
rozwija scenę przez `fullmag.live.prepare_shared_study(scene)`. Każdy zwrócony
`SharedPoint` ma oddzielną scenę. Klient zapisuje operację, indeks i wartość
parametru obok identyfikatora wykonania. Ponowienie tego samego punktu
korzysta z zapisanego UUID żądania.

- `mesh` inicjalizuje siatkę modelu magnetycznego wraz z pomiarem w chwili
  początkowej. Przy eksporcie FEM sprawdź obecność topologii w wynikach.
- `compute_fields` wykonuje pomiar bez kroku LLG. Dostępne są średnie
  objętościowe `H_eff`, `H_ex`, `H_demag` i `H_ext` w A/m. Wyboru dokonuje
  pole `quantity`. Pomiar nie zapewnia pełnej mapy przestrzennej.
- `compute_energies` używa statystyk początkowych i dodaje energię całkowitą
  do tabeli. Składowe energii znajdują się w wierszu zerowym `scalars.csv`.
- `parameter_sweep` przyjmuje od 1 do 128 wartości `values` parametru
  `alpha`, `Ms`, `Aex`, `Dind` albo `Dbulk`. Przy wielu materiałach podaj
  `material_id`. Pole `stage` określa niezależną operację statyczną, Run lub
  Relax. Domyślną operacją jest pomiar energii. Każdy punkt zaczyna od
  oryginalnego stanu i dostaje osobny katalog wynikowy. Nie łącz punktów
  przez `predecessor`.

Po sprawdzeniu identyfikatorów klienta i dostawy pobierz pliki do prywatnego
katalogu. Przed ACK wywołaj `fullmag.live.verify_shared_delivery(directory,
snapshot=snapshot, step=step, manifest=manifest)`. Użyj własnej zapisanej
kopii wejścia. Wyjątek wstrzymuje potwierdzenie. Funkcja weryfikuje transport
i pochodzenie danych. Ocenę wyników fizycznych wykonuje odbiorca.
