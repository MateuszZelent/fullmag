# Mesh and region discretization

- Status: implemented for FEM linear-mesh persistence, COMSOL MPHTXT v4, and Gmsh 4.1 interchange
- Owners: Fullmag core
- Last updated: 2026-12-26
- Related specs: `docs/specs/mesh-roundtrip-semantics-v1.md`, `docs/specs/geometry-policy-v0.md`, `docs/specs/material-assignment-and-spatial-fields-v0.md`
- Governing ADR: `docs/adr/0027-canonical-fem-mesh-policy-and-quality-evidence.md`

(problem-statement)=
## 1. Problem statement

Geometry, regions, material ownership, and boundary selections must survive
numerical realization without becoming backend-specific public semantics. FEM
mesh generation can dominate startup time, so Fullmag supports a lossless native
mesh artifact for repeated execution, COMSOL-native text (`.mphtxt`) exchange,
and a separate Gmsh 4.1 interchange path for other mesh tools. Gmsh `.msh` is
not described as a directly supported COMSOL import format.

The persisted solver mesh remains a derived artifact. It does not replace the
authored universe, geometry, object-region, or mesh-size configuration.

(governing-equations)=
## 2. Governing equations

Mesh persistence introduces no new micromagnetic equation. It preserves the
discrete domain on which the documented exchange, demagnetization, anisotropy,
Zeeman, torque, relaxation, dynamics, and frequency-domain weak forms operate.
Loading is legal only when the current mesh-producing authoring document has
the same canonical fingerprint as the saved artifact.

Rozwiązanie strefowej polityki rozmiaru jest zdefiniowane przez

```{math}
:label: eq-canonical-mesh-size-policy

h_\mathrm{target}(\mathbf x)
=\max\!\left(
\min_{u\in\mathcal U(\mathbf x)}u,
\max_{\ell\in\mathcal L(\mathbf x)}\ell
\right),
\qquad \min\varnothing=+\infty,\quad\max\varnothing=0.
```

`Max(Min(upper), Max(lower))` jest algebrą produktu, a nie przypadkową
kolejnością Gmsh fields. Eligibility powstaje osobno dla universe/far-air,
magnetic bulk, region/interface, surface, edge, corner, transition air,
boundary layer i swept layer. Curvature jest osobnym upper source
$h_\kappa=\kappa R$ aktywnym wyłącznie przez jawną politykę; nie zmienia
maximum, minimum ani growth. Konflikt lower $>$ upper w tej samej strefie
blokuje budowę przed Gmsh.

### Orientacja i objętość geometrii kwadratowej

Kontrola geometrii powinna obejmować wszystkie elementy każdej domeny, w tym obszary
bez magnetyzacji. Współrzędne punktów na krawędziach są danymi geometrycznymi.
Rząd pola magnetyzacji ani wybór materiału nie wyznaczają tych współrzędnych.
W lokalnej numeracji przyjmujemy cztery narożniki, a następnie punkty na
krawędziach w kolejności 01, 02, 03, 12, 13, 23. Współrzędne barycentryczne
są nieujemne i sumują się do jedności. Odwzorowanie Lagrange'a zapisujemy jako

```{math}
:label: eq-tet10-map

\mathbf x(\lambda)=\sum_{i=0}^3 \lambda_i\mathbf{x}_i+
 4\sum_{0\le i<j\le3}\lambda_i\lambda_j
 \left(\mathbf{x}_{ij}-\frac{\mathbf{x}_i+\mathbf{x}_j}{2}\right).
```

Niech $J$ będzie macierzą, której wiersze są pochodnymi po trzech niezależnych
współrzędnych $\lambda_1,\lambda_2,\lambda_3$. Macierz jest afiniczna.
Dla każdego z czterech narożników zapisujemy jej wartość $J_i$.
Rozwijając wyznacznik kolejno po wierszach otrzymujemy

```{math}
:label: eq-tet10-bernstein

c_\alpha=\frac{1}{|S_\alpha|}
 \sum_{(i,j,k)\in S_\alpha}\det
 \begin{pmatrix}(J_i)_{1,:}\\ (J_j)_{2,:}\\ (J_k)_{3,:}\end{pmatrix},
\quad
\min_\alpha c_\alpha\le\det J(\lambda)\le\max_\alpha c_\alpha,
\quad
V_e=\frac{1}{120}\sum_\alpha c_\alpha .
```

Każda grupa odpowiada jednemu z 20 jednomianów stopnia trzeciego w czterech
zmiennych. Po uwzględnieniu liczności grup otrzymujemy bazę Bernsteina.
Jej funkcje są nieujemne, sumują się do jedności, a całka każdej po
czworościanie odniesienia wynosi $1/120$. Stąd ograniczenie w całej komórce
i objętość ze znakiem. Stosunek do dodatniego wyznacznika $D_e$ elementu
prostoliniowego pozwala porównać różne rozmiary. Dla punktów środkowych
na prostych odcinkach wszystkie stosunki są równe jeden.

W arytmetyce FP64 dla każdego z trzech wierszy wybieramy największą normę
euklidesową po czterech narożnikach. Iloczyn trzech norm ogranicza moduł
wyznacznika z góry. Mnożymy go przez 128 i epsilon maszynowe FP64,
a następnie dzielimy przez $D_e$. Ograniczenie względne musi przekraczać ten
zapas. Współczynnik 128 jest marginesem numerycznym dla różnic współrzędnych,
iloczynów mieszanych i redukcji. Nie zapewnia gwarancji arytmetyki przedziałowej.
Niepewne ograniczenie dolne wymaga dokładniejszej kontroli lub naprawy.
Dowodem odwrócenia jest ujemna wartość wyznacznika w konkretnym punkcie.
Dodatnia średnia lub dodatnie wartości w węzłach kwadratury są niewystarczające.
Warunek lokalny nie rozstrzyga globalnej iniektywności ani odchyłki od CAD.

### Wspólne odwzorowanie materiałów i otoczenia

Dla siatki czworościennej para globalnych indeksów wierzchołków w kolejności
rosnącej wyznacza krawędź. Łączność pól pierwszego rzędu nadal opisują
cztery wierzchołki. Oddzielna tablica geometrii drugiego rzędu zawiera
dokładnie jeden punkt Lagrange'a na każdą krawędź, również prostą, w porządku
leksykograficznym par. Punkt oznacza obraz środka krawędzi odniesienia
w metrach. Nie jest to współczynnik Bernsteina pola magnetyzacji.
Lista jest wspólna dla całej siatki po podziałach CAD, łącznie z powietrzem.
Nie używamy jako klucza numeru materiału ani odległości między punktami.
Dwa niepołączone topologicznie brzegi mogą zajmować to samo położenie.

Na wspólnej ścianie w równaniu {eq}`eq-tet10-map` znika współrzędna
barycentryczna dla przeciwległego wierzchołka. Zostają te same trzy
wierzchołki i trzy punkty na krawędziach obu sąsiadów, również po permutacji
lokalnych numerów. Daje to identyczną parametryzację po uzgodnieniu
kolejności wierzchołków i przeciwne normalne zewnętrzne. Przed wykorzystaniem
siatki trzeba potwierdzić tę zgodność także dla oznaczonych trójkątów
brzegowych. Niedopuszczalne są brakujące i nadmiarowe rekordy, różne
identyfikatory węzła jednej krawędzi, ponowne użycie węzła dla dwóch krawędzi
oraz niejednoznaczne przypisania. Weryfikacji podlegają wszystkie elementy
obu stron. Po zmianie geometrii lub skali trzeba sprawdzić je ponownie.

W imporcie Gmsh trzeba uwzględnić lokalną numerację węzłów elementu
i odrębne identyfikatory węzłów siatki. Do pól i znaczników trafiają gęste
indeksy wierzchołków. Położenia na krawędziach przechowujemy oddzielnie
z takim samym przelicznikiem jednostek. Na wyjściu kolejność krawędzi
konsumenta jest ustalana przez końce krawędzi, również po zmianie orientacji
elementów. Zbiór samych narożników bez opisu CAD nie wystarcza do
odtworzenia zakrzywienia. Dla źródła liniowego o nieznanej powierzchni
odniesienia dokładność kształtu względem CAD pozostaje nieokreślona.

Rząd odwzorowania i rząd pola są niezależne. Całkę objętościową waży lokalny
wyznacznik jakobianu. Gradient w postaci kolumny w układzie świata otrzymujemy
przez rozwiązanie układu z macierzą $J$ zdefiniowaną powyżej i gradientem
odniesienia po prawej stronie. Miarę powierzchni i normalną wyznacza iloczyn
wektorowy pochodnych parametryzacji ściany. Dla stałych współczynników
materiałowych całka jednej funkcji bazy stopnia pierwszego lub drugiego
wymaga kwadratury dokładnej co najmniej do stopnia odpowiednio 4 lub 5,
a iloczynu dwóch takich funkcji tego samego rzędu do stopnia 5 lub 7.
Jednakowy podział objętości między węzły w ogólności daje błędne masy.
Dla sztywności, znormalizowanych normalnych i współczynników zmiennych
trzeba sprawdzić zbieżność przy zwiększaniu rzędu kwadratury. Samo
zainstalowanie współrzędnych w MFEM nie kwalifikuje żadnego z tych operatorów.

### Korekta położeń wewnętrznych po projekcji na CAD

Punkty na CAD mogą odwrócić sąsiedni czworościan. Szukamy wspólnej poprawki
punktów Lagrange'a na krawędziach bez zmiany położenia wierzchołków.
Dla narożnika i ustawiamy wiersze $\mathbf v_j=\mathbf x_j-\mathbf x_i$,
gdzie j przebiega pozostałe trzy wierzchołki. Pochodne wzdłuż krawędzi
mają postać $\mathbf z_j=\mathbf v_j+4(\mathbf x_{ij}-(\mathbf x_i+\mathbf x_j)/2)$.
Zmiana lokalnej orientacji występuje w liczniku i w mianowniku tego samego
ilorazu. Z wieloliniowości wyznacznika i minimalizacji ważonej sumy kwadratów
poprawek przy jednym zlinearyzowanym warunku otrzymujemy

```{math}
:label: eq-tet10-projection

r=\frac{\det(\mathbf z_1,\mathbf z_2,\mathbf z_3)}
        {\det(\mathbf v_1,\mathbf v_2,\mathbf v_3)},\qquad
\mathbf g_j=\frac{4(\mathbf z_k\times\mathbf z_l)}
                   {\det(\mathbf v_1,\mathbf v_2,\mathbf v_3)},\qquad
\Delta\mathbf x_{ij}=\frac{(1/8-r)\,w_j\mathbf g_j}
                                {\sum_k w_k\|\mathbf g_k\|^2}.

```

Indeksy j, k, l w iloczynie wektorowym są cykliczną permutacją 1, 2, 3.
Współczynnik mobilności wynosi jeden we wnętrzu i zero na brzegu, na
interfejsach między znacznikami i na wszystkich wskazanych ścianach CAD.
Jedynie w teście z jawnym dodatnim limitem ruchu w metrach można dopuścić
mobilność 1/25 na wewnętrznej powierzchni. Brzeg zewnętrzny pozostaje
nieruchomy. Ograniczenie ruchu dotyczy różnicy względem początkowej pozycji
węzła. Nie daje oszacowania odległości całej powierzchni od CAD.

Poprawki z warunków o $r<1/8$ uśredniamy na wspólnej krawędzi i mnożymy
przez 0,85. Ograniczamy całkowite przesunięcie do 1/8 długości cięciwy
we wnętrzu i do mniejszej z wartości 1/64 długości i jawnego limitu
na ruchomym interfejsie. Są to parametry iteracji, bez interpretacji jako
dokładność fizyczna. Procedura dotyczy wyłącznie kandydatów, które nie
przeszły pełnej kontroli. Wykonuje najwyżej 96 iteracji, z wcześniejszym
zakończeniem po osiągnięciu 0,1 w poprawianych narożnikach albo wyczerpaniu
możliwości ruchu. W każdym przypadku o przyjęciu decyduje osobna ocena
wszystkich współczynników z równania {eq}`eq-tet10-bernstein` w każdej domenie.
Nierozstrzygnięta orientacja wymaga zmiany siatki. Oryginalny kandydat
pozostaje dostępny do diagnostyki.

### Masy i wymiana w zakrzywionych czworościanach FEM CPU

W równaniu {eq}`eq-tet10-map` geometria ma własne współrzędne Lagrange'a.
Funkcje skalarne pola magnetyzacji stopnia $p\in\{1,2\}$ to dla P1
$\lambda_i$, a dla P2 $\lambda_i^2$ i $2\lambda_i\lambda_j$ na krawędzi
$i<j$. Tworzą nieujemny rozkład jedności. Całkujemy tylko elementy
magnetyczne. Współczynniki na styku z powietrzem wchodzą do sumy przez
elementy magnetyczne przylegające do styku. Wiersze wyłącznie powietrzne
mają wagę zero i nie wchodzą do zwartego układu odpowiedzi wymuszonej.

```{math}
:label: eq-tet10-magnetic-mass

M^{(q)}_{ab}=\sum_{e\in\mathcal T_m}\int_{\hat T}
  q_e B_a B_b\,\det J\,\mathrm d\hat V,\qquad
w_a=\sum_b M^{(1)}_{ab},\qquad \sum_a w_a=\sum_{e\in\mathcal T_m}V_e .
```

Dla $q_e=1$ wagi mają wymiar objętości. Masa zgodna ważona materiałem
używa $q_e=M_s$. W projekcji skupionej dla stałego lub węzłowego $M_s$
obowiązuje dotychczasowe $W_a=M_{s,a}w_a$. Dla stałego w każdej komórce
pola DG0 używamy $W_a=\sum_b M^{(M_s)}_{ab}$, bez uśredniania materiałów
przez granicę. Dla izotropowej wymiany $\mathsf A=A\mathsf I$.
Zapis macierzowy obejmuje także symetryczny tensor wymiany.

```{math}
:label: eq-tet10-magnetic-stiffness

g_a=J^{-1}\hat\nabla B_a,\qquad
K_{ab}=\sum_{e\in\mathcal T_m}\int_{\hat T}
  g_a^{\mathsf T}\mathsf A g_b\,\det J\,\mathrm d\hat V,\qquad
E_{\rm ex}=\sum_{ab}K_{ab}\,\mathbf m_a\cdot\mathbf m_b,\qquad
\mathbf H_{{\rm ex},a}=-\frac{2}{\mu_0W_a}
  \sum_b K_{ab}\,\mathbf m_b\quad (W_a>0).
```

Definicja wierszy $J$ pochodzi z {eq}`eq-tet10-bernstein`. W konwencji
MFEM macierz pochodnych jest transponowana względem $J$. Dla masy zgodnej
zamiast dzielenia przez $W_a$ rozwiązuje się układ z $M^{(M_s)}$.
Macierz $K$ zeruje pole stałe. Interfejs RF zwraca podpisane wpisy
macierzy w dżulach i wagi $w_a$. Dla jednorodnego $M_s$ skalowanie
wierszy używa tych samych $W_a$ co projekcja skupiona w relaksacji.

Na wczesnym etapie P1 z DG0 materiału nie ma jeszcze obiektu MFEM.
Rozwinięcie $\det J$ w bazie Bernsteina stopnia trzeciego pozwala
wyznaczyć lokalne wpisy masy także na tym etapie. Dla wielowskaźnika
$\alpha$ z {eq}`eq-tet10-bernstein` całka funkcji Bernsteina wynosi
$1/120$. Pomnożenie jej przez dwie funkcje barycentryczne zwiększa ich
wykładniki o jeden. Iloraz całek jednomianów daje

```{math}
:label: eq-tet10-dg0-mass

M^{(1)}_{e,ij}=\sum_{|\alpha|=3}
 c_\alpha\frac{(\alpha_i+1)(\alpha_j+1+\delta_{ij})}{120\cdot7\cdot8}.
```

Kwadratura z dodatnimi wagami wykorzystuje transformację kostki
jednostkowej na czworościan odniesienia i gaussowską regułę odcinkową
w każdym z trzech kierunków.

```{math}
:label: eq-tet10-magnetic-duffy

(\lambda_1,\lambda_2,\lambda_3)=
 (r,(1-r)s,(1-r)(1-s)t),\qquad
 \mathrm d\hat V=(1-r)^2(1-s)\,\mathrm dr\,\mathrm ds\,\mathrm dt.
```

Jednomian stopnia łącznego $d$ przechodzi w wielomian stopnia najwyżej
$d+2$ w każdej zmiennej po uwzględnieniu miary. Wystarcza
$2n-1\ge d+2$. Dla masy objętościowej $d=2p+3$, dla materiałowej
$d\le 3p+3$ przy interpolacji materiału stopnia do $p$. Używamy
odpowiednio $n=p+3$ i $n=p+4$. Wymiana zawiera odwrotność jakobianu.
Na każdym elemencie porównujemy lokalne macierze dla kolejnych liczb
punktów w osi $4,6,8,12,16,24,32,40,48$. Zostawiamy dokładniejszy wynik, jeśli

```{math}
:label: eq-tet10-exchange-refinement

\max_{ab}|K^{(n)}_{e,ab}-K^{(n')}_{e,ab}|
\le 10^{-8}\max_{ab}|K^{(n)}_{e,ab}|.
```

To lokalny wskaźnik zbieżności kwadratury. Nie ogranicza błędu
dyskretyzacji siatki ani błędu fazy przy rezonansie. Wartość nieliczbowa, przepełnienie
lub brak zbieżności do ostatniej pary reguł kończy montaż z numerem
elementu. Sprawdzenie znaku jakobianu na całym elemencie pozostaje
obowiązkowe przed kwadraturą.

Dodatkowe reguły dotyczą tylko komórek, dla których poprzednia para
nie spełniła warunku. Na osiągnięcie progu wpływa zmienność odwrotności
jakobianu nawet w komórce o dodatnim wyznaczniku. Dla kontroli używamy
odwzorowania jednostkowego czworościanu z pierwszą współrzędną
$0{,}11 r+0{,}89 r^2$ i pozostałymi współrzędnymi bez zmian, gdzie $r$
jest pierwszą współrzędną odniesienia. Dla funkcji próbnej $r$ całkę
energii gradientu można obliczyć analitycznie przez całkowanie przekrojami.
Test obejmuje zarówno taką komórkę w przestrzeniach P1 i P2, jak i silniej
zakrzywiony przypadek wymagający odrzucenia. Dodatkowe reguły nie zmieniają
siatki, tolerancji relaksacji ani parametrów Pythona i `ProblemIR`.
Obowiązują w integratorze dyfuzji MFEM na CPU, także przy składaniu
operatora Poissona. Osobna ścieżka P2 Lagrange’a ze zgodną macierzą masy
korzysta z własnej kwadratury. Metody FDM i kod obliczeniowy GPU
pozostają bez zmian.

| Symbol | Znaczenie | SI |
|---|---|---|
| $p,d,n,n'$ | Stopień pola, stopień integrandu wielomianowego, większa i mniejsza liczba punktów reguły w osi | $1$ |
| $a,b,i,j,\alpha_i,\delta_{ij}$ | Indeksy bazy i wierzchołków, składowa wielowskaźnika, delta Kroneckera | $1$ |
| $\mathcal T_m,e,\hat T$ | Zbiór komórek magnetycznych, komórka, czworościan odniesienia | $1$ |
| $r,s,t,\mathrm d\hat V,B_a,\hat\nabla$ | Parametry kostki, miara odniesienia, funkcja bazy, gradient odniesienia | $1$ |
| $g_a$ | Gradient fizyczny funkcji bazy | $\mathrm m^{-1}$ |
| $q_e$ | Współczynnik masy objętościowej lub materiałowej | $1$ lub $\mathrm{A\,m^{-1}}$ |
| $M_s,M_{s,a}$ | Magnetyzacja nasycenia i jej wartość w stopniu swobody | $\mathrm{A\,m^{-1}}$ |
| $M^{(1)}_{ab},M^{(1)}_{e,ij},w_a$ | Masa objętościowa globalna, lokalna i skupiona | $\mathrm{m^3}$ |
| $M^{(M_s)}_{ab},W_a$ | Masa materiałowa zgodna i skupiona | $\mathrm{A\,m^2}$ |
| $\mathsf I,\mathbf m_a$ | Macierz jednostkowa oraz współczynnik zredukowanej magnetyzacji | $1$ |
| $\mathsf A,A$ | Tensor wymiany i stała wymiany izotropowej | $\mathrm{J\,m^{-1}}$ |
| $K_{ab},K^{(n)}_{e,ab},E_{\rm ex}$ | Sztywność globalna, lokalna w regule o $n$ punktach na oś, energia wymiany | $\mathrm J$ |
| $\mu_0,\mathbf H_{{\rm ex},a}$ | Przenikalność próżni i pole wymiany | $\mathrm{N\,A^{-2}}$, $\mathrm{A\,m^{-1}}$ |

Brak nowych parametrów publicznego Pythona i ProblemIR. Nadal obowiązują
`quadratic_geometry`, jawny rząd pola oraz żądane urządzenie. Opis dotyczy montażu operatora. Wywołanie `fullmag_fem_bernstein_rf_rows_v2` przyjmuje
jawny rząd 1 lub 2 i stałe skalarne $A$. Funkcja v1 pozostaje wyłącznie P2.
Nie wolno odgadywać rzędu z błędnego rozmiaru bufora. Tożsamość
operatora obejmuje położenia na krawędziach. Publikacja nowego stanu i
odblokowanie Solve wymagają osobnego sprawdzenia pozostałych operatorów.

| Realizacja | Stan po tej zmianie |
|---|---|
| FEM CPU | P1 i P2 w montażu mas i wymiany, P1 DG0, jednorodny materiał w ABI RF. Kwalifikacja pełnego solvera pozostaje otwarta. |
| FEM GPU | Brak dopuszczenia zakrzywionej geometrii. |
| FDM CPU | Metoda nie wykorzystuje mapowania Tet10. |
| FDM GPU | Metoda nie wykorzystuje mapowania Tet10. |

Walidację opieramy na komórce z mapowaniem
$h(x(1+0.8y),y,z)$, gdzie $x,y,z$ to trzy bezwymiarowe współrzędne
odniesienia, a $h$ jest długością w metrach. Całka objętości wynosi
$h^3/5$. Oprócz sumy sprawdzamy poszczególne wagi, masę zgodną, pole
stałe, wymianę pola niestałego, oddzielne obszary magnetyczne i powietrze
oraz odrzucenie błędnego rzędu. Kontrakt wymaga wykonania w MFEM.
Wyniki przybliżenia FMR i zgodność z publikacją nie wynikają z tego testu.


### Przenoszenie pól i wielkości obserwowanych do odpowiedzi wymuszonej CPU

Przy montażu RF o jawnym rzędzie pola zachowujemy $w_a$ z generatora
wierszy. Te same liczby opisują objętości obserwacji w podatności i mocy.
Przy projekcji skalarnej wartości stałej w elemencie na wierzchołki P1
używamy lokalnych momentów $M^{(1)}_{e,ij}$ z {eq}`eq-tet10-dg0-mass`.
Ze zbioru uwzględniamy wyłącznie elementy o wymaganym znaczniku. Dla
niezerowej sumy wag definicja średniej i skalowania wierszy RF przy
jednorodnym materiale jest następująca.

```{math}
:label: eq-tet10-dg0-projection

w_{ei}=\sum_j M^{(1)}_{e,ij},\qquad
\bar q_i=\frac{\sum_{e\ni i}w_{ei} q_e}{\sum_{e\ni i} w_{ei}},\qquad
s_a=\frac{2}{\mu_0 M_s w_a}.
```

| Symbol | Znaczenie | SI |
|---|---|---|
| $w_{ei}$ | Lokalna waga wierzchołka | $\mathrm{m^3}$ |
| $\bar q_i$ | Średnia materiałowa o tych samych jednostkach co pole komórki | Dla $M_s$ $\mathrm{A\,m^{-1}}$, dla drugiej stałej anizotropii $\mathrm{J\,m^{-3}}$, dla składowych osi $1$ |
| $s_a$ | Przelicznik z dżuli na pole wymiany w wierszu RF | $\mathrm{A\,m^{-1}\,J^{-1}}$ |

Przy zgodnej masie DG0 projekcja iloczynu pól P1 na gęstość energii
zachowuje całkę słabą. Obliczamy średnią elementową iloczynu skalarnego
z użyciem pełnej macierzy symetrycznej. Następnie stosujemy
{eq}`eq-tet10-dg0-projection` dla $q_e=D_e$.

```{math}
:label: eq-tet10-dg0-dot

V_e=\sum_i w_{ei},\qquad
D_e=\frac{M_{s,e}}{V_e}\sum_{ij}M^{(1)}_{e,ij}\,\mathbf m_i\cdot\mathbf H_j,
\qquad
\sum_i w_i\bar D_i=\sum_e V_e D_e.
```

Objętość $V_e$ jest w $\mathrm{m^3}$, $M_{s,e}$ i $\mathbf H_j$
w $\mathrm{A\,m^{-1}}$, a $\mathbf m_i$ jest bezwymiarowa. Średnie
$D_e$ i $\bar D_i$ mają wymiar $\mathrm{A^2\,m^{-2}}$. Po przemnożeniu
przez $\mu_0$ i odpowiedni bezwymiarowy współczynnik wyrazu energii
otrzymujemy $\mathrm{J\,m^{-3}}$. W ABI żądamy jawnie czterech sum
wierszy albo dziesięciu wpisów górnego trójkąta w kolejności wierszy.
Sam rozmiar bufora nie decyduje o postaci danych.

Projekcja służy wyznaczaniu wielkości obserwowanych. Zachowujemy źródłowe
wartości DG0 w operatorach. Własność geometryczną stopnia swobody na
krawędzi wyznacza para indeksów jej końców. Pozycją pomocniczą w P2 jest
obraz środka odniesienia z {eq}`eq-tet10-map`, czyli odpowiedni
`geometry_points_m`, również w powietrzu. Przy przekazaniu zaakceptowanego
stanu liczą się tożsamość siatki uwzględniająca te współrzędne, kolejność
MFEM i pełny zbiór współczynników. Zmiana samego położenia środka
unieważnia zgodność wcześniejszego stanu. Identyczność mapy numerów
krawędzi lub samego rozmiaru bufora nie wystarcza. Przeliczenie kierunku
z dwóch końców pozostaje dozwolone tylko dla inicjalizacji świeżego stanu.


