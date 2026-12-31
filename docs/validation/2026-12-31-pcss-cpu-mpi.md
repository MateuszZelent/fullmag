# Fullmag na PCSS. Porównanie Solve CPU na jednym, dwóch i trzech węzłach

31 grudnia 2026 r. W badanym modelu **FDM osiągnął najkrótszy czas na dwóch węzłach**.
Trzeci węzeł wydłużył pętlę o 14,6% względem dwóch. **FEM przyspieszył 2,78 raza
na trzech węzłach** względem jednego. To pomiar skalowania jednego zadania MPI
dla stałego rozmiaru każdej siatki. Dla każdej konfiguracji wykonano trzy
oddzielne symulacje. Mała liczba prób i współdzielone węzły ograniczają
możliwość uogólnienia wyniku.

## Czas i pamięć

| Metoda | Węzły | Mediana pętli [s] | Min–max pętli [s] | Przyspieszenie pętli | Mediana srun [s] | RSS procesu [MiB] | Suma szczytów [MiB] |
|---|---:|---:|---:|---:|---:|---:|---:|
| FDM | 1 | 6,304 | 6,268–6,332 | 1,00× | 12,274 | 157,6 | 157,6 |
| FDM | 2 | 4,177 | 4,120–4,196 | 1,51× | 7,885 | 140,1 | 278,7 |
| FDM | 3 | 4,787 | 4,719–4,799 | 1,32× | 8,185 | 130,4 | 389,1 |
| FEM | 1 | 74,137 | 73,898–74,466 | 1,00× | 75,390 | 156,2 | 156,2 |
| FEM | 2 | 38,258 | 38,192–38,674 | 1,94× | 39,392 | 158,5 | 315,7 |
| FEM | 3 | 26,653 | 26,579–28,240 | 2,78× | 27,791 | 155,3 | 464,8 |

Czas pętli to największy pomiar `MPI_Wtime` pośród rang, od bariery przed
pierwszym krokiem do ostatniej redukcji. Mediany obejmują trzy takie pomiary.
Czas `srun` obejmuje też uruchomienie kontenerów, przygotowanie operatorów i
zapis. Pomija oczekiwanie na rezerwację, komunikację klienta z bramą i późniejszą
kontrolę artefaktów. Przyspieszenie jest ilorazem median dla tej samej metody.

RSS procesu to największy `ru_maxrss` solvera ze wszystkich rang i prób,
przeliczony z KiB na MiB. Ostatnia kolumna to największa z trzech sum szczytów
procesów. Poszczególne szczyty mogły wystąpić w różnych chwilach. Osobny
`MaxRSS` kroku w Slurmie ma inny zakres i próbkowanie. Na jeden węzeł przypadła
jedna ranga. Spadek RSS FDM na rangę wyniósł 17,3% między jednym a trzema
węzłami. Dla FEM RSS pozostał zbliżony. Łączny koszt pamięci wzrósł.
Początkowa siatka FEM jest replikowana. Ten model mieści się na jednym
węźle i nie sprawdza jeszcze granicy pojemności pamięci klastra.

## Zgodność obliczeń

Próbą odniesienia była pierwsza symulacja **tej samej metody** na jednym węźle.
Złożono pełne wektory magnetyzacji z końcowych plików rang według globalnego
identyfikatora komórki lub wierzchołka. Sprawdzono kompletność i unikalność
identyfikatorów. Dla średniej magnetyzacji i energii porównano każdy z 40
punktów czasowych. Tabela pokazuje najgorszy wynik z trzech prób.

| Metoda | Węzły | Maks. różnica składowej pola końcowego | RMS długości różnicy wektorów | Maks. różnica składowej średniej | Względna różnica energii |
|---|---:|---:|---:|---:|---:|
| FDM | 2 | 0 | 0 | 1,88e−14 | 4,66e−14 |
| FDM | 3 | 0 | 0 | 1,91e−14 | 4,35e−14 |
| FEM | 2 | 3,81e−13 | 8,12e−14 | 5,34e−14 | 9,09e−15 |
| FEM | 3 | 4,92e−13 | 1,04e−13 | 9,38e−14 | 7,44e−15 |

