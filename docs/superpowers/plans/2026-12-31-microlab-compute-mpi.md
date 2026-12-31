# Plan wdrożenia obliczeń wielowęzłowych w Compute

> Do realizacji etapów użyj procedury `superpowers:executing-plans`. Zaznaczaj tylko punkty poparte wynikami weryfikacji.

**Cel** — użytkownik otwiera swoją symulację, wybiera Remote Solver, FEM CPU lub FDM CPU, 5 węzłów, 6 CPU na węzeł i InfiniBand. Compute odsyła komplet wyników do tej samej sesji. Zmiana liczby węzłów nie może zmieniać modelu, wymaganych wyników ani kryteriów zakończenia.

**Architektura** — Fullmag utrwala rewizję badania, waliduje je i buduje kanoniczny ProblemIR. MicroLab jest jedynym koordynatorem przydziałów, uruchomienia, transportu i odzyskiwania. Jedna symulacja ma jeden świat MPI. Niezależne punkty serii mają osobne światy i osobne wyniki.

**Technologie** — Python DSL, Rust, Control Room, MicroLab FastAPI i PostgreSQL, Slurm, MPI z InfiniBand, MFEM, rozproszona FFT, Zarr.

**Kontrakty** — [Compute Engine](../../specs/microlab-remote-engine-v1.md), [zasoby](../../specs/compute-resource-execution-v1.md) i [kontrola możliwości](../../specs/capability-matrix-v0.md).

## Stan wejściowy i ograniczenia

- Dla wszystkich siedmiu trybów istnieje wspólne planowanie i obsługa cyklu rezerwacji MPI. Osobny Solve v1 przyjmuje Box RK4 i zwraca podsumowanie. Nie zastępuje zwykłego Compute. Test rezerwacji nie potwierdza wykonania skryptu.
- Wariant 5 × 6 oznacza pięć procesów, po sześć wątków. Cztery CPU na węzeł służą obsłudze zadania. Łącznie przydzielamy 50 CPU, solver wykorzystuje 30. Przy 24 GiB na węzeł limit łączny to 120 GiB.
- Zakres pierwszej wersji obejmuje 1–15 węzłów z jednym procesem na węzeł. Przy 2 i 3 węzłach możliwe są dwa procesy na węzeł. Podział CPU między procesy musi być całkowity. Limity konta i dostępność mogą dodatkowo ograniczać wybór.
- Wszelki ruch do PCSS, także odczyt, wdrożenie, odbiór i zwalnianie zasobów, wyłącznie przez uwierzytelniony interfejs działającego MicroLaba. Brak operacji lub uprawnień ma zatrzymać dany etap. Agent nie wchodzi na klaster innym kanałem.
- Lokalny build i testy integracji Fullmaga wykonuj w grupie Docker Compose właściwego worktree. Przed zmianami numerycznymi uaktualnij notę naukową zgodnie z kontraktem projektu. Każdy etap zakończ osobnym przeglądem i commitem wraz z wynikami.

## Pięć przypadków wymagających szczególnej kontroli

1. Geometria inna niż prostopadłościan, wiele materiałów i niestandardowa siatka muszą przejść bez uproszczeń.
2. Przy wznowieniu z inną liczbą procesów każda komórka lub wierzchołek odzyskuje dokładnie jeden stan.
3. Podwójne Compute i zerwanie połączenia nie mogą zdublować rozliczenia ani utracić wyników.
4. Nieaktywny transport InfiniBand, brak operatora lub wymuszone GPU muszą dać konkretny komunikat przed kosztem właściwego Solve.
5. Zależne etapy zachowują kolejność i kompletny stan. Niezależne punkty nie mogą przejąć stanu poprzedniego wariantu.

## 1. Jeden kontrakt modelu i przydziału

