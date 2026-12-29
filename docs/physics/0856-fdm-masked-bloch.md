# Dyspersja Blocha w warstwie FDM z otworami

(problem-statement)=
## Domeny i cel

Dla dwuwymiarowej sieci prostokątnej wyznaczamy dolne gałęzie widma
i zespolone profile magnetyzacji. Jedna relaksacja wyznacza stan równowagi
dla wszystkich punktów ścieżki. Fazę Blocha nakładamy wyłącznie na zaburzenie.
Rozwinięcie [obliczenia w Γ](0855-fdm-masked-gamma.md) zachowuje maskę
komórek i skończony zakres sumowania tensorów. Przyjmujemy znak fazy z
[metody BDMM](0854-bloch-dynamic-matrix.md).

(governing-equations)=
## Równania ruchu

Obwiednia $u$ jest okresowa. Dla źródła i celu po przeciwnych stronach
granicy używamy ich najbliższych reprezentantów w sieci. W wymianie $d_{ij}$
prowadzi od bezpośredniego sąsiada do celu. W demagnetyzacji to wyśrodkowane
przesunięcie celu względem źródła. Dodajemy przesunięcie obrazu $R$.
Tensor $N$ zawiera średnią po objętości źródła i celu.

```{math}
:label: masked-bloch-field
(D_k u)_i=\frac{2A}{M_s}\sum_{j\in\mathcal N_i}
\frac{e^{\mathrm i k\cdot d_{ij}}u_j-u_i}{h_{ij}^2}
-\mu_0 M_s\sum_{j,R} N(d_{ij}+R)e^{\mathrm i k\cdot(d_{ij}+R)}u_j,
\quad B_i=B_a+(D_0m)_i,\qquad
\tau=\max_i\|m_i\times B_i\|_2.
```

Każdą dodatnią więź wymiany uzupełniamy sprzężonym wkładem w kierunku
odwrotnym. Na powierzchni otworu i na obu powierzchniach warstwy pomijamy
brakujących sąsiadów. Dwie kolumny $E_i$ tworzą ortonormalną bazę styczną
zorientowaną zgodnie z $m_i$. Pole statyczne w krzywiźnie pochodzi z Γ.
Przyjmujemy bezstratne równanie Landaua i Lifshitza z dodatnim $\gamma_0$.

```{math}
:label: masked-bloch-modes
u=Eq,\quad \delta m_i(t)=\Re\{u_i e^{\mathrm i(\omega t-k\cdot x_i)}\},
\quad (K_kq)_i=(m_i\cdot B_i)q_i-E_i^{\mathsf T}(D_k E q)_i,
\quad J_i=\begin{pmatrix}0&-1\\1&0\end{pmatrix},
\quad JK_kq=\mathrm i bq,\quad
K_k^{-1}Jq=\frac{\mathrm i}{b}q,\quad b=\frac{\mu_0\omega}{\gamma_0},
\quad f=\frac{\omega}{2\pi},\quad
r=\frac{\|JK_kq-\mathrm i bq\|_2}{b\|q\|_2}.
```

Macierz $K_k$ jest hermitowska. Zespolenie równania zmienia znak wektora
falowego i częstości. Unikamy wymogu parowania częstości przy tym samym $k$.
Dla sąsiednich próbek wybieramy przypisanie maksymalizujące sumę kwadratów
modułów iloczynów skalarnych obwiedni o normie jednostkowej.

```{math}
:label: masked-bloch-overlap
P_{ac}=\left|u_a(k)^\dagger u_c(k')\right|^2,\quad
\Gamma=(0,0),\quad X=(\pi/L_x,0),\quad
M=(\pi/L_x,\pi/L_y),\quad Y=(0,\pi/L_y).
```

Przy $P_{ac}<0{,}25$ rozpoczynamy oddzielną gałąź. W punkcie degeneracji fizycznie
jednoznaczna może pozostawać tylko przestrzeń rozpięta przez grupę modów.