Transformację opisuje M. G. Duffy, *Quadrature Over a Pyramid or Cube of Integrands with a Singularity at a Vertex*,
[SIAM J. Numer. Anal. 19, 1260–1262 (1982)](https://doi.org/10.1137/0719090).
[MFEM 4.7, DiffusionIntegrator](https://docs.mfem.org/4.7/classmfem_1_1DiffusionIntegrator.html).

### Równanie Poissona na wspólnej siatce magnesu i powietrza w FEM CPU

Rozszerzamy postać dyskretną z not 0520 i 0580 na geometrię Tet10. Weryfikacja wykonania w zarządzanym backendzie jest wymagana osobno. Topologia ma nadal cztery narożniki komórki i trzy narożniki fasety. Współrzędne sześciu dodatkowych punktów Lagrange’a definiują geometrię, niezależnie od przestrzeni pola.

#### Postać dyskretna i miary

Niech $\widehat K$ będzie jednostkowym czworościanem odniesienia, $\Omega$ całą domeną z powietrzem, a $\Omega_m$ sumą komórek magnetycznych. $F_K$ jest wspólną mapą Lagrange’a drugiego stopnia, zgodną na ścianach. Używamy dodatniego jakobianu na całym elemencie, według testu z noty 0100. $\widehat B_i$ to nieujemna baza magnetyzacji P1 lub Bernsteina P2. $\widehat N_j$ to węzłowa baza potencjału Lagrange’a P1 lub P2. W tym podrozdziale $J_K$ to macierz w konwencji MFEM, transponowana względem $J$ z równania {eq}`eq-tet10-bernstein`. Dla każdej komórki

```{math}
:label: fem-tet10-poisson-forms

\begin{aligned}
J_K&=\partial_{\hat x}F_K,\quad d_K=\det J_K>0,\quad
g_j=J_K^{-T}\widehat\nabla\widehat N_j,\\
A_{ij}&=\sum_{K\subset\Omega}Q_K[d_K g_i\cdot g_j]
+\sum_{f\subset\partial\Omega}Q_f[\beta\,\widehat N_i\widehat N_j\,s_f],\\
s_f&=\|\partial_1F_f\times\partial_2F_f\|,\qquad
C_{ji\ell}=\sum_{K\subset\Omega_m} Q_K[d_K M_s\widehat B_i(g_j)_\ell],\\
b_j&=\sum_{i,\ell} C_{ji\ell}m_{i\ell},\quad A u=b,\qquad
H_{i\ell}=-W_i^{-1}\sum_j C_{ji\ell}u_j,\qquad
E_d=\frac{\mu_0}{2}u^\top b .
\end{aligned}
```

Dla jednorodnego $M_s$ i danych węzłowych $W_i=M_{s,i}\sum_{K\subset\Omega_m} Q_K[d_K\widehat B_i]$. Dla stałych odcinkami materiałów $W_i=\sum_{K\subset\Omega_m}Q_K[d_K M_{s,K}\widehat B_i]$. Wagi dotyczą aktywnych współczynników z $W_i>0$. Fizyczna projekcja korzysta z transpozycji tego samego sprzężenia, także po wyłączeniu pamięci podręcznej transferu. Potencjał obejmuje wszystkie komórki. Na jednorodnej granicy Dirichleta usuwamy wyznaczone stopnie swobody i pomijamy całkę brzegową. Dla lokalnego przybliżenia dipolowego stosujemy

```{math}
:label: fem-tet10-poisson-centroid

x_c=\frac{\sum_{K\subset\Omega_m}Q_K[d_K F_K]}
{\sum_{K\subset\Omega_m}Q_K[d_K]},\qquad
\beta(x)=c\max\left(0,\frac{(x-x_c)\cdot n}{\|x-x_c\|^2}\right).
```

Geometryczny środek objętości jest wspólny dla obu rzędów magnetyzacji. Reguła z czterech jednakowych wag wierzchołkowych nie daje go na ogólnym zakrzywionym elemencie. Kierunek normalnej wynika z orientacji ściany względem komórki, a jej wartość z pochodnych mapy w punkcie kwadratury.

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\widehat K,\hat x,\widehat\nabla,\widehat B_i,\widehat N_j,Q_K,Q_f$ | element i współrzędne odniesienia, gradient, funkcje bazowe, dodatnie sumy kwadraturowe w przestrzeni odniesienia | $1$ |
| $F_K,F_f,x,x_c,J_K$ | mapa komórki i ściany, położenie, środek i pochodna mapy | $\mathrm m$ |
| $K,\Omega,\Omega_m,d_K$ | komórka, domeny i wyznacznik jakobianu, z miarą objętości | $\mathrm{m^3}$ |
| $f,s_f$ | ściana i powierzchniowy czynnik zmiany zmiennych | $\mathrm{m^2}$ |
| $g_j,\beta$ | gradient bazy fizycznej, współczynnik Robina | $\mathrm{m^{-1}}$ |
| $i,j,\ell,n,c,m_{i\ell}$ | indeksy, jednostkowa normalna zewnętrzna, mnożnik dipolowy, współczynnik składowej znormalizowanej magnetyzacji | $1$ |
| $A_{ij},D_j$ | macierz Poissona i diagonalna dolna granica | $\mathrm m$ |
| $C_{ji\ell},b_j,r_j$ | sprzężenie, źródło, residuum | $\mathrm{A\,m}$ |
| $M_s,M_{s,i},M_{s,K},H_{i\ell}$ | magnetyzacja nasycenia, jej dane węzłowe i komórkowe, pole odmagnesowania | $\mathrm{A\,m^{-1}}$ |
| $W_i,u,u_j$ | waga momentu, potencjał i jego współczynniki | odpowiednio $\mathrm{A\,m^2}$ i $\mathrm A$ |
| $\mu_0,E_d$ | przenikalność próżni i energia odmagnesowania | $\mathrm{N\,A^{-2}}$, $\mathrm J$ |

#### Kwadratura i zakres dowodu błędu algebraicznego

Dla Tet10 wybieramy dodatnią regułę iloczynową Gaussa po transformacji Duffy’ego. Pięć punktów w każdym kierunku całkuje dokładnie wielomiany stopnia całkowitego do 7 w objętości i 8 na ścianie. Wynika to ze stopnia 9 w zmiennej jednowymiarowej i czynników jakobianu transformacji o stopniach 2 oraz 1. Wielomian $d_K$ ma stopień najwyżej 3, a $d_K g_j=\operatorname{cof}(J_K)\widehat\nabla\widehat N_j$ najwyżej 3. Stopień źródła z interpolacją P2 dla $M_s$ i $m$ wynosi najwyżej 7. Operator dyfuzji porównuje lokalne macierze dla 4 i 6 punktów w osi (zachowujemy macierz z wyższego rzędu), a w razie potrzeby kolejno dla 8, 12, 16, 24, 32, 40 i 48 punktów. Próg zmiany wynosi $10^{-8}$ maksymalnego modułu elementu bieżącej macierzy. Brak zbieżności kończy montaż błędem. Jest to test numeryczny zbieżności kwadratury. Dyfuzja i norma wektora powierzchniowego na ogół nie są wielomianami. Ich błąd kwadratury wymaga niezależnego pomiaru przy zwiększeniu rzędu i zagęszczaniu geometrii. Żaden wynik testu residuum nie określa tego błędu.

Ustalmy dowolny środek $x_0$ i promień $R$ obejmujący obrazy wszystkich użytych punktów objętościowych i brzegowych. Otoczka wypukła wierzchołków $x_i$ i punktów kontrolnych Bernsteina $2x_{ij}-(x_i+x_j)/2$ zawiera cały element, gdzie $x_{ij}$ to obraz środka krawędzi w metrach. Promień kuli wokół $x_0$ wyznaczamy z tej otoczki. Dla jednorodnej granicy Dirichleta przyjmujemy $\beta=+\infty$ w poniższym minimum. Dla stałego dodatniego Robina $\beta$ musi odpowiadać rzeczywistemu operatorowi na całej granicy zewnętrznej.

```{math}
:label: fem-tet10-poisson-discrete-lower-bound

\begin{aligned}
y&=x-x_0,\qquad \eta=\min\{3/(2R^2),\beta/R\},\qquad
\Lambda=3\eta-\eta^2R^2,\\
\sum_K Q_K[d_K(3u^2+2u\,y\cdot\nabla u)]
&=\sum_{f\subset\partial\Omega}Q_f[u^2(y\cdot n)s_f],\\
u^\top A u&\ge\Lambda\sum_K Q_K[d_Ku^2]\ge\sum_j D_j u_j^2,\\
D_j&\le\Lambda c_p\sum_{K\ni j}\frac{\min_{q\in Q_K}d_K(q)}6,\qquad
\rho^2=\sum_{j\ {\rm swobodny}}(b_j-(Au)_j)^2/D_j .
\end{aligned}
```

Drugi wiersz to twierdzenie Gaussa dla $y u^2$. Całka objętościowa po sprowadzeniu do elementu odniesienia ma stopień najwyżej $3+4=7$ lub $2+2+3=7$. Całka brzegowa zawiera normalną pomnożoną przez $s_f$, zatem jej stopień nie przekracza $4+2+2=8$. Wkłady wnętrza znoszą się dzięki zgodności śladów. Z dodatniości sumy $Q_K[d_K\|\nabla u+\eta yu\|^2]$ oraz $\eta R\le\beta$ wynika pierwsza nierówność. Druga korzysta z dodatnich wag, minimalnego wyznacznika w punktach oraz najmniejszej wartości własnej referencyjnej macierzy masy węzłowej. Pozostawiamy $c_1=0{,}0499$ i $c_2=0{,}00727$ z noty 0580. Nawet jeśli dyfuzja wymaga wyższej kwadratury, całka z $u^2d_K$ jest dokładna już dla pięciu punktów w osi. Minimum w ograniczeniu masy bierzemy z tej stałej reguły. Średnia objętość komórki nie może tu zastąpić minimum. Od $D_j$ odejmujemy margines zaokrągleń. Niedodatnia lub nieskończona bądź nieokreślona wartość blokuje publikację oszacowania. Zmienne $\beta$, szwy periodyczne, wiązania, niezgodne ściany i brak kompletności granicy pozostają poza tym dowodem.

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $x_0,y,R$ | środek oszacowania, przesunięcie, promień | $\mathrm m$ |
| $\eta,\Lambda$ | parametr nierówności i stała koercywności | $\mathrm{m^{-2}}$ |
| $p,c_p,q$ | stopień potencjału, dolne ograniczenie dla znormalizowanej macierzy masy, punkt odniesienia | $1$ |
| $\rho$ | górne ograniczenie normy energetycznej błędu algebraicznego | $\mathrm{A\,m^{1/2}}$ |

Granica pracy z noty 0580 korzysta z dodatnich funkcji bazowych magnetyzacji i wag objętościowych zgodnych z tą samą mapą. Zakres dowodu pozostaje algebraiczny. Nie obejmuje dokładności odwzorowania CAD, błędu zaokrągleń samego montażu ani przybliżenia otwartej granicy.

#### Python, ProblemIR i kwalifikacja

Wybór `study.fem_geometry_order()` dla geometrii CAD i `mesh.quadratic_geometry.{edges,points_m}` w ProblemIR określają mapę geometrii. Jednostką współrzędnych jest metr. `fem_magnetization_order(1)` lub `fem_magnetization_order(2)` w Pythonie i `fe_order` w planie określają rząd magnetyzacji, a pole potencjału wynika z osobnego wyboru realizacji. Zapisujemy faktyczną regułę kwadratury dla operatora częstotliwościowego. Zakres nie dodaje parametrów DSL i nie zmienia decyzji planera ani urządzenia.

| Realizacja | Status |
|---|---|
| FDM CPU | Nie dotyczy siatki kartezjańskiej. |
| FDM GPU | Nie dotyczy siatki kartezjańskiej. |
| FEM CPU | Projekt do weryfikacji. Pole magnetyczne P1 lub domyślnie Bernsteina P2, wspólne powietrze. Opcja `lagrange_consistent` z [noty 0700](0700-frequency-domain-linearized-llg.md) używa tej samej numeracji V+E, lecz zapisuje kierunki w węzłach na rzeczywistym obrazie elementu. Dla tej opcji obowiązuje pełna macierz masy. Znak sumy wiersza nie określa aktywności magnetycznej. Osobny operator modalny ma magnetyzację P1 i potencjał P1 lub P2. |
| FEM GPU | Brak kwalifikacji geometrii zakrzywionej. Bez automatycznej zmiany urządzenia. |

Test analityczny wykorzystuje mapę $F(\xi,\eta',\zeta)=(\xi(1+a\eta'),\eta',\zeta)$ w metrach, gdzie $a=0{,}8$ i współrzędne odniesienia są bezwymiarowe. Objętość w jednostkach $\mathrm{m^3}$ wynosi $(4+a)/24=1/5$. Pierwszy moment w kierunku $x$ wynosi $(1/24+a/60+a^2/360)\,\mathrm{m^4}$. Dla potencjału $u=x\,\mathrm{A/m}$ i $\mathbf M=(1,0,0)\,\mathrm{A/m}$ w komórce magnetycznej oczekujemy $H_x=-1\,\mathrm{A/m}$ i $u^\top b=0{,}2\,\mathrm{A^2 m}$. Kontrolujemy oba rzędy pola, tę samą geometrię przy przeciwnych numeracjach lokalnych, zgodność transferu i kwadratury, zmianę macierzy po przesunięciu punktu, warunek $A\succeq D$ na próbach oraz nieobecność oszacowania dla zmiennego Robina. Osobnej próby wymaga zbieżność pola i odpowiedzi wymuszonej względem kwadratury i rozmiaru siatki.

Niezależna kontrola obliczeniowa w NumPy 1.26.3 dla tego przypadku i komórki powietrza odbitej względem $z=0$ dała $u^\top K u=0{,}40000000000000085\,\mathrm{A^2 m}$ dla potencjału P2, gdzie $K$ oznacza część objętościową macierzy $A$. Maksymalny błąd odzyskanego pola na kontrolach magnetycznych P1 i P2 wyniósł odpowiednio $1{,}34\cdot10^{-15}$ i $1{,}45\cdot10^{-15}\,\mathrm{A/m}$ po zaokrągleniu w górę. Dla $\beta=1\,\mathrm{m^{-1}}$, środka $(0{,}5,0{,}5,0)\,\mathrm m$ i promienia otoczki Bernsteina najmniejsza wartość własna $A-D$ przekroczyła $0{,}39\,\mathrm m$ dla potencjału P1 oraz $0{,}127\,\mathrm m$ dla potencjału P2. Ten test wzorów nie zastępuje testu kodu MFEM.

### Anizotropia i DMI w komórce o zakrzywionej geometrii

Zakres obejmuje operator FEM CPU, pole magnetyzacji P1 na odwzorowaniu
kwadratowym z {eq}`eq-tet10-map`, stałe materiałowe skalarne lub P1
i magnetyzację nasycenia DG0. Współczynniki $K$ i $D$ zachowują
dotychczasowe lokalizacje. DG0 dotyczy $M_s$ i ewentualnie wymiany $A$.
Nie powstają nowe parametry Pythona. Geometria z `MeshIR.quadratic_geometry`,
`fe_order` i `Ms_element_field` pełnią niezależne role. O wyborze oddziaływań
decyduje jawny zestaw wyrazów energii.

Na elemencie magnetycznym interpolujemy
$\mathbf m=\sum_i\lambda_i\mathbf m_i$, bez normalizacji w punkcie
kwadratury. Wzory dla anizotropii o zadanych osiach jednostkowych
$\mathbf u,\mathbf c_a$ obejmują drugi wyraz jednoosiowy i wszystkie
trzy wyrazy kubiczne. Osie $\mathbf c_1,\mathbf c_2$ są ortogonalne,
$\mathbf c_3=\mathbf c_1\times\mathbf c_2$. Dla
$q=\mathbf m\cdot\mathbf u$, $t_a=\mathbf m\cdot\mathbf c_a$ mamy

```{math}
:label: eq-tet10-local-anisotropy

f_u=-K_{u1}q^2-K_{u2}q^4,\qquad
S=t_1^2t_2^2+t_2^2t_3^2+t_1^2t_3^2,\qquad
f_c=K_{c1}S+K_{c2}t_1^2t_2^2t_3^2+K_{c3}S^2 .
```

Dla osi zmiennych kierunek łatwy jest dyrektorem. Interpolujemy energie
$\sum_i\lambda_i f_u(\mathbf m,\mathbf u_i,K_{u1,i},K_{u2,i})$.
Dzięki temu odwrócenie zwrotu dowolnej osi węzłowej nie zmienia energii
ani pola. Dla stałej osi definicja jest równoważna interpolacji $K$.
Funkcja energii, pochodna kierunkowa i pole pochodzą z jednego wzoru
na pierwszą wariację. Przy permutacji cyklicznej $(a,b,c)$ zachodzi

```{math}
:label: eq-tet10-local-derivative

\frac{\partial f_u}{\partial\mathbf m}
=-(2K_{u1}q+4K_{u2}q^3)\mathbf u,\qquad
\frac{\partial f_c}{\partial t_a}
=2t_a\left[(K_{c1}+2K_{c3}S)(t_b^2+t_c^2)+K_{c2}t_b^2t_c^2\right].
```

Zachowujemy 20 współczynników Bernsteina wyznacznika z walidacji
każdej aktywnej komórki z $M_s$ DG0 i włączoną anizotropią.
Nie rekonstruujemy ich z sum wierszy
ani objętości. Po uwzględnieniu $\det J$ stopnie wielomianów dla
$f_u$ oraz $f_c$ nie przekraczają odpowiednio 8 i 12, również przy
wstawieniu wariacji P1. Dla reguły z {eq}`eq-tet10-magnetic-duffy` wybieramy
odpowiednio $n=6$ i $n=8$. Tę samą regułę stosujemy w pochodnych.

Przyrost energii jednoosiowej liczymy z pochodnej po cięciwie
$\mathbf p=\mathbf m_1-\mathbf m_0$. Ponieważ $f_u$ jest wielomianem
stopnia najwyżej czwartego, całkę po parametrze cięciwy oblicza dokładnie
dwupunktowa reguła Gaussa. Unikamy odejmowania całkowitych energii.

```{math}
:label: eq-tet10-local-chord

\Delta E_u=\tfrac12\sum_{s=\pm1}
E'_u[\mathbf m_0+t_s\mathbf p](\mathbf p),
\qquad t_s=\tfrac12+\tfrac{s}{\sqrt{12}}.
```

Lokalna skala błędu zaokrągleń obejmuje sumę dodatnich wkładów przed
redukcją kierunkową. Dla każdej pozycji cięciwy przyjmujemy
$Q=\sum_i\lambda_i\|\mathbf m_i(t_s)\|_1$,
$P=\sum_i\lambda_i\|\mathbf p_i\|_1$,
$L_j=\sum_i\lambda_i |K_{uj,i}|$.
Całka z $P(2L_1Q+4L_2Q^3)$ uśredniona po obu pozycjach daje
skalę $B$ w dżulach. Dla $N=2\,n^3 N_{\rm mag}$ wkładów,
$\eta=1024\,\epsilon_{64}+N\epsilon_{\rm ld}<1$ przyjmujemy
oszacowanie $B\eta/(1-\eta)+1024N\,\mathrm{denorm}_{\min,64}$
zaokrąglone w górę, gdzie ostatni składnik jest wyrażony w dżulach.
$\epsilon_{64}$ i $\epsilon_{\rm ld}$ oznaczają precyzję maszynową
obliczeń lokalnych oraz redukcji. Dla $\eta\ge1$ zwracamy nieskończoność.
Jest to oszacowanie dla pojedynczego wyrazu lokalnego w arytmetyce
o skończonym zakresie. Nie stanowi kwalifikacji całej reguły Armijo.

DMI korzysta z istniejących jąder pierwszej wariacji i fizycznego
gradientu w każdej pozycji kwadratury. Dla
$\mathbf d=\sum_i\lambda_i D_i\mathbf n_i$ oraz $G_{ab}=\partial_b m_a$
obliczamy

```{math}
:label: eq-tet10-local-dmi

\begin{aligned}
 f_b &=D_b\mathbf m\cdot(\nabla\times\mathbf m),\\
 f_s &= (\mathbf m\cdot\mathbf d)\operatorname{tr}G
        - \sum_{ab}m_b d_a G_{ab},\\
 f_r &=D_r(m_z G_{xx}-m_x G_{zx}+m_x G_{yy}-m_y G_{xy}).
\end{aligned}
```

W $f_s$ kierunek $\mathbf n_i$ jest parametrem materiału. Krzywizna
nie wyznacza samodzielnie normalnej DMI. Ani $D_i$ ani $\mathbf n_i$ nie
podlegają różniczkowaniu względem $\mathbf m$. W wariancie objętościowym
stosujemy interpolację P1 dla $D_b$. Obecność jednego gradientu powoduje
skrócenie mianownika $\det J$ z miarą objętości. Pozostaje wielomian
stopnia co najwyżej $1+1+2=4$, gdzie ostatni składnik wynika z dopełnień
algebraicznych jakobianu. Stosujemy $n=4$. Dla każdej energii
$E=\sum_e\int_{\hat T} f\,\det J\,\mathrm d\hat V$ używamy

```{math}
:label: eq-tet10-local-field

\mathbf r_i=\frac{\partial E}{\partial\mathbf m_i},\qquad
E'[\mathbf p]=\sum_i\mathbf p_i\cdot\mathbf r_i,\qquad
\mathbf H_i=-\frac{\mathbf r_i}{\mu_0 W_i},\qquad
W_i=\sum_{e\ni i}M_{s,e}w_{ei}.
```

Do $W_i$ wliczamy elementy magnetyczne, wagi pochodzą z
{eq}`eq-tet10-dg0-projection`. Węzły wyłącznie powietrzne mają zerowe pole.
Dla wszystkich trzech gęstości DMI energia jest jednorodna stopnia
drugiego, więc $E=\frac12\sum_i\mathbf m_i\cdot\mathbf r_i$.

| Symbol | Znaczenie | SI |
|---|---|---|
| $\mathbf u_i,\mathbf c_a,\mathbf n_i,\mathbf p_i,q,t_a,S$ | Osie materiału, normalna DMI, kierunek wariacji, projekcje i wielomian | $1$ |
| $K_{u1},K_{u2},K_{c1},K_{c2},K_{c3},f_u,f_c,f_b,f_s,f_r$ | Stałe anizotropii i objętościowe gęstości energii | $\mathrm{J\,m^{-3}}$ |
| $\mathbf d,D_i,D_b,D_r$ | Wektor oraz współczynniki DMI | $\mathrm{J\,m^{-2}}$ |
| $G_{ab}$ | Pochodna magnetyzacji zredukowanej | $\mathrm{m^{-1}}$ |
| $\mathbf r_i,E,E'[\mathbf p]$ | Wariacja węzłowa, energia i pochodna kierunkowa | $\mathrm{J}$ |
| $W_i,\mathbf H_i$ | Skupiona masa materiałowa i pole efektywne | $\mathrm{A\,m^2}$, $\mathrm{A\,m^{-1}}$ |

Testy operatorów obejmują zamknięte całki dla odkształcenia
$h(x(1+0.8y),y,z)$, zgodność pochodnej z pracą pola i różnicą
centralną, oś o odwróconym zwrocie, zerowe pole w powietrzu oraz zmianę
$M_s$ przy ustalonej energii. Wykonanie wymaga kompilacji z MFEM.
Testy dotyczą operatorów na FEM CPU w trybie masy skupionej.
Nie rozszerzają dopuszczenia relaksacji, przyrostów Armijo, odpowiedzi RF,
pola P2, GPU lub innych rodzin elementów. FDM CPU i FDM GPU pozostają
poza tym odwzorowaniem.

### Pole zewnętrzne i wybór objętości magnetycznej w RF

Dla pola zewnętrznego stosujemy miary z równań {eq}`eq-tet10-magnetic-mass` i {eq}`eq-tet10-magnetic-stiffness`. Docelowy kontrakt oddziela rząd odwzorowania od rzędu magnetyzacji. Testy poniżej dotyczą lokalnych operatorów. Ustawienie globalnej dostępności Solve pozostaje oddzielną decyzją po kwalifikacji wykonania.

#### Miary używane przez relaksację i odpowiedź wymuszoną

Wspólna siatka obejmuje magnesy i pozostałe domeny. Niech $\mathcal M$ będzie zbiorem komórek magnetycznych wynikającym z przypisania fizyki. Na wspólnej granicy aktywujemy te współczynniki, które należą do co najmniej jednej komórki z $\mathcal M$. Sam dodatni numer domeny nie wystarcza do przypisania jej magnetyzacji. Gdy dostępna jest jawna selekcja objętości magnetycznych RF, adapter ogranicza składanie do tej selekcji i zachowuje wszystkie węzły geometrii dla potencjału.

Niech $\widehat K$ będzie jednostkowym czworościanem odniesienia, $F_K$ wspólną mapą Lagrange’a drugiego stopnia, $J_K=\partial_{\hat x}F_K$, $d_K=\det J_K>0$. Zapis $Q_K$ oznacza dodatnią sumę kwadraturową na $\widehat K$. Dla magnetyzacji używamy funkcji $\widehat B_i$ liniowych lub kwadratowych Bernsteina, nieujemnych i sumujących się do jedności. Współczynnik na krawędzi w bazie Bernsteina jest wartością kontrolną. Pozycja geometryczna na krawędzi pochodzi z mapy Lagrange’a.

```{math}
:label: curved-tet-magnetic-measures

\begin{aligned}
g_i&=J_K^{-T}\widehat\nabla\widehat B_i,\qquad
V_i=\sum_{K\in\mathcal M}Q_K[\widehat B_i d_K],\qquad
V_m=\sum_i V_i,\\
S_{ij}&=\sum_{K\in\mathcal M}Q_K[g_i^\top A_K g_j\,d_K],\qquad
W_{ij}=\sum_{K\in\mathcal M}Q_K[\widehat B_i\widehat B_jM_s d_K],\\
E_{\rm ex}&=\sum_{ij}S_{ij}\mathbf m_i\cdot\mathbf m_j,\qquad
\mathbf H_{{\rm ex},i}=-\frac{2}{\mu_0 W_i}\sum_j S_{ij}\mathbf m_j,\\
E_{\rm Z}&=-\mu_0\sum_i W_i\mathbf m_i\cdot\mathbf H_i,\qquad
N_{\rm RF}=\sum_i V_i\left|\mathbf h_{\omega,i}\right|^2 .
\end{aligned}
```

Dla masy skupionej $W_i=M_{s,i}V_i$ w konwencji materiału jednorodnego lub określonego na współczynnikach. Przy skokowych danych komórkowych DG0 korzystamy z $W_i=\sum_j W_{ij}$. Dzielimy tylko dla aktywnych współczynników z dodatnią wagą. Dla masy zgodnej operator $W$ zastępuje diagonalę przy obliczaniu pola wymiany. Normalizacja RF zawiera pełny zespolony wektor pobudzenia wraz ze składową podłużną. Operator RF dla jednorodnego materiału wymaga dokładnie tych samych $V_i$ co relaksacja. Odtwarzanie objętości przez odwrócenie skali ma niepotrzebny błąd zaokrąglenia.

Przy $p\in\{1,2\}$ wielomiany $\widehat B_i d_K$ mają stopień do $p+3$. Dla macierzy masy geometrycznej stopień wynosi do $2p+3$, a dla interpolacji $M_s$ tego samego rzędu do $3p+3$. Reguła Duffy’ego z $n$ punktami Gaussa na oś jest dokładna do $2n-3$. Wymiana ma na ogół całkę wymierną. Dla niej stosujemy porównanie kolejnych macierzy lokalnych z noty o zakrzywionym operatorze Poissona i zatrzymujemy montaż przy braku zbieżności.

#### Projekcja pola regionalnego

Niech $\mathcal R\subseteq\mathcal M$ oznacza wybrane komórki. Profil przestrzenny $s(x)$ obliczamy we współrzędnych fizycznych. Dla skokowego $M_s$ przyjmujemy $a_K=M_{s,K}$, a dla konwencji węzłowej $a_K=1$. Podczas projekcji i całkowania energii używamy tej samej miary.

```{math}
:label: curved-tet-regional-drive

\begin{aligned}
R_i&=\sum_{K\in\mathcal R}Q_K[a_K\widehat B_i\,s(F_K)\,d_K],\qquad
L_i=\sum_{K\in\mathcal M}Q_K[a_K\widehat B_i d_K],\\
\mathbf H_{{\rm drive},i}(t)
&=\frac{B_0}{\mu_0}\,\mathbf e\,f(t)\frac{R_i}{L_i}.
\end{aligned}
```

Dla $L_i=0$ wkład wynosi zero. W zgodnej projekcji materiału DG0 rozwiązujemy $W\mathbf r=\mathbf R$ na aktywnych stopniach swobody i używamy $r_i$ w miejsce ilorazu. Dla profilu jednostkowego na całej objętości magnetycznej pole jest stałe na wszystkich aktywnych współczynnikach. Miara na styku o dwóch wartościach $M_s$ uwzględnia oba materiały w mianowniku i tylko wybrane w liczniku.

Podział przy przecięciu maski wykonujemy na czworościanie odniesienia. Dla każdego podobszaru obraz mieści się w otoczce wypukłej czterech odwzorowanych narożników $x_i$ i sześciu punktów kontrolnych Bernsteina $2F_K((\hat x_i+\hat x_j)/2)-(x_i+x_j)/2$. Do klasyfikacji masek stosujemy tę otoczkę. Jej wyznaczenie jedynie z wierzchołków może pominąć krzywiznę. W podobszarze $T$ dodatkowo mnożymy wagi przez wartość bezwzględną wyznacznika afinicznego odwzorowania z $\widehat K$ do $T$. Funkcje bazowe i jakobian geometrii nadal pochodzą z oryginalnego elementu. Dla gładkich profili sprawdzamy zmianę momentów przy zwiększeniu rzędu, a dla komórek przeciętych stosujemy lokalne kryterium $10^{-6}$ objętości elementu i limit głębokości 10. Porównujemy sumę modułów zmian wszystkich momentów. Jeżeli obwiednia wskazuje potencjalne przecięcie, a dwie reguły dają wyłącznie próbki zerowe lub wyłącznie niezerowe, dzielimy podobszar do osiągnięcia progu objętości. W ten sposób sprawdzamy także wąskie wycięcia wewnątrz pobudzanego obszaru. Te kryteria są diagnostyką kwadratury. Nie wyznaczają certyfikowanej globalnej granicy błędu nieciągłej maski. Przy braku rozstrzygnięcia trzeba zagęścić siatkę lub rozdzielić maskę w geometrii.

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\widehat B_i,\hat x,\widehat\nabla,\mathbf m_i,\mathbf e,s,f,Q_K,p,n$ | funkcje i punkty odniesienia, gradient odniesienia, magnetyzacja znormalizowana, kierunek, profile, kwadratura i rzędy | $1$ |
| $F_K,J_K,x_i$ | mapa, jej pochodna i położenie fizyczne | $\mathrm m$ |
| $g_i$ | gradient fizyczny | $\mathrm{m^{-1}}$ |
| $V_i,V_m,d_K$ | udział objętościowy współczynnika, objętość magnetyczna i jakobian objętości | $\mathrm{m^3}$ |
| $M_s,\mathbf H_i,\mathbf H_{{\rm ex},i},\mathbf H_{{\rm drive},i},\mathbf h_{\omega,i}$ | magnetyzacja nasycenia i pola | $\mathrm{A/m}$ |
| $W_i,W_{ij}$ | moment magnetyczny, waga i składnik macierzy | $\mathrm{A\,m^2}$ |
| $a_K,R_i,L_i$ | waga materiału i momenty projekcji | odpowiednio $1,\mathrm{m^3},\mathrm{m^3}$ albo $\mathrm{A/m},\mathrm{A\,m^2},\mathrm{A\,m^2}$ |
| $A_K,S_{ij},E_{\rm ex},E_{\rm Z}$ | współczynnik wymiany, macierz sztywności, energie | $\mathrm{J/m}$ dla $A_K$, pozostałe $\mathrm J$ |
| $B_0,\mu_0,t,\omega$ | amplituda indukcji, przenikalność, czas i częstość kątowa | $\mathrm T,\mathrm{N/A^2},\mathrm s,\mathrm{rad/s}$ |
| $N_{\rm RF}$ | kwadrat normy przestrzennej pola RF | $\mathrm{A^2 m}$ |

#### Python, ProblemIR i zakres

W Pythonie wybór $p$ realizuje `fem_magnetization_order`, a stałe pole `Zeeman(B=...)` w teslach. Plan przekazuje rząd przez `fe_order`, pole przez `external_field` w A/m, krzywiznę przez `mesh.quadratic_geometry`, a przypisania domen przez `mesh_parts`. Nie dodajemy parametrów publicznych ani nowego kontraktu ABI. Próba operatorów wymuszonej odpowiedzi dla zakrzywionych elementów obejmuje jednorodny materiał i jednorodne pobudzenie. Lokalna projekcja profilu regionalnego w domenie czasu nie rozszerza automatycznie listy dopuszczonych źródeł RF i etapów P2.

W obliczeniach RF z odwzorowaniem kwadratowym zachowujemy przewodnik w domenie
potencjału. Komórki oznaczone jako niemagnetyczne pomijamy w źródle
magnetostatycznym, wymianie, pracy wymuszenia oraz normie odpowiedzi.
Przydział następuje według roli komórki przed ustaleniem aktywnych wierzchołków
i krawędzi. Dodatni numer materiału przewodnika nie wystarcza do aktywacji.
W pomocniczym planie demagnetyzacji kopiujemy siatkę i zerujemy znaczniki
wyłączonych komórek. Oryginalny opis materiału i punkty krawędzi pozostają
bez zmian. Niespójność wskazania komórek przerywa przygotowanie operatora.

| Realizacja | Zakres |
|---|---|
| FEM CPU | Test lokalny P1 i P2, zgodna geometria Tet10. Produkcyjny Solve wymaga osobnego dopuszczenia. |
| FEM GPU | Nie kwalifikowano. Brak automatycznej zmiany urządzenia. |
| FDM CPU, FDM GPU | Nie dotyczy geometrii elementów skończonych. |

Dla $F_K=h(\xi(1+0{,}8\eta),\eta,\zeta)$ dane odniesienia to $V=h^3/5$ i objętość pod maską ograniczoną do $\eta\le1/2$ równa $h^3\int_0^{1/2}(1+0{,}8\eta)(1-\eta)^2/2\,{\rm d}\eta$. Test kroku sprawdza dowód Armijo oraz zmianę stanu i energii. Wymagany jest odrębny pomiar zbieżności względem rozmiaru siatki na pełnej geometrii.

#### Krzywe zredukowane do punktu w modelu CAD

Biegun powierzchni obrotowej może wejść do listy brzegu ściany jako encja
jednowymiarowa typu `Unknown`. Sam typ nie rozstrzyga o kształcie.
Pomijamy ją tylko wtedy, gdy jednocześnie nie ma elementów liniowych
na tej encji, końce wskazują ten sam punkt topologiczny, a długość OCC
jest skończona i należy do przedziału od zera do `Geometry.Tolerance`.
Porównanie odbywa się w tej samej jednostce modelu przed przeliczeniem
na metry. Używamy nieobciążonej długości geometrycznej z
[Gmsh, model.occ.getMass](https://gmsh.info/doc/texinfo/gmsh.html#gmsh_002fmodel_002focc_002fgetMass).
Nieznany typ powierzchni, dyskretna krzywa, brak rozstrzygających danych
lub dodatnia długość ponad tolerancję nadal zatrzymują budowę.
Sfera pozostaje powierzchnią zakrzywioną. Jej trójkąty oraz czworościany
po obu stronach interfejsu przechodzą zwykłą kontrolę.

Test porównuje objętość sfery o promieniu 1 µm w sześcianie o boku
4 µm z objętością analityczną, z tolerancją 0,01 µm³ dla magnesu
i 10⁻¹⁰ µm³ dla całej domeny. Para przypadków ujemnych obejmuje
rzeczywistą pętlę o wspólnych końcach oraz brak rozstrzygających danych.
Reguła dotyczy wspólnej generacji FEM CPU i FEM GPU. Kwalifikacja
obliczeń pozostaje odrębna. Dla FDM CPU i FDM GPU nie stosuje się tej
reguły. Format ProblemIR, wybór rzędu i jednostki SI w Pythonie są bez zmian.

### Dwa materiały na wspólnym zakrzywionym elemencie brzegowym

Przy idealnym kontakcie wymiennym materiały zajmują rozłączne wnętrza komórek. Na wspólnej ścianie geometria i znormalizowana magnetyzacja mają jeden ślad. Pole $\mathbf M=M_s\mathbf m$ może mieć skok. Skończone sprzężenie dwóch niezależnych śladów, przekładka i energia powierzchniowa wymagają odrębnych modeli.

#### Geometria, momenty i wymiana

Dla każdej aktywnej komórki $K$ przyjmujemy rzeczywiste parametry $M_{s,K}>0$ oraz $A_K\geq0$. Każdy z nich może być stały lub zadany oddzielnie na komórkach (DG0). Współczynniki materiałowe nie są uśredniane przed całkowaniem. Niech $\lambda_a$ oznaczają współrzędne barycentryczne na czworościanie odniesienia, $F_K$ wspólną kwadratową mapę Lagrange’a, $J_K$ jej pochodną i $d_K=\det J_K>0$. Oznaczamy dokładne lokalne momenty P1 przez

```{math}
:label: curved-tet-dg0-mass-moments

\begin{aligned}
Q_{ab}^K&=\int_{\widehat K}\lambda_a\lambda_b d_K\,{\rm d}\hat x,\\
v^K_{a,1}&=\sum_bQ_{ab}^K,\qquad
v^K_{aa,2}=Q_{aa}^K,\qquad
v^K_{ab,2}=2Q_{ab}^K\ \ (a<b),\\
V_i&=\sum_{K\in\mathcal M} v_{i,p}^K,\qquad
W_i=\sum_{K\in\mathcal M} M_{s,K}v_{i,p}^K .
\end{aligned}
```

Równości wynikają z $\sum_b\lambda_b=1$ oraz z bazy Bernsteina drugiego stopnia $\{\lambda_a^2,2\lambda_a\lambda_b\}$. Stopień iloczynu w całce $Q_{ab}^K$ jest najwyżej pięć. Do złożenia momentów używamy globalnego stopnia swobody MFEM rozpoznanego po parze końców krawędzi. Kolejność lokalna sąsiednich komórek może się różnić. Łączna waga jest równa $\sum_i W_i=\sum_K M_{s,K}|K|$. Dla zestawu komórek średnią magnetyzację obliczamy tylko z ich wkładów, również dla wspólnych krawędzi. Wybór przez wierzchołki zachowuje regułę przynależności czterech narożników. Gdy przynależność jest niejednoznaczna, należy użyć indeksów komórek.

Niech $\widehat B_i$ będą funkcjami bazowymi rzędu $p$ oraz $g_i=J_K^{-T}\widehat\nabla\widehat B_i$. Dla skupionej masy i niezerowego $W_i$ obowiązuje

```{math}
:label: curved-tet-dg0-interface-operators

\begin{aligned}
S_{ij}&=\sum_{K\in\mathcal M}\int_{\widehat K} A_K g_i\cdot g_j\,d_K\,{\rm d}\hat x,\\
E_{\rm ex}&=\sum_{ij}S_{ij}\mathbf m_i\cdot\mathbf m_j,\quad
\mathbf H_{{\rm ex},i}=-\frac{2}{\mu_0 W_i}\sum_j S_{ij}\mathbf m_j,\quad
E_{\rm Z}=-\mu_0\sum_i W_i\mathbf H_i\cdot\mathbf m_i,\\
\mathbf H_{{\cal R},i}&=\mathbf H_0
 \frac{\sum_{K\in{\cal R}\cap{\cal M}}M_{s,K}v_{i,p}^K}{W_i},\\
\mathbf m_{\cal R}&=
\frac{\sum_{K\in{\cal R}\cap{\cal M}}\sum_i M_{s,K}v_{i,p}^K\mathbf m_i}
{\sum_{K\in{\cal R}\cap{\cal M}}M_{s,K}|K|}.
\end{aligned}
```

Poza materiałem magnetycznym masa i pole magnetycznych stopni swobody są zerowe. Dodatnia macierz masy materiałowej używana w preconditionerze zachowuje pełne całki $M_{ij}=\sum_K M_{s,K}\int_{\widehat K}\widehat B_i\widehat B_j d_K\,{\rm d}\hat x$. Kontrola $\sum_jM_{ij}=W_i$ wykorzystuje niezależne obliczenia MFEM i momenty analityczne. Zgodna projekcja pola dla P2 wymaga odrębnej kwalifikacji. Po stronie odpowiedzi RF skala wiersza wymiany wynosi $2/(\mu_0 W_i)$, a norma przestrzenna pobudzenia używa $\sum_iV_i|\mathbf h_{\omega,i}|^2$. Przekazywanie $W_i$ w miejsce $V_i$ zmieniłoby jednostki odpowiedzi.

| Symbol | Znaczenie | SI |
|---|---|---|
| $\lambda,\widehat B_i,\mathbf m,\hat x,p$ | współrzędne, baza, spin, rząd | $1$ |
| $F_K,J_K,h$ | mapa, jej pochodna i skala elementu | $\mathrm m$ |
| $g_i$ | gradient fizyczny | $\mathrm{m^{-1}}$ |
| $d_K,Q_{ab}^K,v_{i,p}^K,V_i,\lvert K\rvert$ | wyznacznik i miary geometryczne | $\mathrm{m^3}$ |
| $M_{s,K},\mathbf H,\mathbf h_\omega$ | magnetyzacja nasycenia i pola | $\mathrm{A/m}$ |
| $W_i,M_{ij}$ | momenty magnetyczne | $\mathrm{A\,m^2}$ |
| $A_K,\mu_0$ | współczynnik wymiany i przenikalność | $\mathrm{J/m}$, $\mathrm{N/A^2}$ |
| $S_{ij},E_{\rm ex},E_{\rm Z}$ | macierz sztywności i energie | $\mathrm J$ |

#### Test referencyjny i granice uruchomienia

Dwa tetraedry o przeciwnym porządku na wspólnej ścianie otrzymują mapę $F_K=h(\xi(1+0{,}8\eta),\eta,\pm\zeta)$ z odpowiednią zamianą osi lokalnych dolnej komórki dla dodatniej orientacji. Każdy ma objętość $h^3/5$. Z całki jednomianu barycentrycznego dla stopnia $p$ i wykładnika $\alpha_y$ przy wierzchołku osi $y$ wynika $v_{i,p}^K/h^3=(1+0{,}8(1+\alpha_y)/(p+4))/(6n_p)$, gdzie $n_1=4$ i $n_2=10$. Przy $M_{s,+}=4\cdot10^5$ i $M_{s,-}=8\cdot10^5\,\mathrm{A/m}$ pole ograniczone do górnej komórki ma na wspólnych współczynnikach jedną trzecią amplitudy. Funkcja próbna $u=z/h$ daje $u^\top S u=(A_++A_-)h/5$. Dla źródła $\mathbf m=(1,0,0)$ i funkcji próbnej potencjału $\psi=x$ praca źródła Poissona jest równa $(M_{s,+}+M_{s,-})h^3/5$. Testy mają wykrywać również niepełne dane komórek, niepoprawne przypisanie krawędzi oraz niegotowe wagi P2.

W Pythonie i ProblemIR rząd magnetyzacji pozostaje oddzielony od geometrii. Plan czasowy FEM ma `ms_element_field` i `a_element_field` w kolejności komórek. Ten etap zmienia operatory wewnętrzne FEM CPU. Obsługa żądań P2 z DG0 w publicznym Solve pozostaje zależna od walidacji planu, obsługi zapisu i odczytu oraz testów całego przebiegu. Plan odpowiedzi RF wymaga dodatkowego kontraktu przekazującego obie tablice DG0 i oddzielnie obie miary. Wersja v2 funkcji RF nadal przyjmuje jedną stałą wymiany. Ścieżki FEM GPU i FDM nie są tu modyfikowane.

### Dopuszczenie zakrzywionego Tet4 do PG-BB i wymuszonej odpowiedzi FEM CPU

Pierwszy wspólny przypadek obejmuje jeden magnes z jednorodnymi dodatnimi
$M_s,A$, stałym polem zewnętrznym $\mathbf H_0$, masą skupioną, swobodnym
brzegiem wymiany i zgodnym powietrzem o znaczniku objętości 0. Potencjał
magnetostatyczny należy do przestrzeni Lagrange'a H1(P2) na całej siatce.
Dopuszczamy jednorodny warunek Dirichleta lub Robina ze stałym dodatnim
$\beta$ na całej zewnętrznej powierzchni. Każda ściana zewnętrzna musi
mieć po wewnętrznej stronie komórkę powietrza. Selekcja obejmuje wyłącznie
nieperiodyczne Tet4 z mapą Lagrange'a P2. Liczba współczynników
magnetyzacji wynosi $N=V$ dla P1 albo $N=V+E$ dla P2. Krawędziowe
współczynniki Bernsteina są uporządkowane według przestrzeni MFEM.
Pozycje geometryczne są przypisane przez pary indeksów wierzchołków.
Skalarny potencjał ma $V+E$ stopni swobody niezależnie od $N$.
W stanie pełnym zachowujemy pozycje współczynników należących do powietrza.
Zerujemy ich magnetyzację i wyłączamy je z pracy pola. Kompaktowy układ RF
używa tej samej kolejności aktywnych współczynników co relaksacja.

W zapisie z {eq}`curved-tet-magnetic-measures` niech $P$ oznacza macierz
Poissona, $C$ sprzężenie o wierszach potencjału z trzema składowymi
magnetyzacji oraz $\varphi$ potencjał. Dla $a\in\{x,y,z\}$ i aktywnych
współczynników mamy

```{math}
:label: curved-tet-admission-field

\begin{aligned}
 C_{\ell,ia}
  &= M_s\sum_{K\in\mathcal M} Q_K[
     B_i(\nabla\psi_\ell)_a \det J_K],\qquad P\varphi=C\mathbf m,\\
 E_d&=\tfrac{\mu_0}{2}\,\varphi^\top C\mathbf m,\qquad
 H_{d,ia}=-(C^\top\varphi)_{ia}/W_i,\\
 \mathbf H_i&=\mathbf H_0+\mathbf H_{{\rm ex},i}+\mathbf H_{d,i},
 \qquad
 \mathrm dE[\mathbf p]=-\mu_0\sum_{i\text{ akt.}}W_i\mathbf H_i\cdot\mathbf p_i .
\end{aligned}
```

Równość pochodnej obowiązuje dla rozwiązania dyskretnego układu
Poissona. W obliczeniu iteracyjnym oszacowanie niedokładności rozwiązania
musi zostać przeniesione do testu akceptacji. Po eliminacji jednorodnego
Dirichleta rozróżniamy dozwolone stopnie swobody $I$ i wyeliminowane $D$.
Wiersz tożsamości na $D$ nie pochodzi z kwadratury objętościowej. Wymagamy
$b_D=\varphi_D=0$. Dolną granicę diagonalną pomniejszamy o oszacowanie
błędu składania wyłącznie na $I$. Definiując $r=b-P\varphi$ otrzymujemy

```{math}
:label: curved-tet-admission-bound

 \|e_\varphi\|_P^2\le
 \sum_{i\in I}\frac{|r_i|^2}{d_i},\qquad
 0<\operatorname{diag}(d_i)\preceq P_{II}.
```

Wagi odwrotne na $D$ są zerowe. Nie dopuszczamy PG-BB przy braku
dodatniej granicy na $I$, niedostępnym oszacowaniu residuum, braku
pokrycia całej granicy ani przy odroczonym odświeżaniu pola. Test na
sferze z noty 0580 stosuje te same $W_i$, pola z obu końców kroku i
rzeczywisty ruch współczynników. Warunkiem akceptacji pozostaje
$\Delta E_{\rm upper}\le c_1 L<0$. Brak wiarygodnej cięciwy zatrzymuje
krok przed próbą. Dotyczy to także przekazania współczynników P2
spełniających tolerancję wejścia $10^{-8}$, lecz niespełniających
warunku zaokrąglenia normy kwadratowej z noty 0580. Nie normalizujemy
ich po cichu. Dla P1 zerujemy nieaktywne wierzchołki powietrza przy
normalizacji aktywnego pola. Nie zastępujemy jej różnicą energii całkowitych.

W wymuszonej odpowiedzi liniowej używamy tej samej relacji
$P\,\delta\varphi=C\,\delta\mathbf m$, tego samego operatora wymiany
i czynnika objętościowego do normalizacji. Sygnał ma konwencję
$\operatorname{Re}(\delta\mathbf m\,e^{+i\omega t})$ z noty 0700,
pobudzenie przestrzennie jednorodne i $\mathbf k=0$. Warunkiem przekazania
stanu z relaksacji jest zgodność geometrii oraz rzędu i układu
współczynników. Wartości referencyjne porównania Ni wynoszą
$\mu_0H_0=0{,}7734693876390623\,{\rm T}$, $\phi_H=45^\circ$ i $f=14{,}263\,{\rm GHz}$.
Nie są one kryterium dopuszczenia modelu ani wynikiem walidacji.

| Symbol | Znaczenie | SI |
|---|---|---|
| $V,E,N,I,D,\mathbf m,\mathbf p,B_i,\psi_\ell,c_1$ | Liczności, zbiory indeksów, magnetyzacja zredukowana, wariacja, funkcje bazowe, parametr Armijo | $1$ |
| $M_s,\mathbf H_i,\mathbf H_0,\mathbf H_{d,i}$ | Magnetyzacja nasycenia i pola | $\mathrm{A/m}$ |
| $A,\beta,\omega$ | Wymiana, parametr Robina i częstość kątowa | $\mathrm{J/m}$, $\mathrm{m^{-1}}$, $\mathrm{rad/s}$ |
| $P,d_i,C,W_i$ | Macierz Poissona i granica diagonalna, sprzężenie, skupiony moment | $\mathrm{m}$, $\mathrm{m}$, $\mathrm{A\,m}$, $\mathrm{A\,m^2}$ |
| $\varphi,e_\varphi,b,r$ | Potencjał, jego błąd, prawa strona i residuum | $\mathrm{A}$, $\mathrm{A}$, $\mathrm{A\,m}$, $\mathrm{A\,m}$ |
| $E_d,\Delta E_{\rm upper},L$ | Energia, górne ograniczenie przyrostu, praca liniowa | $\mathrm J$ |

W Pythonie pozostają obowiązujące ustawienia geometrii, rzędu
magnetyzacji, wymiany, pola, realizacji demagnetyzacji oraz etapów.
W ProblemIR rozróżniamy żądany rząd geometrii i magnetyzacji.
W MeshIR obecność kompletnej tabeli `quadratic_geometry` uruchamia
walidację materiału, etapów i urządzenia. Wymagamy jawnego FEM CPU
w podwójnej precyzji z MFEM, MPI i Hypre. FEM GPU, FDM CPU, FDM GPU, eigensolve, obsługa
anizotropii i DMI oraz lokalnych źródeł nie uzyskują tego dopuszczenia.
Żadna z odmów nie zmienia opisu siatki ani urządzenia na inne.


Testy obejmują odmowy dla nieobsługiwanych wejść przy bezpośrednim
wywołaniu API, zgodność rozmiarów P1 i P2, aktywne współczynniki
krawędziowe, istnienie oszacowania Poissona i świadectwa Armijo po
zaakceptowanym kroku. W teście 13 komórek jedna komórka magnetyczna
jest całkowicie otoczona powietrzem. Mapa $F/h=(x+0{,}2xy,y,z)$
ma dodatni wyznacznik $h^3(1+0{,}2y)$ dla $x,y,z$ bezwymiarowych
oraz $h=12\,\mathrm{nm}$. Osiem wierzchołków i 22 krawędzie dają
30 współczynników potencjału, w tym 10 na powierzchni zewnętrznej.
Sprawdzamy wzajemność $\mathbf u^\top W H_d(\mathbf v)=
\mathbf v^\top W H_d(\mathbf u)$ i ujemną pracę własną pola.
Przed kwalifikacją pełnej geometrii konieczne są
odrębne pomiary zbieżności względem siatki i tolerancji, przejście
przez zarządzany runtime oraz porównanie pól zespolonych.

### Złożenie macierzy RF dla dwóch materiałów w FEM CPU

W odpowiedzi wymuszonej z noty 0700 używamy momentów zdefiniowanych w równaniu {eq}`curved-tet-dg0-mass-moments`. Wariant dotyczy nieperiodycznej siatki Tet4 z kwadratową mapą geometrii oraz magnetyzacji P1 lub P2 w bazie Bernsteina. Idealne połączenie wymienne ma jeden ślad znormalizowanej magnetyzacji. Magnetyzacja nasycenia i współczynnik wymiany mogą mieć skoki.

#### Kontrakt całkowania i skali

Przy oznaczeniach $B_i$ dla bazowych funkcji magnetyzacji w przestrzeni fizycznej oraz $\mathcal M$ dla komórek aktywnych, w każdej aktywnej komórce obowiązuje $M_{s,K}>0$, $A_K\geq 0$. W obszarach wykluczonych wartości obu tablic wynoszą zero. Każda tablica zachowuje kolejność wszystkich komórek, łącznie z powietrzem.

```{math}
:label: curved-tet-rf-dg0-abi-v3

\begin{aligned}
V_i&=\sum_{K\in\mathcal M}\int_K B_i\,{\rm d}V,\qquad
W_i=\sum_{K\in\mathcal M} M_{s,K}\int_K B_i\,{\rm d}V,\\
S_{ij}&=\sum_{K\in\mathcal M}A_K\int_K\nabla B_i\cdot\nabla B_j\,{\rm d}V,\\
s_i&=\frac{2}{\mu_0 W_i},\quad
\delta\mathbf H_{{\rm ex},i}=-s_i\sum_{j\ne i} S_{ij}(\delta\mathbf m_j-\delta\mathbf m_i),\\
\lVert \mathbf h_\omega\rVert^2_V&=\sum_i V_i\lvert\mathbf h_{\omega,i}\rvert^2.
\end{aligned}
```

Rozkład jedynki daje $\sum_j S_{ij}=0$. Dlatego przy symetrycznej macierzy po stronie Rust wystarczy pojedynczy wpis dla każdej pary $i<j$, z zachowaniem znaku. Wagi objętości mają jednostkę $\mathrm{m^3}$, momenty $\mathrm{A\,m^2}$, a elementy macierzy $\mathrm J$. Współczynnik $s_i$ przelicza dżule na $\mathrm{A/m}$. Norma kwadratowa pola RF ma jednostkę $\mathrm{A^2\,m}$. Dla stałego $M_s$ odzyskujemy $W_i=M_sV_i$. Na styku iloraz $W_i/V_i$ nie wystarcza do złożenia źródła Poissona.

#### Warunki przekazania

Nowa funkcja C `fullmag_fem_bernstein_rf_rows_v3` dostaje obie tablice DG0 z niezależnymi licznościami oraz rosnącą mapę wszystkich aktywnych współczynników na globalną numerację MFEM. Po sprawdzeniu obu miar i złożeniu macierzy pojedyncze synchroniczne wywołanie przekazuje komplet CSR, $V$ i $W$. Rust sprawdza zgodność topologii z odciskiem v3 siatki użytej do wyznaczenia DG0, w tym kolejność komórek, znaczniki i punkty krawędzi. Odcisk identyfikuje geometrię. Za treść i aktualność tablic materiałowych odpowiada etap, który rozstrzyga przypisania materiałów.

| Symbol | Znaczenie | SI |
|---|---|---|
| $V_i$ | Waga objętości współczynnika | $\mathrm{m^3}$ |
| $W_i$ | Waga momentu magnetycznego współczynnika | $\mathrm{A\,m^2}$ |
| $B_i$ | Funkcja bazowa Bernsteina | 1 |
| $S_{ij}$ | Element macierzy wymiany z uwzględnieniem materiału | $\mathrm{J}$ |
| $A_K$ | Współczynnik wymiany komórki | $\mathrm{J/m}$ |
| $M_{s,K}$ | Magnetyzacja nasycenia komórki | $\mathrm{A/m}$ |
| $s_i$ | Skala wymiany | $\mathrm{A/(J\,m)}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{H/m}$ |
| $\delta\mathbf H_{{\rm ex},i}$ | Przyrost pola wymiany | $\mathrm{A/m}$ |
| $\delta\mathbf m_i$ | Przyrost znormalizowanej magnetyzacji | 1 |
| $\mathbf h_{\omega,i}$ | Zespolona amplituda pola wzbudzającego | $\mathrm{A/m}$ |
| $\mathcal M$ | Zbiór komórek magnetycznych | 1 |

Weryfikacja obejmuje dwie komórki o przeciwnej kolejności wierzchołków na interfejsie, objętościach $h^3/5$, $A_\pm=(7,22)\,\mathrm{pJ/m}$ oraz $M_{s,\pm}=(400,800)\,\mathrm{kA/m}$. Dla wszystkich wspólnych współczynników P1 i P2 oczekujemy $W_i/V_i=600\,\mathrm{kA/m}$. Próba $u=z/h$ ma energię $u^\top S u=(A_++A_-)h/5$. Zmiana samego $M_s$ pozostawia $S$ i $V$ bez zmian. Przypadek jednorodny powinien odtworzyć skalę i macierz wariantu v2 z dokładnością kwadratury i zaokrągleń. Dane niepełne, niefinitywne, niezgodne z aktywnością komórki, utrata dodatniości momentów, obcy odcisk lub błędna mapa współczynników muszą zatrzymać złożenie.

Dla $h=20\,\mathrm{nm}$ niezależne całkowanie w NumPy dało $\sum V_i=3{,}2\cdot10^{-24}\,\mathrm{m^3}$ oraz $\sum W_i=1{,}92\cdot10^{-18}\,\mathrm{A\,m^2}$ dla obu rzędów. Współczynnik $u^\top S u/[h(A_++A_-)]$ z wpisów pozadiagonalnych wyniósł $0{,}2$ z błędem bezwzględnym poniżej $2\cdot10^{-16}$. W wariancie jednorodnym tłumaczenie wagi na skalę przy użyciu $M_sV_i$ lub $W_i$ dało maksymalną różnicę względną $2{,}23\cdot10^{-16}$. To kontrola wzorów i progów odniesienia. Testy natywne wymagają osobnego wykonania.

Włączenie tej ścieżki do obliczeń dynamiki wymaga identycznego przypisania DG0 w relaksacji, polu statycznym i dynamicznym Poissona, metryce preconditionera i obserwablach. Potrzebne są także testy planu, odtwarzania stanu równowagi oraz odpowiedzi zespolonej. Ten etap nie rozszerza dopuszczenia Solve, GPU ani FDM.

### Plan RF ze skokiem parametrów na wspólnej ścianie

Rozpatrujemy magnetyczne bryły o idealnym kontakcie wymiennym, z jednym śladem $\mathbf m$ na wspólnej ścianie, oraz powietrze w tej samej siatce. Geometria ma kwadratowe odwzorowanie czworościanu. Magnetyzacja na elementach jest liniowa lub kwadratowa w dodatniej bazie Bernsteina. Stopnie swobody P2 na krawędziach oznaczają współczynniki wielomianu. Skok $\mathbf M=M_{s,K}\mathbf m$ jest dozwolony.

#### Wspólne dane materiałowe

Para tablic $(M_{s,K},A_K)$ ma po jednej pozycji na każdą komórkę przed redukcją magnetyczną. Każda komórka magnetyczna ma $M_{s,K}>0$ oraz $A_K>0$. Powietrze ma oba wpisy równe zero. Brak danych, niezgodność znaczników z komórkami, zmiana porządku, przesunięcie punktów krawędzi i zmiana materiałów wymagają ponownego złożenia. Niedozwolone jest zastępowanie brakującego wpisu materiałem domyślnym.

Używamy symboli $B_i$ dla bazy magnetycznej, $\psi_b$ dla bazy potencjału, $G$ dla macierzy Poissona z odpowiednim warunkiem Dirichleta albo Robina oraz $Q$ dla sprzężenia magnetyzacji z potencjałem. W objętościach i gradientach występuje wspólne odwzorowanie geometrii.

```{math}
:label: mapped-rf-dg0-state-operators

\begin{aligned}
V_i&=\sum_K\int_K B_i\,{\rm d}V,\quad
W_i=\sum_K M_{s,K}\int_K B_i\,{\rm d}V,\quad
S_{ij}=\sum_K A_K\int_K\nabla B_i\cdot\nabla B_j\,{\rm d}V,\\
Q_{b,i\ell}&=\sum_K M_{s,K}\int_K B_i\,\partial_\ell\psi_b\,{\rm d}V,\\
G\phi_0&=Q\mathbf m_0,\qquad G\delta\phi=Q\delta\mathbf m,\\
H_{{\rm d},i\ell}&=-(Q^\mathsf T\phi)_{i\ell}/W_i,\qquad
\delta\mathbf H_{{\rm ex},i}=-\frac{2}{\mu_0 W_i}\sum_j S_{ij}\delta\mathbf m_j .
\end{aligned}
```

Sumy po $K$ obejmują aktywny materiał. Potencjał jest zdefiniowany na całej domenie wraz z powietrzem. Słaba postać uwzględnia skok normalnej składowej $\mathbf M$ na interfejsie. Dodanie drugiego źródła powierzchniowego dla tego samego skoku podwoiłoby jego wkład. Ta sama macierz sprzężenia występuje w stanie równowagi i w odpowiedzi zespolonej. Pole podłużne zawiera rzut rzeczywistego pola statycznego na $\mathbf m_0$.

#### Obserwable i jednostki SI

Dla amplitudy zespolonej pola $\mathbf h_i$ i konwencji $\exp(+{\rm i}\omega t)$ redukcja w dodatniej metryce skupionej daje

```{math}
:label: mapped-rf-dg0-projection

\begin{aligned}
D &= \sum_i V_i\lvert\mathbf h_i\rvert^2,\\
N &= \sum_i W_i\mathbf h_i^*\cdot\delta\mathbf m_i,\qquad
\chi = N/D .
\end{aligned}
```

Wymiary $V_i$, $W_i$, $Q_{b,i\ell}$, $G_{ab}$, $S_{ij}$ i $\phi$ to odpowiednio $\mathrm{m^3}$, $\mathrm{A\,m^2}$, $\mathrm{A\,m}$, $\mathrm m$, $\mathrm J$ i $\mathrm A$. Wartości $M_s,\mathbf H,\mathbf h$ wyrażamy w $\mathrm{A/m}$, $A_K$ w $\mathrm{J/m}$, $\omega$ w $\mathrm{rad/s}$, a $\mu_0$ w $\mathrm{N/A^2}$. Zarówno $D$, jak i $N$ mają wymiar $\mathrm{A^2\,m}$. Współczynnik $W_i/V_i$ można stosować w redukcji mnożącej go przez $V_i$. Wyznaczanie z niego źródła Poissona zatarłoby skok materiałowy.

#### Zakres implementacji i dowodów

Python → ProblemIR → plan FEM zachowuje materiały przypisane do brył. Plan liniowej odpowiedzi RF otrzymuje jedno opcjonalne przypisanie DG0 powiązane z siatką. Pozostawienie pola pustego zachowuje format starszych planów jednorodnych. Do rozwiązania konieczna jest również wiarygodna zgodność stanu równowagi z układem współczynników i tymi samymi materiałami. Sam odcisk siatki nie świadczy o aktualności stanu ani parametrów.

| Kontrola | Miejsce |
|---|---|
| Model danych, walidacja przypisań i planowanie | `crates/fullmag-ir/src/plan.rs` oraz `crates/fullmag-plan/src/fem.rs` |
| Wagi $V,W$, macierz wymiany, pole podłużne i źródła Poissona | `crates/fullmag-runner/src/frequency_response.rs` i `crates/fullmag-runner/src/frequency_response/open_p2.rs` |
| Przekazanie do FEM CPU i walidacja miar | `crates/fullmag-runner/src/native_fem/frequency_domain.rs`, `crates/fullmag-fem-sys/src/lib.rs`, `native/include/fullmag_fem.h` i `backends/fem/src/api.cpp` |
| Złożenie macierzy i potencjału | `backends/fem/cpu/frequency_domain/operators/bernstein_exchange_rows.cpp` oraz `backends/fem/cpu/mfem/interactions/demag_poisson_rhs.cpp` i `demag_poisson_recovery.cpp` |
| Testy odbioru | `crates/fullmag-runner/src/frequency_response/p2_tests.rs` i `backends/fem/tests/mesh_space_preparation_contract.cpp` |

Pierwszy test obejmuje dwa zakrzywione czworościany o przeciwnym porządku wierzchołków na styku. Dla $M_s=(400,800)\,\mathrm{kA/m}$ i równych lokalnych wag na wspólnej ścianie oczekujemy $W_i/V_i=600\,\mathrm{kA/m}$. W drugim teście obie komórki współpracują z domeną powietrza. Każdy materiał musi zachować własny udział w źródle Poissona, a potencjał ma obejmować wszystkie komórki. Ujemne testy obejmują pochodzenie równowagi, niezgodność odcisków, błędne długości, utratę objętości i brak odpowiadających im momentów. Uruchomienie produkcyjne wymaga niezależnej kontroli rozwiązania statycznego i dynamicznego w obu rzędach. Jeśli weryfikacja się nie powiedzie, wykonanie zatrzymuje się z podaniem przyczyny.

#### Dane przenoszone między etapami

`FemFrequencyResponsePlanIR.dg0_material` zapisuje zwarte przypisania dodatnich znaczników do niezmiennych identyfikatorów obiektów i materiałów. Każdy punkt podziału w domenie magnetycznej ma jedną parę wartości $M_{s,K}, A_K$ na komórkę. Planista sprawdza właściciela, pokrycie komórek przez selektory i zgodność z istniejącymi polami objętościowymi. Odcisk SHA-256 obejmuje wersję danych materiałowych, odcisk topologii v3 z punktami krawędzi, uporządkowane znaczniki, identyfikatory, nazwy materiałów oraz wartości $M_s, A, \alpha$. Podczas złożenia następuje powtórne sprawdzenie odcisku i rozwinięcie przypisań w kolejności komórek. W pamięci trwałej pomijamy obie tablice o długości liczby komórek.

`artifacts::bind_mapped_equilibrium_layout` wiąże ten sam odcisk ze stanem producenta i wejściem RF, sprawdza obie tablice producenta i uwzględnia pole stałe, sposób rozwiązania demagnetyzacji, konfigurację powietrza i warunek brzegowy wymiany. Ta kontrola nie stanowi dowodu zbieżności relaksacji. Krzywizna elementów i rząd pola magnetycznego są niezależne.

Nowa funkcja C `fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v3` przyjmuje $V_i$ oraz $W_i$ w zwartej kolejności magnetycznej, razem ze skalą wymiany $s_i=2/(\mu_0 W_i)$ i polem podłużnym. Wymaga pełnego aktualnego deskryptora i sprawdza dodatniość, skończoność i zgodność iloczynów $M_{s,i}^{\mathrm{obs}}V_i/W_i$ oraz $s_i\mu_0W_i/2$ z jednością do $64\epsilon_{64}$. Warunek dotyczy zgodności danych wejściowych i nie zmienia tolerancji solvera. Wersja v2 zachowuje dotychczasowe argumenty. Przekazywanie $W_i/V_i$ jako ilorazu pomocniczego do obserwabli jest równoważne bezpośredniemu użyciu $W_i$ w liczniku. Częstotliwościową gęstość mocy pochłoniętej dla konwencji dodatniego wykładnika oblicza się jako $-\mu_0\omega\,\operatorname{Im}(N)/(2\sum_i V_i)$ w $\mathrm{W/m^3}$.

#### Niezależny test liczbowy

Punktem wyjścia jest sympleks o wierzchołkach $0,e_x,e_y,e_z$. W kroku $k=0,\ldots,3$ zastępujemy wierzchołek $k$ środkiem ciężkości bieżącego sympleksu, a pozostałe trzy czworościany potomne dopisujemy w porządku rosnących indeksów zastępowanego wierzchołka. Ostatni wewnętrzny czworościan zamyka listę. Komórki 11 i 12, numerowane od zera, są magnetyczne, z $M_s=(400,800)\,\mathrm{kA/m}$ i $A=(7,22)\,\mathrm{pJ/m}$. Pozostałe jedenaście komórek to powietrze. Odwzorowanie $F(x,y,z)=h(x(1+0{,}2y),y,z)$ obowiązuje na wszystkich komórkach. Warunek Robina ma współczynnik $\beta=4/h$ na całej powierzchni zewnętrznej.

Osobny rachunek w pamięci, z $h=20\,\mathrm{nm}$, używał 30 stopni swobody potencjału Lagrange'a P2, gęstych macierzy NumPy i iloczynowej kwadratury Gaussa po transformacji Duffy'ego. Zwiększenie liczby punktów w każdej osi z 9 w objętości i 10 na powierzchni do 14 w obu przypadkach zmieniło średnie pole o mniej niż $10^{-7}\,\mathrm{A/m}$. Dla stałego pobudzenia $\delta m_y=1$ sprawdzamy $\sum_i W_i H_{\mathrm d,iy}/\sum_i W_i$. Wzajemność opisuje względna norma Frobeniusa części antysymetrycznej $W H_y-(W H_y)^\mathsf T$, gdzie $W$ jest macierzą diagonalną momentów i $H_y=-W^{-1}Q_y^\mathsf T G^{-1}Q_y$. Błąd użycia materiału węzłowego to $\lVert \widetilde Q_y-Q_y\rVert_F/\lVert Q_y\rVert_F$ przy $\widetilde Q_{b,iy}=(W_i/V_i)\sum_K\int_K B_i\,\partial_y\psi_b\,{\rm d}V$.

| Magnetyzacja | Aktywne współczynniki | Średnie pole w A/m | Błąd wzajemności dla 14 punktów | Błąd źródła po uśrednieniu w węzłach |
|---|---:|---:|---:|---:|
| P1 | 5 | −49 870,197813 | $1{,}47\cdot10^{-16}$ | 38,92% |
| P2 | 14 | −49 870,197813 | $2{,}20\cdot10^{-16}$ | 34,72% |

Dla zespolonej projekcji próbnej różnica względna między użyciem $W_i$ i iloczynu $V_i(W_i/V_i)$ nie przekraczała $2{,}24\cdot10^{-16}$. Dane dotyczą testu macierzy i pola statycznego. Nie mierzą przesunięcia fazy w układzie woodpile ani błędu solvera produkcyjnego.

#### Warunki dopuszczenia

Zakres obejmuje jawną ścieżkę CPU w podwójnej precyzji, stałe $M_s$ i $A$ na znacznik, wspólne tłumienie, jednolite wymuszenie, swobodny brzeg wymiany i wspólną domenę powietrza. Test planisty obejmuje dwa rozłączne obiekty w domenie 28 komórek. Kontakt różnych obiektów wymaga zachowania dotychczasowego certyfikatu ciągłości. Testy operatora na stykających się komórkach nie upoważniają do automatycznego wiązania niezależnych obiektów. Odrzucamy niejawne zastąpienie materiału parametrami węzłowymi, niespójny stan początkowy, niezależne tłumienie, dodatkowe oddziaływania i niejednoznaczne przypisania.

Pełne Solve dla zakrzywionej geometrii wielomateriałowej pozostaje wyłączone. Wymaga wykonania testów C++ i Rust w zarządzanym środowisku, sprawdzenia relaksacji DG0 i pochodzenia równowagi oraz odniesienia odpowiedzi zespolonej i absorpcji do niezależnego rozwiązania liniowego. Status wykonania natywnego i kwalifikacji fizycznej pozostaje **NOT VERIFIED**.

| Symbol | Znaczenie | SI |
|---|---|---|
| $V_i$ | Całka z funkcji bazowej magnetyzacji | $\mathrm{m^3}$ |
| $W_i$ | Moment magnetyczny w wierszu | $\mathrm{A\,m^2}$ |
| $B_i$ | Funkcja bazowa magnetyzacji | 1 |
| $\psi_b$ | Funkcja bazowa potencjału | 1 |
| $S_{ij}$ | Macierz wymiany po uwzględnieniu współczynnika | J |
| $M_{s,K}$ | Magnetyzacja nasycenia elementu | A/m |
| $A_K$ | Współczynnik wymiany w elemencie | J/m |
| $Q$ | Sprzężenie potencjału z magnetyzacją | $\mathrm{A\,m}$ |
| $G$ | Macierz potencjału skalarnego | m |
| $\phi$ | Potencjał statyczny lub jego zmiana | A |
| $\mathbf m_0$ | Kierunek równowagi | 1 |
| $\delta\mathbf m$ | Zespolona odpowiedź kierunku | 1 |
| $\mathbf H_{\rm d}$ | Pole demagnetyzacji | A/m |
| $\delta\mathbf H_{\rm ex}$ | Zmiana pola wymiany | A/m |
| $\mu_0$ | Przenikalność próżni | $\mathrm{N/A^2}$ |
| $\mathbf h$ | Wymuszenie harmoniczne | A/m |
| $D$ | Norma kwadratowa pola z miarą objętości | $\mathrm{A^2\,m}$ |
| $N$ | Projekcja odpowiedzi na wymuszenie | $\mathrm{A^2\,m}$ |
| $\chi$ | Podatność zespolona | 1 |

### Równowaga DG0 na wspólnej zakrzywionej siatce FEM

Zakres obejmuje FEM CPU w podwójnej precyzji, algorytm PG-BB, skalarne dodatnie współczynniki $A_K$ i $M_{s,K}$ w każdym materiale, stałe wspólne tłumienie, pole jednorodne i potencjał Poissona P2 ze wspólnym powietrzem. Rozdzielamy rząd geometrycznego odwzorowania Tet4, równy dwa, i rząd reprezentacji $\mathbf m$, równy jeden lub dwa. Skalarna baza magnetyzacji $B_i$ jest dodatnią bazą Bernsteina. Dla $B_i\ge0$, $\sum_i B_i=1$ oraz $|\mathbf m_i|=1$ w każdym aktywnym współczynniku stosujemy dodatnią metrykę skupioną.

```{math}
:label: mapped-dg0-relax-measure

\begin{aligned}
V_i &= \sum_{K\subset\Omega_m}\int_K B_i\,{\rm d}V,\qquad
W_i=\sum_{K\subset\Omega_m} M_{s,K}\int_K B_i\,{\rm d}V,\\
(M_C)_{ij} &= \sum_K M_{s,K}\int_K B_i B_j\,{\rm d}V,\qquad
S_{ij}=\sum_K A_K\int_K\nabla B_i\cdot\nabla B_j\,{\rm d}V,\\
\langle \mathbf a,\mathbf b\rangle_E&=\mu_0\sum_i W_i\mathbf a_i\cdot\mathbf b_i .
\end{aligned}
```

$V_i$ wyrażamy w $\mathrm{m^3}$, $W_i$ i wpisy $M_C$ w $\mathrm{A\,m^2}$, a $S$ w dżulach. Sumy obejmują aktywną część magnetyczną. Po stronie powietrza oba współczynniki komórki są zerowe, ale potencjał obejmuje pełną domenę. Na styku wspólny współczynnik dostaje wkład obu materiałów. Każde całkowanie używa zakrzywionego odwzorowania, a wiersze złożonej masy materiałowej mają sumy równe $W_i$. Łączenie dwóch odrębnych obiektów na wspólnej ścianie wymaga wcześniejszego potwierdzenia ciągłości magnetyzacji.

#### Energia i krok PG-BB

Dla $G\phi=Q\mathbf m$, z $Q_{b,i\ell}=\sum_K M_{s,K}\int_K B_i\partial_\ell\psi_b\,{\rm d}V$, i $W=\operatorname{diag}(W_i)$ mamy

```{math}
:label: mapped-dg0-relax-energy

\begin{aligned}
E(\mathbf m)&=\mathbf m^\mathsf T S\mathbf m-\mu_0\sum_i W_i\mathbf m_i\cdot\mathbf H_\mathrm{ext}
                 +\frac{\mu_0}{2}\phi^\mathsf T G\phi,\\
\mathbf H_\mathrm{eff}&=\mathbf H_\mathrm{ext}-\frac{2}{\mu_0}W^{-1}S\mathbf m-W^{-1}Q^\mathsf T\phi,\\
\mathbf g_i&=-P_i\mathbf H_{\mathrm{eff},i},\qquad P_i=I-\frac{\mathbf m_i\mathbf m_i^\mathsf T}{\mathbf m_i\cdot\mathbf m_i},\\
(M_C+2\alpha S/\mu_0)\mathbf z&=W\mathbf g,\qquad \mathbf d_i=-P_i\mathbf z_i .
\end{aligned}
```

Macierze skalarne $S$, $M_C$ i $W$ działają na każdą składową. Pole i gradient mają jednostki $\mathrm{A/m}$, $\mu_0$ ma jednostkę $\mathrm{N/A^2}$, a krok $\alpha$ jednostkę $\mathrm{m/A}$. Wymiana korzysta z komórkowego $A_K$ przy obliczaniu energii i gradientu. Źródło potencjału i rzut powrotny używają tej samej macierzy $Q$. Składnik Zeemana, iloczyny siecznej BB i prawa strona preconditionera korzystają z $W$. Dodatnia określoność na aktywnych współczynnikach daje $\langle\mathbf g,\mathbf d\rangle_E=-\mu_0\mathbf z^\mathsf T(M_C+2\alpha S/\mu_0)\mathbf z<0$ dla niezerowego gradientu i dokładnego rozwiązania. Po rozwiązaniu numerycznym sprawdzamy faktyczny znak.

Obowiązuje istniejący test Armijo na sferze. Dla cięciwy $\mathbf s=\mathbf m'-\mathbf m$ obie energie kwadratowe oblicza się przez formy spolaryzowane. Pole demagnetyzacji na obu końcach wymaga aktualnego rozwiązania Poissona. Oszacowanie błędu obejmuje oba końce oraz poprawkę sferyczną. Z dodatniości bazy wynika $\|M_s\sum_i B_i\mathbf s_i\|_{L^2}^2\le M_{s,\max}^2\sum_i V_i|\mathbf s_i|^2$. Maksimum dotyczy komórek magnetycznych. Utrata dowodu, nieskończone dane lub zanik aktywnej wagi zatrzymują próbę. Nie zwiększamy tolerancji energii i nie dopuszczamy kroku na podstawie samego spadku dwóch zaokrąglonych energii całkowitych.

#### Niezależna kontrola przed linearyzacją

Pochodzenie obejmuje tę samą siatkę z pełną geometrią, porządek współczynników i maskę, materiały oraz ich przypisania, pole, warunek brzegowy wymiany, realizację demagnetyzacji i domenę powietrza. Każdy punkt aktywny musi należeć do sfery w granicach zaokrągleń. W powietrzu magnetyzacja jest zerowa. Wyznaczamy świeże pole na przekazanym stanie. Sprawdzamy niezależnie maksymalny moment siły i oszacowanie błędu algebraicznego rozwiązania Poissona.

Niech $D>0$ oznacza istniejącą dolną granicę diagonalną $G\succeq D$, a $\rho=\|Q\mathbf m-G\hat\phi\|_{D^{-1}}$. Dla dowolnego kierunku jednostkowego $\mathbf u$ test przepływu pracy pola przy $B_i\mathbf u$ daje

```{math}
:label: mapped-dg0-static-residual

\begin{aligned}
\|M_s B_i\mathbf u\|_{L^2}^2 &\le M_{s,\max} W_i,\\
|\delta\mathbf H_{\mathrm d,i}| &\le \rho\sqrt{M_{s,\max}/W_i},\\
T_\mathrm{upper}&=\max_i\Bigl(|\mathbf m_i\times\hat{\mathbf H}_{\mathrm{eff},i}|
                  +|\mathbf m_i|\rho\sqrt{M_{s,\max}/W_i}\Bigr).
\end{aligned}
```

Użyto $B_i^2\le B_i$ i $W_i>0$ na nośniku magnetycznym. $\rho$ ma jednostkę $\mathrm{A\sqrt{m}}$, a $T_\mathrm{upper}$ jednostkę $\mathrm{A/m}$. W próbie kwalifikacyjnej obowiązuje $T_\mathrm{upper}\le0{,}003\,\mathrm{A/m}$. Jest to odrębne kryterium przekazania do RF. Sam powód zakończenia etapu PG-BB nie zastępuje obliczenia $T_\mathrm{upper}$. Oszacowanie obejmuje błąd algebraiczny potencjału przy przyjętej dyskretyzacji. Nie określa błędu względem rozwiązania ciągłego, stabilności minimum ani zgodności pełnego widma.

#### Ścieżka danych i sprawdzenia

Python DSL → ProblemIR → plan FEM stosuje te same selektory oraz znacznik zerowy dla powietrza w relaksacji i RF. Kontrole źródeł dotyczą `crates/fullmag-plan/src/fem.rs`, `fem/p2.rs`, `crates/fullmag-runner/src/dispatch.rs`, `native_fem.rs`, `frequency_response.rs`, `lib.rs` i `artifacts.rs`. W części natywnej sprawdzamy `backends/fem/core/fem_material_runtime.cpp`, `cpu/mfem/interactions/{exchange_operator,demag_poisson_rhs,demag_poisson_recovery,zeeman_energy}.cpp`, `cpu/mfem/relaxation/{projected_gradient_bb,direct_energy_increment,relaxation_math}.cpp`, `cpu/mfem/runtime/backend_step.cpp` i `src/api.cpp`. Warunkiem odbioru jest zgodność obu rzędów z niezależnym małym rozwiązaniem statycznym, dodatnie miary, ujemna górna granica zaakceptowanego przyrostu energii, odmowa przy utracie dowodu i odrzucenie przekazania po zmianie parametrów, stanu lub porządku topologii.


#### Kontrola niezależna w skali pojedynczego styku

Dla testu `curved_cpu_admission_contract` bierzemy czworościan odniesienia z wierzchołkami $0,e_x,e_y,e_z$. W kroku $k\in\{0,1,2,3\}$ dodajemy punkt w środku ciężkości bieżącego czworościanu. Do kolejnego podziału przechodzi ten z jego czterech potomków, w którym punkt zastępuje wierzchołek $k$. Pozostałe trzy komórki zapisujemy według rosnących indeksów zastąpionych wierzchołków. Po ostatnim kroku dopisujemy trzynastą komórkę. Odwzorowanie jest wspólne dla wszystkich sąsiadów.

```{math}
:label: mapped-dg0-test-warp

F(x,y,z)=h\bigl(x(1+0{,}2y),y,z\bigr), \qquad h=12\ \mathrm{nm}.
```

Ostatnie dwie komórki w porządku zapisu dzielą ścianę. Ich współczynniki wynoszą kolejno $M_s=400,800\,\mathrm{kA/m}$ oraz $A=7,22\,\mathrm{pJ/m}$. Jedenaście pozostałych komórek stanowi powietrze. Stosujemy warunek Robina ze współczynnikiem $4/h$ oraz $\mu_0\mathbf H_\mathrm{ext}=(0{,}7734693876390623\,\mathrm T)(1,1,0)/\sqrt2$. Ten przykład służy wyłącznie badaniu operatora na styku. Nie stanowi obliczenia publikowanej struktury woodpile.

Zewnętrzne obliczenie kontrolne wykonano w pamięci, z osobno złożonymi gęstymi macierzami, 14-punktową kwadraturą Gaussa w każdej osi odwzorowania Duffy'ego, liniowym rozwiązaniem potencjału z 30 niewiadomymi oraz dziesięcioma korektami Newtona w płaszczyznach stycznych. Poniższe wartości dotyczą tego modelu. Wynik natywny wymaga odrębnego uruchomienia.

| Wielkość | P1 | P2 |
|---|---:|---:|
| Aktywne współczynniki | 5 | 14 |
| Początkowe $\max_i\|\mathbf m_i\times\mathbf H_i\|$ przy $\mathbf m_i=e_x$ [A/m] | 442617,385 | 479512,761 |
| Początkowa energia [J] | −7,016078593·10⁻²² | −7,016078593·10⁻²² |
| Przyrost po próbie $\alpha=10^{-8}\,\mathrm{m/A}$ z preconditionerem wymiany [J] | −3,001899·10⁻²⁴ | −3,004305·10⁻²⁴ |
| Energia wzorcowej równowagi [J] | −1,0199816165·10⁻²¹ | −1,0199864973·10⁻²¹ |
| Maksymalny moment siły wzorca [A/m] | 2,29·10⁻⁸ | 5,81·10⁻⁸ |
| Maksymalny moment siły wzorca w regule 6 punktów objętości i 5 powierzchni na oś [A/m] | 2,41·10⁻⁶ | 2,91·10⁻⁶ |
| Po zwiększeniu $H_z$ o 100 A/m [A/m] | 99,60 | 99,63 |
| Po zwiększeniu pierwszego $A$ o 10% [A/m] | 1334,32 | 5421,02 |
| Po zmniejszeniu drugiego $M_s$ o 10% [A/m] | 6922,26 | 8932,74 |
| Po zwiększeniu wszystkich długości o 1% przy $\beta=4/h$ [A/m] | 433,39 | 1068,16 |

Ostatnie cztery testy pozostawiają współczynniki magnetyzacji niezmienione i zmieniają po jednym parametrze. W niezależnej próbie CG z diagonalnym preconditionerem przy względnym progu $10^{-14}$ i kwadraturze 6/5 po 34 iteracjach otrzymano $\rho\sqrt{M_{s,\max}/\min_i W_i}$ odpowiednio $4{,}92\cdot10^{-8}$ i $1{,}25\cdot10^{-7}\,\mathrm{A/m}$. W tej próbie dolną granicę wyznaczono analitycznie z $\det F'=h^3(1+0{,}2y)$ oraz ograniczenia promienia $R=\sqrt{3}h/2$. Kontrola ta potwierdza rozdzielczość progu na małym modelu. Nie gwarantuje podobnej dokładności na dużej siatce z dużo mniejszym $\min_i W_i$.

#### Bramka przekazania

Wersjonowane wywołania `fullmag_fem_backend_copy_mapped_dg0_measures_v1` i `fullmag_fem_backend_mapped_dg0_stationarity_v1` zwracają odpowiednio pary miar oraz parę wartości momentu siły. Te drugie oznaczają pomiar i górną granicę uwzględniającą błąd algebraiczny. Stan wczytuje się bez ponownego normowania. Każdy współczynnik aktywny musi spełniać warunek normy używany przez sferyczny test Armijo. Nawet przy równych ilorazach $W_i/V_i$ porównujemy obie miary niezależnie, przy względnym limicie różnicy $10^{-12}$. Ta granica dotyczy zgodności współczynników złożonych dwiema drogami, bez zmieniania tolerancji relaksacji ani progu przekazania.

`fullmag_runner::verify_mapped_dg0_equilibrium_handoff` przyjmuje docelowy plan, metadane źródłowej przestrzeni i współczynniki. Wymaga dostępności interfejsu natywnego RF kompilowanego z cechą `fem-gpu`, przy czym wykonanie obliczeń pozostaje jawnie CPU. Funkcja sprawdza tożsamość problemu, porządek aktywnych współczynników, obie miary i świeże $T_\mathrm{upper}$. Nie uruchamia przemiatania częstotliwości. Pełna odpowiedź wymuszona pozostaje objęta osobną bramką kwalifikacji. Źródła obejmują też `crates/fullmag-ir/src/plan.rs`, `backends/fem/cpu/mfem/runtime/state_io.cpp`, `native/include/fullmag_fem.h` i `crates/fullmag-fem-sys/src/lib.rs`.

Do kwalifikacji natywnej służą test C++ `mesh_space_preparation_contract` oraz testy Rust `mapped_rf_planner_preserves_two_objects_in_a_common_airbox`, `mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity` i `mapped_dg0_handoff_requires_independent_finite_upper_bound`. Odrębną próbę przepływu od DSL stanowią dwa stykające się walce o promieniu 6 nm i wysokości 4 nm każdy, z powyższymi dwiema parami współczynników. W obu wariantach wybieramy geometrię Q2 i osobno rząd magnetyzacji P1 albo P2. Przed porównaniem rozwiązania należy potwierdzić zgodność topologii, wspólną ścianę, obecność zerowego znacznika powietrza, oddzielne znaczniki ciał i skończony dowód ostatniego kroku PG-BB. Dla tej geometrii nie stosujemy wzorcowych energii testu z trzynastoma komórkami.

| Symbol | Znaczenie | SI |
|---|---|---|
| $V_i$ | Waga objętości współczynnika | $\mathrm{m^3}$ |
| $W_i$ | Waga materiałowa współczynnika | $\mathrm{A\,m^2}$ |
| $M_C$ | Macierz masy magnetycznej | $\mathrm{A\,m^2}$ |
| $S$ | Macierz sztywności wymiany | J |
| $B_i$ | Baza Bernsteina | 1 |
| $M_{s,K}$ | Magnetyzacja nasycenia komórki | A/m |
| $A_K$ | Współczynnik wymiany komórki | J/m |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N/A^2}$ |
| $E$ | Energia całego modelu | J |
| $G$ | Macierz sztywności potencjału z warunkiem brzegowym | m |
| $Q$ | Sprzężenie potencjału z magnetyzacją | $\mathrm{A\,m}$ |
| $\phi$ | Potencjał pola magnetycznego | A |
| $\mathbf H_\mathrm{ext}$ | Pole zewnętrzne | A/m |
| $\mathbf H_\mathrm{eff}$ | Pole efektywne | A/m |
| $\mathbf g$ | Rzut gradientu w metryce ważonej | A/m |
| $\mathbf z$ | Rozwiązanie układu pomocniczego | A/m |
| $\mathbf d$ | Kierunek po rzutowaniu | A/m |
| $P_i$ | Rzut na płaszczyznę styczną | 1 |
| $\alpha$ | Długość kroku optymalizacji | m/A |
| $\mathbf m_i$ | Kierunek współczynnika magnetyzacji | 1 |
| $\rho$ | Granica błędu gradientu potencjału w normie całkowej | $\mathrm{A\sqrt{m}}$ |
| $T_\mathrm{upper}$ | Górna granica momentu przed linearyzacją | A/m |
| $M_{s,\max}$ | Największa magnetyzacja nasycenia | A/m |
| $F$ | Testowe odwzorowanie współrzędnych | m |
| $h$ | Długość odniesienia testu | m |
| $(x,y,z)$ | Współrzędne czworościanu odniesienia | 1 |

### Ponowna generacja siatki OCC po odrzuceniu Tet10

Procedura dotyczy wyłącznie swobodnego siatkowania
czworościennego z bieżącym modelem OCC. Python przekazuje istniejące
`geometry_order` do odpowiednich generatorów. Nie zmieniamy wartości
domyślnej, rzędu magnetyzacji, ProblemIR ani kwalifikacji CPU i GPU.
Dla `"linear"` i automatycznego rozpoznania afinicznego CAD nie ma prób
naprawy. Import gotowych siatek, brak CAD, topologia periodyczna, błąd
tożsamości węzłów i wadliwa topologia nie upoważniają do ponownego
siatkowania. Dotychczasowy walidator obejmuje każdą komórkę powietrza.

Po niepowodzeniu korekty wewnętrznej z równania {eq}`eq-tet10-projection`
wybieramy wszystkie komórki, dla których dolne ograniczenie
$\ell_e$ względnego wyznacznika z równania {eq}`eq-tet10-bernstein`
nie przekracza marginesu $\eta_e$. Obie wielkości są bezwymiarowe.
Znak ujemny w narożniku dowodzi lokalnego odwrócenia. Sam wynik
$\ell_e\le\eta_e$ wymaga poprawy siatki, lecz nie dowodzi odwrócenia.
Akceptacja nadal wymaga $\ell_e>\eta_e$ dla każdego elementu.
Nie przyjmujemy łagodniejszego warunku na podstawie próbek.

Niech $S$ będzie dodatnim diagonalnym przelicznikiem ze współrzędnych
modelu na metry, $s$ bezwymiarowym `Mesh.MeshSizeFactor`, a
$u_{\min},u_{\max}$ granicami Gmsh w jednostkach modelu przed mnożeniem
przez $s$. W modelach mikrometrowych $S=10^{-6}I$ m. W importowanym
CAD skale trzech osi mogą być różne. Obliczamy w jednostkach modelu

```{math}
:label: eq-occ-local-retry

\mathbf y_i=S^{-1}\mathbf x_i,\qquad
\mathbf c_e=\tfrac14\sum_{i=1}^4\mathbf y_i,\qquad
d_e=\max_{i<j}\|\mathbf y_i-\mathbf y_j\|,\qquad
u_e=\max\left(u_{\min},\tfrac12\min(u_{\max},d_e/s)\right).
```

Ograniczenia lokalne łączymy w niewielkie obszary przestrzenne. W obrębie
jednej grupy komórki mają zbliżone rozmiary. Promień kuli obejmuje
środki elementów i zapas co najmniej jednej ich średnicy. Dla każdej
kuli ustawiamy górny cel równy najmniejszemu $u_e$ w grupie. Kule są
wyłącznie polami rozmiaru. Nie dodają ani nie zastępują żadnej encji CAD.
Nie wyznaczają też krzywych przecięcia. Poza nimi obowiązuje poprzedni
cel. Przy górnych polach $U$, dolnych $L$ i lokalnych $B_k$ stosujemy

```{math}
:label: eq-occ-retry-sizing

u(\mathbf y)=\max\left(L(\mathbf y),\min\left(U(\mathbf y),
       B_1(\mathbf y),\ldots,B_q(\mathbf y)\right)\right).
```

Pozostawiamy aktywne globalne ograniczenia Gmsh i pola z wcześniejszych
prób. Gmsh dąży do zadanego rozmiaru. Poszczególne krawędzie mogą mieć inną długość. Przy ograniczeniach lokalnych lub braku postępu
uzyskanie dodatniego ograniczenia może być niemożliwe.

Każda próba usuwa tylko węzły i elementy za pomocą `model.mesh.clear()`.
Regenerujemy **całą zgodną siatkę** z lokalnie zmienionym polem na
niezmienionym modelu po operacjach boolowskich. Zachowujemy encje OCC,
grupy fizyczne oraz odniesienia wyborów. Po każdej próbie sprawdzamy
ich tożsamość i zestawy znaczników. Odczytujemy nowe identyfikatory
węzłów, zakresy komórek poszczególnych objętości i miary wyborów.
Pomiary odnoszące się do poprzedniego podziału tracą ważność. Przy
podnoszeniu rzędu w każdej próbie obowiązuje zerowy limit przesunięcia
punktów na wszystkich ścianach CAD i skokach znaczników.

Stosujemy najwyżej dwie ponowne generacje. Do jednej generacji dodajemy
najwyżej 512 lokalnych pól. Po regeneracji porównujemy liczbę komórek
z limitem $N_0+\max(N_0,4096)$ względem pierwszej siatki, przed ponownym
podniesieniem rzędu. Te limity ograniczają koszt ponownego siatkowania. Nie gwarantują maksymalnego RSS procesu Gmsh
podczas pojedynczego wywołania. Nie uruchamiamy ponownie tego samego
podziału przy niezmienionych komórkach bez możliwości poprawy.
Wyczerpanie prób lub zasobów, niemożliwe zmniejszenie rozmiaru,
algorytm niewspierający dodatkowych pól bądź utrata encji powodują
dokładną diagnostykę. Nie ma przejścia na prostą geometrię.

#### Pomiar odległości śladu od CAD

Dla elementu brzegowego przypisanego do konkretnej encji OCC $F$
korzystamy z jej identyfikatora oraz wspólnych punktów na krawędziach
gotowej siatki. Ograniczenie mapy {eq}`eq-tet10-map` do Line3 albo Tri6
daje dla próbki barycentrycznej $\lambda$ punkt $\mathbf p(\lambda)$ [m].
Dla krzywych próbkujemy $t=1/4,1/2,3/4$, dla trójkątów środek i trzy
permutacje $(1/2,1/4,1/4)$. Wartości poza węzłami wychwytują także
odchylenia interpolacji między dokładnie rzutowanymi węzłami.

```{math}
:label: eq-occ-sampled-gap

g_F=\max_{\lambda\in\Lambda_F}\left\|\mathbf p(\lambda)-
   S\Pi_F(S^{-1}\mathbf p(\lambda))\right\|_2 .
```

$\Pi_F$ oznacza rzut na wskazaną encję w układzie OCC. Weryfikujemy
kompletność i skończoność wyników oraz przynależność rzutów do przyciętej
encji. Dla niejednakowych skal wynik jest odległością od konkretnego
punktu CAD i daje górne oszacowanie minimalnej odległości **w tej
próbce**. Maksimum z próbek nie daje certyfikatu dla całej powierzchni,
grubości ani iniektywności. Przy jawnym limicie w metrach nie wolno
potwierdzić dokładności, jeśli porównanie jest nierozstrzygnięte. Nie
wyprowadzamy uniwersalnego progu z nieznanej lokalnej grubości powłoki.

Wewnętrzny limit `tolerance_m` dotyczy tylko próbek. Bez niego
publikujemy w zdarzeniach postępu maksimum dla każdego wymiaru,
liczność próbek, numer encji oraz numer elementu. Dla jawnego limitu
wymagamy $g_F+\delta\le\mathrm{tolerance\_m}$, gdzie
$\delta=\max(\max S_{ii}\,\mathrm{Geometry.Tolerance},
64\epsilon_{64}\max_{j,k}|x_{jk}|)$ w metrach. To kontrola rozdzielczości
arytmetyki i żądanej tolerancji generatora. Nie dowodzi dokładności
wewnętrznej reprezentacji importowanego CAD. Próbki liczymy partiami
do 4096 elementów tej samej encji. Koszt projekcji w OCC rośnie z liczbą
próbek i zależy od stopnia komplikacji powierzchni, zwłaszcza splajnów.

#### Źródła i walidacja

- [Gmsh API, model](https://gmsh.info/doc/texinfo/gmsh.html#Namespace-gmsh_002fmodel)
  opisuje rzuty i ograniczenie ich dziedziny przez `isInside`.
  [Operacje na siatce](https://gmsh.info/doc/texinfo/gmsh.html#Namespace-gmsh_002fmodel_002fmesh)
  rozdzielają usuwanie topologii siatki i modyfikację modelu.
- Dla łuku o promieniu 2,525 µm, cięciwie 1 µm i strzałce
  0,05 µm odchyłka w połowie jest zerowa, lecz w ćwiartkach
  $|2{,}525-\sqrt{0{,}25^2+2{,}5125^2}|$ µm wynosi
  0,09282349 nm. W trójkącie o wierzchołkach na płaszczyźnie
  i jednym węźle krawędzi odsuniętym o 50 nm największa odchyłka
  w wybranych próbkach wewnętrznych wynosi 25 nm. To celowy przykład
  ograniczenia maksimum próbkowanego.
- Wymagane sprawdzenia obejmują zmianę rozmiaru i numeracji w kolejnej
  próbie, zachowanie znaczników i pól dolnych, jednoznaczną odmowę po
  osiągnięciu limitu, wadliwe rzuty oraz okrąg i powierzchnię o znanej
  odchyłce w metrach. Niezależny test z Gmsh ma wymusić odrzucenie
  pierwszej siatki przy niezmienionym CAD materiału i powietrza.
- Dane testowe i status wykonania trzeba rozdzielić od walidacji fizyki
  relaksacji lub odpowiedzi częstotliwościowej.

| Symbol | Znaczenie | SI |
|---|---|---|
| $S$ | Skala osi względem współrzędnych modelu | m |
| $s$ | Mnożnik wielkości elementu w Gmsh | 1 |
| $\mathbf x_i$ | Położenie fizyczne narożnika | m |
| $\mathbf y_i$ | Narożnik w układzie modelu | 1 |
| $\mathbf c_e$ | Średnia współrzędnych narożników w modelu | 1 |
| $d_e$ | Średnica czworościanu w układzie modelu | 1 |
| $u_e$ | Lokalny cel kolejnej próby w modelu | 1 |
| $u_{\min}$ | Minimalny cel przed przeskalowaniem | 1 |
| $u_{\max}$ | Maksymalny cel przed przeskalowaniem | 1 |
| $L$ | Pole ograniczeń dolnych w modelu | 1 |
| $U$ | Pole ograniczeń górnych w modelu | 1 |
| $B_j$ | Lokalne pole wielkości dla grupy elementów | 1 |
| $u$ | Łączne pole wielkości w układzie modelu | 1 |
| $g_F$ | Największa odległość w zbadanym zbiorze próbek | m |
| $\Lambda_F$ | Próbki barycentryczne przypisane do encji | 1 |
| $\mathbf p$ | Punkt na odwzorowanej krawędzi lub ścianie | m |
| $\Pi_F$ | Rzut na encję we współrzędnych modelu | 1 |

### Raport odwzorowania geometrycznego po Build

Ta część uzupełnia notę o dyskretyzacji siatki FEM. Opisuje geometrię zrealizowaną po ostatnim przyjętym kroku generatora. Nie zmienia zamówionego trybu `geometry_order`, rzędu magnetyzacji, przyjęcia przez solver ani zasad kwalifikacji materiałów. Raport dotyczy całej wspólnej siatki wraz z powietrzem.

#### Co mierzy generator

Liczbę prób dla jednej realizacji OCC liczymy od pierwszej siatki Tet4. Każda ponowna lokalna generacja po odrzuceniu Tet10 powiększa ją o jeden. Próbki CAD pochodzą tylko z przyjętej siatki i z bieżącego modelu OCC. Dla odzyskanej geometrii bez historii generacji liczba prób lub wynik próbkowania mogą być niedostępne. Nie zastępujemy ich zerem. Rząd 2 oznacza zapis pełnego odwzorowania z punktami krawędzi Tet10. Rząd 1 oznacza geometrię Tet4 z liniowymi krawędziami, także gdy pole magnetyzacji jest kwadratowe.

Stosujemy osobne zbiory próbek $P_d$ dla krawędzi $d=1$ i powierzchni $d=2$. Dla punktu $p$ o położeniu $x_p$ w metrach, wyniku zwróconego przez rzutowanie na przypisaną encję $c_p$ w metrach i wektora przeliczenia jednostek $s$ z układu OCC na metry podajemy

```{math}
:label: occ-report-sample-estimate

\begin{aligned}
N_d &= |P_d|,\qquad
D_d = \max_{p\in P_d}\|x_p-c_p\|_2,\\
u&=\max\bigl(\tau_{\mathrm{OCC}}\max_j s_j,\;
64\epsilon_{64}\max_{a,j}|X_{a,j}|\bigr),\qquad U_d=D_d+u .
\end{aligned}
```

$N_d$ to liczba próbek, $X_{a,j}$ to składowe współrzędnych narożników w metrach, $\tau_{\mathrm{OCC}}$ to wartość `Geometry.Tolerance` w jednostkach CAD, $\epsilon_{64}$ to precyzja maszynowa FP64. $D_d,u,U_d$ podajemy w metrach. $U_d$ jest szacunkiem dla badanych punktów po dodaniu rozdzielczości użytej przy sprawdzeniu tolerancji. Przy skalowaniu anizotropowym rzut OCC odbywa się w jednostkach modelu. Najbliższy punkt w tej metryce nie musi być najbliższym w SI. Próbkowanie jest jednostronne i skończone. Nie daje ograniczenia błędu Hausdorffa całej powierzchni, dokładności grubości powłoki ani odwzorowania styku pomiędzy próbkami.

#### Ograniczenie lokalnego jakobianu

Dla mapy kwadratowej z sympleksu odniesienia do elementu $K$ wyznacznik jakobianu jest wielomianem stopnia co najwyżej trzy. Niech $b_{K,r}$ będą jego współczynnikami w bazie Bernsteina, a $J_K^0$ jakobianem liniowym wyznaczonym z narożników. Istniejący warunek wymaga dodatniego $\det J_K^0$ oraz $l_K>\rho_K$ dla każdego $K$, gdzie $\rho_K$ jest bezwymiarowym marginesem numerycznym obliczonym przez `tet10_quality`. W raporcie uwzględniamy ten margines.

```{math}
:label: occ-report-minimum-jacobian

\begin{aligned}
l_K &= \min_r b_{K,r}/\det J_K^0,\qquad
l_*=\min_K(l_K-\rho_K),\\
L_* &= \min_K \bigl[(l_K-\rho_K)\det J_K^0\bigr].
\end{aligned}
```

$l_*$ jest bezwymiarowe, $L_*$ ma jednostkę $\mathrm{m^3}$. Niezależne minima mogą pochodzić z różnych komórek. Dla Tet4 ograniczenie wyznacznika pochodzi bezpośrednio z dodatniej orientacji liniowego elementu. Nie publikujemy dodatniego wyniku przy wykryciu nieprawidłowej wartości. To numeryczna kontrola lokalnej regularności, bez dowodu przedziałowego i bez gwarancji globalnej różnowartościowości.

#### Zapis i odczyt

Dla Tet10 pole `geometry_diagnostics.relative_det_j_by_marker` zawiera osobny wpis dla każdego końcowego markera, również powietrza. Kluczem jest dziesiętny zapis markera. Pole `element_count` podaje liczbę komórek. Pola `min`, `p05` i `median` opisują rozkład bezwymiarowej dolnej granicy $l_K-\rho_K$ we wszystkich komórkach tej domeny. Każda komórka ma tę samą wagę. Percentyle liczymy z interpolacją liniową między kolejnymi uporządkowanymi wartościami, od pierwszej dla 0% do ostatniej dla 100%. Minimum spośród minimów domen musi zgadzać się z $l_*$. Zmiana markerów wymaga nowej redukcji. Raport nie przenosi numerów komórek, więc permutacja elementów przy pakowaniu zachowująca ich markery nie zmienia statystyk. Dane te nie zastępują mapy jakości, certyfikatu całej siatki ani kontroli zbieżności rozwiązania.

Python DSL → ProblemIR → wspólny generator OCC → ostatnia przyjęta `MeshData` → `mesh_statistics.geometry_diagnostics` → `FemSharedDomainBuildReportIR.mesh_statistics` → istniejący zasób semantyki lub raportu wspólnej domeny → Inspector siatki. Do JSON nie dokładamy współrzędnych, tablic jakości, list komórek ani próbek. Liczby komórek pobieramy z obecnych `mesh_statistics.scopes[].element_count` po ostatecznej klasyfikacji markerów. Marker 0 obejmuje powietrze. Suma liczb dla wszystkich markerów musi odpowiadać globalnej liczbie komórek.

Realizacje FDM CPU i FDM GPU nie korzystają z tej diagnostyki. Dla FEM CPU i FEM GPU raport dotyczy przygotowania geometrii. Dostępność raportu nie potwierdza wykonania któregokolwiek backendu. Starsze raporty bez rozszerzenia mają zachować dotychczasowe zachowanie. Testy obejmują ponowienie po odrzuceniu, rozdzielczość w SI, zanik próbek po zmianie geometrii, odtworzenie zachowanego raportu, zgodność markerów, dane niepełne i widok w Inspectorze.


| Symbol | Znaczenie w tej części | Jednostka SI |
|---|---|---|
| $d,P_d,N_d$ | Wymiar, zbiór punktów kontrolnych i ich liczba | $1$ |
| $x_p,c_p,X_{a,j}$ | Próbka, rzut na CAD, współrzędna węzła | $\mathrm{m}$ |
| $D_d,u,U_d$ | Największa odległość próbki, rozdzielczość i ich suma | $\mathrm{m}$ |
| $\tau_{\mathrm{OCC}},\epsilon_{64}$ | Tolerancja w jednostkach modelu i precyzja maszyny | $1$ |
| $s_j$ | Przelicznik współrzędnych modelu na metry | $\mathrm{m}$ |
| $l_K,l_*,\rho_K$ | Względne ograniczenia oraz margines obliczeń | $1$ |
| $b_{K,r},\det J_K^0,L_*$ | Współczynnik Bernsteina, liniowy wyznacznik i ograniczenie globalne | $\mathrm{m^3}$ |

### Odczyt stanu P2 i odpowiedzi wymuszonej na siatce zakrzywionej

**Zakres.** W Pythonie i w IR wybór kwadratowej geometrii Tet4
(`MeshIR.quadratic_geometry`) jest niezależny od wyboru bazy Bernsteina
dla magnetyzacji (`is_p2_magnetization()`). Położenie w połowie parametru
krawędzi wyznacza mapa geometryczna Lagrange’a w metrach. Nie zastępujemy
tego punktu środkiem cięciwy. Dla pary wierzchołków $a<b$ i współczynnika
$u_{ab}$ w numeracji MFEM przy $0\leq t\leq 1$ otrzymujemy

```{math}
:label: eq-playback-bernstein-trace

u_{|ab}(t)=(1-t)^2u_a+2t(1-t)u_{ab}+t^2u_b,\qquad
u_{|ab}(1/2)=\tfrac14u_a+\tfrac12u_{ab}+\tfrac14u_b.
```

Dla stanu statycznego $u=\mathbf m$ jest bezwymiarowe. Pełny stan zachowuje
ograniczenie jednostkowe współczynników aktywnych i zera w powietrzu.
Rzut do wyświetlenia pozostaje bez ponownej normalizacji. Dla RF
$u=\delta\widetilde{\mathbf m}$ jest zespolone, bezwymiarowe, w osiach
globalnych. Dla każdej składowej po ewaluacji śladu obliczamy

```{math}
:label: eq-playback-bernstein-phase

A=|u|,\qquad \phi=\operatorname{atan2}(\Im u,\Re u),\qquad
u_\theta=\Re u\cos\theta-\Im u\sin\theta .
```

Fazy i parametr animacji $\theta$ podajemy w radianach. Przy $A=0$
faza nie ma interpretacji fizycznej. Interpolowanie samych faz, modułów
lub kolorów gubi interferencję. Wizualizacja przedstawia próbki pola na wierzchołkach
i w środkach parametrycznych krawędzi. Między próbkami pozostaje
przybliżenie powierzchni i pola na podtrójkątach.

**Zapis i dowód kolejności.** Zapis stanu zawiera pełne $V+E$ współczynników
oraz `p2_magnetization` z maską i skrótem mapy. Dla punktu RF są to
pary rzeczywista–urojona XYZ w aktywnym podzbiorze, deskryptor i mapa
`input/magnetic_node_indices.u64le`. Skrót `map_sha256` stanu
lub `p2_map_sha256` punktu i wejścia opisuje konkatenację par
$(a,b)$ zapisanych jako u32 LE w kolejności globalnych stopni MFEM $d-V$.
Pełna lista par nie jest obecnie zapisywana. Z tej samej siatki odtwarzamy
ją przez `p2_magnetization_space`. Wymagamy zgodnego skrótu, liczników,
generacji, topologii i uporządkowanego nośnika. Każda aktywna krawędź
musi mieć oba aktywne końce. Dwa aktywne końce nie dowodzą aktywności
krawędzi. Brak danych, różna numeracja MFEM albo niezgodność domeny
nie uprawniają do przypisania skrótu do samodzielnie posortowanej tabeli.
CAS, dane restartu i współczynniki solvera pozostają bez zmian.

**Transport.** Wariant binarny wybiera jawne żądanie
`Prefer: fullmag-p2-midpoints-v1`. W odpowiedzi ze zweryfikowanym
śladem FMVP v3 dla Study lub v5 dla RF zakres
`bernstein_p2_midpoints_v1` niesie `scope_id` równy skrótowi MFEM.
`explicit_node_indices` wskazują aktywne próbki w porządku rosnącym,
najpierw wierzchołki, potem $V+i$ według leksykograficznej tabeli
krawędzi FMMT v3. Rozmiar siatki FMVP opisuje liczbę przesłanych próbek.
FMMT, FMSP, zapisany licznik wierzchołków, generacje, formaty FMVP
i trasy v2 pozostają bez zmian. Rozróżnienie wariantów wymaga
`Vary: Prefer` i osobnych ETag. Bez preferencji pozostają dane
wierzchołkowe. Wariant wyłącznie wierzchołkowy powinien być widoczny
w opisie wizualizacji. Odrzucamy niezgodność tożsamości albo nośnika.
Brak możliwości ustalenia mapy nie może dać pozornie pełnego P2.

**Bramki.** Dla syntetycznego śladu z zerami na wierzchołkach i wartością
2 na krawędzi oczekujemy 1. Ten test dotyczy operatora lub RF. Stan statyczny wymaga współczynników jednostkowych. Dla stanu z $\mathbf m_a=\mathbf m_b=(1,0,0)$ i
$\mathbf m_{ab}=(0,1,0)$ wymagamy $(1/2,1/2,0)$. Dla
$u_a=u_b=-1$ oraz $u_{ab}=1+2i$ wymagamy $i$, czyli $A=1$,
$\phi=\pi/2$ i $u_{\pi/2}=-1$. Testy muszą wykryć pomylenie obu
porządków, podmianę skrótu i pominięcie aktywnego końca. Osobno
kwalifikujemy odczyt faktycznego zapisu w środowisku MFEM, klienta
binarnego, WebGL i zgodność wyników fizycznych.


| Symbol | Znaczenie | SI |
|---|---|---|
| $u_a$ | Wartość na pierwszym końcu krawędzi | 1 |
| $u_b$ | Wartość na drugim końcu krawędzi | 1 |
| $u_{ab}$ | Współczynnik Bernsteina krawędzi | 1 |
| $u$ | Składowa magnetyzacji lub jej odpowiedzi | 1 |
| $t$ | Parametr krawędzi | 1 |
| $A$ | Moduł zespolonej składowej | 1 |
| $\phi$ | Faza zespolonej składowej | rad |
| $\theta$ | Przesunięcie fazowe animacji | rad |
| $u_\theta$ | Rzut na chwilową składową rzeczywistą | 1 |

### Transport operatora wymiany do CUDA przy geometrii kwadratowej

Jest to opis weryfikacji operatora. Publiczny Solve FEM GPU z geometrią drugiego rzędu nadal wymaga osobnego dopuszczenia. Obowiązują warunki dodatniości mapy i zbieżności kwadratury z noty 0100. Zbiór $\mathcal M$ obejmuje komórki magnetyczne wybrane maską fizyki.

Niech $F_K$ będzie wspólną mapą Lagrange'a drugiego stopnia, $J_K$ jej macierzą pochodnych w układzie odniesienia, $d_K=\det J_K>0$. Przyjmujemy magnetyzację w liniowej lub kwadratowej bazie Bernsteina $B_i$ i masę skupioną. Dla skalarnych stałych lub materiałów DG0 definiujemy

```{math}
:label: eq-mapped-gpu-measures

\begin{aligned}
 V_i &=\sum_{K\in\mathcal M}\int_{\widehat K} B_i\,d_K\,d\hat x,
 & W_i &=\sum_{K\in\mathcal M} M_{s,K}\int_{\widehat K} B_i\,d_K\,d\hat x,\\
 S_{ij}&=\sum_{K\in\mathcal M} A_K\int_{\widehat K}
 (J_K^{-T}\widehat\nabla B_i)\cdot(J_K^{-T}\widehat\nabla B_j)\,d_K\,d\hat x .
\end{aligned}
```

Współrzędne geometrii są w metrach, $V_i$ w $\mathrm{m^3}$, $M_{s,K}$ w $\mathrm{A/m}$, $W_i$ w $\mathrm{A\,m^2}$, $A_K$ w $\mathrm{J/m}$, $S_{ij}$ w dżulach. Sterowania na granicy dwóch magnesów zbierają niezależne wkłady sąsiadujących komórek. Dla powietrza wkład wynosi zero. Na aktywnych sterowaniach $V_i,W_i>0$, oba muszą znikać na nieaktywnych.

Dla pola jednorodnego $\mathbf H_0$ w $\mathrm{A/m}$ i bezwymiarowych współczynników $\mathbf m_i$ zachodzi

```{math}
:label: eq-mapped-gpu-field

\begin{aligned}
 \mathbf H_{\mathrm{ex},i}
 &= -\frac{2}{\mu_0 W_i}\sum_{j\ne i} S_{ij}(\mathbf m_j-\mathbf m_i),\\
 E_{\mathrm{ex}} &= -\frac12\sum_{i,j:i\ne j} S_{ij}\|\mathbf m_j-\mathbf m_i\|^2,\\
 E_Z&=-\mu_0\sum_i W_i\,\mathbf m_i\cdot\mathbf H_0.
\end{aligned}
```

Zerowe sumy wierszy i symetria $S$ wynikają z podziału jedności i naturalnego warunku brzegowego. Dlatego wymiana używa różnic i symetrycznych współczynników pozadiagonalnych CSR. Pole ma jednostkę $\mathrm{A/m}$, energie są w dżulach. Na nieaktywnym sterowaniu pole wynosi zero bez dzielenia. Iloraz $W_i/V_i$ odtwarza czynnik w już istniejących jądrach CUDA mnożących $M_{s,i}$ przez $V_i$. Dotyczy wyłącznie powyższych operacji. Nie wolno użyć ilorazu do rekonstrukcji skoku $A_K$, źródła Poissona lub lokalnej gęstości energii na granicy materiałów.

#### Warunki transportu i granice zakresu

W Pythonie `study.fem_geometry_order` oraz `study.fem_magnetization_order` oznaczają niezależne wybory. W ProblemIR `mesh.quadratic_geometry.edges` i `mesh.quadratic_geometry.points_m` definiują geometrię. Pole `fe_order` w planie wyznacza przestrzeń magnetyzacji. Dla `Zeeman(B=...)` przeliczenie w modelu do $\mathbf H_0$ dzieli indukcję w teslach przez $\mu_0$. Wewnętrzna weryfikacja nie dodaje pola DSL, ABI, opcji uruchamiania ani zgody na zmianę urządzenia.

MFEM najpierw składa macierze FP64 na hoście z pełną mapą geometrii. Funkcja `initialize_exchange_operator_mfem` w `backends/fem/cpu/mfem/interactions/exchange_operator.cpp` wylicza $S,V$, a `compute_ms_weighted_nodal_mass` w `core/fem_material_runtime.cpp` zwraca $W$. Dla P2 wymagana jest rzeczywista numeracja stopni swobody MFEM na krawędziach. Liczba sterowań to liczba wierzchołków plus liczba krawędzi. Przed przekazaniem wymagamy zgodności klucza złożonego operatora z geometrią, topologią, rzędem, maską i materiałem. Do CUDA trafia wynik całkowania. Surowe współrzędne dziesięciu punktów nie są potrzebne przy mnożeniu macierzowym.

Osobny, wewnętrzny stan CUDA przechowuje tylko operator, miary, maskę, dane pól i pamięć redukcji. Kryterium dotyczy rzeczywistych wywołań `gpu_rk_compute_legacy_sparse_exchange`, `fullmag_cuda_legacy_sparse_exchange_energy_blocks` i `fullmag_cuda_external_energy_blocks`. Przy braku CUDA, niepoprawnych miarach, utracie złożenia lub zmianie geometrii przed publikacją należy odrzucić próbę. Montaż na hoście jest częścią procedury przygotowania operatora. Obliczenie pola i redukcje energii mają odbywać się na urządzeniu.

| Realizacja | Zakres |
| --- | --- |
| FEM GPU | Test wewnętrzny dwóch operatorów FP64. Brak kwalifikacji pełnego przebiegu, rozwiązania czasowego, relaksacji ani odpowiedzi RF. |
| FEM CPU | Źródło zatwierdzonego złożenia MFEM, bez zmiany toru wykonania. |
| FDM CPU | Metoda nie korzysta z mapy Tet10. |
| FDM GPU | Metoda nie korzysta z mapy Tet10. |

Droga GPU dla Zhang–Li pobiera wyłącznie współrzędne narożników. Projektor potencjału, identyfikacja geometrii w pamięci podręcznej Poissona, DMI, anizotropia, mechanika, współczynniki cieplne, operacje periodyczne i redukcje po obiektach wymagają oddzielnych dowodów. Utrzymujemy blokadę startu produkcyjnego GPU, również dla magnetyzacji P1 na geometrii kwadratowej. Deklaracja P2 dla pola sama nie ustawia geometrii.

#### Niezależny wzorzec analityczny

Dwa czworościany po przeciwnych stronach wspólnej ściany mają mapę $F_\pm=h(\xi(1+c\eta),\eta,\pm\zeta)$ dla $c=4/5$ i $h=12\,\mathrm{nm}$. W dolnej komórce zamieniamy lokalną kolejność narożników dla dodatniej orientacji. Współrzędne odniesienia w równaniach odnoszą się do globalnych osi, więc miara obu komórek wynosi $h^3(1+c\eta)$. Niech $p\in\{1,2\}$, $\alpha$ będzie lokalnym wielowskaźnikiem funkcji Bernsteina, $\alpha_y$ dotyczy narożnika na osi $y$, $\alpha_t$ wierzchołka poza wspólną ścianą, a $\alpha_0$ początku układu. Dla $u=z/h$ udział pojedynczej komórki o znaku $\sigma=\pm1$ wynosi

```{math}
:label: eq-mapped-gpu-oracle

\begin{aligned}
 V_{\alpha,K} &= h^3 \frac{p!}{(p+3)!}\left(1+c\frac{1+\alpha_y}{p+4}\right),\\
 (Su)_{\alpha,K} &= \sigma A_K h\frac{p!}{(p+2)!}
 \left(1+c\frac{1+\alpha_y}{p+3}\right)
 \left(\mathbf1_{\alpha_t>0}-\mathbf1_{\alpha_0>0}\right).
\end{aligned}
```

To wynika z całkowania jednomianów po sympleksie i różniczkowania $B_\alpha$ wzdłuż $\zeta$. Objętość wynosi $h^3/5$, pierwszy moment $u$ wynosi $\sigma h^3(1/24+c/120)$, a energia $u^\top S u$ wynosi $A_K h/5$ na komórkę magnetyczną. Liniowa próba $\mathbf m=(u,2u,1-u)$ bada wszystkie trzy osie operatora, więc energia wymiany jest sześć razy większa. To wektor testowy operatora. Fizyczna magnetyzacja w symulacji wymaga jednostkowej normy współczynników. Jednostkowy stały stan musi dać zerowe pole i energię wymiany.

Do kwalifikacji wymagamy testu CUDA na rzeczywistym urządzeniu dla P1 i P2 z jednym materiałem i powietrzem, dwiema różnymi domenami DG0, wspólnymi krawędziami, zgodnością $V,W,\mathbf H_\mathrm{ex},E_\mathrm{ex},E_Z$, odmową błędnych danych i zachowaniem blokady wykonania pełnego etapu. Niezależnie trzeba sprawdzić pamięć i błędy CUDA, stan bez karty, odświeżanie geometrii oraz brak przesyłania buforów podczas mnożenia. Sprawdzenie wzoru analitycznego nie kwalifikuje GPU.


| Symbol | Znaczenie w tej części | Jednostka SI |
|---|---|---|
| $F_K,J_K$ | Mapa fizyczna i jej pochodna | $\mathrm{m}$ |
| $d_K,V_i$ | Wyznacznik i objętość przypisana współczynnikowi | $\mathrm{m^3}$ |
| $B_i,p,\alpha,\widehat K$ | Baza, rząd, wielowskaźnik i dziedzina odniesienia | $1$ |
| $M_{s,K},\mathbf H_0,\mathbf H_{\mathrm{ex},i}$ | Magnetyzacja nasycenia oraz pola | $\mathrm{A/m}$ |
| $W_i$ | Moment przypisany współczynnikowi | $\mathrm{A\,m^2}$ |
| $S_{ij},E_{\mathrm{ex}},E_Z$ | Wpis macierzy wymiany i energie | $\mathrm{J}$ |
| $A_K$ | Stała wymiany | $\mathrm{J/m}$ |
| $\mu_0$ | Przenikalność próżni | $\mathrm{N/A^2}$ |
| $\mathbf m_i,u,c,\sigma$ | Zredukowana magnetyzacja, funkcja testowa, deformacja i znak | $1$ |
| $h$ | Skala modelu kontrolnego | $\mathrm{m}$ |

#### Objętość zakrzywionych komórek i liczba ścian zewnętrznych

Wspólna siatka FEM korzysta z tej samej mapy geometrycznej dla P1 i P2 magnetyzacji. W raporcie po Build, w statystykach domen i regionów oraz przy wyborze przedziału histogramu potrzebna jest miara rzeczywistej komórki dyskretnej. Objętość analitycznej bryły CAD może się różnić. Dla Tet10 rozwijamy wyznacznik jakobianu w bazie Bernsteina stopnia trzeciego, tak jak przy kontroli regularności. Całka z każdej z 20 funkcji tej bazy po standardowym czworościanie odniesienia wynosi $1/120$.

```{math}
:label: occ-report-curved-measures

\begin{aligned}
V_K &= \int_{\widehat K} \det J_K(\xi)\,\mathrm d\xi
     = \frac{1}{120}\sum_{r=1}^{20} b_{K,r},\\
V_D &= \sum_{K\in D} V_K,\qquad
h_K = \left(6\sqrt{2}\,V_K\right)^{1/3}.
\end{aligned}
```

$V_K,V_D,b_{K,r}$ mają jednostkę $\mathrm{m^3}$, a $h_K$ oznacza długość boku czworościanu foremnego o tej samej objętości w metrach. Zbiór $D$ wybiera komórki po końcowym przypisaniu markerów. Wspólna ściana nie wnosi dodatkowej objętości. Wymagamy dodatniości wyznacznika z marginesem jak powyżej. Błąd orientacji lub brak punktu krawędzi unieważnia wyznaczenie miary. W przypadku liniowym pozostaje dotychczasowe $V_K=|\det J_K^0|/6$ wraz z osobną kontrolą orientacji.

W raporcie siatki czworościennej zliczamy każdą oznaczoną ścianę zewnętrzną $\Gamma_{\mathrm{out}}$ raz, na podstawie pojedynczej incydencji z komórką całego obszaru. Do identyfikacji służy uporządkowana trójka identyfikatorów narożników. Ściana wspólna dla dwóch komórek liczy się do granic odpowiednich domen, a w przypadku różnych markerów także do statystyki interfejsów. Nie powiększa liczby ścian zewnętrznych. Liczność jest bezwymiarowa. Raport Tet10 nie publikuje miary pola powierzchni. Jej wyznaczenie wymagałoby całkowania normy iloczynu wektorowego pochodnych mapy powierzchniowej. Długości krawędzi w rozkładzie rozmiarów są długościami cięciw w metrach. Wskaźniki SICN i gamma dla narożników oraz ich rozkłady nie są dowodem regularności mapy kwadratowej.

Python DSL zachowuje dotychczasowy wybór `geometry_order`. W `MeshData.statistics_ir` dane z `tet10_quality` zasilają `mesh_statistics.global.volume`, `scopes[].volume`, rozmiary równoważne i histogramy. Wartość `definition = quadratic_tet10_jacobian_integral` oznacza całkę z wyznacznika. Pole `boundary:gamma_out` zawiera liczbę wyłącznie ścian zewnętrznych. Statystyki odczytane ze starych raportów dla czworościanów liniowych zachowują poprzednią definicję. Do JSON nie dochodzi żadna tablica komórek. Odtworzenie statystyk na żądanie z geometrii oraz podzbiór komórek w API wykorzystują tę samą definicję. Przygotowanie miar dla FEM CPU i FEM GPU nie zmienia wag solvera ani jego kwalifikacji. FDM CPU i FDM GPU nie korzystają z tych wielkości.

Dla $F_K(\xi,\eta,\zeta)=h(\xi(1+0{,}8\eta),\eta,\zeta)$ obowiązuje $V_K=h^3/5$. Testy obejmują zmianę skali, zamianę kierunku trójkąta, dwa czworościany we wspólnej domenie, rozkłady rozmiarów oraz niekompletną mapę krawędzi. Wymagana względna różnica objętości do $10^{-12}$ względem rozwiązania analitycznego lub niezależnej całki powierzchniowej na tej samej siatce. Liczby ścian i komórek muszą być identyczne. Dodatkowe wzorce kontrolne to mała kula o objętości niklu $1{,}371348588959331\cdot10^{-23}\,\mathrm{m^3}$ oraz wycinek powłoki o objętości $1{,}979184041497888\cdot10^{-22}\,\mathrm{m^3}$. Pierwszy ma 20 ścian zewnętrznych i 20 ścian styku, a drugi 156 i 28. Są to miary dyskretnych siatek o 140 i 270 komórkach, bez wnioskowania o błędzie względem CAD.



| Symbol | Znaczenie w tej części | Jednostka SI |
|---|---|---|
| $V_K$ | Objętość komórki po odwzorowaniu | $\mathrm{m^3}$ |
| $V_D$ | Objętość domeny po przypisaniu markerów | $\mathrm{m^3}$ |
| $b_{K,r}$ | Współczynnik Bernsteina wyznacznika | $\mathrm{m^3}$ |
| $h_K$ | Długość boku czworościanu foremnego o tej samej objętości | $\mathrm{m}$ |
| $J_K$ | Jakobian mapy ze współrzędnych odniesienia do fizycznych | $\mathrm{m}$ |
| $\xi$ | Współrzędne na czworościanie odniesienia | $1$ |
| $D$ | Zbiór indeksów komórek domeny | $1$ |
| $\widehat K$ | Czworościan odniesienia | $1$ |

Dla jednego dodatniego markera w powietrzu sprawdzamy ten sam kontrakt przy
stałych $M_s$ i $A$, bez tworzenia zastępczych pól komórkowych. Dla każdej
aktywnej funkcji kształtu obowiązuje $W_i=M_s V_i$. Współczynniki bez
podparcia w materiale muszą być dokładnie zerowe. Niepełny opis DG0
jest błędem. Ponowne przekazanie zaakceptowanego stanu nie może zmieniać
normy jego współczynników. Nowy pomiar na uchwycie RF obejmuje także
sprawdzenie zgodności wymiany z noty 0700.

Test `curved_cpu_admission_contract` obejmuje też jeden materiał na ostatnim
z 13 czworościanów, pole 0,7734693876390623 T pod kątem 45°, magnetyzację
nasycenia 400 kA/m i stałą wymiany 8 pJ/m. Kontrolą jest rozwiązanie gęste
przy jednorodnym warunku Dirichleta i dziesięciu korektach Newtona
na przestrzeni stycznej. Ocenie podlegają obie miary w każdym węźle,
energia całkowita i zmiana momentu po oddzielnym zaburzeniu pola, obu
stałych materiałowych i warunku brzegowego. Ocena wymaga rzeczywistego
wykonania testu. Dane odniesienia nie są pomiarem z solvera natywnego.

#### Świeżość oszacowania błędu przy przekazaniu DG0

Uzupełnienie równania `mapped-dg0-static-residual` w nocie 0100. FEM CPU oblicza moment i jego górną granicę dla tego samego stanu P1 albo P2 na wspólnej geometrii Q2 z powietrzem. Przed wyznaczeniem pola unieważnia poprzednią normę reszty i na czas pomiaru żąda jej wyznaczenia przez solver Poissona. Dla $G\succeq D>0$ i $\rho=\|Q\mathbf m-G\hat\phi\|_{D^{-1}}$ w $\mathrm{A\sqrt{m}}$ obowiązuje dotychczasowe $T_\mathrm{upper}\leq0{,}003\,\mathrm{A/m}$. Nieskończone, nieokreślone lub niedostępne $\rho$ wyklucza wydanie pomiaru. Nie wolno wykorzystać wartości z wcześniejszego stanu ani z rozwiązania stycznego.

Po powodzeniu i po błędzie przywracamy wcześniejsze żądanie normy. Pozostałe obliczenia nie ponoszą dodatkowego kosztu. Pomiar nie wykonuje kroku PG-BB i nie zmienia współczynników ani tolerancji. Kontrakt Python → ProblemIR → FEM CPU pozostaje bez zmian. Zmiana obejmuje wyłącznie FEM CPU.

W `backends/fem/cpu/mfem/` zakres żądania wyznacza `interactions/demag_poisson_runtime.hpp` (`ScopedPoissonErrorNorm`). Pomiar `relaxation/direct_energy_increment.cpp` (`mapped_dg0_stationarity`) korzysta z mechanizmu używanego przez `relaxation/relaxation_math.cpp` (`fresh_line_search_snapshot`). Publikację normy realizuje `interactions/demag_poisson_hypre.cpp` (`solve_demag_poisson_hypre`). Test `backends/fem/tests/mesh_space_preparation_contract.cpp` (`curved_cpu_admission_contract`) wymaga dla obu rzędów zgodności pomiaru z rozwiązaniem gęstym, świeżego rozwiązania, przywrócenia żądania w obu stanach i odmowy przy utracie $D^{-1}$. Sprawdzenie operatora w zarządzanym teście natywnym pozostaje niezależne od analizy źródeł i obliczeń gęstych.

### Reguła lokalna i przedział przejścia

Dla statycznej siatki FEM CPU i GPU użytkownik wybiera zbiór $S$ w układzie świata
albo obiektu. Niech $d$ będzie nieujemną odległością od $S$ w metrach, $h_0$
lokalnym maksimum, $b$ rozmiarem tła i $t$ szerokością przejścia w metrach.
Wewnątrz obowiązuje $h_0$. Dla $0<d<t$ wkład do ograniczeń górnych wynosi

```{math}
:label: eq-local-transition
h_S = h_0+(\max(b,h_0)-h_0)d/t .
```

Poza zasięgiem wkład jest neutralny.
Dla jednakowych kul w jednej regule minimum ich pól można obliczyć
z odległości do najbliższego środka. Wynika to z monotoniczności powyższej
funkcji odległości. W OCC grupujemy co najmniej osiem trafień o tym samym
promieniu, ograniczeniu do objętości, celu, tle i przejściu. Po fragmentacji
tworzymy pomocnicze punkty dla pola Gmsh `Distance`. Pierwszy próg leży na
promieniu kuli, drugi na promieniu powiększonym o przejście. Pomijamy
wykluczenia, a odmienne wartości nadpisane obsługujemy oddzielnie. Pomocnicze
punkty nie są osadzane w objętości, nie wyznaczają Airboxu ani stopni swobody.
Trafienia mogą współdzielić identyfikator pola generatora. Każde zachowuje
własny identyfikator wyboru, pomiar i pozycję w raporcie.
Przy $t=0$ granica jest skokowa. Wynikające długości krawędzi mierzy się po
budowie, ponieważ pole rozmiaru jest celem generatora. Korekta jakości
wykorzystuje sześcian wokół centroidu, o boku $4\bar l$ i celu $\bar l/2$,
gdzie $\bar l$ to średnia długość krawędzi. Wybór elementu zachowuje numer
wyłącznie w pochodzeniu propozycji. Współrzędne reguły pozostają w metrach.

Wpis `LocalRule` w `per_geometry.size_fields` przenosi tożsamość reguły,
nazwę, układ, selektor, wyłączenia, rozmiar i przejście. DSL i Inspector
zachowują go przy eksporcie. Każda realizacja rozwiązuje selektor względem
bieżącej geometrii przed publikacją. Brak lub zmiana rodzaju połączenia
wymagają naprawy celu. Porównać wejście generatora, rozmiary lokalne i
topologię Compute dla tej samej generacji. Mechanizm nie stosuje się do
lokalnej adaptacji FDM ani do przenoszenia stanu w trakcie kroku czasowego.
Kwalifikacja wykonania i zbieżności pozostaje otwarta.

### Encje CAD po operacjach boolowskich

Dla wspólnej domeny FEM CPU i GPU źródłem wyboru jest topologia CAD po
scaleniu i podziale brył. Krawędź to krzywa ograniczająca powierzchnię.
W woodpile obejmuje to przestrzenne krzywe, wzdłuż których spotykają się
powierzchnie prętów po Union. Przy zmianie rozstawu osi trzeba ponownie
wyznaczyć krzywe. Obrys na płaszczyźnie, przekątna trójkąta podglądu i bok
czworościanu nie definiują takiej krzywej. Odróżniamy też sztuczny szew
parametryzacji gładkiej powierzchni. Selekcja granicy materiałowej wymaga
rozpoznania różnych materiałów po stronach wspólnej granicy.

Dla krawędzi, powierzchni i wierzchołków $d$ oznacza odległość od wybranej
encji. Grubość $w$ wyznacza rdzeń, $g>1$ ogranicza nachylenie pola,
a $L$ to efektywna szerokość przejścia. Wyznaczamy ją oddzielnie dla
lokalnego tła $b$ i żądanego maksimum $h_0$.

```{math}
:label: eq-cad-edge-transition

L=\max\left(t,\frac{\max(0,b-h_0)}{g-1}\right),\qquad
h_S(d)=h_0+\max(0,b-h_0)\frac{\max(0,d-w)}{L}
\quad (0\le d\le w+L,\ L>0).
```

Przy zerowym przejściu efektywnym stosujemy tylko rdzeń. Dalej pole jest
neutralne. Minimum w rdzeniu jest dolnym ograniczeniem docelowego rozmiaru.
Sprzeczne granice wymagają odmowy. Współczynnik wzrostu dotyczy funkcji
rozmiaru. Stosunek długości sąsiednich boków gotowych elementów zależy też
od krzywizny, zgodności podziału i optymalizacji jakości. Gmsh próbkuje
krzywe do wyznaczania odległości, dlatego potrzebny jest pomiar na gotowej
siatce. Wybór domeny ogranicza rozmiar w materiale w całej jej objętości,
bez rampy poza domeną. Wybór strony strefy zachowuje jeden zestaw węzłów
na granicy. Nawet przy zakresie tylko w powietrzu zgodność może więc
wymusić zmianę pierwszej warstwy elementów materiału.

W Pythonie selektor `target.kind="cad"` należy do reguły `local_rule`.
`level` rozróżnia domenę, powierzchnię, krawędź i wierzchołek. `mode`
wybiera zbiór bazowy. Dodajemy `include`, następnie odejmujemy `exclude`.
Kąt progowy `angle_deg` jest w stopniach. Pola `hmin`, `thickness`,
`growth` i `scope` znajdują się w `target`. Maksimum i żądane przejście
pozostają na regule. ProblemIR zachowuje wybór, bez numerów encji OCC.
Utrata albo niejednoznaczność ręcznej referencji wymaga ponownego
wskazania lub wyłączenia reguły. Widoczność w scenie nie ogranicza zbioru.

Kryterium odbioru obejmuje identyczną geometrię tła i wariantu lokalnego,
pomiar długości boków przy wybranej i wykluczonej krzywej oraz w oddalonej
strefie kontrolnej. Sprawdzamy osobno liczbę trafień po Union, zmianę
położenia krzywych po zmianie przenikania i ponowne rozwiązanie referencji
po zapisie. FDM CPU i GPU nie mają tej operacji.

### Położenie i wysokość regionu FEM

Dla regionu w ramie `object` środek w metrach przechodzi przez te same
złożone obroty wokół zadanych punktów i przesunięcia co bryła właściciela.
Kierunek osi przechodzi tylko przez obroty i jest normalizowany. W ramie
`world` środek i kierunek pozostają w układzie świata. Warstwy Build, Auto
i Compute używają tej samej geometrii do ograniczeń rozmiaru i zgodnego CAD.
Skalowanie ramy lokalnej wymaga ponownego zdefiniowania regionu. Prostopadłościan
po obrocie zachowującym równoległość do osi ma odpowiednio przestawione wymiary.
Gdy obrót ustawia ściany ukośnie do osi świata, ta ścieżka odmawia realizacji.

Cylinder o promieniu $r$ i pełnej wysokości $H$ obejmuje punkty w odległości
promieniowej do $r$ i odległości osiowej od środka do $H/2$ (wszystkie w m).
Brak przejścia zachowuje obie pokrywy. Przecięcie dwóch przeciwnie skierowanych
pól [Cylinder w Gmsh](https://gmsh.info/doc/texinfo/gmsh.html#Specifying-mesh-element-sizes)
realizuje ten sam zakres dla górnej i dolnej granicy rozmiaru. Poza zakresem
wartością neutralną dolnej granicy jest zero, a górnej bardzo duży rozmiar.
Zgodny podział CAD zaczyna się na jednej pokrywie i biegnie wzdłuż osi o $H$.
Wpis `region_field_geometry = rigid_finite.v1` w identyfikatorze wejścia
unieważnia wcześniejsze wyniki budowy z aktywnym polem lub zgodnym regionem
CAD. Sceny bez takich regionów zachowują dotychczasowe klucze pamięci podręcznej.

### Dziedziczenie rozmiaru i periodyczność

W trybie `inherit` obiekt zachowuje lokalne pola rozmiaru. Nieaktywne limity
rozmiaru obiektu pozostają w zapisie ustawień, a generator FEM pobiera limity
z domeny wspólnej. Build i Compute stosują tę samą kolejność wyboru par ścian.
Pierwszeństwo ma niepusta lista `shared_domain_mesh.periodic_pair_ids`, następnie
`mesh_defaults.periodic_pair_ids`. Gdy obu brak, osie okresowe `study.pbc`
wyznaczają odpowiednie pary `x_faces`, `y_faces`, `z_faces`. Pary wyprowadzone
z osi są obliczane ponownie po zmianie PBC. Wybór par siatki nie zmienia
warunków fizycznych ani modelu pola odmagnesowania. Tryb automatyczny
odrzuca fizyczne PBC, ponieważ jego estymator zakłada układ izolowany.
Przy odczycie sceny dowiązania zgodności `hmax`, `hmin`, `growth_rate` są
używane tylko wtedy, gdy odpowiadające im `maximum_element_size`,
`minimum_element_size`, `maximum_element_growth_rate` pozostają puste.

### Translational images of local zones

Explicit axis-aligned FEM periodic pairs require the same size target on
corresponding faces. A finite local zone contributes a translated copy at
each opposite face touched by its support, including the transition width.
Translations at a corner compose. Their integer period offsets appear in
the resolved hit IDs as `@P[dx,dy,dz]`. The physical period is the extent of
the rectangular domain on that axis in metres. Compute these copies after
transforming the object to world coordinates. An oblique or curved target
uses a conservative world bounding box for candidate images and its original
distance function to evaluate each copy. An image without cell centroids has
no local measurement. Component-wide fields continue to use their selected
CAD entities. A point-anchored object pair that would require a distinct
periodic interface needs a new binding. Pair IDs remain explicit. A repeated
geometric pattern alone introduces no boundary condition. The geometric
node/face certificate remains a separate requirement. A swept extrusion with
fixed layering cannot honor these local three-dimensional targets.

### Kotwica pary i wybór materiałów

Dla celu `pair` z kotwicą środek $c$ i promień $r>0$ wyznaczają kulę
w metrach, opcjonalnie w układzie właściciela. Po zbudowaniu siatki Tet4,
przed publikacją, sprawdzamy liczbę składowych wewnątrz kuli. Na wspólnej
granicy dwa trójkąty łączymy tylko przez krawędź przecinającą wnętrze kuli.
Sam wspólny punkt i styczność do kuli nie wystarczają. Bez wspólnej granicy
wybieramy czworościany o centroidzie $x$ wewnątrz kuli spełniające
$\max(d(x,S_A),d(x,S_B))\leq t$, gdzie $S_A,S_B$ to granice obiektów,
a $t$ to `thickness` lub domyślnie lokalne `hmax`. Spójność wymaga wspólnej
ściany. Jest to test dyskretny zależny od rozdzielczości szczeliny.
Brak, wiele składowych lub nieobsługiwana topologia blokują publikację
i wymagają ponownego wskazania miejsca albo zmiany rozdzielczości.

`body.mesh.material_pairs(other, id="ab", name="A/B", hmax=2e-9, exclude=["g7"])`
wybiera przypisany materiał obiektu i drugi materiał magnetyczny.
W Pythonie materiał lokalny identyfikuje ta sama instancja, a opublikowany
rodzina i wersja. Inspector korzysta z referencji materiałów sceny. Operacja
rozwija aktualne pary całych obiektów do oddzielnych reguł `pair` z polami
`first_id`, `other_id` oraz `shared_only=true`. Wszystkie reguły należą do
jednej polityki. Po zmianie składu materiałów należy powtórzyć wybór.
Lista `exclude` zawiera identyfikatory jawnie pominiętych obiektów.
Granice ziaren wewnątrz pojedynczego obiektu wymagają oddzielnych regionów.
Brak wspólnej powierzchni oznaczamy jako `not_adjacent` bez pola przez
powietrze. Rozwinięcie nie zmienia materiałów ani markerów. Koszt liczby
kandydatów rośnie z iloczynem liczebności obu zbiorów. Jedna operacja
obsługuje maksymalnie 4096 par przed sprawdzeniem ich sąsiedztwa.

### Przekrój i sonda w gotowej siatce

Dla elementów Tet4 przekrój jest wielokątem o wierzchołkach w punktach
przecięcia krawędzi z płaszczyzną. Pomijamy punkt lub odcinek o zerowym
polu. Na ścianie wspólnej obie komórki mogą dać ten sam trójkąt. Liczba
przeciętych komórek służy do porównania rozdzielczości, bez sumowania pól.

Sonda światowa o zadanym początku i końcu ogranicza parametr odcinka do
przedziału od zera do jedności. W każdym tetraedrze przecina go z czterema
przedziałami nieujemnych współrzędnych barycentrycznych, które są liniowe
wzdłuż sondy. Długość dodatniego przecięcia to długość sondy pomnożona przez
rozpiętość uzyskanego przedziału. Łączymy przyległe odcinki o tym samym
markerze. Luka poza domeną jest oznaczona osobno. Współliniowość ze ścianą
dwóch komórek o dodatniej długości przecięcia wymaga przesunięcia sondy.
Marker zero oznacza powietrze we wspólnej domenie Fullmaga. Liczba przecięć
z tetrami nie potwierdza dokładnej liczby warstw w siatce przeciąganej.

Dla karbu, ścianki i szczeliny przesuwamy ten sam odcinek wzdłuż wybranej
osi świata. Rozkładamy nieparzystą liczbę sond równomiernie od minus do
plus połowy szerokości skanu. Środkowa sonda pozostaje na miejscu.
Wśród rozłącznych odcinków wskazanego markera wybieramy najkrótszy,
którego oba końce leżą wewnątrz sondy. Wykluczamy odcinki ucięte przez
koniec sondy, również gdy koniec leży dokładnie na granicy. Raportujemy
liczbę sond z pełnym przecięciem i liczbę uciętych odcinków. Przy remisie
zachowujemy pierwsze trafienie w kolejności przesunięcia i marszu.
Brak pełnego przecięcia daje brak wyniku, nigdy szerokość zero.
Próbkowane minimum długości wzdłuż wybranego kierunku zależy od odstępu
sond, orientacji i siatki. Pomiar grubości wymaga sond prostopadłych do
ścianki. Nie jest to globalne minimum odległości ani pola przekroju.
Operacja odczytuje gotową siatkę. Nie zmienia fizyki, sceny ani ProblemIR.

(symbols-and-si-units)=
## 3. Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---|
| $\mathbf x$ | Punkt świata dla wyceny rozmiaru | $m$ |
| $\mathbf b$ | Półwymiary początku gradacji powietrza | $m$ |
| $r$ | Większa z bezwzględnych współrzędnych x i y | $m$ |
| $h_b$ | Rozmiar wnętrza pręta | $m$ |
| $h_e$ | Rozmiar końca pręta | $m$ |
| $h_{\min}$ | Minimum pola rozmiaru | $m$ |
| $h_a$ | Maksimum rozmiaru w powietrzu | $m$ |
| $s$ | Początek strefy końców | $m$ |
| $d$ | Długość przejścia do strefy końców | $m$ |
| $g$ | Współczynnik wzrostu w powietrzu | $1$ |
| $h(\mathbf x)$ | Lokalny rozmiar zadany generatorowi | $m$ |
| $F_T$ | Mapa P2 rodzica | $m$ |
| $F_{T'}$ | Mapa P2 dziecka | $m$ |
| $\boldsymbol\lambda$ | Współrzędne barycentryczne w dziecku | $1$ |
| $A$ | Macierz zanurzenia dziecka w rodzicu | $1$ |
| $V_T$ | Objętość komórki wyznaczona z mapy P2 | $m^3$ |
| $\mathbf{x}_i$ | Coordinate of mesh node i | $\mathrm{m}$ |
| $\lambda_i$ | Współrzędna barycentryczna narożnika i | $1$ |
| $\mathbf{x}_{ij}$ | Pozycja geometryczna na krawędzi ij przy parametrze odniesienia 1/2 | $\mathrm{m}$ |
| $J$ | Macierz pochodnych odwzorowania elementu | $\mathrm{m}$ |
| $J_i$ | Macierz pochodnych w narożniku i | $\mathrm{m}$ |
| $\alpha$ | Cztery liczności indeksów narożników o sumie trzy | $1$ |
| $S_\alpha$ | Zbiór uporządkowanych trójek indeksów i, j, k o licznościach α | $1$ |
| $c_\alpha$ | Współczynnik Bernsteina wyznacznika | $\mathrm{m}^3$ |
| $D_e$ | Wyznacznik afiniczny dla narożników elementu e | $\mathrm{m}^3$ |
| $V_e$ | Objętość ze znakiem elementu e | $\mathrm{m}^3$ |
| $\mathbf v_j$ | Wektor cięciwy od narożnika | $\mathrm{m}$ |
| $\mathbf z_j$ | Pochodna wzdłuż krawędzi w narożniku | $\mathrm{m}$ |
| $r$ | Stosunek wyznaczników w narożniku | $1$ |
| $\mathbf g_j$ | Gradient stosunku wyznaczników względem położenia punktu krawędzi | $\mathrm{m}^{-1}$ |
| $w_j$ | Mobilność punktu krawędzi w korekcie geometrii | $1$ |
| $\Delta\mathbf x_{ij}$ | Liniowa poprawka położenia punktu krawędzi | $\mathrm{m}$ |
| $h_S$ | Local upper constraint | $\mathrm{m}$ |
| $h_0$ | Target size in the selected zone | $\mathrm{m}$ |
| $b$ | Bulk target size | $\mathrm{m}$ |
| $d$ | Distance from the selected zone | $\mathrm{m}$ |
| $w$ | CAD core thickness | $\mathrm{m}$ |
| $L$ | Effective transition width | $\mathrm{m}$ |
| $g$ | Growth parameter | $1$ |
| $t$ | Transition width | $\mathrm{m}$ |
| $m_e$ | Canonical Fullmag volume marker of element $e$ | $1$ |
| $b_f$ | Canonical Fullmag boundary marker of facet $f$ | $1$ |
| $g_e$ | Immutable Fullmag global ordinal of element $e$ inside one native mesh identity | $1$ |
| $g_f$ | Immutable Fullmag global ordinal of facet $f$ inside one native mesh identity | $1$ |
| $H_A$ | Mesh authoring fingerprint | $1$ |
| $H_T$ | Mesh topology fingerprint | $1$ |
| $\epsilon_{V,P}$ | Relative volume error recorded by the Python mixed-mesh certificate producer | $1$ |
| $\epsilon_{V,R}$ | Relative volume error independently recomputed by the Rust validator | $1$ |
| $\tau_V$ | Physical relative-volume acceptance limit for mixed-mesh certificates | $1$ |
| $\mathbf x$ | Physical policy-evaluation point | $\mathrm m$ |
| $\mathcal U(\mathbf x)$ | Eligible upper size constraints at $\mathbf x$ | $\mathrm m$ |
| $\mathcal L(\mathbf x)$ | Eligible lower size constraints at $\mathbf x$ | $\mathrm m$ |
| $h_\mathrm{target}(\mathbf x)$ | Resolved target element size | $\mathrm m$ |
| $\kappa$ | Curvature factor | $1$ |
| $R$ | Sampled positive local curvature radius | $\mathrm m$ |
| $S_i$ | Zamknięta powłoka o indeksie $i$ | $\mathrm{m}^2$ (miara powierzchni) |
| $F_i$, $f$ | Zbiór zorientowanych trójkątów i jego element | $1$ (indeksy) |
| $\mathbf a,\mathbf b,\mathbf c$ | Wierzchołki trójkąta w kolejności źródłowej | $\mathrm{m}$ |
| $\mathbf o_i$ | Lokalny początek układu do całkowania objętości | $\mathrm{m}$ |
| $V_i$ | Objętość ze znakiem zamkniętej powłoki | $\mathrm{m}^3$ |
| $\mathbf p$ | Punkt zapytania poza powierzchnią | $\mathrm{m}$ |
| $\omega_f(\mathbf p)$ | Zorientowany kąt bryłowy trójkąta widzianego z punktu | $1$ |
| $w_i(\mathbf p)$ | Liczba nawinięć powłoki | $1$ |
| $d_i$, $i$, $j$ | Głębokość i indeksy powłok | $1$ |
| $\operatorname{parent}(j)$ | Bezpośrednia powłoka nadrzędna | $1$ (indeks) |
| $U$ | Ograniczona domena universe | $\mathrm{m}^3$ (miara objętości) |
| $\Omega_{\mathrm m}$, $\Omega_{\mathrm a}$ | Rozłączne wnętrza materiału i powietrza | $\mathrm{m}^3$ (miara objętości) |

(assumptions-and-validity)=
## 4. Assumptions and validity

- Coordinates in native artifacts are always metres.
- The first interchange version supports linear `tet4`, `prism6`, `pyramid5`,
  `hex8`, `tri3`, and `quad4` cells/facets.
- Gmsh or COMSOL may renumber nodes, elements, Physical Groups, or geometric
  entities. External
  import therefore creates a new topology identity.
- An `.msh` or `.mphtxt` file is not a lossless Fullmag cache. Fullmag-only ordinals, mesh
  parts, periodic descriptors, and semantic maps are recorded in the adjacent
  `.fullmag.json` sidecar and are revalidated on import.
- Higher-order external elements and ambiguous or incomplete Physical Groups
  fail closed.
- Exact through-thickness layers mean an exact three-dimensional cell-layer and
  node-plane count only. They do not imply a structured Cartesian,
  tensor-product, or mapped in-plane mesh.
- ProblemIR V04 mesh policy changes only with the single atomic writer cutover
  in ADR 0024/0027; v0.3 and V04 are never parallel editable canonical models.

(python-api)=
## 5. Python API

| Python | Type | Default | SI unit | Validation / explicit error | Meaning | Backend support | ProblemIR destination | Source |
|---|---|---|---|---|---|---|---|---|
| `GeometryMeshHandle.material_pairs.other` | `Material` | required | $1$ | Drugi przypisany materiał magnetyczny. | Druga grupa obiektów. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.target.other_id` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.material_pairs` |
| `GeometryMeshHandle.material_pairs.id` | `str` | required | $1$ | Niepusty prefiks, wynikowe ID unikalne. | Tożsamość generowanych reguł. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.id` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.material_pairs` |
| `GeometryMeshHandle.material_pairs.name` | `str` | required | $1$ | Niepusta nazwa. | Etykieta z identyfikatorami obu obiektów. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.name` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.material_pairs` |
| `GeometryMeshHandle.material_pairs.hmax` | `float` | required | $\mathrm{m}$ | Skończone i dodatnie. | Docelowy rozmiar elementów. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.hmax` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.material_pairs` |
| `GeometryMeshHandle.material_pairs.transition` | `float` | 0 | $\mathrm{m}$ | Skończone i nieujemne. | Zasięg przejścia. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.transition` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.material_pairs` |
| `GeometryMeshHandle.material_pairs.exclude` | `Sequence[str]` | () | $1$ | Unikalne ID obiektów, co najmniej jedna para po wykluczeniach. | Pominięte obiekty przed rozwinięciem. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.target` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.material_pairs` |
| `GeometryMeshHandle.local_rule.id` | `str` | required | $1$ | Nonempty and unique on the owner. | Immutable rule identity. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.id` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.local_rule` |
| `GeometryMeshHandle.local_rule.name` | `str` | required | $1$ | Nonempty. | Editable label. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.name` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.local_rule` |
| `GeometryMeshHandle.local_rule.target` | `Mapping` | required | SI | Selector must resolve unambiguously. | Object, region, shape, CAD entity, pair or crossing. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.target` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.local_rule` |
| `GeometryMeshHandle.local_rule.hmax` | `float` | required | $\mathrm{m}$ | Finite and positive. | Maximum target size. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.hmax` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.local_rule` |
| `GeometryMeshHandle.local_rule.transition` | `float` | 0 | $\mathrm{m}$ | Finite and nonnegative. | Transition to the background. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.transition` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.local_rule` |
| `GeometryMeshHandle.local_rule.frame` | `str` | object | $1$ | world or object. | Frame of manual coordinates. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.frame` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.local_rule` |
| `GeometryMeshHandle.local_rule.enabled` | `bool` | True | $1$ | Boolean. | Whether to apply the rule. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.enabled` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.local_rule` |
| `GeometryMeshHandle.local_rule.exclude` | `Sequence[str]` | () | $1$ | Unique resolved hit IDs. | Exceptions for this rule. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.exclude` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.local_rule` |
| `GeometryMeshHandle.local_rule.overrides` | `Mapping` | None | $\mathrm{m}$ | Positive finite values on included hits. | Size by hit ID. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.overrides` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.local_rule` |
| `GeometryMeshHandle.local_rule.origin` | `Mapping` | None | $1$ | Generation, element index and quality metric. | Evidence for a static quality rule. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.origin` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.local_rule` |
| `GeometryMeshHandle.local_rule.field_origin` | `Mapping` | None | SI | Generation, revision, part, angle and edge length. | Evidence for a static angle rule. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.field_origin` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.local_rule` |
| `fm.mesh_diagnostics.section_mesh.mesh` | `Tet4 mesh` | required | SI | Complete Tet4 connectivity. | Published mesh in world coordinates. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::section_mesh` |
| `fm.mesh_diagnostics.section_mesh.axis` | `int` | required | $1$ | 0, 1 or 2. | Axis normal to the plane. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::section_mesh` |
| `fm.mesh_diagnostics.section_mesh.offset` | `float` | required | $\mathrm{m}$ | Finite. | Coordinate of the plane. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::section_mesh` |
| `fm.mesh_diagnostics.line_probe.mesh` | `Tet4 mesh` | required | SI | Complete Tet4 connectivity and cell markers. | Published mesh in world coordinates. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::line_probe` |
| `fm.mesh_diagnostics.line_probe.start` | `Sequence[float]` | required | $\mathrm{m}$ | Three finite coordinates. | First endpoint. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::line_probe` |
| `fm.mesh_diagnostics.line_probe.end` | `Sequence[float]` | required | $\mathrm{m}$ | Finite and distinct from start. | Last endpoint. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::line_probe` |
| `fm.mesh_diagnostics.minimum_chord.mesh` | `Tet4 mesh` | required | SI | Complete Tet4 connectivity and cell markers. | Published mesh in world coordinates. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::minimum_chord` |
| `fm.mesh_diagnostics.minimum_chord.start` | `Sequence[float]` | required | $\mathrm{m}$ | Three finite coordinates. | First endpoint. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::minimum_chord` |
| `fm.mesh_diagnostics.minimum_chord.end` | `Sequence[float]` | required | $\mathrm{m}$ | Finite and distinct from start. | Last endpoint. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::minimum_chord` |
| `fm.mesh_diagnostics.minimum_chord.axis` | `int` | required | $1$ | 0, 1 or 2. Not parallel to the segment. | Translation axis. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::minimum_chord` |
| `fm.mesh_diagnostics.minimum_chord.span` | `float` | required | $\mathrm{m}$ | Finite and positive. | Full width of the scan. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::minimum_chord` |
| `fm.mesh_diagnostics.minimum_chord.count` | `int` | required | $1$ | Odd integer from 3 to 33. | Number of parallel probes. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::minimum_chord` |
| `fm.mesh_diagnostics.minimum_chord.marker` | `int` | required | $1$ | Nonnegative integer. | Cell marker to measure, including air at zero. | FEM CPU/GPU | `read only` | `packages/fullmag-py/src/fullmag/meshing/_section.py::minimum_chord` |
| `study.fem_geometry_order.order` | `str` | required | $1$ | auto, linear or quadratic. Requires FEM and Tet4 connectivity. | Coordinate interpolation on the shared mesh, including air. | FEM CPU/GPU preparation | `backend_policy.discretization_hints.fem.geometry_order` | `packages/fullmag-py/src/fullmag/world.py::StudyBuilder.fem_geometry_order` |
| `fm.fem_geometry_order.order` | `str` | required | $1$ | auto, linear or quadratic. Requires FEM and Tet4 connectivity. | Coordinate interpolation on the shared mesh, including air. | FEM CPU/GPU preparation | `backend_policy.discretization_hints.fem.geometry_order` | `packages/fullmag-py/src/fullmag/world.py::fem_geometry_order` |
| `FEM.geometry_order` | `str \| None` | None | $1$ | auto, linear or quadratic. Requires FEM and Tet4 connectivity. | Coordinate interpolation on the shared mesh, including air. | FEM CPU/GPU preparation | `backend_policy.discretization_hints.fem.geometry_order` | `packages/fullmag-py/src/fullmag/model/discretization.py::FEM` |
| `body.mesh.woodpile_shell.cap_start` | `float` | required | $m$ | s > 0 | Początek pełnego zagęszczenia końców | FEM CPU | `problem_meta.runtime_metadata.mesh_workflow.per_geometry[].operations[].params.cap_start` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.woodpile_shell` |
| `body.mesh.woodpile_shell.cap_maximum_element_size` | `float` | required | $m$ | minimum obiektu ≤ wartość ≤ maksimum obiektu | Docelowy rozmiar końca pręta | FEM CPU | `problem_meta.runtime_metadata.mesh_workflow.per_geometry[].operations[].params.cap_maximum_element_size` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.woodpile_shell` |
| `body.mesh.woodpile_shell.transition_distance` | `float` | required | $m$ | d > 0 | Długość przejścia w stronę środka | FEM CPU | `problem_meta.runtime_metadata.mesh_workflow.per_geometry[].operations[].params.transition_distance` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.woodpile_shell` |
| `body.mesh.woodpile_shell.grading_half_size` | `Sequence[float]` | required | $m$ | trzy dodatnie wartości | Półwymiary otoczki wokół początku układu | FEM CPU | `problem_meta.runtime_metadata.mesh_workflow.per_geometry[].operations[].params.grading_half_size` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.woodpile_shell` |
| `body.mesh.woodpile_shell.interface_tolerance` | `float` | required | $m$ | wartość ≥ 0 | Dopuszczalne przesunięcie węzła interfejsu P2 | FEM CPU | `problem_meta.runtime_metadata.mesh_workflow.per_geometry[].operations[].params.interface_tolerance` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.woodpile_shell` |
| `body.mesh.refine_region.splits` | `int` | required | $1$ | liczba całkowita > 0 | Dokładna liczba krawędzi do podziału | FEM CPU | `problem_meta.runtime_metadata.mesh_workflow.per_geometry[].operations[].params.splits` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.refine_region` |
| `body.mesh.refine_region.outside_xy` | `float \| None` | None | $m$ | wartość > 0, wyklucza bounds | Wybór punktów o większym r | FEM CPU | `problem_meta.runtime_metadata.mesh_workflow.per_geometry[].operations[].params.outside_xy` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.refine_region` |
| `body.mesh.refine_region.bounds` | `Sequence[Sequence[float]] \| None` | None | $m$ | dwa wektory XYZ, dolny ≤ górny, wyklucza outside_xy | Domknięty obszar w układzie świata | FEM CPU | `problem_meta.runtime_metadata.mesh_workflow.per_geometry[].operations[].params.bounds` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.refine_region` |
| `body.mesh.refine_region.priority_ramp` | `Sequence[float] \| None` | None | $m$ | para 0 ≤ a < b | Wzrost wagi długości cięciwy od 1 do 1,25 | FEM CPU | `problem_meta.runtime_metadata.mesh_workflow.per_geometry[].operations[].params.priority_ramp` | `packages/fullmag-py/src/fullmag/world.py::GeometryMeshHandle.refine_region` |
| `study.mesh.save.path` | `str \| Path` | required | $1$ | otherwise `ValueError`; must end in `.fullmag-mesh` and resolve to a strictly valid shared-domain FEM mesh. | Native artifact destination. | FEM CPU/GPU | `geometry_assets.fem_domain_mesh_asset` | `packages/fullmag-py/src/fullmag/meshing/persistence.py::save_mesh_artifact` |
| `study.mesh.load.path` | `str \| Path` | required | $1$ | Schema, digests, authoring fingerprint, topology fingerprint, markers, and certificates must validate. | Native artifact source. | FEM CPU/GPU | `geometry_assets.fem_domain_mesh_asset` | `packages/fullmag-py/src/fullmag/meshing/persistence.py::load_mesh_artifact` |
| `study.mesh.load.expected_sha256` | `str \| None` | `None` | $1$ | When provided, 64 lowercase hexadecimal characters must match the full archive. A canonical reference must resolve beneath the script directory. | Opt into canonical transport of the exact native archive. | FEM CPU/GPU | `study.fem_domain_mesh.sha256` | `packages/fullmag-py/src/fullmag/world.py::StudyMeshHandle.load` |
| `study.mesh.load.build_requested` | `bool \| None` | `None` | $1$ | When provided, the flag participates in the mesh authoring fingerprint check. | Restore the authored build flag when replaying a pinned Scene reference. | FEM CPU/GPU | `study.fem_domain_mesh.build_requested` | `packages/fullmag-py/src/fullmag/world.py::StudyMeshHandle.load` |
| `study.mesh.save_or_load.path` | `str \| Path` | required | $1$ | Corrupt and unsupported artifacts fail closed; only missing or authoring-stale artifacts rebuild. | Reusable native artifact path. | FEM CPU/GPU | `geometry_assets.fem_domain_mesh_asset` | `packages/fullmag-py/src/fullmag/world.py::StudyMeshHandle.save_or_load` |
| `study.mesh.export.path` | `str \| Path` | required | $1$ | otherwise `ValueError`; must end in `.mphtxt` for COMSOL or .msh for Gmsh; every marker must have a semantic name. | Interchange destination. | FEM CPU/GPU | `not stored; external artifact` | `packages/fullmag-py/src/fullmag/world.py::StudyMeshHandle.export` |
| `study.mesh.export.format` | `str` | auto | $1$ | auto, comsol, or gmsh; auto resolves from suffix. | Interchange format selector. | FEM CPU/GPU | `not stored; external artifact` | `packages/fullmag-py/src/fullmag/world.py::StudyMeshHandle.export` |
| `study.mesh.import_.path` | `str \| Path` | required | $1$ | otherwise `ValueError`; must be a supported COMSOL .mphtxt v4 or Gmsh .msh file. | External mesh source. | FEM CPU/GPU | `geometry_assets.fem_domain_mesh_asset` | `packages/fullmag-py/src/fullmag/world.py::StudyMeshHandle.import_` |
| `study.mesh.import_.region_map` | `Mapping[str, int] \| None` | None | $1$ | otherwise `ValueError`; required when a matching sidecar or unambiguous Physical Volume names are absent. | External volume name to canonical marker mapping. | FEM CPU/GPU | `geometry_assets.fem_domain_mesh_asset.region_markers` | `packages/fullmag-py/src/fullmag/meshing/persistence.py::import_comsol_mesh` |
| `study.mesh.import_.boundary_map` | `Mapping[str, int] \| None` | None | $1$ | otherwise `ValueError`; required for boundary selections not recoverable from sidecar or Physical Surface names. | External surface name to canonical marker mapping. | FEM CPU/GPU | `geometry_assets.fem_domain_mesh_asset.mesh.boundary_markers` | `packages/fullmag-py/src/fullmag/meshing/persistence.py::import_comsol_mesh` |
| `study.mesh.import_.region_entity_map` | `Mapping[int, int] \| None` | None | $1$ | otherwise `ValueError`; COMSOL only and required without a matching sidecar. | COMSOL domain entity to canonical Fullmag volume marker. | FEM CPU/GPU | `geometry_assets.fem_domain_mesh_asset.element_markers` | `packages/fullmag-py/src/fullmag/meshing/persistence.py::import_comsol_mesh` |
| `study.mesh.import_.boundary_entity_map` | `Mapping[int, int] \| None` | None | $1$ | otherwise `ValueError`; COMSOL only and required without a matching sidecar. | COMSOL boundary entity to canonical Fullmag boundary marker. | FEM CPU/GPU | `geometry_assets.fem_domain_mesh_asset.mesh.boundary_markers` | `packages/fullmag-py/src/fullmag/meshing/persistence.py::import_comsol_mesh` |
| `study.mesh.import_.coordinate_unit` | `str \| None` | None | $1$ | otherwise `ValueError`; one of `m`, `mm`, `um`, `nm`, and required when no valid sidecar supplies the unit. | Unit of imported node coordinates. | FEM CPU/GPU | `normalized to geometry_assets.fem_domain_mesh_asset.mesh.nodes in metres` | `packages/fullmag-py/src/fullmag/meshing/persistence.py::import_comsol_mesh` |

```python
# %%
import fullmag as fm

study = fm.study("cached_relaxation")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="auto", padding=(100e-9, 100e-9, 100e-9))
study.universe.mesh(maximum_element_size=100e-9)

film = study.geometry(
    fm.Box(size=(500e-9, 125e-9, 3e-9), name="film_geom"),
    name="film",
)
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.02
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
film.mesh(maximum_element_size=3e-9)
study.exchange()
study.demag(realization="poisson_robin")
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)

# %%
# First run builds and saves. Matching later runs load without Gmsh.
mesh_result = study.mesh.save_or_load("film.fullmag-mesh")

# %%
# COMSOL-native interchange is explicit and separate from native reuse.
study.mesh.export("film.mphtxt")

# Gmsh remains available for general mesh-tool interchange.
study.mesh.export("film.msh", format="gmsh")
```

(problem-ir)=
## 6. ProblemIR

No second mesh representation is introduced. A generated, native-loaded, or
externally imported mesh converges to the existing
`geometry_assets.fem_domain_mesh_asset` contract:

```json
{
  "mesh_source": "film.fullmag-mesh",
  "mesh": {
    "mesh_name": "study_domain",
    "nodes": [],
    "cells": {
      "types": [],
      "offsets": [],
      "nodes": [],
      "global_ordinals": [],
      "mesh_parts": []
    },
    "element_markers": [],
    "facets": {
      "types": [],
      "roles": [],
      "offsets": [],
      "nodes": [],
      "global_ordinals": []
    },
    "boundary_markers": []
  },
  "region_markers": [],
  "object_region_markers": [],
  "build_report": null
}
```

The abbreviated empty arrays above show field placement, not an executable
mesh. Runtime materialization supplies the validated arrays. Requested mesh
intent stays in `runtime_metadata.mesh_workflow`; resolved mesh provenance is
recorded separately under `runtime_metadata.mesh_persistence`.

(round-trip-and-failure-semantics)=
## 7. Round-trip and failure semantics

`H_A` and `H_T` answer different questions. `H_A` changes when geometry,
imported source content, universe, FEM hints, object regions, size fields,
periodicity, or topology-producing mesher options change. Materials, initial
magnetization, solver tolerances, outputs, and visualization are excluded.
`H_T` changes when canonical coordinates, typed connectivity, markers, roles,
ordinals, mesh parts, or periodic pairs change.

`load()` rejects an $H_A$ mismatch and reports the differing normalized paths.
`save_or_load()` rebuilds only for absence or an $H_A$ mismatch. Digest failure,
schema incompatibility, invalid topology, stale certificates, and ambiguous
external groups never trigger a silent overwrite.

Requested intent remains in the authored mesh configuration, while resolved execution
remains planner-owned. Validation errors reject malformed artifacts,
and unsupported combinations fail explicitly without CPU/GPU or FDM/FEM
fallback.

A native mesh archive becomes a pinned canonical-scene reference only when
loaded with `study.mesh.load(path, expected_sha256=...)`. The
`study.fem_domain_mesh` reference carries an asset-root-relative
`.fullmag-mesh` path, its verified SHA-256 digest, and the authored mesh build
flag. Unpinned `load()` and `save_or_load()` keep their legacy session-bound
behavior and do not create this reference, so standalone scripts can continue
to load an archive outside the script asset root. Canonical preparation verifies
a pinned archive and replays the mesh-authoring check before producing the
existing `fem_domain_mesh_asset`. Missing, changed, or incompatible pinned
archives fail preparation before solver admission.

### 7.1 Transakcja ręcznej przebudowy w sesji interaktywnej

Ręczna przebudowa FEM jest zmianą dyskretyzacji w bezczynnym runtime,
dopuszczalną wyłącznie w `awaiting_command` albo `waiting_for_compute`.
Stan `paused` wymaga wcześniejszego zakończenia etapu; samo wstrzymanie
nie upoważnia do zastąpienia siatki używanej przez wznowienie. API i zasób
gotowości komend korzystają z tej samej reguły. Druga aktywna operacja mesh
lub compute blokuje przyjęcie nowej przebudowy.

Jedyną polityką stanu tej operacji jest `reinitialize_from_model`: nowy plan
próbkuje autorską definicję magnetyzacji początkowej na nowej siatce.
Nie jest to interpolacja magnetyzacji po relaksacji ani transfer bieżącego
stanu. Jednostki, równania, publiczne konstruktory Python i obniżanie do
`ProblemIR` pozostają bez zmian. Parametry universe, object i region
zachowują odrębne znaczenie; końcowy solver FEM używa siatki shared-domain.

Kandydat obejmuje siatkę, markery, certyfikaty PBC, wszystkie plany etapów,
magnetyzację początkową oraz wymaganą realizację runtime. Przygotowanie
kandydata nie modyfikuje poprzedniej siatki, stanu kontynuacji ani jej
pochodzenia. Błąd dowolnego kroku kończy konkretną operację jako odrzuconą
lub nieudaną. Dopiero zatwierdzony kandydat zastępuje działający stan i
unieważnia kontynuację wcześniejszej dyskretyzacji.

Wynik zapisuje `command_id`, `build_id`, politykę stanu i identyfikator nowej
generacji. Ograniczony rejestr wyników zachowuje zakończenia pomiędzy
publikacjami snapshotów; tekst loga nie stanowi potwierdzenia komendy.
Historia zawiera snapshot żądanych parametrów, zakres i wynik realizacji.
Komunikat sukcesu oznacza zatwierdzenie backendu; pobranie zasobów i render
pozostają osobnymi stanami UI. Ta reguła jest wspólna dla FEM CPU/GPU,
natomiast utworzenie runtime zachowuje jawnie wybraną realizację urządzenia.
FDM wymaga osobnej transakcji grid/membership i nie używa meshera FEM.

Status kwalifikacji: kontrakt implementowany w ramach audytu UI mesh;
testy fault injection i izolacji komend są wymagane przed zamknięciem,
a dowód uruchomienia FEM i przeglądarki powstaje wyłącznie w kanonicznej
ścieżce kontenerowej `just`. Transfer bieżącej magnetyzacji pozostaje
odrębną funkcją numeryczną i nie jest deklarowany przez tę zmianę.

(discrete-realization)=
## 8. Discrete realization

Wewnętrzna funkcja `tet10_quality` służy do oceny kandydata geometrii
FEM CPU lub GPU. Kontroluje lokalne położenia przekazane w metrach,
zwraca ograniczenie dolne i minimum narożne względem afinicznego elementu
odniesienia, objętość oraz oszacowanie zapasu arytmetycznego. Odrzuca błędny
układ tablic, wartości nieskończone i NaN oraz osobliwe lub ujemnie zorientowane
elementy odniesienia. Sama funkcja nie zmienia publicznego konstruktora,
`ProblemIR`, pliku projektu ani dostępności solvera. Nie uprawnia do
przekazania Tet10 do ABI dla Tet4. FDM CPU i GPU używają siatki
kartezjańskiej, dla której ta kontrola nie ma zastosowania.

W Pythonie `quadratic_geometry_from_tet10` łączy lokalne rekordy, a
`QuadraticGeometry.validate` sprawdza wszystkie komórki w kolejności wejścia.
Identyfikacja obejmuje domenę `fullmag.quadratic_geometry.v1` z końcowym
bajtem zerowym, 32 bajty wyniku SHA-256 liniowej topologii, liczbę krawędzi
jako uint64, pary uint32 i pozycje FP64. Liczby zapisuje się w porządku
little-endian i tablice wierszami. Zmiana samego położenia na krawędzi
oznacza inną siatkę. Kontrola identyfikatora nie zastępuje walidacji.

Docelowy kontrakt dla siatki z odwzorowaniem kwadratowym zachowuje
łączność Tet4 i Tri3 oraz dołącza pole `quadratic_geometry` do siatki
w `ProblemIR`. Tablica `edges` zawiera pary indeksów od zera, tablica
`points_m` odpowiadające im trójki liczb FP64 w metrach. Obie tablice
uczestniczą w identyfikacji siatki, zapisie, wznowieniu i przekazaniu do
natywnego ABI. Brak pola zachowuje reprezentację liniową i jej dotychczasowe
identyfikatory. Przekazanie geometrii w częściowo obsługiwanej konfiguracji
wymaga jawnej diagnostyki przed obliczeniami. Nie wolno pominąć tych danych
w którymkolwiek składniku energii ani zmienić urządzenia bez zgody użytkownika.
Opis określa wymagania dla implementacji. Dostępność wyznaczają walidacja
planera oraz osobne próby każdego operatora na CPU i GPU.

`study.fem_geometry_order("auto")` sprawdza typ powierzchni i krawędzi
CAD po podziale objętości. Wykrycie krzywej lub powierzchni innej niż
płaszczyzna wybiera odwzorowanie kwadratowe na całym obszarze FEM.
`linear` wybiera cięciwy przy generacji, a `quadratic` wymaga zapisanych lub
wyznaczonych położeń również na płaskim CAD. Zachowujemy punkty przy wczytaniu
gotowej siatki. Tryb automatyczny dla STL bez CAD pozostawia powierzchnię
wielokątną. Generator odrzuca utratę parametryzacji CAD przy przejściu
do STL, jeśli podano `auto` lub `quadratic`. Nieobsługiwane połączenia
topologii periodycznej i zakrzywionych elementów wymagają błędu.

Użytkownik ustawia parametr przed etapami badania. Parametry `fem_geometry_order` i `fem_magnetization_order`
można zmieniać niezależnie. Brak wyboru zachowuje dotychczasowe zachowanie.

W wywołaniach budowy siatki obiektu i wspólnej domeny parametr
`FEM.geometry_order` obowiązuje także przy pominięciu argumentu
`geometry_order`. Sprzeczne wartości przerywają budowę przed uruchomieniem
generatora. Przy braku obu ustawień gotowa siatka zachowuje swoją mapę.
Jawny wybór `linear` i zapisana mapa kwadratowa w materiale lub w powietrzu
oznaczają konflikt. Warunek dotyczy także zamrożonej siatki magnetyka.
Obejmują go testy `test_asset_*` w `test_gmsh_quadratic.py`.

Zapis wyboru w `problem_meta.runtime_metadata.mesh_workflow.fem.geometry_order`
określa żądanie przebudowy. Pole siatki `quadratic_geometry` określa
faktyczne odwzorowanie. Sam wybór rzędu geometrii nie kwalifikuje solvera.

Kontrakt rozdziela przygotowanie geometrii i dopuszczenie obliczeń.
Funkcja `occ_quadratic_candidate` pobiera punkty z modelu OpenCASCADE
po fragmentacji i liniowej ekstrakcji. Wyznacza kolejność lokalną z położeń
w elemencie odniesienia Gmsh. Obejmuje także powierzchnie bez grupy fizycznej.
Kandydat wymaga kontroli orientacji. Funkcja nie określa dokładności CAD.
W pliku `.fullmag-mesh` pola `geometry_order`, `geometry_edges`
i `geometry_points_m` należą do jednego rekordu topologii. Liniowe eksportery
zatrzymują zapis, jeśli nie potrafią przenieść położeń.

Wersja 3 deskryptora `fullmag_fem_mesh_desc` zawiera liczby skalarów,
odpowiednio dwa indeksy i trzy współrzędne na krawędź. Dla siatki liniowej
oba wskaźniki są puste i obie długości zerowe. Klient i biblioteka muszą
uzgodnić wersję i rozmiar struktury przed odczytem. MFEM uzyskuje odrębne
pole współrzędnych rzędu drugiego po ustaleniu numeracji na całym obszarze.
W tej ścieżce przygotowania wymagane są komórki Tet4, ściany Tri3 i brak
periodyczności. Planer i natywna warstwa obliczeń sprawdzają dopuszczenie każdego
operatora i etapu. Zakres weryfikowanej ścieżki FEM CPU opisują równania
{eq}`curved-tet-admission-field` i {eq}`curved-tet-admission-bound`.
Sama zmiana rzędu pola nie usuwa ograniczeń.

### 8.1 FDM CPU and GPU

FDM continues to use its resolved Cartesian grid certificate. The FEM mesh API
is not applicable and does not alter FDM CPU or GPU execution.

### 8.2 FEM CPU and GPU

The same typed `MeshIR` is consumed by FEM CPU and GPU realizations. Persistence
does not change operators, precision, signs, units, or memory residency. Rust
planner/runtime validation remains authoritative after Python container
validation.

| Solver | Device | Status | Qualification |
|---|---|---|---|
| FDM | CPU | not applicable | Uses the separate FDM grid certificate |
| FDM | GPU | not applicable | Uses the separate FDM grid certificate |
| FEM | CPU | implemented | Native reuse, COMSOL MPHTXT v4, and Gmsh interchange feed the existing validated `MeshIR` path |
| FEM | GPU | implemented | Same mesh contract; runtime/device qualification remains owned by each GPU workflow |

### 8.3 Zamknięte powłoki STL i wnęki

(stl-shell-domain-contract)=

Status tej sekcji: klasyfikator źródeł i konstrukcja domen są zaimplementowane.
23 testy klasyfikacji oraz diagnostyczne testy generycznego Gmsh sprawdzają
puste sześciany, orientację i właścicieli komponentów. Rzeczywisty STL
BuckyBalla (362516 trójkątów) daje dwie powłoki o głębokości 0 i 1 oraz
objętość materiału 2.6007237847284727e-18 m³ po przeskalowaniu do 5 µm.
Jest to dowód źródłowy i geometrii; managed runtime, FEM GPU oraz zbieżność
mikromagnetyczna pozostają NOT VERIFIED. Zmiana nie rozszerza wcześniejszych
dowodów persistence ani nie kwalifikuje wykonania GPU.

Powierzchnia STL jest uporządkowanym zbiorem trójkątów, bez jednostek,
magnetyzacji i materiału. `ImportedGeometry.source`, `scale` i `units` zachowują
istniejącą semantykę: współrzędne są jawnie normalizowane do metrów; orientacja
wierzchołków zostaje zachowana. Podgląd otwartej powierzchni nie oznacza
możliwości zbudowania z niej objętościowej domeny FEM. Niefinitywne i
zdegenerowane trójkąty są odrzucane już przy imporcie. Brakujące krawędzie,
niezgodna orientacja, stykanie, przecięcia i niejednoznaczne zawieranie blokują
realizację bryły, bez cichego zszywania lub wypełniania.

Dla zamkniętej, spójnie zorientowanej powłoki $S_i$ objętość ze znakiem jest
liczona w przesuniętym układzie, aby ograniczyć utratę cyfr:

```{math}
:label: eq-stl-signed-shell-volume
V_i=\frac{1}{6}\sum_{(\mathbf a,\mathbf b,\mathbf c)\in F_i}
(\mathbf a-\mathbf o_i)\cdot
[(\mathbf b-\mathbf o_i)\times(\mathbf c-\mathbf o_i)].
```

Niezerowa objętość i zamknięcie krawędzi nie dowodzą braku samoprzecięć.
Klasyfikacja wnętrza wykorzystuje liczbę nawinięć w punktach poza powierzchnią:

```{math}
:label: eq-stl-shell-winding
w_i(\mathbf p)=\frac{1}{4\pi}\sum_{f\in F_i}\omega_f(\mathbf p).
```

Dla poprawnej powłoki wynik wynosi zero na zewnątrz i ma moduł jeden wewnątrz;
wynik niejednoznaczny w precyzji zmiennoprzecinkowej wymaga odmowy. Odległości
nie większe niż 256 epsilon float64 razy największy wymiar wspólnej obwiedni
są traktowane jako kontakt lub niepewność. Tolerancja liczby nawinięć względem
zera lub modułu jeden wynosi 1e-7. To konserwatywne predykaty float64, bez
obietnicy arytmetyki dokładnej i bez tolerancyjnego sklejania wierzchołków. Testy
przecinania i stykania pozostają osobnym warunkiem przed użyciem drzewa
zawierania. Sam test punktu albo zawieranie obwiedni nie zastępują tego warunku.

Głębokość $d_i$ w drzewie ścisłego zawierania jest zerowa dla powłoki
zewnętrznej. Przy domyślnej polityce `volume="full"` materiał tworzą wnętrza
powłok parzystych z odjętymi bezpośrednimi nieparzystymi dziećmi:

```{math}
:label: eq-stl-shell-domain-partition
\Omega_{\mathrm m}=\bigcup_{i:\,d_i\ \mathrm{even}}
\left(\operatorname{int}S_i\setminus
\bigcup_{j:\,\operatorname{parent}(j)=i}\operatorname{int}S_j\right),
\qquad \Omega_{\mathrm a}=U\setminus\overline{\Omega_{\mathrm m}}.
```



Gmsh `geo.addVolume` otrzymuje najpierw pętlę zewnętrzną, następnie pętle
bezpośrednich wnęk. Powietrze we wnękach tworzy osobne objętości pod tym samym
markerem powietrza co domena zewnętrzna. Granice są wspólne topologicznie;
materializacja nadal używa istniejącego MeshIR, map obiektów/regionów oraz
markerów interfejsów. Wiele plików zachowuje pochodzenie komponentu z importu,
bez wybierania właściciela według największego przecięcia obwiedni.

Ta geometria jest wspólna dla FEM CPU i GPU; zmienia domenę dyskretyzacji,
a nie model demag, warunki brzegowe, precyzję ani urządzenie. Ścieżki FDM CPU
oraz FDM GPU nie są przez tę zmianę promowane. Tryb `volume="surface"`
pozostaje podglądem, bez objętościowego solvera FEM. Żądany mesh size i SI
pozostają w authoringu, a rzeczywiste objętości, topologia i markery w raporcie
oraz `geometry_assets.fem_domain_mesh_asset`.

Przed siatkowaniem można przeprowadzić kontrolę źródła w Pythonie.

```python
import fullmag as fm

part = fm.ImportedGeometry("sample.stl", units="nm", scale=1.0, name="sample")
evidence = fm.mesh_diagnostics.inspect_stl(part)
print(evidence["extent_m"], evidence["cavity_count"])
```

Współrzędne źródła mnożymy przez skalę każdej osi wyrażoną w metrach na
jednostkę pliku. Zgodność całych krawędzi wyznacza składowe bez tolerancyjnego
scalania wierzchołków. Identyczne trójkąty, także odwrócone, powodują odmowę
przed naprawą lub generowaniem siatki. Klasyfikator sprawdza zamknięcie,
przecięcia i zagnieżdżenie. Liczba wnęk obejmuje granice o nieparzystej
głębokości. Objętość w m³ wynika z parzystości zagnieżdżenia. Pojedynczy
obrys nie dowodzi istnienia powłoki materiałowej o zadanej grubości.
Sprawdzenie zamknięcia nie zmienia trybu podglądu `volume="surface"`.

W raporcie budowy `operation_statuses` wpis `stl_shells` ma zakres
niezmiennego ID obiektu. Metryki dotyczą całego źródła, a lista pierwszych
32 granic służy do prezentacji. Pełne wyniki można odczytać z funkcji
`inspect_stl`. Na obiekcie importowanym wybieramy strefy ręczne, np.
`target={"kind": "box", "center": [0., 0., 0.], "size": [2e-8] * 3}`
w metodzie `mesh.local_rule`. STL nie przechowuje historii CAD, parametrów
przenikania ani stabilnych identyfikatorów prętów. Selekcje parametryczne
wymagają geometrii Woodpile. Zagęszczenie nie odtworzy utraconego detalu.

Dla komponentów STL z typowanymi liczbowymi polami rozmiaru importer
skaluje współrzędne robocze z metrów do mikrometrów przed klasyfikacją
powierzchni. Parametry rozmiaru, airbox i selektory używają tego samego
przelicznika. Węzły wracają do metrów, a statystyki objętości globalnej
oraz każdej domeny do metrów sześciennych przed materializacją MeshIR.
Znaczniki i tożsamość elementów nie zmieniają się. Pola zawierające surowe
wyrażenia Gmsh, nieznane rodzaje pól oraz polityki z dolnymi ograniczeniami
zachowują dotychczasowy układ SI; importer nie interpretuje ich wyrażeń
ani nie zmienia niejawnie jednostek. Dotyczy to również selektorów warstw
brzegowych oraz aktywnych kontroli krzywizny i wąskich obszarów, w tym
ustawień wynikających z presetu. Ta ścieżka nie ma jeszcze dowodu
odporności numerycznej dla rzeczywistego BuckyBall.

Klasyfikacja tworzy płaty z wymuszoną możliwością parametryzacji przed
`createGeometry`. Pojedynczy import korzysta z tej samej ścieżki komponentowej
co wiele importów: lokalny rozmiar materiału jest ograniczony do odzyskanych
objętości, a nie całego prostopadłościanu obejmującego źródło.

Tymczasowy STL granicy zamrożonej siatki magnetycznej jest wyprowadzany
z zewnętrznych ścian komórek objętościowych. Metadane faset mogą zawierać
tylko fizyczny interfejs, pomijając przekroje periodyczne, i nie określają
orientacji całej zamkniętej powłoki. Ściany mające dwóch właścicieli są
wewnętrzne; więcej niż dwóch właścicieli powoduje odrzucenie siatki.
Pozostałe ściany są orientowane na zewnątrz ich komórki, a czworokąty
dzielone na trójkąty. Dotyczy to wyłącznie wejścia pomocniczego generatora
powietrza: zamrożone węzły, komórki, fasety, markery i pary periodyczne
pozostają niezmienione. Nie osłabia to walidacji STL dostarczonego przez
użytkownika ani nie kwalifikuje nowej realizacji PBC w solverze.

Regresja przyjęcia obejmuje generyczny import pustego sześcianu o objętości
materiału 7 i wnęki 1 w universe o objętości 64: powietrze zewnętrzne 56,
łącznie powietrze 57. Wymaga dodatnich objętości Tet4, pełnej rozłącznej
partycji, braku materiału we wnęce, konforemnego interfejsu, zachowania nazw
komponentów, niezależności od globalnego odwrócenia orientacji oraz jawnej
odmowy błędów topologii. BuckyBall jest osobnym rzeczywistym wejściem, nie
zamiennikiem tej regresji ani dowodem zbieżności mikromagnetycznej.

### Podział stref na zakrzywionej powłoce

W badaniu wpływu lokalnej rozdzielczości na fazę wymuszonej odpowiedzi
magnetycznej utrzymujemy ten sam obszar fizyczny. Odróżniamy budowę
powierzchni bazowej od kolejnych podziałów. Obiekt to różnica dwóch
sum warstw prętów. Powietrze obejmuje również wnętrze powłoki.
Wewnętrzny generator OCC stosuje jednostki modelu przeliczone z SI.
Dla punktu $\mathbf x=(x,y,z)$ w metrach, połówek rozmiaru otoczki
$\mathbf b$ w metrach i $r=\max(|x|,|y|)$ w metrach zadajemy pole
docelowego rozmiaru w metrach

```{math}
:label: eq-shell-mesh-size

h(\mathbf x)=\operatorname{clip}_{[h_{\min},h_a]}
\left[h_e+(h_b-h_e)\operatorname{clip}_{[0,1]}((s-r)/d)
 +(g-1)\max(0,\max_{i=1,2,3}(|x_i|-b_i))\right].
```

$\operatorname{clip}$ oznacza obcięcie do podanego przedziału. $h_b$
i $h_{\min}$ to maksimum i minimum obiektu, $h_a$ to maksimum powietrza,
$g$ to bezwymiarowy współczynnik wzrostu. $h_e$ określa rozmiar na
końcach, $s$ początek strefy, $d$ długość przejścia. Te długości
podajemy w metrach. Nie jest to gwarancja granicy każdej krawędzi.
W tym profilu strefy mierzymy od początku układu świata. Nie nakładamy
niejawnie dodatkowych reguł. Traktujemy korektę położeń węzłów P2
jako część przygotowania bazy. Wierzchołki i zewnętrzny brzeg pozostają
nieruchome. Zmiana położenia węzła interfejsu względem kandydata OCC
musi mieścić się w jawnym limicie. Nie jest to miara błędu całej powierzchni
względem CAD. Zachowujemy istniejące zasady innych generatorów.

Niech $F_T$ będzie kwadratową mapą czworościanu rodzica $T$ do przestrzeni
fizycznej w metrach. Współrzędne barycentryczne i stała macierz $A$
opisująca afiniczne zanurzenie dziecka $T'$ w rodzicu są bezwymiarowe.
Przy przecięciu krawędzi w połowie parametru jedno z jej końcowych
położeń odniesienia zastępujemy średnią obu. Daje to

```{math}
:label: eq-shell-subdivide

F_{T'}(\boldsymbol\lambda)=F_T(A\boldsymbol\lambda),\qquad
V_{T'_1}+V_{T'_2}=V_T.
```

$\boldsymbol\lambda$ jest wektorem współrzędnych barycentrycznych dziecka.
$V_T$ to objętość w $\mathrm{m}^3$. Wyznaczamy wszystkie dziesięć
wartości węzłowych przez powyższe złożenie. Dzielimy całą gwiazdę
krawędzi, w tym przylegające powietrze. Sprawdzamy dodatniość
orientacji liniowej oraz dolne ograniczenie wyznacznika ze wszystkich
20 współczynników Bernsteina względem liniowego elementu potomnego.
Dla tej procedury wymagamy wartości większej od 0,10. Przy wyborze
gwiazdy stosujemy dodatkowy margines. Dla potomka na głębokości
$k$ w bieżącym przebiegu wyznaczamy bezwymiarowe
$R=2^k\det J_{T',\mathrm{lin}}/\det J_{T,\mathrm{lin}}$,
gdzie $T$ oznacza element na wejściu do przebiegu. Odrzucamy całą
gwiazdę, jeśli $R<0{,}23$ lub dolne ograniczenie rodzica jest mniejsze
od $0{,}102R$. Po zakończeniu bezpośrednio przeliczamy certyfikat
każdego elementu. Brak wystarczającej
liczby dopuszczalnych krawędzi kończy budowę błędem.

Wykonywalny przykład [Ni-28](../../examples/fem_woodpile_ni28_refinement.py)
tworzy model od geometrii aż do pomiaru odpowiedzi. Ustawienie
`LEVEL = 0` wybiera bazę. Wartości 1 i 2 dzielą odpowiednio 6500 i
14 500 krawędzi bazy na wszystkich końcach. Wartość 3 dodaje do
poziomu 2 kolejny tysiąc podziałów w otoczeniu jednego końca.
Parametry wyznaczają własną serię zbieżności Fullmaga. Wczytanie
siatki autorów jest oddzielną próbą. Poza geometrią P2 wymagane są
jawne rozmiary minimalny i maksymalny obiektu, maksimum i współczynnik
wzrostu powyżej jedności w powietrzu. Każdy podział wymaga dokładnie
jednego z parametrów `outside_xy` lub `bounds`. Wybór odnosi się do
punktu mapy P2 w połowie parametru krawędzi, a priorytet do długości
odcinka między wierzchołkami. Nie łączymy profilu z innymi regułami
rozmiarów ani z importem obcej siatki. Obejmujemy całą geometrię, w tym
powietrze wewnątrz. Zaznaczenie krzywych CAD ma odrębną semantykę.

Reguły na obiekcie wprowadzamy przez `body.mesh.woodpile_shell(...)`
oraz `body.mesh.refine_region(...)`. Pierwsza określa bazowy profil,
druga wybiera środki parametryczne w przedziałach współrzędnych
świata lub poza centralnym kwadratem. Priorytet daje długość cięciwy,
opcjonalnie z liniowym wzrostem wagi od 1 do 1,25 we wskazanym
przedziale $r$. Wielokrotne operacje działają kolejno. Wspólne
`study.build_mesh()` i Solve odczytują zlecenie z
`problem_meta.runtime_metadata.mesh_workflow`. Wynikiem jest jedna
siatka `geometry_assets.fem_domain_mesh_asset` z geometrią kwadratową
oraz raportem `build_report.operation_statuses`. Eksport odtwarza
reguły z parametrami w SI. Zmiana reguł unieważnia poprzednią budowę.
Nie zmieniamy postaci słabej, etapów ani wyboru urządzenia.
Zakres próby to FEM CPU, jeden obiekt i ręcznie zdefiniowana domena
prostopadłościenna. Próba nie kwalifikuje solvera FEM GPU. Oba warianty
FDM mają siatkę regularną i nie stosują tego podziału.

Można zachować wynik przez `study.mesh.save(...)` po Build. Skrypt
z takimi samymi danymi wejściowymi może zastąpić `study.build_mesh()`
przez `study.mesh.load(..., build_requested=True)`. Używamy wówczas
własnego archiwum `.fullmag-mesh`. Weryfikujemy geometrię, reguły,
wyniki operacji i skrót pliku w `mesh_workflow.domain_mesh_sha256`.
Budowanie pełnego ProblemIR sprawdza zgodność archiwum z modelem
również po ponownym wczytaniu skryptu. Zewnętrzną topologię COMSOL
badamy osobno, bez reguł budowy profilu.

Korektę węzłów P2 wykonujemy z jednym wątkiem BLAS na czas całej
optymalizacji. Kolejność redukcji wpływa na kierunek i zakończenie
iteracji L-BFGS-B, a przez to na położenie punktów kontrolnych.
Limit obowiązuje w procesie budującym siatkę i jest przywracany także
po błędzie. Nie zmienia liczby wątków solvera. Porównanie Build i Solve
obejmuje wszystkie współrzędne punktów kwadratowych. Raport zapisuje
wersje Gmsh, NumPy i SciPy. Dla innych wersji bibliotek należy sprawdzić
ponownie geometrię, nawet jeśli zgadza się topologia.

Testy muszą objąć interfejs z powietrzem, odtworzenie mapy rodzica,
objętość, jakość, wyczerpanie budżetu, eksport i ponowne wykonanie.
Dla przykładu Ni-28 oceniamy też spójność niklu, 56 końców, odchylenie
objętości od analitycznej poniżej 1% oraz niezmienność pozostałych
końców przy wyborze jednego. Zgodność faz względem filmu i stabilizacja
przy podziale są osobnymi pomiarami. Samo przygotowanie siatki nie
potwierdza zbieżności odpowiedzi.

(implementation-mapping)=
## 9. Implementation mapping

- `StudyMeshHandle` owns the public study facade.
- `save_mesh_artifact()` and `load_mesh_artifact()` own the native container.
- `export_comsol_mesh()` and `import_comsol_mesh()` own COMSOL MPHTXT v4 interchange.
- `export_gmsh_mesh()` and `import_gmsh_mesh()` own general Gmsh interchange.
- `MeshData` remains the only Python typed-topology owner.
- `build_geometry_assets_for_request()` inlines persisted topology into the
  existing `FemDomainMeshAssetIR` route.

(validation)=
## 10. Validation

Kontrolę korekty przeprowadzić na krawędzi otoczonej trzema czworościanami
w trzech skalach. Zbadać nieruchomy brzeg, współdzielony interfejs bez
znacznika i położenie po wielu iteracjach przy zadanym limicie całkowitym.
Wymagane są zachowanie każdego unieruchomionego punktu, odrzucenie
nienaprawialnej komórki i dodatnie ograniczenie w każdym elemencie po naprawie.

Dla geometrii kwadratowej porównać analityczny przypadek afiniczny i
przesunięcie jednego węzła z wartościami dokładnymi. Zweryfikować zmianę
skali, obrót, translację, degenerację, ujemny wyznacznik przy dodatniej
kwadraturze oraz dodatnie odwzorowanie z nierozstrzygającym ograniczeniem.
Kryterium dla dobrze uwarunkowanych analitycznych stosunków to błąd
bezwzględny do $10^{-12}$. Osobno zbadać wartości po obu stronach interfejsu,
zgodność współrzędnych i błąd położenia na powierzchni. Testy obejmują
zamianę stron interfejsu, permutacje numeracji, sprzeczny punkt przypisany
przez sąsiada, brakujące i nadmiarowe krawędzie oraz odwrócenie wyłącznie
po stronie powietrza. Odcisk po zmianie samego punktu na krawędzi musi się
zmienić. Dla reprezentacji liniowej pozostaje identyczny.

Tests prove native round-trip, digest rejection, authoring mismatch reporting,
quality-report preservation, no-builder reuse, ProblemIR materialization,
COMSOL and Gmsh export/import, explicit external-entity mapping, sidecar unit
enforcement, and Fullmag air marker zero round-trip. Final FEM execution evidence uses the repository container-backed
`just` verification route.

For an accepted mixed prism/pyramid/tetrahedron certificate, Python records a
relative volume error $\epsilon_{V,P}$ and Rust independently recomputes
$\epsilon_{V,R}$. NumPy/LAPACK determinant evaluation and reduction order are
not bitwise identical to Rust scalar determinant arithmetic and sequential
summation. The cross-language evidence comparison is therefore

```{math}
:label: mixed-mesh-volume-evidence-comparison

\left|\epsilon_{V,P}-\epsilon_{V,R}\right|
\leq
\max\!\left(
10^{-12}\max\!\left(\left|\epsilon_{V,P}\right|,
                     \left|\epsilon_{V,R}\right|\right),
4\times10^{-12}
\right).
```

This comparison tolerance is not the physical mesh-acceptance tolerance. Both
implementations still require the relative volume error itself to remain below
$\tau_{V}=10^{-8}$, and dimensional volumes, authored bounds, topology,
markers, conformity, and quality evidence retain their existing stricter
checks. The comparison applies identically before FEM CPU and FEM GPU planning;
FDM CPU and FDM GPU use the separate structured-grid certificate.

Regresje transakcji interaktywnej muszą objąć awarię generowania, PBC,
markerów, planowania i tworzenia runtime, zachowanie poprzedniej generacji
i kontynuacji, izolację dwóch identyfikatorów komend oraz koaleskowanie ich
wyników. Macierz admission musi obejmować running, paused i oba dozwolone
stany bezczynności, również bez opcjonalnych preconditions.

(limitations)=
## 11. Limitations

- Proprietary COMSOL mesh-operation history is not preserved.
- COMSOL import supports Mesh serialization version 4. In COMSOL 6.4, export a
  returned mesh with `fileversion=v44`; v64 Mesh serialization is rejected.
- Complete COMSOL exports may include `vtx` and `edg` blocks. The importer
  validates and consumes those blocks, then intentionally omits them from
  `MeshData`, whose canonical solver topology begins at boundary facets and
  volume cells. A provenance-pinned fixture created by COMSOL qualifies this
  complete-file ingress.
- When a COMSOL round-trip invalidates or omits the Fullmag sidecar, the caller
  must provide both semantic name maps and external geometric-entity maps.
- Higher-order curved elements are rejected.
- An external mesh without names requires explicit maps; Fullmag does not guess
  geometric equivalence.
- Partial stale-mesh reuse remains the separate frozen-magnetic-submesh
  workflow.

(scientific-bibliography)=
## 12. Scientific bibliography

- A. Johnen, J.-F. Remacle, C. Geuzaine, [Geometrical validity of curvilinear finite elements](https://www.sciencedirect.com/science/article/pii/S0021999112005219), Journal of Computational Physics, 2013.

- A. Jacobson, L. Kavan, O. Sorkine-Hornung, “Robust Inside-Outside Segmentation
  using Generalized Winding Numbers,” ACM Transactions on Graphics 32(4), 2013,
  <https://doi.org/10.1145/2461912.2461916>.
- Gmsh API, `gmsh/model/geo/addVolume`,
  <https://gmsh.info/doc/texinfo/gmsh.html#gmsh_002fmodel_002fgeo_002faddVolume>.

- C. Geuzaine and J.-F. Remacle, “Gmsh: a three-dimensional finite element mesh
  generator with built-in pre- and post-processing facilities,” *International
  Journal for Numerical Methods in Engineering* 79(11), 2009,
  <https://doi.org/10.1002/nme.2579>.
- Gmsh 4.1 file-format reference, <https://gmsh.info/doc/texinfo/gmsh.html#MSH-file-format>.
- COMSOL Multiphysics Programming Reference Manual, “Mesh” native text
  serialization and mesh element type documentation.

(source-code-index)=
## 13. Source-code index

| Claim | Path | Stable symbol | Responsibility | Lane | Evidence |
|---|---|---|---|---|---|
| shell-profile | `packages/fullmag-py/src/fullmag/meshing/_gmsh_woodpile_shell.py` | `_size_expression` | Profil rozmiaru od końców do powietrza | FEM CPU | `test_gmsh_woodpile_shell.py` |
| shell-occ | `packages/fullmag-py/src/fullmag/meshing/_gmsh_woodpile_shell.py` | `generate_woodpile_shell` | Budowa wspólnej domeny z geometrii obiektu | FEM CPU | `test_gmsh_woodpile_shell.py` |
| shell-check | `packages/fullmag-py/src/fullmag/meshing/_shell_correction.py` | `correct_edges_nm` | Korekta punktów P2 z ograniczeniem ruchu powierzchni | FEM CPU | `test_gmsh_woodpile_shell.py` |
| shell-edge | `packages/fullmag-py/src/fullmag/meshing/_quadratic_refinement.py` | `_bisect_stars` | Dopuszczenie podziału całej gwiazdy krawędzi | FEM CPU | `test_quadratic_refinement.py` |
| shell-restrict | `packages/fullmag-py/src/fullmag/meshing/_quadratic_refinement.py` | `_restrict_geometry` | Ograniczenie mapy P2 do dzieci | FEM CPU | `test_quadratic_refinement.py` |
| shell-operations | `packages/fullmag-py/src/fullmag/meshing/_curved_workflow.py` | `build_shell` | Kolejność operacji i raport budowy | FEM CPU | `test_woodpile_shell_build.py` |
| shell-archive | `packages/fullmag-py/src/fullmag/meshing/_shell_archive.py` | `validate_shell_inputs` | Kontrola danych wejściowych i wyniku zapisanej budowy | FEM CPU | `test_woodpile_shell_build.py` |
| shell-dsl | `packages/fullmag-py/src/fullmag/meshing/_curved_operations.py` | `normalize_operation` | Sprawdzenie parametrów profilu i stref w SI | FEM CPU | `test_curved_mesh_operations.py` |
| tet10-quality | `packages/fullmag-py/src/fullmag/meshing/_quadratic_geometry.py` | `tet10_quality` | Ograniczenia wyznacznika i całka objętości | FEM CPU/GPU, przygotowanie | `test_quadratic_geometry.py` |
| tet10-geometry | `packages/fullmag-py/src/fullmag/meshing/_quadratic_mesh.py` | `class QuadraticGeometry` | Wspólne punkty, odcisk i walidacja całej siatki | FEM CPU/GPU, przygotowanie | `test_quadratic_mesh.py` |
| tet10-assembly | `packages/fullmag-py/src/fullmag/meshing/_quadratic_mesh.py` | `quadratic_geometry_from_tet10` | Kontrola tożsamości węzłów Tet10 i Tri6 | FEM CPU/GPU, przygotowanie | `test_quadratic_mesh.py` |
| tet10-projection | `packages/fullmag-py/src/fullmag/meshing/_quadratic_projection.py` | `certify_quadratic_candidate` | Korekta i ponowna kontrola orientacji całej siatki | FEM CPU/GPU, przygotowanie | `test_quadratic_projection.py` |
| tet10-occ | `packages/fullmag-py/src/fullmag/meshing/_gmsh_quadratic.py` | `occ_quadratic_candidate` | Pobranie geometrii ze wspólnej siatki po podziałach CAD | FEM CPU/GPU, przygotowanie | `test_gmsh_quadratic.py` |
| tet10-wire | `packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py` | `class MeshData` | Topologia, współrzędne, zapis i ProblemIR | FEM CPU/GPU, przygotowanie | `test_quadratic_mesh_data.py` |
| tet10-artifact | `packages/fullmag-py/src/fullmag/meshing/persistence.py` | `_geometry_from_npz` | Weryfikacja pary tablic binarnych i rzędu geometrii | FEM CPU/GPU, przygotowanie | `test_quadratic_persistence.py` |
| tet10-ir | `crates/fullmag-ir/src/quadratic_geometry.rs` | `QuadraticGeometryIR` | Walidacja strukturalna i identyfikacja geometrii | FEM CPU/GPU, przygotowanie | `quadratic_geometry::tests` |
| tet10-native | `backends/fem/core/fem_quadratic_geometry.cpp` | `validate_quadratic_geometry` | Natywna walidacja i ograniczenie jakobianu | FEM CPU/GPU, przygotowanie | `fem_mesh_contract` |
| tet10-mass | `backends/fem/cpu/mfem/runtime/curved_tet_quadrature.hpp` | `curved_tet_mass_rule` | Dodatnia kwadratura mas | FEM CPU | `curved_magnetic_assembly_contract` |
| tet10-stiffness | `backends/fem/cpu/mfem/runtime/curved_tet_quadrature.hpp` | `CurvedTetDiffusionIntegrator::AssembleElementMatrix` | Zbieżność lokalnej sztywności | FEM CPU | `curved_magnetic_assembly_contract` |
| tet10-stiffness-test | `backends/fem/tests/demag_poisson_contract.cpp` | `curved_diffusion_quadrature_contract` | Całka analityczna P1 i P2 oraz odrzucenie niezbieżnej reguły | FEM CPU | `fem_demag_poisson_contract` |
| tet10-relaxation | `backends/fem/cpu/mfem/interactions/exchange_operator.cpp` | `initialize_exchange_operator_mfem` | Montaż mas i wymiany w relaksacji | FEM CPU | `curved_magnetic_assembly_contract` |
| tet10-dg0 | `backends/fem/core/fem_quadratic_geometry.cpp` | `quadratic_tet_p1_mass` | Dokładne wpisy macierzy dla DG0 | FEM CPU | `curved_magnetic_assembly_contract` |
| tet10-rf | `backends/fem/cpu/frequency_domain/operators/bernstein_exchange_rows.cpp` | `extern "C" FULLMAG_FEM_API int fullmag_fem_bernstein_rf_rows_v2` | Jawny rząd pola i zwarty układ magnetyczny | FEM CPU | `curved_magnetic_assembly_contract` |
| tet10-duffy | `backends/fem/cpu/mfem/runtime/curved_tet_quadrature.hpp` | `curved_simplex_rule` | Dodatnie reguły produktowe trójkąta i czworościanu | FEM CPU | `curved_magnetic_assembly_contract` |
| tet10-weights | `backends/fem/cpu/frequency_domain/operators/bernstein_exchange_rows.cpp` | `extern "C" FULLMAG_FEM_API int fullmag_fem_curved_p1_cell_weights_v1` | Momenty P1 lub macierz zgodna na komórkę w kolejności CSR | FEM CPU | `curved_magnetic_assembly_contract` |
| tet10-native-dg0 | `crates/fullmag-runner/src/native_fem.rs` | `curved_p1_cell_weights` | Spójna projekcja DG0 i wartości regionalnych | FEM CPU | `curved_dg0_projection_uses_cell_moments` |
| tet10-dg0-energy | `crates/fullmag-runner/src/native_fem.rs` | `conservative_dg0_p1_dot_projection` | Zachowanie całki słabej w gęstości energii | FEM CPU | `curved_dg0_projection_uses_cell_moments` |
| tet10-rf-rows | `crates/fullmag-runner/src/frequency_response/open_p2.rs` | `from_csr` | Wagi przekazywane wprost i skala RF | FEM CPU | `curved_rf_p1_and_p2_preserve_native_weights` |
| tet10-handoff | `crates/fullmag-runner/src/lib.rs` | `materialize_study_magnetization_input_with_overlay` | Pełna zgodność geometrii i układu stopni swobody | FEM CPU | `curved_rf_handoff_rejects_moved_support_with_the_same_dof_map` |
| tet10-p2-layout | `crates/fullmag-runner/src/native_fem/p2_magnetization.rs` | `from_dofs` | Pozycje pomocnicze w rzeczywistej kolejności MFEM | FEM CPU | `p2_support_positions_follow_global_geometry` |
| tet10-poisson-rule | `backends/fem/cpu/mfem/runtime/curved_tet_quadrature.hpp` | `curved_tet_rule` | Dodatnie reguły objętości i powierzchni | FEM CPU | `curved_tet_poisson_transfer_and_bound` |
| tet10-poisson-measure | `backends/fem/cpu/mfem/interactions/curved_poisson.hpp` | `poisson_curved_centroid` | Miary i orientacja | FEM CPU | `curved_tet_poisson_transfer_and_bound` |
| tet10-poisson-operator | `backends/fem/cpu/mfem/interactions/demag_poisson_lifecycle.cpp` | `context_initialize_poisson` | Operator potencjału | FEM CPU | `curved_tet_poisson_transfer_and_bound` |
| tet10-poisson-boundary | `backends/fem/cpu/mfem/interactions/demag_poisson_boundary.cpp` | `magnetic_volume_centroid_for_mesh` | Środek i brzeg | FEM CPU | `curved_tet_poisson_transfer_and_bound` |
| tet10-poisson-source | `backends/fem/cpu/mfem/interactions/demag_poisson_rhs.cpp` | `PoissonRhsWorkspace` | Źródło | FEM CPU | `curved_tet_poisson_transfer_and_bound` |
| tet10-poisson-field | `backends/fem/cpu/mfem/interactions/demag_poisson_recovery.cpp` | `recover_demag_poisson_field_impl` | Odzyskanie pola | FEM CPU | `curved_tet_poisson_transfer_and_bound` |
| tet10-poisson-bound | `backends/fem/cpu/mfem/interactions/demag_poisson_error_bound.cpp` | `build_demag_poisson_error_weights` | Dolna granica i odmowa oszacowania | FEM CPU | `curved_tet_poisson_transfer_and_bound` |
| tet10-poisson-rf | `backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp` | `import_modal_shared_domain_mesh` | Topologia, potencjał i sprzężenia | FEM CPU | `curved_tet_modal_edge_geometry` |
| tet10-local-det | `backends/fem/core/fem_quadratic_geometry.cpp` | `quadratic_tet_p1_mass` | Wspólne współczynniki wyznacznika i masy | FEM CPU | `curved_local_interactions_contract` |
| tet10-local-anisotropy | `backends/fem/cpu/mfem/interactions/curved_anisotropy.hpp` | `curved_anisotropy_integral` | Energia, pochodna kierunkowa i pole dla mapy Q2 | FEM CPU | `curved_local_interactions_contract` |
| tet10-local-chord | `backends/fem/cpu/mfem/interactions/anisotropy_uniaxial.cpp` | `uniaxial_anisotropy_energy_difference` | Przyrost energii jednoosiowej po cięciwie | FEM CPU | `curved_local_interactions_contract` |
| tet10-local-dmi | `backends/fem/cpu/mfem/interactions/curved_dmi.hpp` | `compute_curved_dmi_field` | Trzy niezmienniki DMI i projekcja | FEM CPU | `curved_local_interactions_contract` |
| tet10-zeeman | `backends/fem/cpu/mfem/interactions/zeeman_regional_field.cpp` | `project_mapped_field` | Projekcja pola regionalnego na rzeczywistych współrzędnych | FEM CPU | `curved_exchange_zeeman_step_and_projection` |
| tet10-rf-demag-mask | `crates/fullmag-runner/src/frequency_response.rs` | `frequency_response_demag_backend_plan_for_lane` | Wybór źródeł pola w pełnej domenie potencjału RF | FEM CPU | `mapped_rf_excludes_conductor_cells_from_mass_and_drive` |
| tet10-rf-mask | `crates/fullmag-runner/src/frequency_response/open_p2.rs` | `magnetic_markers` | Wybór objętości magnetycznych RF | FEM CPU | `mapped_rf_excludes_conductor_cells_from_mass_and_drive` |
| occ-collapsed-curve | `packages/fullmag-py/src/fullmag/meshing/_gmsh_quadratic.py` | `is_collapsed_occ_curve` | Rozpoznanie zdegenerowanego brzegu ściany | Python / OCC | `test_unknown_curve_requires_a_collapsed_occ_pole` |
| occ-sphere-air | `packages/fullmag-py/tests/test_gmsh_quadratic.py` | `test_real_occ_sphere_and_surrounding_air_share_curved_interface` | Porównanie objętości kuli i pudełka | Python / OCC | `test_real_occ_sphere_and_surrounding_air_share_curved_interface` |
| tet10-dg0-mass | `backends/fem/core/fem_material_runtime.cpp` | `bind_bernstein_moments` | Momenty Bernsteina z lokalnej macierzy masy P1 i przypisania krawędzi | FEM CPU | `curved_two_material_contract` |
| tet10-dg0-rf | `backends/fem/cpu/frequency_domain/operators/bernstein_exchange_rows.cpp` | `assemble_bernstein_dg0_rf_rows` | Oddzielne miary geometryczne i magnetyczne oraz A na komórkach | FEM CPU | `curved_two_material_contract` |
| tet10-dg0-test | `backends/fem/tests/mesh_space_preparation_contract.cpp` | `main` | Styk dwóch komórek o różnych parametrach | FEM CPU | `curved_two_material_contract` |
| curved-tet-scope | `crates/fullmag-plan/src/mesh.rs` | `reject_unsupported_mixed_topology` | Selekcja geometrii i badania, zachowanie żądania RF | FEM CPU | `mapped_magnetic_cpu_scope_distinguishes_the_driven_proxy_from_an_eigensolve` |
| curved-tet-native | `backends/fem/core/fem_context_builder.cpp` | `build_context_from_plan` | Import z walidacją przed inicjalizacją MFEM | FEM CPU | `curved_cpu_admission_contract` |
| curved-tet-armijo | `backends/fem/cpu/mfem/relaxation/projected_gradient_bb.cpp` | `run_projected_gradient_bb_step` | Wymaganie wiarygodnej cięciwy | FEM CPU | `curved_cpu_admission_contract` |
| curved-tet-poisson-proof | `backends/fem/cpu/mfem/interactions/demag_poisson_error_bound.cpp` | `build_demag_poisson_error_weights` | Granica po eliminacji Dirichleta | FEM CPU | `curved_cpu_admission_contract` |
| curved-tet-driven | `crates/fullmag-runner/src/frequency_response.rs` | `frequency_response_demag_backend_plan_for_lane` | Plan sprzężenia pola RF z potencjałem | FEM CPU | `mapped_rf_excludes_conductor_cells_from_mass_and_drive` |
| tet10-rf-v3-abi | `native/include/fullmag_fem.h` | `fullmag_fem_bernstein_rf_rows_v3` | Przekazanie obu miar i macierzy w jednym wywołaniu | FEM CPU | `curved_rf_v3_contract` |
| tet10-rf-v3-cpu | `backends/fem/cpu/frequency_domain/operators/bernstein_exchange_rows.cpp` | `assemble_bernstein_dg0_rf_rows` | Sprawdzenie rozmiarów i całkowanie na aktywnych komórkach | FEM CPU | `curved_rf_v3_contract` |
| tet10-rf-v3-runner | `crates/fullmag-runner/src/frequency_response/open_p2.rs` | `assemble_dg0` | Spójność odcisku geometrii oraz dodatnich wag | FEM CPU | `mapped_rf_v3_binds_dg0_to_cell_order_and_separates_volume_from_moment` |
| tet10-rf-v3-test | `crates/fullmag-runner/src/frequency_response/p2_tests.rs` | `mapped_rf_v3_binds_dg0_to_cell_order_and_separates_volume_from_moment` | Pomiar objętości, wag momentu oraz energii wymiany | FEM CPU | `mapped_rf_v3_binds_dg0_to_cell_order_and_separates_volume_from_moment` |
| tet10-plan-dg0 | `crates/fullmag-ir/src/plan.rs` | `FemFrequencyResponseDg0IR` | Przypisanie materiałów do komórek i identyfikacja | FEM CPU | `mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity` |
| tet10-plan-material | `crates/fullmag-plan/src/fem.rs` | `mapped_rf_material` | Przeniesienie materiałów do planu RF | FEM CPU | `mapped_rf_material_packs_cells_not_shared_vertices` |
| tet10-plan-m0 | `crates/fullmag-runner/src/artifacts.rs` | `bind_mapped_equilibrium_layout` | Porównanie pochodzenia stanu i tablic DG0 | FEM CPU | `mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity` |
| tet10-plan-operator | `crates/fullmag-runner/src/native_fem.rs` | `create_for_dg0_response` | Wspólne dane w polu statycznym i odpowiedzi | FEM CPU | `mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity` |
| tet10-plan-projection | `native/include/fullmag_fem.h` | `fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v3` | Przekazanie miar na współczynnik | FEM CPU | `mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity` |
| tet10-plan-check | `crates/fullmag-runner/src/frequency_response/p2_tests.rs` | `mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity` | Spójność operatorów i równowagi | FEM CPU | `mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity` |
| tet10-static-weight | `backends/fem/core/fem_material_runtime.hpp` | `mapped_dg0_magnetic_measures` | Obie miary wyliczone z tego samego uchwytu | FEM CPU | `mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity` |
| tet10-static-control | `backends/fem/cpu/mfem/relaxation/direct_energy_increment.hpp` | `mapped_dg0_handoff_controls_valid` | Sprawdzenie ograniczenia sferycznego | FEM CPU | `mesh_space_preparation_contract` |
| tet10-static-poisson | `backends/fem/cpu/mfem/relaxation/direct_energy_increment.hpp` | `mapped_dg0_stationarity` | Oszacowanie błędu pola przy przekazaniu | FEM CPU | `mapped_dg0_handoff_requires_independent_finite_upper_bound` |
| tet10-static-source | `crates/fullmag-ir/src/plan.rs` | `from_mapped_fem_plan` | Identyfikacja komórkowych danych materiałowych | FEM CPU | `mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity` |
| tet10-static-transfer | `crates/fullmag-runner/src/frequency_response.rs` | `verify_mapped_dg0_equilibrium_handoff` | Niezależna kontrola przekazania stanu | FEM CPU | `mapped_dg0_handoff_requires_independent_finite_upper_bound` |
| tet10-static-check | `crates/fullmag-runner/src/native_fem.rs` | `mapped_dg0_handoff_requires_independent_finite_upper_bound` | Sprawdzenie odrzucenia niepotwierdzonego progu | FEM CPU | `mapped_dg0_handoff_requires_independent_finite_upper_bound` |
| tet10-retry-invalid | `packages/fullmag-py/src/fullmag/meshing/_quadratic_mesh.py` | `validate` | Indeksy wszystkich niepotwierdzonych komórek | Python / OCC | `test_real_occ_retries_on_same_fragments_and_rebuilds_air_interface` |
| tet10-retry-size | `packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py` | `_apply_mesh_options` | Łączenie pól dolnych i górnych | Python / OCC | `test_quadratic_adaptive.py` |
| tet10-retry-step | `packages/fullmag-py/src/fullmag/meshing/_gmsh_adaptive.py` | `generate_certified_occ_mesh` | Zachowanie CAD i ograniczenia liczby prób | Python / OCC | `test_real_occ_retries_on_same_fragments_and_rebuilds_air_interface` |
| tet10-retry-entity | `packages/fullmag-py/src/fullmag/meshing/_gmsh_occ.py` | `generate_shared_domain_mesh_via_occ` | Wspólna siatka i wybory | Python / OCC | `test_real_occ_retries_on_same_fragments_and_rebuilds_air_interface` |
| tet10-retry-sample | `packages/fullmag-py/src/fullmag/meshing/_gmsh_cad_distance.py` | `measure_cad_deviation` | Rzut próbek na odpowiadające encje OCC | Python / OCC | `test_interpolation_between_exact_arc_nodes_and_face_gap_are_in_si` |
| occ-report-value | `packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py` | `_geometry_diagnostics` | Redukcja bez przesyłania próbek | Python / OCC | `test_build_statistics_use_only_the_final_samples_and_final_domain_markers` |
| occ-report-check | `packages/fullmag-py/src/fullmag/meshing/_gmsh_cad_distance.py` | `measure_cad_deviation` | Weryfikacja próbek krzywych i powierzchni | Python / OCC | `test_build_statistics_use_only_the_final_samples_and_final_domain_markers` |
| occ-report-test | `packages/fullmag-py/tests/test_quadratic_adaptive.py` | `test_build_statistics_use_only_the_final_samples_and_final_domain_markers` | Kontrola po ponowieniu budowy | Python / OCC | `test_linear_build_and_unmeasured_import_never_invent_cad_samples` |
| occ-domain-bounds | `packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py` | `_relative_bounds_by_marker` | Rozkład dolnej granicy po odjęciu marginesu w każdej domenie | Python / FEM | `test_relative_bounds_follow_the_final_markers_and_survive_reordering` |
| occ-domain-bounds-test | `packages/fullmag-py/tests/test_quadratic_mesh_data.py` | `test_relative_bounds_follow_the_final_markers_and_survive_reordering` | Kontrola percentyli, zmiany markerów i permutacji elementów | Python / FEM | `test_relative_bounds_follow_the_final_markers_and_survive_reordering` |
| occ-report-ui | `apps/control-room/src/shared/domain/mesh/qualityStatistics.ts` | `normalizeMeshGeometryDiagnostics` | Odczyt po walidacji wspólnych danych i liczby komórek | Python / OCC | `test_build_statistics_use_only_the_final_samples_and_final_domain_markers` |
| tet10-playback-0 | `crates/fullmag-runner/src/native_fem/p2_magnetization.rs` | `p2_magnetization_space` | pary końców i SHA-256 | FEM / UI | `bernstein_trace_keeps_native_order_separate_from_geometry_and_support` |
| tet10-playback-1 | `crates/fullmag-runner/src/artifacts.rs` | `p2_magnetization_layout` | zapis z pełną maską | FEM / UI | `bernstein_trace_keeps_native_order_separate_from_geometry_and_support` |
| tet10-playback-2 | `crates/fullmag-api/src/router_v2/handlers/data/bernstein_trace.rs` | `sample_trace` | ocena na zweryfikowanych krawędziach | FEM / UI | `bernstein_trace_keeps_native_order_separate_from_geometry_and_support` |
| tet10-playback-3 | `crates/fullmag-api/src/router_v2/handlers/persistence/solutions/study_state.rs` | `get_study_result_magnetization` | przypięty stan z CAS | FEM / UI | `bernstein_trace_keeps_native_order_separate_from_geometry_and_support` |
| tet10-playback-4 | `crates/fullmag-api/src/router_v2/handlers/data/response_source_map.rs` | `resolve_source_map` | odwzorowanie aktywnych DOF | FEM / UI | `bernstein_rf_samples_complex_coefficients_before_amplitude_and_phase` |
| tet10-playback-5 | `crates/fullmag-api/src/router_v2/handlers/data/fields.rs` | `analysis_complex_component_view_values` | widok zespolony lub rzeczywisty po ewaluacji | FEM / UI | `bernstein_rf_samples_complex_coefficients_before_amplitude_and_phase` |
| tet10-playback-6 | `crates/fullmag-runner/src/frequency_response/accepted_artifacts.rs` | `source_indexing` | zapis skrótu MFEM w źródle RF | FEM / UI | `bernstein_rf_samples_complex_coefficients_before_amplitude_and_phase` |
| tet10-playback-7 | `apps/control-room/src/modules/viewport-3d/viewport3dQuadraticSelection.ts` | `prepareBernsteinDisplay` | pełne pokrycie komórek przez nośnik | FEM / UI | `bernstein_trace_keeps_native_order_separate_from_geometry_and_support` |
| tet10-playback-8 | `apps/control-room/src/modules/analysis-plots/components/spatialModeViewerModel.ts` | `sampledSurface` | przypisanie próbek do powierzchni | FEM / UI | `bernstein_rf_samples_complex_coefficients_before_amplitude_and_phase` |
| tet10-cuda-measure | `backends/fem/gpu/cuda/exchange/mapped_exchange.cpp` | `mapped_measures` | Miary na współczynnik | FEM GPU | `fem_cuda_mapped_exchange_contract` |
| tet10-cuda-transfer | `backends/fem/cpu/mfem/interactions/exchange_legacy_gpu_upload.cpp` | `upload_mapped_exchange_csr` | Przekazanie wierszy wymiany z MFEM | FEM GPU | `fem_cuda_mapped_exchange_contract` |
| tet10-cuda-oracle | `backends/fem/tests/cuda_mapped_exchange_contract.cpp` | `void make_mesh` | Dwie komórki z przesuniętymi punktami | FEM GPU | `fem_cuda_mapped_exchange_contract` |
| tet10-cuda-fields | `backends/fem/gpu/cuda/exchange/mapped_exchange.cpp` | `apply` | Obliczenie pola i energii | FEM GPU | `fem_cuda_mapped_exchange_contract` |
| tet10-report-volume | `packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py` | `_build_mesh_statistics_report` | Miary i zewnętrzne ściany po końcowej klasyfikacji | Python / FEM | `test_quadratic_measures_and_exterior_incidence` |
| tet10-report-lookup | `crates/fullmag-api/src/router_v2/handlers/meshing/mesh_cell_geometry.rs` | `cell_geometry` | Odczyt miary geometrycznej z punktów Lagrange’a | Python / FEM | `curved_volume_and_histogram_use_the_same_geometry` |
| tet10-asset-choice | `packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py` | `_asset_geometry_request` | Zgodność żądania geometrii obiektu i domeny z ustawieniami FEM | FEM CPU/GPU geometry input | `test_asset_hints_reach_every_shared_occ_entry_point` |
| tet10-poisson-guard | `backends/fem/cpu/mfem/relaxation/direct_energy_increment.cpp` | `mapped_dg0_stationarity` | Zakres pomiaru normy reszty DG0 i przywrócenie poprzedniego żądania | FEM CPU | `curved_cpu_admission_contract` |
| tet10-poisson-norm | `backends/fem/cpu/mfem/interactions/demag_poisson_hypre.cpp` | `solve_demag_poisson_hypre` | Wyznaczenie normy reszty rozwiązania bieżącego zadania | FEM CPU | `curved_cpu_admission_contract` |
| tet10-mfem | `backends/fem/cpu/mfem/runtime/mfem_mesh_builder.cpp` | `install_quadratic_geometry` | Osobna przestrzeń współrzędnych Lagrange’a w MFEM | FEM CPU/GPU, przygotowanie | `fem_mesh_space_preparation_contract` |
| local-section_mesh | `packages/fullmag-py/src/fullmag/meshing/_section.py` | `section_mesh` | World-space plane intersections for Tet4 cells. | FEM CPU/GPU | `test_mesh_section.py` |
| local-line_probe | `packages/fullmag-py/src/fullmag/meshing/_section.py` | `line_probe` | Ordered positive-length intervals by marker. | FEM CPU/GPU | `test_mesh_section.py` |
| local-minimum-chord | `packages/fullmag-py/src/fullmag/meshing/_section.py` | `minimum_chord` | Shortest complete sampled chord for one material marker. | FEM CPU/GPU | `test_mesh_section.py` |
| region-world-shape | `packages/fullmag-py/src/fullmag/meshing/_region_geometry.py` | `world_region_shape` | Wspólna rama regionu dla pól i OCC | FEM CPU/GPU | `test_geometry_mesh_build.py` |
| region-cylinder-field | `packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py` | `_finite_cylinder_field` | Dwie pokrywy cylindra dla obu limitów | FEM CPU/GPU | `test_geometry_mesh_build.py` |
| local-material-selection | `packages/fullmag-py/src/fullmag/world.py` | `material_pairs` | Rozwinięcie wyboru materiałów do par obiektów | FEM CPU/GPU | `test_local_mesh_rules.py` |
| local-pair-components | `packages/fullmag-py/src/fullmag/mesh_diagnostics.py` | `_interface_components` | Spójność wspólnej granicy po ograniczeniu kulą | FEM CPU/GPU | `test_mesh_diagnostics.py` |
| local-field-selection | `packages/fullmag-py/src/fullmag/meshing/_local_rules.py` | `resolve_local_rules` | Resolve each stable selector | FEM CPU/GPU | `test_local_mesh_rules.py` |
| local-field-installation | `packages/fullmag-py/src/fullmag/meshing/_local_rules.py` | `install_local_zone` | Apply the SI target in Gmsh working units | FEM CPU/GPU | `tests/fem_woodpile_validation/qualify.py` |
| Public API | `packages/fullmag-py/src/fullmag/world.py` | `class StudyMeshHandle` | `save`, `load`, `save_or_load`, `export`, `import_` | FEM CPU/GPU | `test_mesh_persistence.py` |
| Native artifact | `packages/fullmag-py/src/fullmag/meshing/persistence.py` | `save_mesh_artifact` | Atomic container writer | FEM CPU/GPU | Native round-trip and corruption tests |
| Native validation | `packages/fullmag-py/src/fullmag/meshing/persistence.py` | `load_mesh_artifact` | Digest, fingerprint, topology, and semantic validation | FEM CPU/GPU | Mismatch/corruption tests |
| Pinned domain mesh | `packages/fullmag-py/src/fullmag/runtime/scene_document_ir.py` | `_capture_scene_document` | Verifies the native mesh in the script asset root before lowering the Scene | FEM CPU/GPU | Canonical Scene round-trip tests |
| COMSOL export | `packages/fullmag-py/src/fullmag/meshing/persistence.py` | `export_comsol_mesh` | COMSOL MPHTXT v4 and sidecar writer | FEM CPU/GPU | COMSOL interchange tests |
| COMSOL import | `packages/fullmag-py/src/fullmag/meshing/persistence.py` | `import_comsol_mesh` | MPHTXT v4 parser, entity mapping, validation, and new identity | FEM CPU/GPU | COMSOL interchange tests |
| Mixed volume evidence | `crates/fullmag-ir/src/mixed_certificate.rs` | `validate_mixed_certificate_evidence_against_mesh` | Recomputes certificate evidence and distinguishes cross-language rounding tolerance from the physical volume-acceptance limit | FEM CPU/GPU | `fullmag-ir` mixed-certificate regression tests and managed SP4 two-stage smoke |
| Gmsh export | `packages/fullmag-py/src/fullmag/meshing/persistence.py` | `export_gmsh_mesh` | Gmsh 4.1 and sidecar writer | FEM CPU/GPU | Interchange tests |
| Gmsh import | `packages/fullmag-py/src/fullmag/meshing/persistence.py` | `import_gmsh_mesh` | Unit conversion, group mapping, new identity | FEM CPU/GPU | Interchange and air-marker tests |
| Typed topology | `packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py` | `class MeshData` | Canonical arrays, validation, fingerprints, quality serialization | FEM CPU/GPU | Persistence and meshing tests |
| IR ingress | `packages/fullmag-py/src/fullmag/model/problem.py` | `build_geometry_assets_for_request` | Inline persisted mesh in `FemDomainMeshAssetIR` | FEM CPU/GPU | Materialization test |
| Periodic targets | `packages/fullmag-py/src/fullmag/meshing/_local_rules.py` | `periodic_images` | Translate the exact target at periodic faces and corners | FEM CPU/GPU | Source test |
| Canonical mesh policy | `docs/adr/0027-canonical-fem-mesh-policy-and-quality-evidence.md` | `DOC-ANCHOR:canonical-fem-mesh-policy` | Planowana algebra stref, upper/lower bounds, curvature i migracja | Cross-layer contract | planned contract |
| Ręczna transakcja remeshu | `crates/fullmag-cli/src/orchestrator/manual_remesh.rs` | `execute_manual_interactive_remesh` | Kandydat, commit i jawna inicjalizacja z modelu | FEM CPU/GPU | kwalifikacja implementacji w toku |
| Izolacja wyniku komendy | `crates/fullmag-api/src/session.rs` | `remesh_command_completion` | Odczyt strukturalnego wyniku właściwej operacji | Control plane | kwalifikacja implementacji w toku |

| Semantyka powłok STL | `docs/physics/0100-mesh-and-region-discretization.md` | `DOC-ANCHOR:stl-shell-domain-contract` | Zachowanie wnęk, orientacji i partycji materiał/powietrze | FEM CPU/GPU | source contract; managed runtime NOT VERIFIED |
| Klasyfikacja powłok STL | `packages/fullmag-py/src/fullmag/meshing/_stl_shells.py` | `classify_closed_shells` | Manifold, BVH/SAT, objętości ze znakiem i zawieranie | FEM geometry input | 23 source tests; actual BuckyBall source analysis |
| Inspekcja STL | `packages/fullmag-py/src/fullmag/mesh_diagnostics.py` | `inspect_stl` | Skala SI, zagnieżdżenie, wnęki i objętość | FEM geometry input | source contract |
| Kontrola importu | `packages/fullmag-py/tests/test_stl_inspection.py` | `test_scaled_bounds_exact_nesting_no_implicit_coating` | Skala trójosiowa i wnęka bez założenia powłoki | FEM geometry input | source test |
| Wnętrze powłoki | `packages/fullmag-py/src/fullmag/meshing/_stl_shells.py` | `_winding` | Suma zorientowanych kątów bryłowych | FEM geometry input | Concave-parent and nesting source tests |
| Materiał z wnękami | `packages/fullmag-py/src/fullmag/meshing/_gmsh_stl_shells.py` | `material_shell_volumes` | Zewnętrzna pętla i bezpośrednie otwory, owner z element IDs | FEM geometry input | Generic Gmsh cube-domain diagnostics; managed runtime NOT VERIFIED |
| Współrzędne robocze STL | `packages/fullmag-py/src/fullmag/meshing/_gmsh_generators.py` | `_stl_work_coordinate_scale` | Typowane pola liczbowe w mikrometrach; surowe wyrażenia i dolne polityki w SI | FEM CPU/GPU geometry input | source tests; managed BuckyBall NOT VERIFIED |
| Przywrócenie SI | `packages/fullmag-py/src/fullmag/meshing/_gmsh_generators.py` | `_stl_mesh_in_si` | Węzły w metrach i statystyki objętości w metrach sześciennych | FEM CPU/GPU geometry input | `test_work_mesh_returns_si_nodes_and_global_and_domain_volume_statistics`; source proof |
| Eksport granicy zamrożonej siatki | `packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py` | `_write_frozen_boundary_ascii_stl` | Zewnętrzne ściany komórek, orientacja na zewnątrz i domknięcie przekrojów periodycznych w pomocniczym STL | FEM CPU/GPU geometry input | `test_frozen_boundary_stl_export.py`; source tests |
| Regresja współrzędnych STL | `packages/fullmag-py/tests/test_stl_coordinate_conditioning.py` | `test_work_mesh_returns_si_nodes_and_global_and_domain_volume_statistics` | Niezależna kontrola węzłów i globalnych oraz domenowych objętości | FEM CPU/GPU geometry input | source tests |
