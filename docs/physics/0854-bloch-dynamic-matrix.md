# Fale spinowe w komórce okresowej. Metoda macierzy dynamicznej Blocha

(problem-statement)=
## Film paskowy i periodyczna geometria 3D

Obie realizacje wyznaczają małe drgania wokół okresowego stanu równowagi.
W FEM kształt magnesu w komórce wyznacza siatka czworościanów P1.
Może zawierać otwory, zakrzywione powierzchnie i niejednorodną teksturę.
Okresowość wymaga zgodnych par ścian i węzłów oraz zgodnej magnetyzacji
statycznej na szwach. Skończona, izolowana bryła ma rezonanse własne.
Ścieżka Blocha dla takiej bryły wymaga zdefiniowania powtarzanej komórki.

### FDM

Badamy małe, swobodne drgania okresowej tekstury w filmie o otwartych
powierzchniach z. Komórka ma pełny okres magnetyczny w x, jest niezmienna
w y i składa się z warstw o jednorodnej grubości komórki. Warunek Blocha
dotyczy perturbacji. Stan statyczny ma zerową fazę na szwie. Jest to
rozszerzenie [operatora warstwowego](0846-fdm-bloch-spectral-foundation.md)
i [linearyzacji](0852-fdm-linear-bloch-slab-eigensolver.md) na tekstury.

(governing-equations)=
## Równowaga i dynamika