(symbols-and-si-units)=
## Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka |
|---|---|---|
| $i,j$ | Indeksy komórek magnetycznych | $1$ |
| $u$ | Pole próbne | $1$ |
| $A$ | Sztywność wymiany | $\mathrm{J/m}$ |
| $M_s$ | Magnetyzacja nasycenia | $\mathrm{A/m}$ |
| $\mu_0$ | Przenikalność próżni | $\mathrm{N/A^2}$ |
| $\mathcal N_i$ | Zbiór sąsiednich komórek | $1$ |
| $h_{ij}$ | Odległość środków sąsiadów przez wspólną ścianę | $\mathrm m$ |
| $N_{ij}$ | Uśredniony tensor demagnetyzacji z obrazami | $1$ |
| $D$ | Pochodna pola po magnetyzacji zredukowanej | $\mathrm T$ |
| $m$ | Jednostkowa magnetyzacja równowagowa | $1$ |
| $B_a$ | Jednorodne pole przyłożone | $\mathrm T$ |
| $B_i$ | Lokalne pole efektywne pomnożone przez przenikalność próżni | $\mathrm T$ |
| $\tau$ | Maksymalna norma momentu pola | $\mathrm T$ |
| $E$ | Baza styczna | $1$ |
| $K$ | Sztywność na płaszczyznach stycznych | $\mathrm T$ |
| $J$ | Obrót styczny o kąt prosty | $1$ |
| $q$ | Zespolony wektor styczny | $1$ |
| $\delta m$ | Zespolony profil kartezjański | $1$ |
| $\mathrm i$ | Jednostka urojona | $1$ |
| $b$ | Częstość przeliczona na pole | $\mathrm T$ |
| $\gamma_0$ | Dodatni współczynnik żyromagnetyczny dla pola H | $\mathrm{m/(A\,s)}$ |
| $\omega$ | Częstość kołowa | $\mathrm{rad/s}$ |
| $t$ | Czas | $\mathrm s$ |
| $f$ | Częstotliwość | $\mathrm{Hz}$ |
| $r$ | Względne residuum | $1$ |
| $k$ | Wektor falowy w płaszczyźnie | $\mathrm{rad/m}$ |
| $x_i$ | Położenie środka komórki | $\mathrm m$ |
| $d_{ij}$ | Wektor od sąsiedniego źródła do celu | $\mathrm m$ |
| $R$ | Przesunięcie obrazu względem celu | $\mathrm m$ |
| $L_x,L_y$ | Długości okresów | $\mathrm m$ |
| $a,c$ | Indeksy modów w sąsiednich próbkach | $1$ |
| $P_{ac}$ | Kwadrat modułu nakładania się unormowanych obwiedni | $1$ |

(assumptions-and-validity)=
## Warunki stosowalności

Jednorodny materiał, kubiczna siatka FDM z maską, PBC w osiach $x,y$,
otwarta oś $z$, pole jednorodne, wymiana izotropowa i demagnetyzacja
Newella z obrazami. Stan początkowy musi być zbieżny. Pomijamy straty,
napędy, anizotropię, DMI, temperaturę i korekcję częściowych komórek.
Limit wynosi 65 536 wokseli, do 64 obrazów w każdym kierunku osi okresowych
i 256 przechowywanych profili na analizę. Widok przestrzenny wymaga
niezerowej średniej magnetyzacji. Akceptujemy stany o $\tau\leq 10^{-6}\,\mathrm{T}$.

(python-api)=
## Python i parametry

Wejście wytwarza [przykład relaksacji Py](../../examples/validation/fdm_antidot_gamma/py_gamma_d100_g5.py).
Analiza wymaga NumPy, SciPy (od 1.12) i threadpoolctl. Dla okresu 500 nm brzeg strefy
w każdym kierunku leży przy około $6{,}2832\,\mathrm{rad/\mu m}$.

```python
# %% Import analizy
from fullmag.analysis.fdm_bloch import solve

# %% Punkty na ścieżce i obliczenie modów
result = solve("py_gamma_d100_g5.zarr", "bands", route="GXMYG", intervals=2, count=4)
```

| Parametr | Typ | Domyślnie | SI | Walidacja | Znaczenie | Backend | ProblemIR |
|---|---|---|---|---|---|---|---|
| `path` | str lub Path | wymagany | 1 | Zakończona relaksacja FDM | Katalog Zarr obliczenia | FDM CPU FP64 | `execution_plan.backend_plan` |
| `destination` | str lub Path | wymagany | 1 | Pusty lub nowy katalog | Wynik analizy | FDM CPU FP64 | `poza ProblemIR, katalog analizy` |
| `route` | str | GXMYG | 1 | G, GX, GY, GXMG lub GXMYG | Kolejność punktów symetrii | FDM CPU FP64 | `poza ProblemIR, route` |
| `intervals` | int | 2 | 1 | Od 1 do 16 | Podział jednego odcinka | FDM CPU FP64 | `poza ProblemIR, intervals` |
| `count` | int | 4 | 1 | Od 1 do 32, do 256 profili łącznie | Liczba dodatnich częstości w próbce | FDM CPU FP64 | `poza ProblemIR, count` |