Wektory są znormalizowane. Użyto średniej objętościowej. Względna różnica
energii to maksimum bezwzględnych różnic w czasie podzielone przez maksimum
wartości bezwzględnej energii odniesienia. Zsumowano wymianę, energię Zeemana i
demagnetyzację. Maksymalne raportowane odchylenie normy od jedności wyniosło
3,33e−16 dla FDM i 2,22e−16 dla FEM. Końcowe wartości odniesienia wynoszą

- FDM — ⟨m⟩ = (0,9999432554, 0,0026203838, −0,0070151786), E = 4,23285836e−17 J.
- FEM — ⟨m⟩ = (0,9999608827, 0,0024082908, −0,0070249795), E = 1,11708082e−17 J.

Dwie metody mają różne siatki i warunki brzegowe demagnetyzacji. W szczególności
bardzo cienka warstwa powietrza w FEM wpływa na energię. Porównanie ocenia
wpływ podziału MPI. Badanie zgodności fizycznej FDM z FEM wymaga osobnego
testu zbieżności względem siatki i rozmiaru otoczenia.

## Model i wykonanie

Prostopadłościan 288 × 192 × 24 nm, jednorodny stan początkowy (1, 0, 0),
Ms = 800 000 A/m, A = 13 pJ/m, α = 0,02, γ₀ = 221 100 m/(A·s),
H = (0, 40 000, 12 000) A/m. Włączono wymianę, pole zewnętrzne i
demagnetyzację. Wykonano 40 stałych kroków RK4 po 20 fs, łącznie 0,8 ps.
W obu przypadkach użyto `fullmag.cpu_mpi.box.v1`.

- [FDM](../physics/0400-fdm-exchange-demag-zeeman.md) — 96 × 64 × 8 komórek po 3 nm,
  49 152 wektory, rozproszony splot z użyciem FFTW MPI.
- [FEM](../physics/0413-fem-cpu-mpi-llg-rk4.md) — 48 × 32 × 4 komórek po 6 nm,
  36 864 magnetyczne tetraedry, 8 085 wierzchołków magnetycznych P1.
  Jedna warstwa powietrza i zerowy potencjał na zewnętrznej granicy.

Na partycji `standard` każdy węzeł przydzielał 10 CPU i 24 GiB. Krok otrzymał
6 CPU na rangę i `OMP_NUM_THREADS=6`. To ograniczenie zasobów, bez pomiaru
wykorzystania poszczególnych rdzeni. Użyto `srun --exact --kill-on-bad-exit=1
--cpu-bind=cores --mpi=pmix_v5 --cpus-per-task=6`, HPC-X 2.18.1, Open MPI
4.1.7a1 i UCX 1.16. Na każdej randze wielowęzłowej potwierdzono wybór
`rc_mlx5` w protokołach UCX, urządzenie InfiniBand oraz wzrost liczników
nadawania i odbierania. Port EDR zgłaszał 100 Gb/s. To nominalna szybkość
łącza. Liczniki portu mogą też uwzględniać ruch innych użytkowników.

| Węzły | Rezerwacja Slurm | Kroki FDM | Kroki FEM | Przedział pomiarów według Slurma |
|---:|---:|---|---|---|
| 1 | 9918472 | 0, 2, 4 | 1, 3, 5 | 08:09:59–08:14:41 |
| 2 | 9918498 | 0, 2, 4 | 1, 3, 5 | 08:22:15–08:25:17 |
| 3 | 9918500 | 0, 2, 4 | 1, 3, 5 | 08:25:54–08:28:24 |

Wszystkie 18 kroków obliczeniowych zakończyło się jako `COMPLETED` z kodem
`0:0`. Rezerwacje zwolniono po odczytaniu wyników. Stąd stan `CANCELLED`
zadania nadrzędnego. Zestawienie pomija wcześniejsze próby ze współbieżnym
obciążeniem tych samych hostów, rozruch i próby diagnostyczne.