- [x] W kliencie Python połączyć ustawienia Remote Engine z `study.resources` i `ComputeResources`. Sprawdzić zachowanie żądania w obie strony dla walca w FEM i FDM w `packages/fullmag-py/tests/test_compute_resources.py`.
- [ ] W `crates/fullmag-api/src/router_v2/handlers/platform/microlab/remote_engine/study.rs` utrwalać dokładną rewizję, źródło, `ProblemIR`, wejściowe pliki siatek i pól, harmonogram danych wyjściowych oraz skróty. Zmiana w trakcie przygotowania ma zwrócić konflikt. Przez JSON przesyłać tylko opis i odwołania do artefaktów.
- [ ] W `remote_engine/mpi_policy.rs` porównać żądanie z rzeczywistym profilem puli i obrazem. Sprawdzić wszystkie etapy, operatory, integratory, precyzję, warunki brzegowe, pamięć oraz możliwość zapisania zamówionych pól. Brak pokrycia dowolnego etapu blokuje wykonanie i wskazuje jego nazwę.
- [x] W `packages/fullmag-py/tests/test_microlab_mpi_study_parity.py` porównać lokalny ProblemIR z żądaniem 5 × 6 po usunięciu wyłącznie pola zasobów, także po ponownym wczytaniu skryptu. Sprawdzono dwa materiały, impuls pola i Relax → Run w FEM oraz FDM. Osobny przypadek FEM sprawdza plik siatki tetraedrycznej i integrator Heuna. Konflikt z wymuszonym GPU odrzucany jest niezależnie od kolejności ustawień. To porównanie wejść. Zgodność wyników wymaga prób z punktu 6.

## 2. Brama MicroLaba dla pełnego badania

- [ ] W `backend/app/routers/task_queue_routes/fullmag.py` i `backend/app/services/fullmag_mpi/` dodać wersjonowany kontrakt badania obok zamkniętego formatu v1. Powiązać konto, projekt, identyfikator żądania, rewizję, skróty wejść, przydział, próbę i wydanie. Test z pomylonym projektem lub poprzednią próbą musi zostać odrzucony bez alokacji.
- [ ] W katalogu MicroLaba wystawić możliwości podpisanego wydania dla każdej partycji. Weryfikować skróty obrazu i operatora oraz ograniczenia konta w API i procesie kolejki. Zapewnić administratorowi w MicroLabie sposób aktywacji zatwierdzonego wydania, kontroli gotowości i wycofania bez zmiany uruchomionych prac.
- [ ] Po przydziale zweryfikować liczbę różnych hostów, mapę procesów, przydział CPU i pamięci oraz transport w tej samej konfiguracji co Solve. Zachować potwierdzenie komunikacji między hostami przez InfiniBand. Test bez RDMA ma zwrócić błąd przed integracją. Jednego hosta nie traktować jako dowodu połączenia między węzłami.
- [ ] Przy timeout po przyjęciu zadania odzyskać stan po UUID. Przetestować dwukrotne kliknięcie, przerwę między zapisem a odpowiedzią, restart procesu kolejki oraz idempotentne anulowanie.

## 3. Podział jednej symulacji na procesy

- [ ] W `native/mpi/solve.cpp` i `solve.hpp` przyjmować zweryfikowaną reprezentację planu solvera i zasobów. Nie uruchamiać skryptu użytkownika osobno na każdej randze. Sprawdzić uszkodzony fragment danych i kolektywne zakończenie bez zawieszenia pozostałych procesów.
- [ ] W `native/mpi/solve_fem.cpp` zastąpić wymóg generowania siatki kartezjańskiej w nowej ścieżce odczytem docelowej siatki z airboxem, regionami i globalnymi identyfikatorami. Podzielić elementy, rozwiązać współwłasność stopni swobody. Usunąć konieczność trzymania pełnej siatki na każdym węźle. Testować podział niejednorodny i proces z samym powietrzem.
- [ ] W `native/mpi/solve_fdm.cpp` i `backends/fdm/cpu/distributed/` przekazać maskę aktywności, identyfikatory materiałów, tekstury i warunki brzegowe. Zweryfikować wymianę warstw sąsiadów, rozkład FFT, niepodzielne wymiary, puste fragmenty i zgodność identyfikatorów po transpozycjach.
- [ ] Dla każdej metody podłączać kolejne operatory zgodnie z pełnym planem Fullmaga. Krok adaptacyjny musi mieć wspólny błąd i decyzję o przyjęciu, relaksacja wspólne kryterium zbieżności, przebiegi losowe odtwarzalny stan niezależny od liczby rang. Porównać także odrzucone kroki i dokładne momenty próbkowania. Dla modów własnych, transportu i sprzężeń zebrać oddzielne dowody poprawności.
- [ ] Przekazać ograniczenia pamięci do planera. Sprawdzić skalowanie słabe i model większy niż limit jednego węzła dopiero po pomiarze pamięci przygotowania, wymiany, FFT i zapisu. Nie wnioskować o pojemności na podstawie przyspieszenia.

## 4. Powrót danych i wznowienie

