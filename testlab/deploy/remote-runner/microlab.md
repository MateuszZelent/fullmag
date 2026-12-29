# FullMagValid na PCSS przez MicroLab

Hub kieruje pojedynczą próbę `solver_headless` do dedykowanego workera. Worker
przekazuje do kolejki MicroLaba jeden skrypt `headless` na próbę. Każda próba
dostaje własne zadanie Slurma. Nie wymaga otwartej sesji Control Room ani
rezerwacji Shared runner.

## Warunki i konfiguracja

1. Wybierz projekt MicroLaba z prywatnym katalogiem
   `workspace/scratch/fullmag_scratch`. Worker i proces PCSS muszą mieć
   dostęp do tych samych plików z prawami odczytu i zapisu. Sprawdź mapowanie
   UID użytkownika `node` w obrazie workera. Katalog próby ma prawa 0700.
   Skrypt uruchomiony na PCSS musi widzieć obok siebie pliki pakietu,
   mieć zapisywalny katalog i interpreter z zainstalowanym Fullmagiem.
   Udostępnij ten worker tylko zaufanym autorom scenariuszy, którzy mogą
   wykonywać Python na koncie projektu i korzystać z jego budżetu.
2. W Hubie wystaw oddzielny token wykonawcy `runner-solver` dla środowisk
   `env-fullmag-solver` i `env-fullmag-solver-gpu`. Ustaw w prywatnym
   pliku środowiska `FULLMAGVALID_HUB_URL`, unikalny `FMV_SOLVER_WORKER_ID`,
   `FMV_SOLVER_WORKER_TOKEN` i poniższe wartości. Token CLI MicroLaba przechowuj
   poza repozytorium i scratch. Worker loguje się bezpośrednio przez HTTPS
   do `amucontainers.orion.zfns.eu.org/api/v1`.

   ```dotenv
   FMV_MICROLAB_NODE=pcss
   FMV_MICROLAB_PROJECT_ID=123
   FMV_MICROLAB_CLI_TOKEN=<sekret konta MicroLab>
   FMV_MICROLAB_SCRATCH=/mnt/project/workspace/scratch/fullmag_scratch
   ```

3. Wdróż zgodne wersje Huba i workera. W osobnym projekcie wdrożeniowym
   wykonawcy użyj gotowego obrazu solvera oraz plików [compose.yaml](compose.yaml)
   i [compose.microlab.yaml](compose.microlab.yaml) w tej kolejności, wyłącznie
   z profilem `solver`. Dla samego CPU ustaw `FMV_MICROLAB_ENVS=env-fullmag-solver`.
   Sprawdź w Hubie rejestrację workera z kompetencją `microlab` i identyfikatorem
   `microlab-pcss`. Zwykłe stacje nie powinny używać prefiksu `microlab-`.

## Zlecenie

Wyślij jako uprawniony operator `POST /api/runs` w Hubie. Zastąp identyfikator
istniejącym scenariuszem solvera. Dla GPU wybierz `env-fullmag-solver-gpu`
i scenariusz z profilem GPU. Dla powtórzeń tego samego żądania HTTP przekaż
ten sam nagłówek `Idempotency-Key`.

```json
{
  "scenario_id": "id-scenariusza-cpu",
  "target_node_id": "microlab-pcss",
  "environment_id": "env-fullmag-solver"
}
```

Worker używa 10 CPU, 24 GB RAM i limitu `timeout_s` na partycji `standard`
lub `proxima` dla GPU. Czas oczekiwania na kolejkę wlicza się do budżetu
próby Huba. Podanie `target_commit` (pełny SHA) wymaga potwierdzenia rewizji
przez uruchomiony solver. Kolejka nie buduje podanej rewizji. Przebudowy,
brudne checkouty, UI, MuMax3 i zestawy repo pozostają poza tym trybem.
Dla jawnego wyboru PCSS Hub pomija współdzielony cache wyników.

