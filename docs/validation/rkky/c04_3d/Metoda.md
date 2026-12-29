# C04 3D. Protokół walidacji magnetostatyki i dynamiki Py/Ru/Py

## Pytanie i zakres

Jak zmienia się pole dwóch skończonych ferromagnetyków po wprowadzeniu
skorelowanego uskoku, gdy pionowy odstęp i powierzchniowe stałe IEC
pozostają takie same? Czy dynamika obu warstw po wychyleniu jest zgodna
z pochodną energii i czy wynik zależy od urządzenia?

To test numeryczny operatorów Fullmag. Wykorzystuje
[serie i podział danych C04](../README.md#rozdział-danych) i
[zamrożone dane treningowe](../c04/training.json). Parametry Py i wybór
odległości nawiązują do [Belmeguenai i in.](https://epub.uni-regensburg.de/14927/1/Belmeguenai-PRB07.pdf).
Próbka, uskok, pole i tłumienie są założeniami testu. Nie dysponujemy
mapą obu powierzchni tej próbki z mikroskopii. Efekt magnetostatyczny
skorelowanych nierówności i rolę pól krawędziowych omawiają
[Schrag i in.](https://www.micromagnetics.com/pdfs/schrag_00_neel_orange_peel_coupling.pdf).
Ich model sinusoidalny nie stanowi wzorca liczbowego dla uskoku.

### Geometria

- Kwadrat XY o boku 20 nm. Każda warstwa Py ma grubość 30 nm,
  objętość $V=12\,000\ \mathrm{nm^3}$ i pole rzutu $S=400\ \mathrm{nm^2}$.
  Dla płaskiej próbki dolna warstwa zajmuje $z\in[0,30]$ nm, górna
  $z\in[31{,}48,61{,}48]$ nm.
- W drugiej próbce podnosimy **wszystkie cztery powierzchnie** o 1 nm
  na środkowym kwadracie $10\times10\ \mathrm{nm^2}$. Po odjęciu średniej
  0,25 nm otrzymujemy wysokość RMS $\sqrt{3}/4$ nm i korelację równą 1.
  Zachowujemy objętości. Wpływ nierówności obejmuje powierzchnie zewnętrzne
  i pionowe ścianki uskoku. Jest to jedna deterministyczna realizacja.
- Wszystkie pary IEC wiążą poziome elementy nad tym samym punktem XY.
  Długość pionowej przekładki Ru wynosi $d=1{,}48$ nm. Przy krawędzi uskoku
  odległość między przeciwległymi narożami może wynosić 0,48 nm.
  W tym modelu krawędź nie dodaje bocznych wiązań IEC. Pole magnetostatyczne
  obejmuje całą geometrię. Zmienna grubość przy płaskich warstwach
  pozostaje oddzielną [próbą C03](../README.md#etap-c03-lokalna-grubość-ru).

### Materiał i energia

Dla obu warstw przyjmujemy $M_s=800$ kA/m, $A=13$ pJ/m,
$\gamma/(2\pi)=29{,}5$ GHz/T, $\alpha=0{,}05$,
$\mu_0 H_k=0{,}5$ mT wzdłuż X ($K_u=200\ \mathrm{J/m^3}$) oraz
stałe pole przyłożone $\mathbf B_0=(45,8,17)$ mT. $\gamma$ jest tu
dodatnim modułem w rad/(s T). Do wejścia używającego A/m przekazujemy
$\gamma\mu_0$. W każdym punkcie magnetycznym $|\mathbf m|=1$.
Dla $c=\mathbf m_1\cdot\mathbf m_2$ gęstość powierzchniowa wynosi

$$
w_\mathrm{IEC}=-J_1c-J_2c^2,\qquad
\frac{\partial w_\mathrm{IEC}}{\partial c}=-J_1-2J_2c.
$$

Interpolacja liniowa pomiędzy 1,39 i 1,56 nm daje odpowiednio
$J_1=-107{,}235294$ i $J_2=-22{,}823529$ µJ/m².
W kontroli bez IEC oba współczynniki zerujemy. Dodatni $J_1$ preferuje
ustawienie równoległe. Energia wymiany z raportu zawiera również wymianę
wewnątrz warstw. Tylko dla jednorodnego początku w każdej warstwie
$E_\mathrm{ex}(0)=S w_\mathrm{IEC}$. W każdym odczycie sprawdzamy sumę
energii wymiany, anizotropii, Zeemana i odmagnesowania w dżulach.

## Dwie realizacje przestrzenne

[Scenariusz Rust](../../../../crates/fullmag-runner/tests/rkky_ab/finite.rs)
uruchamia plan w natywnym solverze przez `run_planned_problem_with_callback`.
Wersja płaska korzysta z tabeli powiązanej z przekładką. Dla uskoku
obliczamy skalarne $J_1,J_2$ tym samym prawem i kontrolujemy odstęp,
pole, liczbę par i udział podniesionego obszaru w gotowym planie.
To wejście testowe nie dodaje publicznej składni Pythona dla chropowatości.

| Właściwość | [FDM](../../../../crates/fullmag-runner/tests/rkky_ab/terrace_fdm.rs) | [FEM](../../../../crates/fullmag-runner/tests/rkky_ab/terrace_fem.rs) |
|---|---|---|
| Pole | Splot tensorowy 3D Newella z dopełnieniem zerami, pola własne i wzajemne | Potencjał skalarny P1 na wspólnej domenie z warunkiem Robina |
| Przekładka | Niemagnetyczna szczelina, maski przestrzenne i pary ścian komórek | Jawne pryzmaty niemagnetyczne bez stopni swobody LLG, pary trójkątów |
| Podział $n=4$ | Komórki $5\times5\times1$ nm³ | Równy podział XY co 5 nm, warstwy pryzmatów w Z |
| Podział $n=12$ | Komórki $(5/3)\times(5/3)\times0{,}5$ nm³ | Węzły XY przy $0,\pm2{,}4,\pm4{,}2,\pm5,\pm5{,}8,\pm8{,}5,\pm10$ nm i zagęszczenie Z do 0,5 nm przy styku |
| Pary IEC | $n^2$ | $2n^2$ |
| Urządzenie | Referencyjny CPU lub natywny splot wielowarstwowy CUDA | CPU CG z AMG i tolerancją $10^{-12}$ lub GPU cuDSS |

W FDM generator testowy planuje maski, a potem dodaje pary po sprawdzeniu
obu aktywnych ścian i zgodności kolumn. Publiczny planer zakłada płaskie
powierzchnie przy automatycznym wiązaniu przekładki. W FEM używamy
strukturalnej siatki przygotowanej przez test. Obiekty nominalne opisują
materiały, o położeniu interfejsów rozstrzygają rzeczywiste ściany.
Siatka przechodzi walidację topologii v3 i jakości. Wskaźnik jakości
to piąty percentyl skalowanego jakobianu dla każdej rodziny elementów,
z progiem 0,1. Ru ma tu przenikalność próżni i należy do domeny potencjału.
Test nie obejmuje dynamiki spinów przewodnictwa w Ru.

Obszar powietrza FEM sięga po 24 nm poza obwiednię
$[-10,10]^2\times[0,62{,}48]$ nm. Dla obu podziałów powtarzamy pomiar P i AP
z marginesem 40 nm, zachowując podział przy materiale. Dodatkowo na
$n=4$ badamy wpływ granicy na trajektorię. Dla kontroli bez pola
odmagnesowania pomijamy powietrze zewnętrzne. Pole w domenie skończonej
obciążone jest błędem warunku na granicy i błędem przestrzeni P1.

## Niezależny wzorzec w przestrzeni otwartej

Dla jednorodnej magnetyzacji każdej warstwy korzystamy z ładunków
powierzchniowych $\sigma=\mathbf M\cdot\mathbf n$. Pole własne i wzajemne
uzyskujemy z [całki](reference.py) dla współczynników bezwymiarowych

$$
N_{aa}^{ij}=\frac{1}{4\pi V}
\int_{\partial V_i}\int_{\partial V_j}
\frac{n_a(\mathbf r)n_a(\mathbf r')}{|\mathbf r-\mathbf r'|}\,dS'\,dS .
$$

Odbicia względem płaszczyzn XZ i YZ zerują wyrazy mieszane, a obrót o
90° daje $N_{xx}=N_{yy}$. Każdy uskok to suma ze znakami trzech brył.
Od pełnego prostopadłościanu odejmujemy dolną płytkę i dodajemy górną.
Używamy tożsamości $1/r=(2/\sqrt{\pi})\int_0^\infty\exp(-u^2r^2)\,du$.
Po rozdzieleniu osi całki po przedziałach wykonujemy analitycznie.
Dla reszty przyjmujemy $u=\exp(q)$, $q\in[-28,28]$ z krokiem 1/8,
przy współrzędnych liczonych w nm. [Kontrole](test_reference.py) obejmują
sześcian, translację, wzajemność, ślady 1 i 0 oraz zmianę kroku na 1/16
i granic na $\pm32$. Wzorzec nie wywołuje FFT, Newella ani solvera Poissona.

$$
E_d=\frac{\mu_0 M_s^2 V}{2}\sum_{a=x,y,z}
  \left[N_{aa}^{11}(m_{1a}^2+m_{2a}^2)+2N_{aa}^{12} m_{1a}m_{2a}\right].
$$

Dla magnetyzacji równoległych (P) i antyrównoległych (AP) wzdłuż X
obliczamy $J_d=(E_d^\mathrm{AP}-E_d^\mathrm{P})/(2S)
=-\mu_0 M_s^2 t N_{xx}^{12}$ w J/m². W różnicy używamy wyłącznie
energii magnetostatycznej. Sygnał $\Delta J_d=J_d^\mathrm{uskok}-J_d^\mathrm{płasko}$
mierzy zmianę oddziaływania magnetostatycznego przy stałym IEC.
Dodatni przyrost sprzyja P względem wariantu płaskiego, nawet jeśli oba
$J_d$ pozostają ujemne. Nie przypisujemy go zmianie parametrów Ru.
Oddzielną kontrolę składowej Z zapewnia ustawienie obu wektorów wzdłuż Z.
[Nota o polu własnym](Newell.md) opisuje błąd wykryty tym sposobem w FDM.

## Dynamika stanów niekolinearnych

Przyjmujemy pary $(0{,}6,\pm0{,}8,0)$ i $(0{,}8,\pm0{,}6,0)$.
Znak dodatni dotyczy dolnego filmu. Odpowiadają im początkowe kąty 106,26°
i 73,74°. W obu przypadkach składowa proporcjonalna do $J_2$ jest niezerowa
i ma przeciwny znak pomiędzy próbami. Są to zadane stany początkowe,
bez założenia równowagi. Całkujemy równanie Landaua–Lifszyca–Gilberta

$$
\dot{\mathbf m}_i=
-\frac{\gamma}{1+\alpha^2}\left[
\mathbf m_i\times\mathbf B_i+
\alpha\mathbf m_i\times(\mathbf m_i\times\mathbf B_i)\right].
$$

W chwili początkowej pole wymiany wewnątrz jednorodnego filmu znika.
Równanie jest liniowe względem pola przy ustalonym $\mathbf m_i$,
więc dla średniej objętościowej pochodnej możemy użyć

$$
\langle\mathbf B_i(0)\rangle=\mathbf B_0+
\frac{2K_u}{M_s}m_{ix}\mathbf e_x
-\mu_0 M_s\sum_j N^{ij}\mathbf m_j+
\frac{J_1+2J_2c}{M_s t}\mathbf m_{3-i}.
$$

Wzór obowiązuje dla dwóch jednakowych objętości z pełnym pokryciem IEC.
Nie przedłużamy go na niejednorodne stany późniejsze. Dla średnich
objętościowych $\mathbf y=(\langle\mathbf m_1\rangle,\langle\mathbf m_2\rangle)$
porównujemy $(-3\mathbf y_0+4\mathbf y_1-\mathbf y_2)/(2h)$ z powyższą
pochodną. Błąd dzielimy przez normę maksimum wektora odniesienia.
Odstęp między zapisami wynosi $h=T/8$. W pomiarze pozostaje błąd
różnicy w przód drugiego rzędu.

Czas obserwacji $T=2^{-40}$ s (około 0,9095 ps) jest dokładnie
reprezentowalny w arytmetyce binarnej. RK4 wykonuje 128 lub 256 kroków.
Na uskoku powtarzamy oba kąty przy 256 lub 512 krokach. W wynikach
znajduje się stan początkowy i osiem obserwacji w tych samych chwilach
fizycznych. Kontrola energii w Rust obejmuje każdy przyjęty krok.
Dla P, AP i Z wykonujemy jeden krok i mierzymy energię początkową.
Przestrzenne odchylenie RMS od średniej w warstwie wyznaczamy z tożsamości
$\sqrt{\langle|\mathbf m-\langle\mathbf m\rangle|^2\rangle}
=\sqrt{1-|\langle\mathbf m\rangle|^2}$ dla wektorów jednostkowych,
z wagami objętościowymi komórek lub skupionej masy węzłów P1.

## Kryteria i odtwarzanie

[Protokół](protocol.json) zawiera dokładne przypadki, progi i skrót
kalibracji. [Skrypt oceny](assess_3d.py) wymaga pełnej próby poprzednich
etapów, czystego źródła, zgodnego pakietu bibliotek, wykonania FP64 bez
przejścia na CPU i zgodności wszystkich oczekiwanych grup wyników.
Dla GPU sprawdza dowody wykonania i rezydencji. W FEM liczba rozwiązań
Poissona musi odpowiadać liczbie wywołań prawej strony przy aktywnym
polu, co najmniej cztery na krok. W FDM te liczniki nie są dostępne.
Sprawdzamy wybór splotu 3D, energię, pola i efekt wyłączenia operatora.

| Wielkość | Wymaganie |
|---|---:|
| Maksimum różnicy składowej średniej warstwy między CPU a GPU | $10^{-6}$ |
| Różnica energii całkowitej lub jednej ze składowych między urządzeniami | $10^{-25}$ J |
| Błąd długości wektora w migawkach | $10^{-9}$ |
| Dopuszczalny wzrost energii pomiędzy krokami | $10^{-28}$ J |
| Zmiana średniej warstwy po podwojeniu liczby kroków | $10^{-6}$ |
| Zmiana przy zagęszczeniu siatki lub różnica FDM i FEM na gęstej siatce | 0,002 |
| Wpływ wyłączenia osobno IEC i odmagnesowania w kontroli na uskoku, $n=4$ | każdy powyżej $10^{-6}$ |
| Odchylenie RMS w obu warstwach na końcu obu trajektorii na uskoku, $n=12$ | powyżej 0,001 |
| Względny błąd $E_d(0)$ | FDM $10^{-7}$ na obu siatkach, FEM 5% na gęstej |
| Względny błąd sygnału uskoku na gęstej siatce | 10% |
| Względny błąd pochodnej początkowej na gęstej siatce | 5% |
| Zmiana $E_d(0)$ po powiększeniu domeny FEM i zmiana sygnału względem wzorca | 2% |

Przy porównaniach średnich przyjmujemy maksimum po warstwach,
chwilach i współrzędnych. Próby z dwiema siatkami i ustalonymi progami
są walidacją dla zadanej geometrii. Nie wyznaczają rzędu zbieżności,
częstotliwości rezonansu, czasu przełączania ani rozkładu statystycznego
chropowatości. Wykonanie kontroli operatorów oraz kwalifikacja materiałowa
z [C04](../README.md#wynik-obliczeń) mają osobne wyniki.