Kwalifikacja operatorska użyła prywatnej instalacji na PCSS, skryptu rezerwacji,
potwierdzenia listy hostów i bramy Solve w trybie `pcss_runner`. Jeden węzeł
stanowi osobną kalibrację. Publiczny kontrakt rezerwacji obejmuje dwa i trzy
węzły. Uruchomienie przez konto użytkownika w produkcyjnym MicroLabie oraz
pozostałe tryby wymagają własnego sprawdzenia po instalacji zaufanej bramy.
[Kontrakt integracji](../specs/microlab-remote-engine-v1.md) ogranicza tę
ścieżkę do pojedynczego, jednorodnego prostopadłościanu z obsługiwanymi
członami LLG i stałym krokiem RK4.

## Diagnoza pamięci i odtwarzalność

W próbach diagnostycznych FDM na dwóch węzłach wystąpił duży wzrost RSS.
Sama zmiana `MALLOC_MMAP_THRESHOLD_=8388608` dała 1 998 492 i 2 009 356 KiB
dla 40 kroków oraz 3 873 348 KiB dla 80 kroków. Po niezależnej zmianie
`UCX_RCACHE_ENABLE=n` uzyskano 143 240 i 143 492 KiB dla odpowiednio 40 i 80
kroków na tych samych hostach. Końcowe pomiary obu metod używały
`UCX_RCACHE_ENABLE=n` i `UCX_TLS=rc,sm,self`. Obserwacja dotyczy tej wersji
stosu MPI i UCX. Dłuższy test z większą siatką pozostaje potrzebny do oceny
retencji pamięci.

Zadanie budujące 9918442 użyło [recepty PCSS](../../scripts/ci/pcss_cpu_mpi_build.sbatch).
Wszystkie 38 plików wejściowych archiwum źródeł porównano z kodem
`c229c2b2a424b6e00bf266e15a390033e05b055f`. Do obrazu dołączono prywatny,
przypięty pakiet FFTW double z biblioteką MPI. Skróty SHA-256 zapisano poniżej.

| Artefakt | SHA-256 |
|---|---|
| SIF | `2601e1a9c2e9d6f5e92de483b637e36f5ca4f0a64b6bdc997b2ee74699896995` |
| sources.tar | `c45b14530f5e48bade0d3361fae723cef189802f1eb8462e5c241ac80bd2fe33` |
| fftw.tar | `4c3f155f6e7cd9fbee07860a6c755590cad40182ecbd12c4ed84656564020b8e` |
| fullmag_cpu_mpi_solve | `7e305f2d66eb94e6d66124b67b663b69929e58bacb57041eeaa75966d73e5018` |
| solve_gateway.py | `123abb778f22914c777b80ac648d836b0388bc79ea1f0d6e57744fdf5755e9a2` |
| solve_rank.py | `94503116a43696769aa88c849ab54a4dcbe29670625da053a35990aa958ce3ef` |

Poniższe polecenia z zainstalowanym pakietem Fullmag odtwarzają oba modele.
W celu powtórzenia pomiarów po instalacji zaufanej bramy użyj procedury
`qualify_box.py` z katalogu `backend/scripts/fullmag_pcss/cpu-mpi-v1` MicroLaba.
Skrypt operatora wprowadzono po eksperymencie. Odtworzył on w trybie offline
18 identycznych żądań. Publiczna ścieżka użytkownika pozostaje oddzielna.

```bash
python3 scripts/analysis/pcss_cpu_mpi_model.py fdm > fdm.json
python3 scripts/analysis/pcss_cpu_mpi_model.py fem > fem.json
```

W archiwum wyników katalog `controlled/<fdm|fem>/<1|2|3>/<1|2|3>/` grupuje
metodę, liczbę węzłów i powtórzenie. Każdy zawiera model `cpu_box.py`,
sąsiedni `cpu_box.zarr`, wejście tekstowe, pola rang, przebieg, pomiary,
potwierdzenia bramy i logi UCX. Poniższe polecenie odtwarza porównanie
z surowych danych, przy ustawionym katalogu archiwum w `RESULTS`.

```bash
python3 scripts/analysis/pcss_cpu_mpi_compare.py --root "$RESULTS/controlled" --output comparison.json
```
