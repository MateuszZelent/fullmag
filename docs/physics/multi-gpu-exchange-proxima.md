# Jeden model na czterech GPU Proximy · wymiana i demagnetyzacja FFT w FP64

**Decyzja techniczna, 25.12.2026.** Najpierw porównujemy pole i energię wymiany na jednym węźle dla 1, 2 i 4 części tego samego stanu. Uruchomienie produkcyjnego Solve na wielu GPU pozostaje zablokowane. Po próbach operatorów mierzymy pełne kroki Heuna z rozproszoną demagnetyzacją w prywatnym interfejsie natywnym. Zachowujemy DSL, IR, publiczne ABI, rezerwacje i format wyników solvera.

(mg-problem-statement)=
## 1. Co musi pozostać wspólne

Cztery karty mają liczyć jeden stan magnetyzacji, jeden krok czasu i jedną decyzję o zbieżności. Wybór jednej karty z listy [ADR 0090](../adr/0090-multi-gpu-selection-and-session-reservation.md) oraz niezależne przebiegi [ADR 0093](../adr/0093-parametric-study-loops-and-pcss-dag-orchestration.md) rozwiązują inne zadania. Zgodnie z [opisem PCSS](https://wiki.man.poznan.pl/kdm/Eagle) węzeł GPU Proxima ma cztery H100. Dostępność P2P, wersję sterownika, topologię połączeń, limit pamięci i rzeczywistą maskę kart trzeba zmierzyć w przydziale.

| Ścieżka | Rola w teście | Stan produkcyjnego Solve na wielu GPU |
|---|---|---|
| FDM CPU | Niezależna suma po wiązaniach do porównań z GPU. Docelowo także CpuReference | Poza zakresem. MPI mechaniki nie kwalifikuje magnetyki |
| FDM GPU | Osobny test wymiany i kwalifikacja rozproszonego demag FFT w pełnym kroku Heuna | Niedostępny. Trwa kwalifikacja ścieżki natywnej |
| FEM CPU | Mała, analityczna macierz P1 do sprawdzenia znaków i objętości. Docelowo także MFEM CPU | Poza zakresem |
| FEM GPU | Podział wierszy operatora P1, w tym wspólnych węzłów | Niedostępny. Docelowo ParMesh i rozproszony układ hypre |

(mg-governing-equations)=
## 2. Kontrakt testu operatora

Stosujemy [definicję FDM](0400-fdm-exchange-demag-zeeman.md) i [sformułowanie FEM](0410-fem-exchange-demag-zeeman-mfem-gpu.md). Po zgrupowaniu różnic magnetyzacji na krawędziach otrzymujemy

```{math}
:label: mg-field
\mathbf H_i = \frac{2}{\mu_0 M_s V_i}
    \sum_{j\ne i}g_{ij}(\mathbf m_j-\mathbf m_i).
```

```{math}
:label: mg-energy
E = \sum_{i<j}g_{ij}\lVert\mathbf m_i-\mathbf m_j\rVert^2
  = -\frac{\mu_0 M_s}{2}\sum_i V_i\,\mathbf m_i\cdot\mathbf H_i .
```

Każdą parę w pierwszej sumie liczymy raz. Równość wynika z symetrii wag po zsumowaniu obu orientacji. W drugiej sumie uczestniczą tylko wiersze właściciela. Ujemna pochodna energii podzielona przez $\mu_0 M_s V_i$ daje pole w A/m.

(mg-symbols-and-si-units)=
## 3. Symbole i jednostki SI

| Symbol | Znaczenie | SI |
|---|---|---|
| $i$ | indeks komórki lub węzła | $1$ |
| $j$ | indeks sąsiada | $1$ |
| $g_{ij}$ | symetryczna waga połączenia | $\mathrm{J}$ |
| $V_i$ | objętość komórki lub masa skupiona P1 bez gęstości | $\mathrm{m^3}$ |
| $\mu_0$ | przenikalność magnetyczna próżni | $\mathrm{H\,m^{-1}}$ |
| $M_s$ | magnetyzacja nasycenia | $\mathrm{A\,m^{-1}}$ |
| $\mathbf m_i$ | wektor magnetyzacji zredukowanej | $1$ |
| $\mathbf m_j$ | magnetyzacja zredukowana sąsiada | $1$ |
| $\mathbf H_i$ | pole wymiany | $\mathrm{A\,m^{-1}}$ |
| $E$ | energia wymiany | $\mathrm{J}$ |
| $A$ | stała wymiany | $\mathrm{J\,m^{-1}}$ |
| $d_{ij}$ | rozstaw środków komórek wzdłuż osi połączenia | $\mathrm m$ |
| $K_{ij}$ | wyraz macierzy sztywności P1 bez stałej wymiany | $\mathrm m$ |
| $\sum$ | suma po wskazanych indeksach | $1$ |
| $\lVert\cdot\rVert$ | norma euklidesowa magnetyzacji zredukowanej | $1$ |

(mg-assumptions-and-validity)=
## 4. Zakres

Materiał jednorodny, dodatnie $A$, $M_s$ i $V_i$, jednostkowa magnetyzacja, swobodny brzeg, FP64. Stałe testowe to $A=13\cdot10^{-12}\,\mathrm{J/m}$, $M_s=8\cdot10^5\,\mathrm{A/m}$ i $\mu_0=4\pi\cdot10^{-7}\,\mathrm{H/m}$ zgodnie z konwencją backendu. Brak masek, PBC, nierównych materiałów, korekt brzegowych, demagnetyzacji i dynamiki. Przed rozszerzeniem zakresu trzeba przenieść też metadane połączeń, warunki brzegowe i indeksy redukcji periodycznej.

(mg-python-api)=
## 5. Co można dziś zapisać w Pythonie

Poniższy przykład testuje wyłącznie deskryptor zasobów. Można go uruchomić bez CUDA. Oczekiwany wynik to słownik z sekcji 6. Nie istnieje jeszcze publiczny przykład obliczenia tej symulacji na czterech GPU.

```python
# %% Opis topologii jednego zadania
import fullmag as fm

request = fm.ComputeResources(
    gpu=fm.GpuResources(devices_per_task=4),
    parallelism=fm.DistributedResources(
        ranks=4, threads_per_rank=2, ranks_per_node=4, gpus_per_rank=1
    ),
)
# %% Kontrola zapisu i odczytu
wire = request.to_ir()
assert fm.ComputeResources.from_ir(wire) == request
print(wire)
```

| Parametr | Typ | Domyślnie | SI | Walidacja | Znaczenie | Wsparcie | Ścieżka w metadanych |
|---|---|---|---|---|---|---|---|
| `ComputeResources.gpu` | GpuResources lub None | None | $1$ | zgodny budżet GPU | żądanie GPU | FDM/FEM, tylko opis | `compute_resources.gpu` |
| `ComputeResources.parallelism` | DistributedResources lub None | None | $1$ | iloczyn rang i GPU na rangę równy budżetowi | topologia obliczeń | FDM/FEM, tylko opis | `compute_resources.parallelism` |
| `GpuResources.devices_per_task` | int | 1 | $1$ | 1…2³²−1, dla single_process tylko 1 | liczba kart na zadanie | FDM/FEM, tylko opis | `compute_resources.gpu.devices_per_task` |
| `DistributedResources.ranks` | int | required | $1$ | 1…2³²−1 | liczba rang | FDM/FEM, tylko opis | `compute_resources.parallelism.ranks` |
| `DistributedResources.threads_per_rank` | int | required | $1$ | 1…2³²−1, zgodne z jawnym CPU threads | wątki na rangę | FDM/FEM, tylko opis | `compute_resources.parallelism.threads_per_rank` |
| `DistributedResources.ranks_per_node` | int | required | $1$ | 1…ranks | rangi na węzeł | FDM/FEM, tylko opis | `compute_resources.parallelism.ranks_per_node` |
| `DistributedResources.gpus_per_rank` | int | 0 | $1$ | 0…2³²−1, iloczyn z ranks mieści się w u32 | karty na rangę | FDM/FEM, tylko opis | `compute_resources.parallelism.gpus_per_rank` |

(mg-problem-ir)=
## 6. ProblemIR

Fragment wartości pola `compute_resources` w metadanych. Domyślne `selection_policy=auto` i `allocation_mode=on_compute` są pomijane przez serializator. `device_uuids` jest pustą listą dla domyślnego `any_compatible`. Nie zapisujemy tu fizycznych UUID jako wyniku wyboru.

```json
{
  "schema_version": "compute_resources.v1",
  "target": {"kind": "local"},
  "cpu": {"threads": "auto", "affinity": "auto", "native_threads": "auto", "blas_threads": "auto"},
  "ram": {}, "scratch": {},
  "parallelism": {"kind": "distributed", "ranks": 4, "threads_per_rank": 2, "ranks_per_node": 4, "gpus_per_rank": 1},
  "placement": "balanced",
  "gpu": {"selector": "any_compatible", "device_uuids": [], "devices_per_task": 4}
}
```

(mg-round-trip-and-failure-semantics)=
## 7. Od żądania do przydziału

`requested intent` zachowuje powyższy opis nawet w razie odmowy. `validation errors` obejmują niespójny iloczyn rang i GPU na rangę, wartość logiczną zamiast liczby całkowitej, brak czterech GPU w budżecie i przekroczenie u32. `unsupported combinations` obejmują wykonanie rozproszone w obecnym plannerze i `RuntimeSelection.gpu_count > 1`. Możliwość zapisania deskryptora nie oznacza dopuszczenia problemu do wykonania.

Docelowy `resolved execution` musi zawierać atomowy przydział wszystkich żądanych kart, osobny UUID każdej karty, rangę lokalną, widoczny numer CUDA, architekturę, SHA źródła, mapę podziału, precyzję, transport i wersje bibliotek. Przy remapowaniu Slurm wybieramy kartę względem widoczności procesu. Nie wolno zakładać, że lokalny numer CUDA jest fizycznym indeksem węzła. Brak karty, konflikt rezerwacji, błąd rangi lub brak wymaganego transportu przerywa całe zadanie. Tylko koordynator publikuje stan po barierze wszystkich rang. Anulowanie musi zwolnić całą dzierżawę i zachować ostatni kompletny checkpoint z globalnymi indeksami.

(mg-discrete-realization)=
## 8. Podział danych i wybór bibliotek

Próba jednowęzłowa używa jednego procesu sterującego i jednego bloku wierszy na GPU. Dla każdej części najpierw układamy lokalne wiersze, potem posortowane unikalne zdalne kolumny. Sąsiednie odcinki pobieramy z pamięci właściciela przez CUDA P2P. Po uzupełnieniu halo wykonujemy jedno mnożenie macierzy rzadkiej przez trzy kolumny magnetyzacji za pomocą [cuSPARSE SpMM](https://docs.nvidia.com/cuda/cusparse/index.html#cusparsespmm). Każda karta dostaje własny uchwyt, strumień, bufor roboczy i wiersze. Końcowy odczyt pola na CPU służy wyłącznie porównaniu. Forma CSR jest tu sposobem sprawdzenia podziału na obu siatkach. W produkcyjnym FDM zachowujemy stencil CUDA, w FEM właścicielem dyskretyzacji pozostaje MFEM.

### FDM GPU · wymiana i magnetostatyka

Dla regularnej siatki prostokątnej stosujemy połączenia wzdłuż osi, po jednym w każdą dostępną stronę. Na brzegu zewnętrznym pomijamy brakujące połączenie. Na granicy partycji używamy rzeczywistej wartości sąsiada.

```{math}
:label: mg-face
g_{ij} = A\, V_i / d_{ij}^2 .
```

Dla cienkiej warstwy o jednej komórce w osi z tniemy wiersze w osi y i zachowujemy ciągłość x. W integratorze wymiana halo musi następować po **każdej zmianie stanu wejściowego RHS**, również dla etapów pośrednich i ponowień. Redukcja maksimum błędu i decyzja o akceptacji muszą być globalne.

| Technologia | Co zapewnia | Decyzja dla Fullmaga |
|---|---|---|
| [CUDA P2P](https://docs.nvidia.com/cuda/cuda-runtime-api/group__CUDART__PEER.html) | Dostęp między kartami, zależny od kierunku i topologii | Pierwsza próba. Sprawdzić wymagane pary i odrzucić brak ścieżki |
| [NCCL](https://docs.nvidia.com/deeplearning/nccl/user-guide/docs/api/p2p.html) | Grupowane Send/Recv i redukcje | Kandydat dla halo i norm wielu rang. Osobno sprawdzić kolejność, pracę strumieni i awarie |
| [cuFFT Xt](https://docs.nvidia.com/cuda/cufft/index.html) | Jeden proces i wiele kart, rozkład widma po permutacji | Wariant jednowęzłowy. Testować rozmiary, rzeczywiste dopełnienie i zgodność rozkładu sześciu składowych tensora |
| [cuFFTMp](https://docs.nvidia.com/cuda/cufftmp/) | Rozproszona FFT 2D/3D z MPI, podział slab lub pencil | Pierwszy kandydat do testu dla rang. Osobny pakiet. [Ograniczenia wersji i transportu](https://docs.nvidia.com/cuda/cufftmp/usage/supported_functionalities.html) obejmują m.in. maskę urządzeń przy NVSHMEM i rozmiary osi. Dla cienkich warstw sprawdzić plan 2D zamiast ślepego podziału z |
| [heFFTe](https://github.com/icl-utk-edu/heffte/blob/master/doxygen/basic_usage.md) | Pudełka indeksów MPI i lokalne FFT z backendem cuFFT | Porównać, jeśli dostępne MPI i układ danych lepiej pasują do obrazu PCSS |

Demag wymaga **jednego globalnego splotu**. Lokalna FFT każdego fragmentu zmieniłaby fizykę. Wspólny padding, przestawienie widma, mnożenie tensora, odwrotna transformacja, normalizacja i obcięcie muszą być sprawdzone na impulsie przy styku partycji. Obecne linkowanie `CUDA::cufft` nie dowodzi dostępności cuFFTMp.

### Natywne FDM · podział pojedynczego splotu 2D

**Zakres drugiego etapu.** Dla jednej warstwy z gotowymi sześcioma widmami tensora porównujemy pole z [natywnym splotem FP64](0420-fdm-dipolar-demag-foundations.md). Korzystamy z [planów cuFFT o jawnym układzie danych](https://docs.nvidia.com/cuda/cufft/index.html#advanced-data-layout). Dzięki temu indeks każdej częstotliwości jest znany również przy nierównym podziale półwidma. Zachowujemy dotychczasową ścieżkę jednej karty jako odniesienie.

1. GPU 0 pakuje trzy składowe magnetyzacji z dotychczasowym maskowaniem, namagnesowaniem nasycenia i dopełnieniem. Dzielimy pełne wiersze dopełnionej siatki pomiędzy urządzenia. Każda część wykonuje rzeczywistą FFT wzdłuż x.
2. Przenosimy prostokąty półwidma pomiędzy częściami. Każdy właściciel pasma częstotliwości x dostaje **wszystkie wiersze y**, łącznie z dopełnieniem. Wykonuje zespoloną FFT wzdłuż y i stosuje ten sam kernel splotu tensora co na jednej karcie. Sześć odpowiadających pasm tensora kopiujemy tylko przy przygotowaniu planu.
3. Po transformacji odwrotnej w y odtwarzamy układ wierszy i wykonujemy odwrotną FFT w x. GPU 0 zbiera wiersze. Wspólna funkcja rozpakowuje wynik i normalizuje go raz przez liczbę komórek dopełnionej siatki.
4. Najpierw porównujemy pełne pole i energię na jednej karcie przy dwóch i czterech częściach. Następnie powtarzamy próbę na dwóch i czterech oddzielnych GPU. Brak wymaganych połączeń P2P kończy próbę błędem.

Pierwsza wersja zachowuje pełny obszar roboczy na GPU 0. Koszt rozdzielania, dwóch wymian i zbierania danych oraz synchronizacji wchodzi do czasu pola. Rozmiar możliwego zadania nadal ogranicza pamięć GPU 0. Czas jednej oceny pola obejmuje synchronizację po rozpakowaniu. Przygotowanie planów, jedna rozgrzewka i odczyt na CPU są poza pomiarem. Z pomiaru pola nie wnioskujemy o czasie trajektorii LLG.

### FDM GPU · pełny krok Heuna i koszt komunikacji

Prywatny tryb kwalifikacyjny `enable_distributed_heun_2d` przypina jeden plan do dedykowanego uchwytu przed pierwszym krokiem. Każde wywołanie `fullmag_fdm_backend_step` przechodzi przez istniejący integrator `launch_heun_step_fp64`. Obliczamy pole dla magnetyzacji na początku kroku i ponownie dla znormalizowanej predykcji. Korektor korzysta z obu pochodnych. Wymiana, jednorodne pole zewnętrzne, obliczenie prawej strony LLG i aktualizacja stanu pozostają na GPU 0. Tylko globalny splot tensora jest rozproszony. Bufory i plany cuFFT powstają przed rozgrzewką i żyją do zwolnienia uchwytu. Wykluczamy zmianę integratora, kroki adaptacyjne, grafy CUDA, stosy warstw, FP32 i FFT 3D. Zwykłe uchwyty działają nadal na jednej karcie.

**PCIe też może wystarczyć.** [Dokumentacja CUDA o połączeniach między GPU](https://docs.nvidia.com/cuda/cuda-programming-guide/03-advanced/multi-gpu-systems.html) opisuje dostęp bezpośredni również przez PCIe. Sprawdzamy każdy wymagany kierunek P2P i włączamy dostęp przed obliczeniami. Dwie karty wymagają dwóch kierunków, cztery wymagają dwunastu. Brak któregokolwiek kończy próbę błędem. Nie przenosimy danych przez pamięć hosta. Zapisujemy topologię węzła. Jedna szybka para może wyprzedzić cztery karty podłączone przez wolniejsze łącza. [Pomiary BORIS, suplement S4 i S5](https://arxiv.org/pdf/2308.08447#page=41) pokazują znaczenie topologii dla innego solvera. O wyniku Fullmaga rozstrzyga czas pełnego kroku.

Dla dopełnienia do $2n_x$ na $2n_y$ oznaczmy $H=n_x+1$, $Y=2n_y$. Część $i$ ma $y_i$ wierszy i $h_i$ kolumn półwidma. Jedna liczba zespolona FP64 zajmuje 16 bajtów. W jednym obliczeniu pola trzy składowe przechodzą przez rozdział i zebranie wierszy oraz dwie zmiany podziału. Łączna liczba bajtów logicznych przekraczających granicę kart wynosi

$$
B=2\cdot 3\cdot 16\left[(Y-y_0)H+YH-\sum_i y_i h_i\right].
$$

Dla kroku bez dodatkowych obserwacji jest to $2B$. Wzór pomija inicjalizację tensora, narzut protokołu, lokalne kopie i synchronizację. Nie jest pomiarem przepustowości. Dodatkowe GPU skrócą krok, jeśli oszczędność czasu FFT i mnożenia przewyższy koszt przesyłania, lokalnego przepakowania i barier.

### FEM GPU · przestrzenie i układy liniowe

Wzorcowa próbka obejmuje dwa czworościany P1 o wspólnej ścianie. Stosujemy analitycznie zadane wagi oraz masę skupioną, po jednej czwartej objętości każdego przyległego elementu. Dla różnych węzłów

```{math}
:label: mg-p1
g_{ij} = -A K_{ij},\qquad i\ne j .
```

W każdym z dwóch prostokątnych czworościanów o równych krawędziach przy początku układu jedyne niezerowe wyrazy pozadiagonalne łączą początek z trzema pozostałymi wierzchołkami. Iloczyn gradientów funkcji kształtu wynosi tam minus odwrotność kwadratu długości krawędzi. Po pomnożeniu przez objętość daje to minus jedną szóstą długości krawędzi. Sumujemy wkłady obu elementów na wspólnej ścianie. To mały wzorzec algebraiczny, bez meshera ani własnego produkcyjnego składania FEM.

- [MFEM](https://mfem.org/features/) obsługuje MPI i [CUDA](https://mfem.org/gpu-support/). Docelowo jedna ranga na GPU, `ParMesh`, `ParFiniteElementSpace`, jawna mapa lokalnych i globalnych true DOF, prolongacja i sumowanie wkładów współdzielonych. Nie można zamienić samego `MPI_COMM_SELF` na `MPI_COMM_WORLD` przy szeregowych zakresach wierszy.
- [hypre BoomerAMG](https://hypre.readthedocs.io/en/latest/solvers-boomeramg.html) jest pierwszym kandydatem dla rozproszonego Poissona z airboxem Dirichleta. Wybrać warianty koarseningu, interpolacji i wygładzania działające na GPU, sprawdzić faktyczny transport MPI i prawdziwe residuum globalne. Osobno kwalifikować Robin, PBC i FEM/BEM.
- [libCEED](https://libceed.org/en/latest/intro/) może realizować lokalne operatory bez jawnej macierzy. Podział siatki i komunikacja pozostają po stronie aplikacji i MFEM. [PETSc](https://petsc.org/release/overview/gpu_roadmap/) jest opcją dla rozproszonych wektorów i macierzy GPU w ścieżkach KSP. Wymaga odrębnego pomiaru transferów i kosztu preconditionera.
- Obecna ścieżka Poissona GPU w `initialize_demag_poisson_hypre_device_solver` owija pełny zakres wierszy. Również wariant PCG z grafem CUDA sprawdza, czy komunikator ma jeden proces. Przed włączeniem MPI musi powstać prawdziwa macierz równoległa i osobno zakwalifikowana ścieżka iteracji.
- W `docker/fem-gpu/Dockerfile` baza przewiduje CUDA 12.4.1, MFEM 4.10, hypre 3.1.0, libCEED 0.12.0, Open MPI i `MFEM_USE_MPI=YES`. To deklaracje buildu. Przed biegiem sprawdzić obraz, `sm_90`, CUDA-aware MPI, widoczność urządzeń i zgodność ABI ze środowiskiem przydziału.

(mg-implementation-mapping)=
## 9. Etapy implementacji

1. **Próba operatora.** Podział bez powielania wierszy, jeden wpis halo na zdalną kolumnę, FP64, jawne rozróżnienie emulacji i fizycznych kart. Wyniki porównujemy z sumą po połączeniach niezależną od CSR.
2. **Integracja natywna.** FDM wykorzysta istniejący kernel i bufor duchów. FEM wymaga eksportu operatora i map MFEM oraz próby rozproszonego Poissona. Bufory i plany muszą żyć przez cały etap. Zmierzyć osobno komunikację, operatory i synchronizację.
3. **Przebieg sprzężony.** Zintegrować globalne redukcje LLG, FFT lub Poissona, licznik kroków odrzuconych, zatrzymanie i restart z innym podziałem. Utrzymać dotychczasowe bramki rzeczywistej rezydencji GPU.
4. **Dopuszczenie.** Dopiero po testach jakości, rezerwacji całej grupy, błędów i odtwarzania przeprowadzić zmiany capability, DSL, IR, plannera, runnera, API i UI. Do tego czasu utrzymać odmowę. Brak progu wydajności dla małej próby.

(mg-validation)=
## 10. Plan odbioru na Proximie

W jednym przydziale na jednym węźle zebrać listę GPU, topologię `nvidia-smi topo -m`, UUID, sterownik, wersje CUDA i biblioteki, rzeczywiste P2P oraz użycie VRAM. Zachować maskę Slurm. Próba jednego procesu wymaga widoczności wszystkich żądanych GPU w tej samej przestrzeni. Dla docelowego MPI oddzielnie zweryfikować wiązanie rang. [Opis partycji PCSS](https://help.pcss.plcloud.pl/portal/hpc/5%20Data%20Management%20and%20Transfer/) nie gwarantuje parametrów konkretnego grantu.

| Bramka | Dane | Warunek |
|---|---|---|
| Struktura | 1, 2, 4 części, nierówne pasy, jeden wiersz, wspólny węzeł | Każdy wiersz dokładnie raz, halo zgodne z globalnymi sąsiadami, brak pustych części |
| Pole FP64 | Stan jednorodny, niejednorodny i zakłócenie przy podziale | Wszystkie składowe skończone. Błąd bezwzględny najwyżej $10^{-7}\,\mathrm{A/m}$ plus $10^{-12}$ modułu wartości odniesienia |
| Energia | Suma po parach wobec iloczynu pola i magnetyzacji | Błąd najwyżej $10^{-30}\,\mathrm J$ plus $10^{-12}$ modułu energii odniesienia |
| Sprzęt | Kolejno 1, 2, 4 fizyczne UUID | Liczba kart i bloków zgodna z żądaniem, rzeczywiste transfery przez granice. Emulacja nie zalicza bramki |
| Awarie | Brak kart, brak P2P, uszkodzony podział | Błąd bez częściowego sukcesu ani przejścia na CPU |
| Integracja | To samo zadanie na 1, 2, 4 GPU i referencja CPU danego solvera | Pole, energia składników i całkowita, moment, norma, trajektoria, test pochodnej energii, zbieżność siatki i kroku, µMAG SP4 po dodaniu demag |
| Skalowanie | Osobno problem stały i proporcjonalnie rosnący | Po rozgrzewce raportować medianę z co najmniej pięciu prób, rozrzut, czas najwolniejszej rangi, transfery, maksymalne VRAM, liczbę iteracji i identyczne kryterium stopu |

### Jak zmierzyć korzyść dla FDM

Pytanie użytkowe brzmi, ile czasu potrzeba do osiągnięcia tego samego czasu fizycznego z tą samą dokładnością. W [badaniu BORIS, rys. 4–5 i suplement](https://arxiv.org/pdf/2308.08447#page=13) autorzy raportują dla 4 GPU do **1,70×** dla samego demagu przy transferach FP32 i **2,80×** dla całej symulacji z RKF56 i ekstrapolacją pola demagnetyzacji przy transferach FP32. Przy zmniejszeniu precyzji transferów osiągnęli odpowiednio 2,19× i 3,14×. Powyżej pojemności jednej karty czas odniesienia ekstrapolowali. Wyniki dotyczą innego algorytmu, precyzji i sprzętu. Nie służą za prognozę FP64 dla H100 ani za zgodę na obniżenie precyzji.

Zmierzyć na tym samym węźle najpierw przypadki mieszczące się na pojedynczej H100. Dla każdej siatki porównać ten sam stan wejściowy, granice, dokładność, tolerancje, integrator, okres symulacji, wersję kodu i zapis wyników. Interesuje nas cały krok razem z ewentualnymi ponowieniami. Osobno raportować inicjalizację, wykonanie do końca przedziału fizycznego oraz zapis.

| Próba | Konfiguracja | Odczyt |
|---|---|---|
| A | Samo pole wymiany i Zeeman, ten sam integrator bez demagu | Koszt halo, redukcji i integratora |
| B | Te same parametry z włączonym demagiem | Czas całego odcinka, liczba wywołań RHS i FFT, kroki zaakceptowane i odrzucone |
| C | Para FFT na jednej wspólnej tablicy, bez mnożenia tensora | Koszt samych transformacji i ich komunikacji w narzędziu Python |
| D | Natywny splot 2D z sześcioma widmami FP64 | Czas całego pola demagnetyzacji razem z komunikacją, porównany z dotychczasową ścieżką jednej karty |
| D | Największy przypadek mieszczący się na 2 lub 4 GPU | Przy braku zmierzonej bazy 1 GPU podać osiągalny rozmiar i czas, bez przyspieszenia względem 1 GPU |

Dla prób A i B zacząć od filmów 256², 512², 1024², 2048² i 4096² komórek, potem zweryfikować reprezentatywny model 3D. To rozmiary fizyczne. Rozmiary transformat po dopełnieniu trzeba raportować osobno. Przy tej samej pracy współczynnik przyspieszenia to mediana czasu na jednej karcie podzielona przez medianę czasu na badanej liczbie kart. Względne zużycie GPU-godzin to liczba kart podzielona przez przyspieszenie. Dla przykładowego 2× na czterech GPU czas spada o połowę, a koszt GPU-godzin rośnie dwukrotnie. Dla pojedynczego zadania wybrać najszybszy zweryfikowany wariant po uwzględnieniu rozrzutu. Dla serii niezależnych parametrów porównać także przepustowość czterech zadań po jednej karcie.

### Uruchomienie prywatnej próby

Z katalogu głównego repozytorium lub rozpakowanego pakietu. Wymagane są Linux, Python od 3.10, sterownik CUDA oraz dostępne biblioteki `libcuda.so.1`, `libcudart.so.12`, `libcusparse.so.12`. Pomiar FFT wymaga dodatkowo NumPy i `libcufft.so.11`. Narzędzie korzysta z istniejących bibliotek, bez kompilacji, bez Fullmag API i bez przydzielania zasobów Slurm.

| Wejście | Oczekiwany wynik |
|---|---|
| `python3 -B -m unittest scripts.test_multigpu_exchange` | Testy CPU partycji, błędów, pochodnej i obliczania przyspieszenia |
| `python3 -B -m tools.multigpu_exchange --gpus 1` | Jeden GPU, jedna partycja |
| `python3 -B -m tools.multigpu_exchange --gpus 1 --local-parts 4` | Cztery logiczne części na jednej karcie, jawny tryb `local_partitions`, zero bajtów P2P |
| `python3 -B -m tools.multigpu_exchange --gpus 4` | Cztery różne identyfikatory GPU i urządzenia PCI, kopie P2P, porównanie pól i energii. Brak kart lub wymaganej łączności kończy proces błędem |
| `python3 -B -m tools.multigpu_exchange.fft --max-gpus 4` | Mediany dla pierwszych 1, 2 i 4 widocznych kart. Wariant z `--max-gpus 1` mierzy tylko bazę |
| `bash tools/multigpu_exchange/proxima.sh` | W przydziale Slurm na jednym węźle, jedno zadanie widzące cztery GPU. Cztery rekordy JSON na stdout i topologia na stderr. Skrypt nie wywołuje sbatch |

Liczba GPU musi należeć do zbioru 1, 2, 4. Opcja `--local-parts` przyjmuje 2 lub 4 wyłącznie dla jednej karty. Wynik wymiany podaje identyfikatory urządzeń, rozmiary bloków i halo, pary urządzeń oraz liczbę bajtów żądanych kopii P2P na pole. To licznik logiczny, bez pomiaru sprzętowego przepływu. Pierwsze uruchomienie na kilku GPU wymaga sprawdzenia śladu komunikacji. Brak obsługi układu FFT w konkretnej wersji biblioteki ma zakończyć próbę błędem.

W teście C przeprowadzamy po dwie serie rozgrzewkowe i dziewięć mierzonych. Jedna próbka to pięć par D2Z i Z2D na rzeczywistej tablicy kwadratowej, w miejscu, w FP64. Czas ścienny dzielimy przez pięć. Obejmuje wywołania z Pythona i końcową synchronizację wszystkich urządzeń, z pominięciem przygotowania planu, początkowej kopii i powrotnego odczytu. Każda seria zaczyna od tych samych impulsów po obu stronach cięć i na końcu wiersza. Po normalizacji maksymalny błąd powrotu nie może przekroczyć $10^{-10}$. Parametr `--sizes` wybiera boki transformat ze zbioru 256, 512, 1024, 2048 i 4096. Rozkład widma i skalowanie samej FFT nie rozstrzygają o koszcie pełnego operatora demag.

### Próba D · natywny splot jednej siatki

Prywatna funkcja C++ `measure_demag_fft_2d` używa dedykowanego, bezczynnego uchwytu CUDA na widocznym GPU 0. Podział działa wyłącznie w obrębie wywołania. Publiczny planista i domyślne wywołania `launch_demag_field_fp64` zachowują ścieżkę jednej karty. Nie obsługujemy tutaj stosu warstw, FFT 3D, FP32 ani przechwytywania grafu CUDA. Uruchomienie wymaga wyłącznego dostępu do wybranych kart w procesie. Kernel kopiujący prostokąty odczytuje pamięć drugiej karty bezpośrednio przez CUDA P2P. Po zakończeniu plan zwalnia tylko połączenia, które sam włączył.

Domyślny test ma 38 × 31 komórek, maskę i deterministyczny stan. Sześć syntetycznych widm hermitowskich reprezentuje kombinacje wartości centralnej i dwóch przesuniętych sąsiadów. Bezpośrednia suma na CPU stanowi niezależny wzorzec znaku, dopełnienia, mieszania składowych i energii. Wymagamy błędu maksymalnego pola względem skali wzorca do 2 · 10⁻¹¹ oraz względnego błędu energii do 8 · 10⁻¹¹. Ta próba nie kwalifikuje generowania widm Newella.

W zarejestrowanym worktree z wolnym portem DEV uruchamiamy test jednej karty przez zarządzany backend. Wymaga sprzętowego CUDA. Launcher wiąże wynik z wersją źródeł, binarium testu oraz biblioteką `libfullmag_fdm.so` w pakiecie.

```bash
just docker-dev-toolchain
just docker-dev "$PWD" 3269 "" required fdm-distributed-demag-fft
```

Na Proximie potrzebny jest **jeden proces** widzący wszystkie przydzielone karty, w tej samej kolejności w każdym powtórzeniu. Po przygotowaniu celu CMake `fdm_distributed_demag_fft_runtime` z obsługą CUDA dla GPU węzła uruchamiamy z katalogu binariów `backends/fdm` wewnątrz przydziału. Nie zmieniamy maski urządzeń Slurma.

```bash
nvidia-smi topo -m
./fdm_distributed_demag_fft_runtime --gpus 2
./fdm_distributed_demag_fft_runtime --gpus 4
./fdm_distributed_demag_fft_runtime --gpus 4 --size 1024 --repetitions 20
```

Najpierw sprawdzamy poprawność, następnie dla tych samych wymiarów i precyzji powtarzamy pomiar z różnymi liczbami GPU. Do porównania stosujemy mediany wielu serii. Jednokartowe wykonanie dwóch lub czterech części służy wyłącznie sprawdzeniu indeksów i rachunku. Nie przewiduje ono przepustowości P2P ani przyspieszenia.

### Benchmark całego kroku LLG na Proximie

Wymagany jest ten sam natywny cel CUDA `fdm_distributed_demag_fft_runtime` z pasującą biblioteką `libfullmag_fdm.so`, skompilowany dla GPU przydziału. W katalogu głównym repozytorium, w ramach **istniejącego** przydziału Slurma na jednym węźle, uruchamiamy jeden proces z dostępem do czterech urządzeń. Podajemy ścieżkę do binarium oraz nowy katalog wyników. Skrypt nie wysyła zadań do kolejki.

```bash
bash tools/multigpu_llg/proxima.sh --binary "$FDM_BENCH" \
  --output "$PWD/llg-$SLURM_JOB_ID" \
  --sizes 256x256,512x512,1024x1024,2048x2048,1024x1017 \
  --steps 20 --warmup 3 --repeats 5
```

Dla każdego rozmiaru mierzymy 1, 2 i 4 fizyczne GPU. Cztery kwadraty rozdzielają koszt uruchomienia i koszt dużych FFT. Prostokąt dodatkowo sprawdza nierówny podział wierszy oraz inne czynniki długości transformacji. Ostatniego przypadku nie porównujemy bezpośrednio z kwadratem jako miary samej komunikacji.

Test wykorzystuje jednowarstwowy film o komórce 4 × 5 × 1,5 nm, otwarte brzegi, deterministyczny niejednorodny stan początkowy, $M_s=8\cdot10^5$ A/m, $A=13$ pJ/m, $\alpha=0{,}02$, $\gamma=2{,}211\cdot10^5$ m/(A·s), $H_{ext}=(0,16000,4000)$ A/m i $\Delta t=10^{-14}$ s. Sześć widm do testu tworzy istniejąca procedura CUDA Newella przed inicjalizacją solvera. Sprawdzamy zgodność podziałów dla tych samych widm. Niezależna walidacja generatora względem produkcyjnego wzorca Rust pozostaje osobną bramką.

Mierzymy czas ścienny serii kroków po rozgrzewce, od synchronizacji do synchronizacji. Ustawienie `FULLMAG_FDM_STATS_NONE` wyłącza dodatkowe diagnostyki w pętli. Wymagamy dwóch ocen demag na krok, braku nowych planów i alokacji urządzenia w kroku oraz zgodności czasu fizycznego. Odczyty pełnych pól i diagnostyki są poza pomiarem. Dla każdej próby wielokartowej odtwarzamy identyczny przebieg na jednej karcie, łącznie z rozgrzewką. Sprawdzamy wszystkie składowe końcowych pól $m$ i $H_{demag}$, normę $m$, energię i moment siły. Miarą przyspieszenia jest iloraz median czasów kroku $S_p=T_1/T_p$, a efektywności $S_p/p$. Przy $S_p<1$ rozproszenie wydłuża obliczenia. Wyniku emulacji nie wliczamy do tej tabeli.

Względny błąd pól liczymy jako największą różnicę składowych podzieloną przez większą z wartości 1 i maksimum modułów składowych wzorca w jednostkach danego pola. Dopuszczamy $2 \cdot 10^{-10}$ dla pól i $2 \cdot 10^{-9}$ dla energii wymiany, demagnetyzacji, pola zewnętrznego, sumy oraz maksymalnego momentu, z dolnym ograniczeniem mianownika $10^{-30}$ w jednostkach SI. Odchylenie kwadratu normy od jedności ma być najwyżej $2 \cdot 10^{-12}$. Porównanie dotyczy stanu końcowego, bez zapisu trajektorii w pętli.

Plik `manifest.json` zawiera ustawienia, topologię i identyfikatory, a `events.jsonl` zawiera surowe wyniki poszczególnych wywołań. Dopiero po powodzeniu całej macierzy powstają `summary.csv` i `summary.json`. Uruchomienie celu bez argumentów sprawdza dodatkowo 38 × 31 komórek przez 2 kroki rozgrzewki i 5 mierzonych dla 1, 2 i 4 części logicznych na jednym GPU. To test poprawności podziału.

### Wynik wstępny · jedna RTX 4080 SUPER

W Ubuntu2 z CUDA Runtime 12.6 i cuSPARSE 12.5.4 próba przeszła dla 1, 2 i 4 części logicznych na jednym GPU. Film 17 × 11 × 1 i dwa czworościany P1 sprawdzono w trzech stanach. Największa różnica pola względem niezależnej sumy po parach wyniosła $1{,}17\cdot10^{-9}\,\mathrm{A/m}$ lub mniej, a energii $6{,}17\cdot10^{-33}\,\mathrm J$ lub mniej. Żądanie czterech fizycznych kart zostało odrzucone. Na tej samej karcie cuFFT 11.3.0 przeszedł test powrotu na pięciu rozmiarach. Testy P2P, cuFFT Xt na wielu kartach, solver natywny i skalowanie na Proximie pozostają **NOT VERIFIED**.

(mg-limitations)=
## 11. Granice wniosku

Pomiar na jednej karcie może wykryć zgubioną kolumnę, podwójne zliczenie lub błąd znaku. Nie potwierdzi transportu P2P, skalowania ani poprawności rozwiązania całego LLG. Macierz P1 wymaga niezależnego porównania z eksportem MFEM. Należy osobno kwalifikować reprezentację FP32 i mieszane precyzje. Próba nie zapisuje sesji, Zarr ani statusu walidacji użytkownika.

(mg-scientific-bibliography)=
## 12. Literatura

- Lepadatu, [Accelerating micromagnetic and atomistic simulations using multiple GPUs](https://arxiv.org/abs/2308.08447) (2023). Skalowanie mikromagnetyki i ograniczenia transferów.

- Vansteenkiste i in., [The design and verification of MuMax3](https://doi.org/10.1063/1.4899186), AIP Advances 4, 107133 (2014). Dyskretyzacja FDM i walidacja.
- Anderson i in., [MFEM: A modular finite element methods library](https://doi.org/10.1016/j.camwa.2020.06.009), Computers & Mathematics with Applications 81 (2021). Równoległe przestrzenie FEM.
- Dokumentację producentów i PCSS podlinkowano bezpośrednio przy decyzjach w sekcjach 1, 8 i 10.

(source-code-index)=
## 13. Indeks kodu i dowodów

Dla istniejących backendów punktem odniesienia jest baza `9e3e4c678dc12a3cb1a9d006141341008e2bd154`. Ścieżki i symbole opisują stan źródeł. Testy wykonania GPU są odrębnym dowodem.

| Ścieżka | Symbol | Odpowiedzialność |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/compute_resources.py` | `class GpuResources` | Selekcja GPU i budżet kart |
| `packages/fullmag-py/src/fullmag/model/compute_resources.py` | `class DistributedResources` | Topologia rang |
| `packages/fullmag-py/src/fullmag/model/compute_resources.py` | `class ComputeResources` | Spójność budżetu i round-trip |
| `packages/fullmag-py/src/fullmag/model/problem.py` | `class RuntimeSelection` | Odrzucenie gpu_count powyżej jednego |
| `crates/fullmag-ir/src/compute_resources.rs` | `ComputeResourcesIR` | Żądanie w IR |
| `crates/fullmag-plan/src/compute_resources.rs` | `validate_current_runtime_support` | Blokada wykonania rozproszonego |
| `backends/fdm/gpu/cuda/interactions/exchange_fp64.cu` | `exchange_field_fp64_kernel` | Pole wymiany FDM GPU |
| `backends/fdm/gpu/cuda/interactions/demag_fp64.cu` | `tensor_convolution_fp64_kernel` | Mnożenie widm FDM GPU |
| `backends/fdm/gpu/cuda/demag/distributed_fft.cu` | `measure_demag_fft_2d` | Natywny pomiar globalnego pola FFT na częściach jednej siatki |
| `backends/fdm/tests/distributed_demag_fft_runtime.cpp` | `main` | Porównanie pola z bazowym planem jednej karty |
| `backends/fdm/gpu/cuda/demag/distributed_fft.cu` | `enable_distributed_heun_2d` | Przygotowanie stałego planu demag dla kroków Heuna |
| `backends/fdm/gpu/cuda/integrators/llg_fp64.cu` | `launch_heun_step_fp64` | Dwie oceny pola dla predyktora i korektora |
| `backends/fdm/tests/distributed_heun_runtime.cpp` | `run_distributed_heun` | Końcowe pola i energia względem trajektorii na jednej karcie |
| `tools/multigpu_llg/runner.py` | `validate_result` | Kontrola liczby kart i poprawności przed porównaniem czasów |
| `backends/fem/gpu/cuda/exchange/exchange_operator.cpp` | `build_gpu_exchange_off_diagonal_csr` | Postać pozadiagonalna CSR w FEM GPU |
| `backends/fem/cpu/mfem/runtime/mpi_init.hpp` | `fullmag_serial_comm` | Szeregowy adapter hypre |
| `packages/fullmag-py/tests/test_compute_resources.py` | `test_compute_resources_rejects_distributed_shape_conflicts` | Test sprzecznych budżetów |
| `docs/physics/multi-gpu-exchange-proxima.md` | `DOC-ANCHOR:mg-discrete-realization` | Projekt rozkładu wierszy i połączeń |
| `tools/multigpu_exchange/operator_plan.py` | `film` | Połączenia filmu FDM |
| `tools/multigpu_exchange/operator_plan.py` | `p1_pair` | Analityczne wagi pary czworościanów P1 |
| `tools/multigpu_exchange/operator_plan.py` | `partition` | Własność wierszy i ciągłe zakresy halo |
| `tools/multigpu_exchange/operator_plan.py` | `reference` | Niezależna suma po parach na CPU |
| `tools/multigpu_exchange/operator_plan.py` | `check_result` | Porównanie pól i energii |
| `tools/multigpu_exchange/cuda.py` | `class Exchange` | Wymiana buforów i cuSPARSE FP64 |
| `tools/multigpu_exchange/fft.py` | `benchmark` | Mediany czasów i porównanie urządzeń |
| `scripts/test_multigpu_exchange.py` | `test_p1_shared_face` | Test pola i energii przy zmianie jednego wierzchołka |
| `scripts/test_multigpu_exchange.py` | `test_energy_directional_derivative_across_cut` | Test zgodności pochodnej energii z polem |
| `packages/fullmag-py/tests/test_compute_resources.py` | `test_compute_resources_survives_builder_scene_ir_and_script_round_trip` | Test opisu 2 i 4 rang przez scenę oraz skrypt |
| `backends/fem/gpu/cuda/demag_poisson/hypre_device_solver.cpp` | `initialize_demag_poisson_hypre_device_solver` | Pełny zakres wierszy Poissona |
| `backends/fem/gpu/cuda/demag_poisson/hypre_pcg_graph_solver.cpp` | `try_create_demag_hypre_pcg_graph_solver` | Warunek pojedynczej rangi dla grafu PCG |