Zdarzenie `microlab.submitted` zawiera ID zadania, projektu, partycję i UUID
zgłoszenia. Sprawdź stan końcowy, rzeczywisty run ID, wersję, urządzenie,
artefakty i werdykt Huba. Limit transferu wynosi 500 plików i 64 MiB łącznie
oraz końcowe 64 KiB każdego strumienia logu. Worker przekazuje zużycie CPU
i RAM procesu. Brak próbek obciążenia i pamięci GPU z PCSS może pozostawić
telemetrię niepełną. Obowiązują zwykłe bramki walidacji Huba.

Przy anulowaniu worker prosi o zatrzymanie znanego zadania. Utrata odpowiedzi
na zgłoszenie nie powoduje ponownej wysyłki. Przy niepewnym stanie lub
braku wyniku sprawdź nazwę `fmv-<UUID>` z logu w MicroLabie, potwierdź
zatrzymanie procesu, zachowaj wyniki i dopiero wtedy usuń prywatny katalog
próby o tej samej nazwie. Worker usuwa katalog po odebraniu wyniku.

## Prompt dla zespołu MicroLaba

> Chcemy uruchamiać próby FullMagValid z workera poza PCSS również bez
> montowania scratch. Obecny klient używa POST /api/v1/auth/cli-login,
> GET /api/v1/auth/me, POST /api/v1/tasks/fullmag z operacjami catalog,
> enqueue (mode=headless) i cancel oraz GET /api/v1/tasks/{id}.
> Sprawdź najpierw, czy istnieje udokumentowane API transferu pakietu.
> Jeśli tak, podaj jego kontrakt oraz przykład. Zachowaj zgodność istniejących
> klientów Fullmaga, Shared runner i UI.
>
> Potwierdź, czy enqueue uruchamia skrypt fmv-UUID/run.py w miejscu,
> z dostępem przez Path(__file__).parent do request.json, _testlab_supervisor.py,
> harness/, package/ oraz opcjonalnego _field3d_ref/. Interpreter musi móc
> uruchomić przez sys.executable supervisor z tych plików i importować fullmag.
> Wynik result.json jest publikowany atomowo w katalogu skryptu również
> przy niezerowym kodzie solvera. Jeśli skrypt jest kopiowany osobno, zapewnij
> przeniesienie całego katalogu próby i synchronizację wyniku przed statusem
> końcowym. Podaj wymagania UID, uprawnień, limity i reguły retencji.
>
> Dla pracy bez mountu dodaj do catalog wersjonowaną flagę możliwości
> fullmagvalid_bundle_v1 i operacje przesłania plików do prywatnego katalogu
> próby, zatwierdzenia manifestu oraz uzgodnienia request_id po utracie
> odpowiedzi. Powiąż pakiet z owner_id, project_id i request_id. Weryfikuj
> rozmiary, SHA-256, ścieżki względne, brak symlinków i uprawnienia projektu.
> Powtórzenie identycznego zgłoszenia musi zwrócić ten sam task_id, a zmiana
> zawartości pod tym samym kluczem ma dać konflikt. Nie udostępniaj tokenów
> w procesie obliczeniowym. Udostępnij result.json przez results i chunk
> z wersją, rozmiarem i sumami kontrolnymi także dla FAILED. Dodaj TTL
> niezatwierdzonych pakietów oraz potwierdzenie odbioru przed zwolnieniem danych.
>
> Udostępnij przed wysłaniem zadania pełny git_commit obrazu i obsługiwane
> kombinacje FDM/FEM, CPU/GPU oraz precyzji. Odrzuć niedostępną wymaganą
> rewizję lub GPU przed zajęciem zasobów. Po wykonaniu zwróć rzeczywisty
> digest obrazu, SHA, host, Slurm ID, UUID GPU oraz próbki użycia GPU i VRAM.
> Dostarcz OpenAPI, przykładowy przebieg CPU i GPU, testy utraty odpowiedzi,
> anulowania, złego SHA, braku uprawnień i odbioru po awarii. Wskaż zmiany
> klienta potrzebne do przełączenia z katalogu współdzielonego na nowe API.