Dla ustalonej długości komórki szukamy stacjonarnej magnetyzacji o jednostkowej
długości. Dla optymalizacji okresu porównujemy energię na jednostkę powierzchni
po ponownej relaksacji dla każdego okresu. Stosujemy ten sam funkcjonał w
relaksacji i przy różniczkowaniu. Źródła to wymiana, pole jednorodne, anizotropia
jednoosiowa, międzyfazowe DMI z normalną +z i demagnetyzacja. Między sąsiednimi
warstwami różnych obiektów można włączyć
[energię międzywarstwową](0104-material-regions-parameter-fields-and-interface-couplings.md#material-rkky-energy)
w miejsce bezpośredniej wymiany przez tę granicę.

```{math}
:label: bdmm-static
\mathbf H_i=-\frac{1}{\mu_0 M_{s,i} V_i}\frac{\partial E}{\partial\mathbf m_i},
\qquad r=\max_i\Vert\mathbf m_{0,i}\times\mathbf H_{0,i}\Vert.
```

Sprzężenie powierzchniowe obejmuje liniowy i kwadratowy człon energii.
Wariacja pola musi uwzględnić również zmianę współczynnika $J_1+2J_2s$.

```{math}
:label: bdmm-iec
s=\mathbf m_1\cdot\mathbf m_2,\qquad E_{\rm IEC}/S=-J_1s-J_2s^2.
```

Dwie lokalne współrzędne styczne tworzą obwiednię. Wybieramy prawoskrętną
bazę, okresową w x. Fazę nakładamy dokładnie raz na pole kartezjańskie.

```{math}
:label: bdmm-bloch
\Lambda=N_x\Delta x,\quad G=2\pi/\Lambda,\quad k_n=q_x+nG,\qquad
\delta\mathbf m=\Re\left[e^{i\omega t-iq_y y}\sum_n
\mathbf c_n(z)e^{-ik_n x}\right],\qquad
\mathbf m_0\cdot\delta\mathbf m=0.
```

Wymiana w płaszczyźnie ma symbol różnicowy z noty 0846. Dla warstw
stosujemy jej tensor Greena do kartezjańskiej amplitudy magnetyzacji
w każdej harmonicznej. Zmienna lokalna baza i pole statyczne mieszają
harmoniczne. Statyka przy zerowym q nadal zawiera harmoniczne niezerowe.

```{math}
:label: bdmm-kernel
\widehat{\delta\mathbf H}_{d,n,i}=
-\sum_j\widetilde{\mathsf N}_{ij}(k_n,q_y)\widehat{M_s\delta\mathbf m}_{n,j},
\qquad
D(k)=-4\sin^2(k\Delta x/2)/\Delta x^2 .
```

Nie pomijamy krzywizny ograniczenia długości spinu. Metryka energii
uwzględnia moment magnetyczny każdej komórki. Przez P oznaczamy bazę
próbną w zważonych współrzędnych stycznych, pełną lub ograniczoną
do wybranych harmonicznych i profili grubościowych. Dla zerowego tłumienia

```{math}
:label: bdmm-pencil
K=W^{1/2}\left[\operatorname{diag}(\mathbf m_0\cdot\mathbf H_0)
-T^\dagger\delta\mathbf H_{q}T\right]W^{-1/2},\quad
W_i=M_{s,i}V_i,\qquad
\gamma_0 J P^\dagger K P v=i\omega v,\quad f=\omega/(2\pi).
```

Przy dodatniej sztywności stosujemy hermitowską redukcję żyroskopową.
W przypadku osobliwym nie dodajemy sztucznego pola. Oddzielamy jądro
sztywności od niestabilności i mierzymy residuum w oryginalnym równaniu.
Kandydat na mod translacyjny ma profil pochodnej tekstury po x.
Dyskretyzacja i pinning mogą otworzyć szczelinę. Rozstrzyga zbieżność.

```{math}
:label: bdmm-weights
I_{a,n}^{\mathrm{coh}}=\left|\sum_j w_j c_{a,n,j}\right|^2,\qquad
I_{a,n}^{\mathrm{inc}}=\sum_j w_j|c_{a,n,j}|^2,\qquad
\sum_jw_j=1.
```

Przy $\sum_{x,j}|u(x,j)|^2=1$ współczynniki $c_n$ liczymy przez
nieznormalizowaną odwrotną FFT obwiedni $u$ pomnożoną przez
$\sqrt{N_z/N_x}$. Domyślnie $w_j=1/N_z$, więc suma wag niekoherentnych
po harmonicznych i składowych wynosi jeden. Dla parzystego $N_x$ pojedynczy
koszyk Nyquista zapisujemy pod rzędem $-N_x/2$. W polu dipolowym uśredniamy
oba znaki tej harmonicznej, aby pole statyczne pozostało rzeczywiste.

Wagi znormalizowanych modów są obserwablami przestrzennymi. Nie określają
sprzężenia anteny, tłumienia ani czułości optycznej. Wagi podprzestrzeni
zdegenerowanej interpretujemy łącznie po ortonormalizacji.

### FEM. Pełna komórka 3D

Używamy [pełnej reprezentacji Blocha](../adr/0031-fem-nonzero-k-dispersion-representations.md)
i [operatora Floqueta](0828-fem-frequency-domain-floquet-demag.md).
Lokalne współrzędne na każdym węźle mają dwie składowe styczne. Macierz
$C$ rozwija niezależne współrzędne na wszystkie węzły z transportem baz.
Dla pary o translacji $\mathbf a_j$ mnożnik fazowy wynosi
$\exp(-i\mathbf q\cdot\mathbf a_j)$. Operator elementowy stosuje zwykłe
gradienty pełnego pola. Tę samą fazę otrzymują pary potencjału w powietrzu.
Sztywność statyczna pochodzi z tej samej równowagi dla wszystkich próbek.

```{math}
:label: bdmm-fem-pencil
A_{\mathbf q}=C^\dagger A C,\qquad
B_{\mathbf q}=C^\dagger B C,\qquad
A_{\mathbf q}v=\lambda B_{\mathbf q}v .
```

W zapisie blokowym $A,B$ oznaczają parę macierzy natywnego równania
modalnego z [noty 0831](0831-fem-dynamic-pencil-modal-response-and-krylov.md).
Włączenie demagnetyzacji wymaga rozwiązania zespolonego problemu Poissona
w tym samym sektorze Blocha. W punkcie $\Gamma$ faza wynosi jeden.
W przykładzie paska z otworem magnetyzacja ma liniowe funkcje kształtu
P1, a potencjał ma kwadratowe funkcje P2 z dodatkowymi stopniami swobody
na krawędziach czworościanów. Te węzły na ścianach okresowych również
otrzymują czynnik Blocha. Oba rzędy podaje diagnostyka każdej próbki.
Bez pola dipolowego macierz żyroskopową wyznacza całka z
$N_i N_j\,\mathbf m_0\cdot(\mathbf e_{ia}\times\mathbf e_{jb})$.
$N_i$ oznacza funkcję kształtu, zaś $\mathbf e_{ia}$ wektor lokalnej
bazy stycznej. Macierz dodatniej normy zawiera w jej miejsce iloczyn
skalarny baz. Krzywizna więzu $|\mathbf m_i|=1$ wprowadza na przekątnej
ujemną sumę statycznych wkładów wymiany i DMI rzutowanych na stan lokalny.
Oddzielne macierze są ważne szczególnie dla tekstur niejednorodnych.
Stan równowagi musi być ciągły na parowanych ścianach magnetycznych.
Warunek Floqueta nie dopuszcza dodatkowej anizotropii powierzchniowej
zadanej wyłącznie w etapie modalnym. Przy braku tłumienia wymagamy
$|\operatorname{Re}\lambda|\le 10^{-9}\max(|\operatorname{Im}\lambda|,1\,\mathrm{s}^{-1})$.
Po zapisaniu układu zespolonego jako rzeczywistego odtwarzamy sektor
fizyczny próbki z obu części wektora i sprawdzamy niezależność modów.

Wektor harmonicznej wynika z niezależnych translacji zapisanych jako
kolumny $L$. Poniżej $n$ jest całkowitym wektorem rzędów.

```{math}
:label: bdmm-fem-projection
R=2\pi L(L^\mathsf{T} L)^{-1},\quad
\mathbf G=Rn,\quad\mathbf k=\mathbf q+\mathbf G,\quad
u_{ia}=e^{+i\mathbf q\cdot\mathbf r_i}\delta m_{ia},\quad
f_i=e^{-i\mathbf G\cdot\mathbf r_i},\quad
I_a=\frac{|f^\dagger M u_a|^2}
{(f^\dagger M f)\sum_b u_b^\dagger M u_b}.
```

Macierz masy $M$ składa się tylko z magnetycznych czworościanów.
Element o objętości $V$ wnosi $V/10$ na przekątnej i $V/20$ poza nią.
To nakładanie interpolantów węzłowych P1. Odwinięcie fazy przy odczycie
modu odbywa się raz. Każda waga jest nieujemna, a suma po składowych
dla jednego rzędu nie przekracza jedności. Na nieregularnej domenie
projekcje różnych fal płaskich mogą być nieortogonalne. Suma po rzędach
nie jest wtedy regułą normalizacji. Zwiększenie liczby rzędów obserwacji
nie zmienia wymiaru układu rozwiązywanego przez FEM.

### Kontynuacja podprzestrzeni na ścieżce FEM

Dla kolejnych punktów tej samej konserwatywnej ścieżki z powietrzem
można zachować macierze elementowe niezależne od fazy i użyć wcześniejszych
modów do rozpoczęcia iteracji. W każdym punkcie od nowa narzucamy fazy na
magnetyzację i potencjał. Dla $e^{i\omega t}$ zapiszmy operator po eliminacji
potencjału jako $H$ i hermitowską macierz żyroskopową jako $G=iB_{\mathbf q}$.
Rozwiązując przesunięty układ sprzężony, otrzymujemy naraz kolumnę próbną
i odpowiadający jej potencjał. Rzut Rayleigha–Ritza w bazie $V$ daje

```{math}
:label: bdmm-fem-ritz
w=(H-\sigma G)^{-1}Gv,\qquad
(V^\dagger H V)c=\omega(V^\dagger G V)c,\qquad
v_{\rm Ritz}=Vc .
```

Wybór podprzestrzeni przyspiesza znajdowanie par własnych. O akceptacji
decydują residua obu równań w oryginalnym układzie, zgodność na szwach
oraz liczba niezależnych modów w dolnej części okna. Sprawdzamy ją przez
różnicę liczb ujemnych wartości własnych przesuniętych macierzy sprzężonych
na końcach tego przedziału. W reprezentacji rzeczywistej każda wartość
występuje dwukrotnie. Dla stabilnego problemu bez tłumienia każdy mod
o dodatniej częstości zwiększa tę liczbę zespoloną o jeden. Jeżeli nie można
potwierdzić wyboru modów, wracamy do pełnego rozwiązania w tym samym punkcie.
W szczególności nie przesuwamy granicy zliczania przez osobliwy mod.
W podprzestrzeni rozwiązujemy równoważne zagadnienie z odwrotnością
częstości. Dodatnia określoność zredukowanej sztywności jest warunkiem
akceptacji. Wektory o ujemnych częstościach pozostają poza wynikiem.
W punkcie $\Gamma$ zachowujemy oddzielne rozwiązanie dla zerowej fazy.
Przy zmianie znaku wektora falowego ponownie rozwiązujemy równania.

(symbols-and-si-units)=
## Wielkości

| Symbol | Znaczenie | Jednostka |
|---|---|---|
| $E$ | Energia | J |
| $\mathbf m_0,\delta\mathbf m$ | Magnetyzacja względna i jej perturbacja | 1 |
| $\mathbf H, r$ | Pole i norma momentu | A/m |
| $M_s$ | Magnetyzacja nasycenia | A/m |
| $\mu_0$ | Przenikalność próżni | N/A² |
| $V$ | Objętość komórki | m³ |
| $\Lambda,x,y,z,\Delta x$ | Okres, współrzędne i krok | m |
| $N_x,n,i,j,a$ | Liczba komórek i indeksy | 1 |
| $G,q_x,q_y,k_n$ | Wektory sieci odwrotnej, Blocha i widma | rad/m |
| $\mathbf c_n$ | Amplituda przestrzenna | 1 |
| $t$ | Czas | s |
| $\omega$ | Częstość kołowa | rad/s |
| $f$ | Częstotliwość | Hz |
| $\mathsf N$ | Tensor odmagnesowania | 1 |
| $D(k)$ | Symbol laplasjanu | 1/m² |
| $T,P,J,v$ | Bazy, obrót i współrzędne modu | 1 |
| $\gamma_0$ | Współczynnik żyromagnetyczny dla pola H | m/(A s) |
| $W$ | Moment magnetyczny | A m² |
| $K$ | Sztywność w jednostkach pola | A/m |
| $I,w$ | Wagi harmonicznych i detektora | 1 |
| $J_1,J_2$ | Stałe sprzężenia powierzchniowego | J/m² |
| $s$ | Iloczyn skalarny magnetyzacji | 1 |
| $S$ | Pole powierzchni | m² |
| $N_z,u$ | liczba warstw i obwiednia kartezjańska | 1 |
| $L,\mathbf a_j,\mathbf r_i$ | Macierz translacji, wektor okresu i współrzędne węzła | m |
| $R,\mathbf G,\mathbf q,\mathbf k$ | Baza odwrotna, przesunięcie, wektor Blocha i wektor obserwacji | rad/m |
| $M$ | Spójna macierz masy P1 na domenie magnetycznej | m³ |
| $C,f_i,n,a,b$ | Transport z fazą, odniesienie harmoniczne, rzędy i indeksy kartezjańskie | 1 |
| $A,B,\lambda$ | Para operatorów i wartość własna w konwencji noty 0831 | zgodnie z równaniem modalnym 0831 |
| $H,G$ | Sztywność po eliminacji potencjału i hermitowska macierz żyroskopowa | J, J s |
| $\sigma$ | Przesunięcie częstości kołowej | rad/s |
| $V,c,v_{\rm Ritz}$ | Baza próbna, współrzędne i odtworzony wektor | 1 |
| $w$ | Wynik działania przesuniętej odwrotności na $Gv$ przed normalizacją | s |

(assumptions-and-validity)=
## Zakres

Obowiązuje linearyzacja w otoczeniu stabilnego stanu, bez RF i tłumienia.
W FEM lokalna orientacja może zmieniać się we wszystkich trzech kierunkach.
W FDM zależy od x i z. Należy sprawdzić
zbieżność względem siatki, przycięcia bazy i rozdzielczości ścian domenowych.
Rozkład harmoniczny nie modeluje losowych defektów poza okresową komórką.

(python-api)=
## Skrypt

Etap study.stages.add_eigenmodes z wyborem method="bdmm", bc="floquet",
operator="full_2x2", damping_policy="ignore" używa standardowej ścieżki
wektorów falowych w rad/m. BlochBasis wybiera największy rząd harmonicznej
oraz opcjonalną liczbę profili grubościowych. Domyślna jest pełna baza.
Źródło provided wymaga stacjonarnej tekstury. Relax minimalizuje energię.
Wariant ograniczony stosuje rzędy od $-M$ do $M$ dla lokalnych amplitud
stycznych oraz pierwsze profile kosinusowe DCT-II w z. Kartezjański wektor
modu po rekonstrukcji może mieć składowe również poza tym zakresem.

```python
"""One period of a saturated film, with a known dipole-exchange dispersion."""

import math

import fullmag as fm

# %% Geometria i stan statyczny
study = fm.study("bdmm_uniform")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)

nx, dx, dz = 9, 6e-9, 12e-9
period = nx * dx
size = (period, dx, dz)
study.universe(mode="manual", size=size, center=(0, 0, 0), padding=(0, 0, 0))
study.cell(dx, dx, dz)
study.pbc(x=True, y=True)
film = study.geometry(fm.Box(*size), name="film")
film.Ms = 140.0e3
film.Aex = 3.7e-12
film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
study.b_ext(0.0, 0.0, 0.5)
study.exchange()
study.demag()
study.solver(gamma=2.211e5)
study.save("spectrum")

# %% Pięć modów w każdym punkcie
q = 0.8 * math.pi / period
study.stages.add_eigenmodes(
    stage_id="uniform",
    method="bdmm",
    basis=fm.BlochBasis(harmonics=2, thickness_modes=1),
    operator="full_2x2",
    bc="floquet",
    count=5,
    equilibrium_source="provided",
    k_sampling=fm.KPath(
        [fm.KPoint("-q", (-q, 0, 0)), fm.KPoint("Gamma", (0, 0, 0)), fm.KPoint("+q", (q, 0, 0))],
        [4, 4],
    ),
)
```

W [przykładzie pasków](../../examples/validation/bdmm_stripes.py) inicjalizujemy
jeden obrót magnetyzacji w płaszczyźnie xz przez `fm.init.texture.spiral`.
Można też podać stan z zewnętrznej relaksacji po sprawdzeniu okresu, osi,
kolejności próbek (x, potem z) i siatki.
Ustawienie `provided` sprawdza jego stacjonarność dla energii BDMM.

W Control Room wybierz etap **Eigenmodes** i w polu **Linearized operator**
ustaw **Bloch dynamic matrix (BDMM)**. Puste pola rzędu Fouriera i liczby
profili oznaczają pełną bazę. Wartość zero w pierwszym polu pozostawia
tylko stałą harmoniczną amplitudy stycznej. Dla domen paskowych warto
zacząć od pełnej bazy i zmniejszać ją dopiero po porównaniu częstości,
wag i residuów. Wykres pokazuje domyślnie trzy strefy. Kolory RGB
oznaczają kolejno składowe x, y i z magnetyzacji.

### Wybór metody na siatce FEM

Dla FEM wybierz CPU, precyzję podwójną, tryb ścisły i elementy P1.
W etapie Eigenmodes ustaw `method="bdmm"`, `operator="full_2x2"`,
`bc="floquet"`, `target="frequency_window"` i `k_sampling=fm.KPath(...)`.
Podaj granice okna w Hz. Wariant bez pola dipolowego wymaga
`include_demag=False` i `magnetostatic_bc="open"`. Wariant dipolowy
wymaga wspólnej siatki magnesu i powietrza, realizacji Poissona oraz
`magnetostatic_bc="floquet_airbox"`. Pozostaw domyślną pełną bazę.
Ograniczenia liczby harmonicznych x i profili grubościowych dotyczą FDM.
W FEM każdy węzeł magnetyczny wnosi dwie współrzędne przed redukcją
okresową. Rozwiązanie w oknie częstotliwości ogranicza liczbę szukanych
modów. Koszt zależy od liczby stopni swobody komórki, kształtu magnesu,
powietrza, kroku siatki i ścieżki.

W oknie częstotliwości `count` określa górny limit liczby modów fizycznych
w każdej próbce. W węższym oknie solver może znaleźć mniej modów.
W wariancie bez demagnetyzacji pole `bdmm_selection` w diagnostyce próbki
podaje liczbę kandydatów przed projekcją i liczbę niezależnych modów po
projekcji. Odrzucamy pusty wynik oraz wzrost lub zanik amplitudy w modelu
bez tłumienia. Samo osiągnięcie limitu nie potwierdza kompletności widma.

W obliczeniu bez pola dipolowego dzielimy okno na zachodzące na siebie
przedziały. W każdym szukamy wartości najbliższych środkowi przedziału.
Gdy zbieżny przebieg SLEPc zwróci dodatnią częstość poza przeszukiwanym
przedziałem, a wszystkie znalezione w nim wektory przejdą kontrolę residuum,
nie zwiększamy liczby szukanych wartości wyłącznie po to, aby wypełnić
lokalny limit. Reguła obowiązuje dla gęstego operatora przy niezerowej
fazie oraz dla rzeczywistej macierzy rzadkiej CSR w punkcie $\Gamma$.
W diagnostyce takiego przedziału
pojawia się `window_guard_reached=true`. Wynik zachowuje status
`best_effort` bez gwarancji kompletności. Brak zbieżności solvera
pozostaje błędem.

Dla $\mathbf q\ne0$ przed rzutowaniem na sektor fizyczny rezerwujemy
miejsce na maksymalnie osiem kandydatów na mod z ograniczeniem do
wymiaru zespolonego zagadnienia. Budżet uwzględnia dwa sektory fazowe,
zdwojenie przy przejściu do rzeczywistej postaci rotowanego równania
i możliwość powtórzenia tej samej przestrzeni własnej w dwóch sąsiednich
przedziałach. O liczbie zwracanych modów decydują rząd przestrzeni
po rzutowaniu w metryce masy i limit użytkownika.

Jeśli początkowa magnetyzacja już spełnia próg momentu siły, relaksacja
FEM CPU może potwierdzić równowagę w kroku zerowym. Przekazanie do modów
wymaga zbieżnego zakończenia minimalizacji, identycznego stanu początkowego
i końcowego, zgodnej siatki oraz certyfikatu ponownego obliczenia pól.
Czas fizyczny pozostaje równy czasowi początku etapu.

Bez demagnetyzacji obecna implementacja przechowuje pełne macierze.
Dla $N$ węzłów przed scaleniem ścian, $p$ jednoczesnych próbek, $s$
punktów ścieżki i $m$ modów kontrola przydziału RAM szacuje
$2048 p N^2+192 s m N$ bajtów. To oszacowanie robocze, a nie pomiar
zużycia pamięci. Ścieżka z powietrzem używa osobnego operatora rzadkiego.

Zacznij od [pręta bez pola dipolowego](../../examples/validation/bdmm_fem_exchange.py),
[sześcianu z trzema okresami](../../examples/validation/bdmm_fem_bulk.py)
lub [periodycznej struktury z otworem](../../examples/validation/bdmm_fem_antidot.py).
W tych skryptach Relax przekazuje do Eigenmodes stan równowagi wraz
z potwierdzeniem zbieżności dla tej samej siatki i fizyki.
Sam wektor początkowy nie spełnia wymogu certyfikowanej równowagi FEM.
Wybór `fm.FloquetBC(["x_faces"])` wskazuje parę ścian. Kolejność
niezależnych przesunięć w siatce ustala indeksy harmonicznych. Wektor
Blocha musi należeć do przestrzeni rozpiętej przez te przesunięcia.

Dla wariantu z polem dipolowym dostępne są jedna lub dwie periodyczne
osie kartezjańskie. Na pozostałych ścianach obowiązuje warunek zewnętrzny
potencjału. Potrójnie okresowy problem magnetostatyczny wymaga zdefiniowania
składowej jednorodnej pola i oddzielnej obsługi punktu $\Gamma$.
Bez demagnetyzacji dopuszczamy od jednej do trzech niezależnych translacji
i jednorodne $M_s$ w materiale magnetycznym. Ta realizacja przechowuje
gęste macierze. Podwojenie liczby niezależnych węzłów zwiększa ich
zapotrzebowanie na pamięć czterokrotnie przy tej samej reprezentacji.

W plikach `eigen/spectrum.v2.json` i `eigen/spectrum.v3.json` nagłówek
`bdmm` przechowuje translacje i bazę odwrotną w jednostkach SI.
Lista `bloch_harmonics` dla każdego modu obejmuje rząd zerowy, oba znaki
pierwszego rzędu każdej osi oraz rzędy drugiego sąsiedztwa (w tym drugi rząd
na osiach i strefy przekątne) w podprzestrzeni okresowej. Moduł `fullmag.analysis.fem_bdmm`
udostępnia odczyt przez `load_fem_bdmm_spectrum`, rozwinięcie pasm
przez `unfold_fem_spectrum` i ważone dopasowanie przez `fit_fem_frequencies`.
Dla innych rzędów wywołaj `project_fem_mode` na zapisanym zespolonym
polu węzłowym. Ustaw `cell_mask` na elementy magnetyczne, jeśli siatka
zawiera także powietrze.

### Wybór metody na siatce FDM

Zarządzane wykonanie wymaga samodzielnego etapu FDM CPU w trybie
`strict` z precyzją `double`. Relaksacja `relax` odbywa się w tej samej
komórce i przy tej samej energii co obliczenie modów. Dla próbek
przekazanych w pamięci przez `SampledMagnetization` dostępne jest
`solve_bdmm`. Do odtworzenia takiej tekstury w scenie wymagany jest plik
źródłowy, który można wskazać przez `fm.init.load_magnetization`.
Ten wariant nie korzysta
z przekazania stanu od wcześniejszego etapu Relax FEM.

| Python | Typ | Domyślnie | SI | Walidacja | Znaczenie | Realizacja | ProblemIR |
|---|---|---|---|---|---|---|---|
| `method` | `str lub None` | `None` | `1` | `bdmm dla konserwatywnych modów` | `Wybór metody` | `FDM i FEM CPU FP64` | `study.operator.kind.bdmm` |
| `basis` | `BlochBasis lub None` | `None` | `1` | `FEM wymaga pełnej bazy` | `Baza pełna albo obcięta` | `FDM i FEM CPU FP64` | `study.operator.kind.bdmm` |
| `BlochBasis.harmonics` | `int lub None` | `None` | `1` | `M ≥ 0, 2M+1 ≤ Nx` | `Najwyższy rząd symetryczny` | `FDM CPU FP64` | `study.operator.kind.bdmm.harmonics` |
| `BlochBasis.thickness_modes` | `int lub None` | `None` | `1` | `1 ≤ P ≤ Nz` | `Liczba profili grubości` | `FDM CPU FP64` | `study.operator.kind.bdmm.thickness_modes` |
| `operator` | `str` | `linearized_llg` | `1` | `wymagane full_2x2` | `Dwie składowe styczne` | `FDM i FEM CPU FP64` | `study.operator.kind` |
| `bc` | `str lub FloquetBC` | `free` | `1` | `wymagane floquet` | `Faza na szwie siatki` | `FDM i FEM CPU FP64` | `study.spin_wave_bc` |
| `equilibrium_source` | `str` | `relax` | `1` | `FDM provided lub relax, FEM zweryfikowany stan` | `Źródło stanu stacjonarnego` | `FDM i FEM CPU FP64` | `study.equilibrium.kind` |
| `k_sampling` | `KPath lub None` | `None` | `rad/m` | `FDM w pierwszej strefie, FEM w podprzestrzeni okresowej` | `Próbki wektora Blocha` | `FDM i FEM CPU FP64` | `study.k_sampling` |
| `count` | `int` | `10` | `1` | `dodatnia liczba modów` | `Limit modów na próbkę` | `FDM i FEM CPU FP64` | `study.count` |
| `include_demag` | `bool lub None` | `None` | `1` | `zgodność z energią` | `Pole dipolowe w statyce i dynamice` | `FDM i FEM CPU FP64` | `study.operator.include_demag` |
| `target` | `str` | `lowest` | `1` | `FEM wymaga frequency_window` | `Wybór zakresu modów` | `FDM i FEM CPU FP64` | `study.target.kind` |
| `frequency_min` | `float lub None` | `None` | `Hz` | `nieujemna dla frequency_window` | `Dolny brzeg okna` | `FDM i FEM CPU FP64` | `study.target.frequency_min_hz` |
| `frequency_max` | `float lub None` | `None` | `Hz` | `większa od frequency_min` | `Górny brzeg okna` | `FDM i FEM CPU FP64` | `study.target.frequency_max_hz` |
| `magnetostatic_bc` | `str` | `open` | `1` | `FEM z demag wymaga floquet_airbox` | `Warunek dla potencjału` | `FDM i FEM CPU FP64` | `study.magnetostatic_bc` |

(problem-ir)=
## ProblemIR

StudyIR::Eigenmodes zachowuje geometrię, parametry SI, równowagę i próbki.
EigenOperatorIR::Bdmm przechowuje wybór bazy. Zadany model i faktyczne
wykonanie są osobnymi elementami historii. Dla przykładu powyżej pole
`study.operator` ma postać

```json
{"kind":{"bdmm":{"harmonics":2,"thickness_modes":1}},"include_demag":true}
```

W `SceneDocument` wybór metody jest zapisany jako `eigen_operator="bdmm"`
oraz `bdmm_harmonics` i `bdmm_thickness_modes`. Wartość 0 zachowuje
harmoniczną podstawową, a null zachowuje wszystkie rzędy. Eksport odtwarza
edytowalny etap Pythona.

(round-trip-and-failure-semantics)=
## Błędy i eksport

Nieznana metoda, błędna siatka, nieobsługiwane oddziaływanie, utrata
równowagi, niestabilność lub przekroczenie limitu kończą się diagnostyką.
Wybór użytkownika (requested intent) wskazuje FDM lub FEM CPU double.
W FEM zachowujemy metodę BDMM, natywny identyfikator solvera, siatkę,
translacje, model pola dipolowego oraz drogę obliczenia równowagi.
W FDM obowiązują następujące ograniczenia paskowej reprezentacji filmu.
Wynik wykonania (resolved execution) wskazuje `fdm_cpu_reference`,
`fdm_bdmm` i faktyczne użycie procesora. Błędy danych (validation errors)
obejmują m.in. składową $q_z$ różną od zera i wyjście poza pierwszą strefę.
Niedozwolone zestawienia (unsupported combinations) obejmują wymuszenie RF,
tłumienie, termikę, mechanikę i wymuszone GPU. Planer je odrzuca.

(discrete-realization)=
## Realizacje

| Tor | Przeznaczenie |
|---|---|
| FDM CPU | Ograniczony rozmiarem problem referencyjny FP64 |
| FDM GPU | Wymaga oddzielnej realizacji i dowodu rezydencji |
| FEM CPU | Pełna komórka Floqueta 3D, P1, okno częstotliwości i zespolone projekcje |
| FEM GPU | Osobny solver Floqueta, poza tą realizacją |

W FDM komórka ma wymiary $N_x\times1\times N_z$. Wymagamy pełnego wypełnienia,
$N_z\le128$, najwyżej 2048 komórek, wymiaru stycznego do 512 oraz do
1025 próbek i 1 048 576 iloczynów komórka × mod × próbka. Nakładające
się warstwy, niemagnetyczne przerwy i różne skalarne DMI między
obiektami nie należą do obsługiwanego przypadku. Wymiana w objętości
korzysta ze średniej harmonicznej, a granica obiektów bez IEC rozłącza
ich wymianę. Sprzężenie dipolowe pozostaje aktywne przy włączonym demag.

Relaksacja stosuje krok Barzilaia–Borweina z kontrolą spadku energii Armijo.
Stan dostarczony przez użytkownika musi spełniać $r\le10^{-3}$ A/m.
Relaksacja własna ma limit 20 000 iteracji i cel
$r\le\min(10^{-3},\max(10^{-6},64\epsilon H_s))$ w A/m.
$H_s$ to skala pola z wymiany, anizotropii, DMI, pola zewnętrznego,
magnetyzacji i sprzężeń warstw, a $\epsilon$ to precyzja maszynowa FP64.
Dokładność relaksacji ma znaczenie zwłaszcza w pobliżu modu translacji.
Pozostały moment siły może tam zmienić znak najmniejszej krzywizny.
Dla $K_P=P^\dagger K P=LL^\dagger$ diagonalizujemy
$-i\gamma_0 L^\dagger J L$. Dla wymiaru $d$ stosujemy próg
$\tau=256\epsilon d\max_{ij}|(K_P)_{ij}|$. Rozkład Choleskiego
macierzy $K_P-\tau I$ sprawdza, czy cała sztywność leży powyżej progu.
Właściwe częstości liczymy zawsze z macierzy bez przesunięcia.
Jeśli test zawodzi, rozkład spektralny rozróżnia jądro numeryczne
($|\lambda|\le\tau$) i niestabilność ($\lambda<-\tau$).
W zredukowanej bazie badana stabilność dotyczy tej podprzestrzeni.

Dla obu rozkładów hermitowskich przypisujemy wartość własną do
konkretnej kolumny $y$ przez iloraz Rayleigha
$\operatorname{Re}(y^\dagger A y)/(y^\dagger y)$, gdzie $A$ oznacza
sztywność albo operator częstości. Robimy to przed wyborem liczby modów.
Przy bliskich częstościach samo porównanie uporządkowanych wartości
nie wykrywa zamiany profili. Dlatego sprawdzamy też residuum każdej
pary w oryginalnym równaniu ruchu.

(implementation-mapping)=
## Własność

Tensor warstwowy pozostaje w fullmag-fdm-demag. Planer sprawdza
dopuszczalność, warstwa wykonawcza publikuje częstotliwości, profile,
wagi i diagnostykę w artefaktach etapu.

W `eigen/spectrum.v2.json` tablica `samples` zawiera całą ścieżkę.
Pole `modes` w korzeniu jest widokiem pierwszej próbki. `raw_mode_index`
identyfikuje mod przed filtrowaniem, a `band_index` wynika ze śledzenia
nakładania obwiedni między sąsiadami. Przy przecięciach trzeba kontrolować
`tracking_confidence` i `tracking_edge`. Obwiednie są w
`eigen/bdmm/envelopes.c128`, little endian, kształt $[N_z,N_x,3]$,
pozycja `envelope_offset_bytes`. Do odczytu służą `load_bdmm_spectrum`,
`load_mode_envelope` i `project_mode_envelope` w `fullmag.analysis.bdmm`.

Do skanu można użyć `solve_bdmm(problem, k_range_rad_per_m=(-8e7, 8e7))`
z modułu `fullmag.analysis.bdmm`. Natywne rozszerzenie wykonuje plan w pamięci.
Zwraca stan i wagi w zadanym przedziale, bez archiwum obwiedni.
W `fullmag.analysis.bdmm_fit` funkcja `evaluate_candidates` zachowuje błędy
poszczególnych prób. `fit_parameters` dopasowuje parametry w granicach.
Koszt wykorzystuje częstości i ich niepewności, z przypisaniem obserwacji
do różnych modów. Tę samą linię powtórzoną w różnych strefach należy
potraktować jako jedną obserwację. `optimize_period` wymaga energii na
jednostkę powierzchni po ponownej relaksacji. Zmiana okresu zmienia również
wektor sieci odwrotnej i odwzorowanie $k$ na $q$.

Po zapisie wyniku przez API wskaż w `load_bdmm_spectrum` katalog etapu
z plikiem `frequency_domain/generation.v2.json`. Czytnik sprawdza sumy
kontrolne widma i obwiedni. Dla starszego układu plików można przekazać
bezpośrednio `eigen/spectrum.v2.json`. [Skrypt wykresu](../../examples/validation/plot_bdmm.py)
przyjmuje ten sam argument i zapisuje obraz wskazany przez `--out`.
Opcja `--mumax` dodaje porównanie z trajektorią Zarr. Wymaga porównywalnego
stanu równowagi, tej samej osi propagacji i wyboru projekcji po grubości.
Nie należy utożsamiać intensywności po wzbudzeniu z wagami modów.

(validation)=
## Walidacja

Sprawdzić granicę jednorodnego filmu, znak fazy fali, antyfazową
dwuwarstwę, pochodną energii, stacjonarność, symetrię ważoną, Parsevala,
jądro i ujemną sztywność. Porównać pełną i zredukowaną bazę oraz śledzić
zbieżność przy zagęszczaniu siatki. Odtworzenie wykresów eksperymentalnych
wymaga odrębnych danych materiałowych i definicji detektora.

[Kontrola filmu](../../examples/validation/check_bdmm_uniform.py) porównuje
45 częstości z analitycznym wynikiem dipolowo-wymiennym na tej samej siatce
i przelicza wagi z obwiedni. Dopuszczalny względny błąd częstości wynosi
$10^{-8}$, bezwzględny błąd wagi $10^{-10}$. Residuum w rzucie
`projected_residual_relative_l2` powyżej $10^{-7}$ zatrzymuje obliczenia.
Residuum w całej przestrzeni `residual_relative_l2` mierzy także błąd
obcięcia bazy. Oba odnoszą normę błędu do większej z wartości
$\gamma_0\max |(K_P)_{ij}|$ i $|\omega|$. Nawet niski błąd w rzucie
wymaga kontroli zbieżności częstości i wag pod wpływem zwiększania bazy.

### Kontrola komórki FEM

[Skrypt walidacyjny FEM](../../examples/validation/check_bdmm_fem.py) przyjmuje
nazwę przypadku (`exchange`, `bulk` lub `antidot`) i katalog wyniku
z podkatalogiem `frequency_domain`. Dla jednorodnego pręta i sześcianu
bez pola dipolowego punktem odniesienia jest

$$
f(\mathbf q,\mathbf G)=\frac{\gamma_0}{2\pi\mu_0}
\left(B_\mathrm{ext}+\frac{2 A}{M_s}\left|\mathbf q+\mathbf G\right|^2\right).
$$

W pręcie kontrolujemy 15 częstości dla trzech rzędów i obu znaków
$q_x$ oraz punktu $\Gamma$. W tym punkcie dwa zdegenerowane mody mogą
tworzyć fale stojące. Suma wag dla obu odpowiadających im rzędów musi
wynosić co najmniej 0,8 dla każdego modu. W sześcianie sprawdzamy
cztery próbki, w tym kierunek [111], oraz wagę rzędu zerowego co najmniej
0,9. Dopuszczalny błąd częstości dla obu przykładowych siatek wynosi 3%.
Odniesienie opisuje granicę ciągłą, więc błąd obejmuje dyskretyzację P1.

Dla paska z otworem test wymaga dwóch modów w 17 punktach,
niezerowych projekcji i diagnostyki operatora dipolowego przy każdym
wektorze Blocha. Test potwierdza wykonanie sprzężonego obliczenia.
Do oceny dokładności bezwzględnej potrzeba niezależnego porównania
i sprawdzenia zbieżności względem siatki i rozmiaru obszaru powietrza.

### Kontrola domen paskowych FDM

[Kontrola pasków](../../examples/validation/check_bdmm_stripes.py) korzysta
z tego samego stanu równowagi. Dla tej jednowarstwowej cykloidy
przy $q_y=0$ sztywności wychylenia w płaszczyźnie xz i wychylenia
wzdłuż y tworzą osobne bloki. Po wyeliminowaniu jednej współrzędnej
kwadraty częstości wynikają z wartości własnych iloczynu tych bloków.
Skrypt buduje je w NumPy przez jawną macierz fal płaskich. Porównuje
328 częstości, sprawdza zespolone obwiednie w obu równaniach ruchu
i przelicza 13 448 wektorów wag. Granice błędu wynoszą $10^{-8}$ dla
częstości względnej i normy residuum podzielonej przez $|\omega|$
oraz $10^{-10}$ dla składowej normalnej i wag. To test dyskretnego
modelu dla ustalonego okresu. Porównanie z dynamiką czasową wymaga
osobnego przebiegu.

Przed dopasowaniem powtórz relaksację i obliczenie dyspersji dla kilku
wartości `nx`, zachowując okres, grubość i parametry materiałowe.
Przykład z 41 komórkami służy do sprawdzania równań na ustalonej siatce.
W tym przykładzie siatka przypina położenie ścian i daje pozorną przerwę
około 0,68 GHz w punkcie $q=0$. Przy zagęszczaniu siatki najniższy mod
zbliża się do zera. Przed wykorzystaniem przerwy w dopasowaniu trzeba
sprawdzić jej zbieżność w jednostkach częstotliwości. Błąd względny
względem zera jest nieokreślony.

(limitations)=
## Granice weryfikacji

Przy FEM sprawdź zbieżność zarówno częstotliwości, jak i projekcji przy
zagęszczaniu siatki. Dla zewnętrznej granicy powietrza sprawdź też
zależność wyniku od jej odległości. Lokalny warunek Robina ze współczynnikiem
$|\mathbf q|$ złożonym do pierwszej strefy Brillouina dla dwóch okresowych osi
dokładnie odwzorowuje zanik podstawowej harmonicznej (przechodząc w brzeg
Neumanna w punktach sieci odwrotnej), a wyższe harmoniczne mają inne długości
zaniku; dla jednej okresowej osi współczynnik Robina skaluje zanik podłużny
zmodyfikowanego równania Helmholtza.

Sama nota i testy operatora nie kwalifikują czasu skanu ani GPU.

(scientific-bibliography)=
## Literatura

- [Henry, Gladii i Bailleul, tensory fal płaskich](https://arxiv.org/abs/1611.06153)
- [Körber i in., macierz dynamiczna w reprezentacji FEM](https://arxiv.org/abs/2104.06943)
- [Gonzalez-Chavez i in., dyskretyzacja macierzy dynamicznej](https://arxiv.org/abs/2401.02933)
- [Buijnsters i in., mody zerowe](https://doi.org/10.1103/PhysRevB.89.174433)
- [Grassi i in., przesunięcie pasków](https://doi.org/10.1103/PhysRevB.105.094444)

(source-code-index)=
## Indeks źródeł

| Plik | Symbol | Odpowiedzialność |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/eigen.py` | `class BlochBasis` | Granice bazy |
| `packages/fullmag-py/src/fullmag/world.py` | `add_eigenmodes` | Budowa etapu |
| `crates/fullmag-ir/src/study.rs` | `BlochBasisIR` | Zapis bazy |
| `crates/fullmag-ir/src/plan.rs` | `validate_bdmm` | Weryfikacja planu przed obliczeniami |
| `crates/fullmag-plan/src/bdmm.rs` | `plan_fdm_bdmm` | Siatka, materiały i pary powierzchni |
| `crates/fullmag-fdm-demag/src/bloch_slab.rs` | `BlochSlabOperator` | Tensor Greena warstw |
| `crates/fullmag-runner/src/fdm/bdmm/mod.rs` | `static_field_and_energy` | Energia i moment w równowadze |
| `crates/fullmag-runner/src/fdm/bdmm/field.rs` | `apply` | Pole i jego pochodna |
| `crates/fullmag-runner/src/fdm/bdmm/spectrum.rs` | `Basis` | Baza Fouriera i profile DCT |
| `crates/fullmag-runner/src/fdm/bdmm/spectrum.rs` | `solve` | Redukcja hermitowska i jądro |
| `crates/fullmag-runner/src/fdm/bdmm/spectrum.rs` | `make_mode` | Obwiednia i residua |
| `crates/fullmag-runner/src/eigen/tracking.rs` | `track_branches` | Ciągłość gałęzi |
| `crates/fullmag-runner/src/fdm/bdmm_run.rs` | `harmonics` | Wagi i rozwinięcie stref |
| `crates/fullmag-runner/src/fdm/bdmm_run.rs` | `solve_bdmm_spectrum_json` | Wykonanie próby w pamięci |
| `crates/fullmag-api/src/accepted_bdmm_worker.rs` | `prepare_bdmm` | Powiązanie planu BDMM z wykonaniem i publikacją etapu |
| `packages/fullmag-py/src/fullmag/analysis/bdmm.py` | `_committed_root` | Odczyt zapisanego widma i weryfikacja obwiedni |
| `packages/fullmag-py/src/fullmag/analysis/bdmm.py` | `solve_bdmm` | Wywołanie z Pythona |
| `packages/fullmag-py/src/fullmag/analysis/bdmm.py` | `project_mode_envelope` | Wybrana głębokość detekcji |
| `packages/fullmag-py/src/fullmag/analysis/bdmm_fit.py` | `fit_frequencies` | Przypisanie obserwacji i koszt |
| `examples/validation/check_bdmm_uniform.py` | `check_uniform` | Niezależna kontrola modów jednorodnego filmu |
| `examples/validation/check_bdmm_stripes.py` | `check_stripes` | Kontrola częstości, obwiedni i wag jednowarstwowej cykloidy |
| `crates/fullmag-plan/src/fem_bdmm.rs` | `validate_request` | Zakres metody i zgodność modelu pola |
| `crates/fullmag-plan/src/fem_bdmm.rs` | `from_translations` | Baza dualna dla rzeczywistych translacji |
| `crates/fullmag-runner/src/fem/eigen_operator.rs` | `bdmm_exchange_curvature` | Hesjan wymiany na sferze jednostkowej |
| `crates/fullmag-runner/src/fem/eigen_operator.rs` | `assemble_bdmm_gyrotropic` | Forma żyroskopowa bez pola dipolowego |
| `backends/fem/src/frequency_domain/modal_eigen_solver.cpp` | `solve_modal_eigen_contract` | Wybór operatora Poissona i solvera modalnego |
| `crates/fullmag-runner/src/fem/eigen_native_window.rs` | `native_modal_window_completeness_policy` | Zasady przeszukiwania okna przy zerowej i niezerowej fazie |
| `backends/fem/cpu/frequency_domain/production_cpu_modal_eigen.cpp` | `solve_dense_production_modal_window_payload` | Podział okna i wybór kandydatów |
| `backends/fem/cpu/frequency_domain/production_cpu_modal_eigen.cpp` | `bounded_magnetic_floquet_window` | Wspólna reguła dla macierzy gęstej i CSR w punkcie Gamma |
| `backends/fem/cpu/frequency_domain/slepc_modal_eigen.cpp` | `solve_slepc_gyrotropic_modal_eigen_with_matrices` | Warunek zakończenia przeszukiwania przedziału |
| `crates/fullmag-runner/src/fem/eigen_native_result.rs` | `independent_bdmm_modes` | Rzutowanie na sektor fizyczny i kontrola residuum |
| `crates/fullmag-runner/src/fem/eigen_bdmm.rs` | `project_path` | Wagi modów i harmonicznych na tetraedrach |
| `packages/fullmag-py/src/fullmag/analysis/fem_bdmm.py` | `project_fem_mode` | Projekcja P1 na wybrane wektory odwrotne |
| `packages/fullmag-py/src/fullmag/analysis/fem_bdmm.py` | `load_fem_bdmm_spectrum` | Odczyt i walidacja widma FEM |
| `examples/validation/check_bdmm_fem.py` | `check_exchange` | Analityczne pasma pręta przy obu znakach wektora Blocha |
| `examples/validation/check_bdmm_fem.py` | `check_bulk` | Wymiana przy trzech niezależnych okresach |
| `examples/validation/check_bdmm_fem.py` | `check_antidot` | Mody i diagnostyka operatora dipolowego w pasku z otworem |
| `backends/fem/cpu/frequency_domain/modal/bdmm_continuation.cpp` | `try_bdmm_continuation` | Zliczanie modów i rzut Rayleigha–Ritza na ścieżce FEM |
| `backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp` | `apply_bdmm_shift` | Działanie przesuniętej odwrotności z odzyskaniem potencjału |
| `backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp` | `certify_bdmm_ritz_mode` | Sprawdzenie obu równań i warunków na granicach periodycznych |
| `backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp` | `class BdmmAssemblyCacheKey` | Warunki ponownego użycia części magnetycznej przed nałożeniem faz |
| `examples/validation/compare_bdmm_fem.py` | `compare` | Porównanie częstotliwości, wag i podprzestrzeni na tej samej siatce |
| `backends/fem/cpu/frequency_domain/modal/bdmm_ritz.hpp` | `solve_bdmm_ritz_pencil` | Dodatnie częstości z hermitowskiej pary macierzy w bazie próbnej |