(problem-ir)=
## ProblemIR i pochodzenie

`study.cell`, `study.pbc`, obiekt z różnicą brył, `Ms`, `Aex`, `study.b_ext`,
`study.solver` oraz `add_relax` wyznaczają siatkę, materiał, osie okresowe,
pole, stałą żyromagnetyczną i stan wykonania. Łańcuch Python → ProblemIR →
plan FDM kończy się opublikowaniem wyniku relaksacji. Odczytujemy
`execution_plan.backend_plan`, maskę i wektory końcowe `m_final.json` oraz
wykonaną okresowość. Parametry ścieżki należą do analizy po relaksacji.
Dla projektu Control Room wybieramy dokładnie jedną zakończoną relaksację
z opublikowanych etapów. Weryfikujemy przypisanie pliku końcowego do próby
w lokalnym magazynie sesji i zgodność wektorów z oryginałem. Pomijamy
końcową magnetyzację przebiegu czasowego. Kopia projektu bez dostępu do
potwierdzenia relaksacji wymaga pełnego pakietu z katalogiem `artifacts`.
Schemat ProblemIR i ograniczenia etapu `add_eigenmodes` pozostają bez zmian.

(round-trip-and-failure-semantics)=
## Odtwarzanie i odrzucenia

Jedna funkcja Python obsługuje skrypt i zadanie Analyze. Proweniencja
zawiera identyfikator wejścia, parametry analizy i rzeczywiste urządzenie.
Zachowujemy żądane wykonanie (requested intent) i rzeczywiste wykonanie
(resolved execution). Błędy walidacji (validation errors) obejmują niespójny
opis siatki. Odrzucamy nieobsługiwane kombinacje (unsupported combinations),
w szczególności nieokresową warstwę lub zmienny materiał.
Sprawdzamy materiał, warunki brzegowe, zbieżność relaksacji, normy wektorów,
moment pola i błędy równań. Przy błędzie albo anulowaniu analiza nie publikuje
kompletnego wyniku. Każda próbka ma własny indeks. Przy powrocie do Γ ponownie używamy
obliczonych profili i przypisujemy im gałęzie zgodnie z poprzednią próbką.

(discrete-realization)=
## Realizacja dyskretna

Sumujemy wyśrodkowane obrazy w granicach zapisanych przez relaksację.
Dla parzystej osi na połowie okresu uśredniamy dwie równoważne reprezentacje
ze znakami przeciwnymi, każdą z własną fazą. Dla dwóch takich osi uśredniamy
cztery reprezentacje. W granicy Γ odzyskujemy zerowanie składowych nieparzystych.
Poniżej 40 kroków siatki stosujemy wzory Newella, dalej przybliżenie dipolowe
jak w modelu referencyjnym. Obliczamy splot FFT na siatce z dopełnieniem
w osi $z$. Pełna zespolona transformacja zachowuje przesunięte widmo.

Do 128 stopni swobody stosujemy pełną diagonalizację.
Dla większych siatek odwrócenie sztywności w iteracji Arnoldiego realizuje metoda gradientów
sprzężonych z dodatnim przybliżeniem odwrotności wymiany w pełnej warstwie.
Przybliżenie wpływa wyłącznie na zbieżność. W wyznaczonym profilu ponownie
uwzględniamy fazę przestrzenną w obrębie komórki. Poza materiałem zapisujemy
zera. Plik binarny zawiera pary części rzeczywistej i urojonej każdej z trzech
składowych w porządku XYZ, jako FP64 little-endian, z osią $x$ zmienną najszybciej.

### Podgląd fali na kilku okresach

Plik zawiera już czynnik $e^{-\mathrm i k\cdot x_i}$. Dla każdej kopii
przesuniętej o wektor sieci $R$ mnożymy cały zapisany wektor przez
$e^{-\mathrm i k\cdot R}$. Na przekroju xy przemieszczenie o jeden okres w
kierunku dodatnim daje zmianę fazy $-k_xL_x$ lub $-k_yL_y$. Animacja
wyświetla część rzeczywistą wybranej składowej po obrocie czasowym
$e^{+\mathrm i\omega t}$ ze wspólną skalą. Moduł zespolonego wektora jest
niezależny od czasu. Znak i przesunięcie sprawdzamy na fali płaskiej,
w tym po upływie jednej trzeciej okresu dla $k_yL_y=2\pi/3$.