- [ ] W `remote_engine/execution.rs` oraz po stronie bramy zapewnić zgodny zapis Zarr i manifestu wszystkich wymaganych pól, tabel, czasu, energii, stanu integratora, przyczyny zakończenia i pochodzenia danych. Uzgadniać fragmenty po globalnych identyfikatorach. Symulować zduplikowany fragment i brak jednego z pięciu procesów.
- [ ] Zapisać checkpoint dopiero po potwierdzeniu wszystkich części. Porównać nieprzerwany przebieg na pięciu węzłach ze wznowieniem 5 → 2 oraz 2 → 5. Wymagać zgodności fizycznej z góry określonej dla danej metody i precyzji.
- [ ] Po przerwaniu odbioru pobrać brakujące fragmenty po ponownym logowaniu właściciela. Potwierdzić odbiór dopiero po walidacji kopii lokalnej i ponownym otwarciu wyników w Control Room.

## 5. Cykl życia w siedmiu trybach

Wspólne wejście to zatwierdzony plan i manifest z punktów 1–2. Wyjściem jest zweryfikowany zestaw z punktu 4. Dla każdego trybu wykonać osobno test pozytywny FEM, FDM, anulowanie, zerwanie połączenia i sprawdzenie właściciela.

| Tryb | Warunek odbioru |
|---|---|
| On demand, `pcss_per_compute` | Zwykłe Compute pobiera przydział i zwalnia go po odbiorze. Brak ręcznego importu JSON. |
| Keep reserved, `pcss_reserved` | Dwa obliczenia wykorzystują ten sam zgodny przydział. Zmiana topologii nie przejmuje poprzedniej rezerwacji. |
| Shared Runner, `pcss_runner` | Kontrola tożsamości i topologii przy dołączeniu. Izolacja sesji, kolejka i bezpieczne opróżnienie. |
| Headless, `headless` | Skrypt uruchamia się raz. Wyniki i raport są dostępne po wyjściu klienta. |
| Remote session, `remote-controlled` | Ponowne połączenie odtwarza stan tej samej próby bez ponowienia Solve. |
| Interactive WebUI, `remote` | Jedna sesja steruje całym światem MPI. Zamknięcie karty nie powiela obliczenia. |
| Pool, `pool` | Każdy niezależny wariant ma własny przydział. Limit uwzględnia równoczesne warianty razy węzły na wariant. |

- [ ] W `study_dag_orchestrator.rs` zachować graf zależności i przekazywanie checkpointów. Dla pięciu niezależnych parametrów porównać pięciu pracowników po jednym węźle z jednym pracownikiem na pięciu węzłach. Raportować przepustowość serii osobno od czasu jednego Solve.
- [ ] W `apps/control-room/src/kernel/layout/compute-engine/` zastąpić blokadę wysyłki dla zgodnych badań potwierdzeniem możliwości wykonawcy. Weryfikować bieżącą sesję, profil, skrót i koszt przed Compute. Testować zmianę konta podczas planowania, równoczesne otwarcie dwóch projektów i próbę wykorzystania niezgodnego runnera.

## 6. Próba odbiorowa w MicroLabie

- [ ] Najpierw uruchomić zwykły Remote Solver FEM CPU dla tej samej rewizji na 1 i 5 węzłach z 6 CPU solvera na węzeł. Zachować identyfikatory z MicroLaba, wersję, mapę procesów, potwierdzenie RDMA i pełne wyniki. Powtórzyć dla FDM.
- [ ] Dla obu metod i siedmiu trybów porównać 1, 2 i 3 węzły, następnie 5, 10 i 15 w granicach limitów projektu. Przed serią sprawdzić koszt. Przy każdym rozmiarze co najmniej trzy próby, przeplatana kolejność, osobno warianty zimne i rozgrzane.
- [ ] Zmierzyć oczekiwanie, przygotowanie, pętlę solvera, zapis i pełne Compute do otwarcia wyniku. Podać medianę, rozrzut, iloraz czasu jednego węzła do czasu N węzłów, efektywność i koszt CPU. Raportować szczyt na proces, szczyt na węzeł i szczyt jednoczesny, jeśli występuje w telemetrii. Suma maksimów procesów nie oznacza szczytu jednoczesnego.
- [ ] Porównać pola, energię, średnią magnetyzację, czas zakończenia i integralność checkpointów z wykonaniem jednowęzłowym tej samej metody oraz z referencją lokalną. Wynik przyspieszenia wolno podać wyłącznie dla zgodnych przebiegów. Nie zastępować brakującego pomiaru wcześniejszym testem poza MicroLabem.