Wartość $2\pi/|k|$ określa okres fazy Blocha wzdłuż wektora falowego.
Lokalna magnetyzacja może też zawierać wyższe harmoniczne sieci. Przy
przesunięciu fazy o zero lub pół obrotu dopuszczalne są profile stojące.
Ruch fazy nie wyznacza kierunku przepływu energii.

(implementation-mapping)=
## Odpowiedzialność

FDM CPU FP64 oblicza dyspersję. Relaksacja FDM może być wykonana na GPU.
Zadanie analizy zachowuje odrębne informacje o urządzeniu relaksacji i analizy.
Analiza nie obsługuje wykonania na GPU ani siatek FEM CPU/GPU.
Analyze przesyła parametry i stan zadania w JSON. Dla wybranej pary indeksów
przesyła jedno pole przez FMVP.

(validation)=
## Weryfikacja

- Porównanie małej siatki z bezpośrednią sumą przesuniętych obrazów, w tym
  sprzężenia przy zmianie znaku $k$ i na granicy Nyquista.
- Test hermitowskości, dodatniości sztywności, styczności i residuum
  $r\leq 10^{-7}$ dla każdego opublikowanego modu.
- Weryfikacja częstości w Γ względem [0855](0855-fdm-masked-gamma.md)
  oraz zgodności obu końców zamkniętej ścieżki.
- Kontrola macierzy nakładania dla gałęzi zmieniających kolejność.
- Kontrola wizualizacji wybranego modu w Analyze oraz odrzucenia
  niestacjonarnego stanu i nieobsługiwanej fizyki.

(limitations)=
## Ograniczenia

Wynik próbuje skończony zbiór punktów w pierwszej strefie Brillouina.
Oszacowanie najniższej krzywizny metodą iteracyjną nie gwarantuje stabilności
na całej ścieżce. Potwierdzenie przerwy częstotliwościowej wymaga zagęszczania
siatki przestrzennej, zakresu obrazów i próbkowania całej strefy.
Nakładanie modów może być niejednoznaczne przy słabym próbkowaniu i na
granicy wybranego przedziału widma. Kwalifikacja urządzeń pozostaje odrębna.

(scientific-bibliography)=
## Literatura

- A. J. Newell, W. Williams, D. J. Dunlop, *A generalization of the demagnetizing tensor for nonuniform magnetization*, JGR 98 (1993), 9551–9555.
- R. B. Lehoucq, D. C. Sorensen, C. Yang, *ARPACK Users' Guide*, SIAM (1998).
- H. W. Kuhn, *The Hungarian method for the assignment problem*, Naval Research Logistics Quarterly 2 (1955), 83–97.

(source-code-index)=
## Indeks źródeł

| Ścieżka | Symbol | Odpowiedzialność |
|---|---|---|
| `crates/fullmag-fdm-demag/src/newell.rs` | `try_compute_periodic_xy_newell_kernels_with_pz` | Obrazy w płaszczyźnie i otwarta oś z |
| `scripts/verify_fdm_multilayer_independent_oracle.py` | `independent_newell_tensor` | Całka dla pary komórek |
| `packages/fullmag-py/src/fullmag/analysis/fdm_bloch/kernel.py` | `class BlochTensor` | Sumowanie obrazów z fazą i uśrednianie par na granicy |
| `packages/fullmag-py/src/fullmag/analysis/fdm_bloch/operator.py` | `exchange_matrix` | Więzy wymiany z fazą |
| `packages/fullmag-py/src/fullmag/analysis/fdm_bloch/operator.py` | `class BlochOperator` | Pole równowagi, baza styczna i sztywność |
| `packages/fullmag-py/src/fullmag/analysis/fdm_bloch/operator.py` | `solve_modes` | Wartości własne i błędy równań |
| `packages/fullmag-py/src/fullmag/analysis/fdm_bloch/equilibrium.py` | `read_equilibrium` | Siatka, materiał i proweniencja z relaksacji |
| `packages/fullmag-py/src/fullmag/analysis/fdm_bloch/__init__.py` | `track_branches` | Śledzenie modów |
| `packages/fullmag-py/src/fullmag/analysis/fdm_bloch/__init__.py` | `solve` | Pętla po wektorach falowych i zapis wyników |
| `packages/fullmag-py/src/fullmag/analysis/fdm_bloch/equilibrium.py` | `_project_equilibrium` | Wybór zgodnej próby relaksacji z projektu |
| `apps/control-room/src/modules/analysis-plots/components/blochWaveSlice.ts` | `repeatBlochSlice` | Faza fizyczna w sąsiednich kopiach komórki |
