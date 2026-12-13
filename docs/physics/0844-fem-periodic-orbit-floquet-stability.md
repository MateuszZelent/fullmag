# Stabilność okresowych orbit LLG i LLGS — FEM CPU

(problem-statement)=

Etap stabilności odczytuje zbieżną orbitę z wcześniejszego etapu zachowawczego 2A, wymuszonego 2B lub autonomicznego z prądem 2C. Widmo opisuje wzrost małych zaburzeń pełnej orbity. Dodatni inkrement wykładnika Floqueta sygnalizuje niestabilność liniową.

Realizację HBM-S2 w trybie FEM GPU FP64 wraz z próbami wykonania opisuje
[nota 0853](0853-fem-gpu-nonlinear-orbits-and-floquet.md).
Ograniczenia SLEPc, różnic centralnych i TW w tej nocie dotyczą ścieżki CPU.

(governing-equations)=

Dla fazy $\theta=\omega_p t$ oraz jednostkowego magnetyzowania $\mathbf m_\star(\theta)$ prawą stronę LLG definiuje

```{math}
:label: floquet-gilbert-rhs
\mathbf F(\mathbf m,\theta) =
-\frac{\gamma_0}{1+\alpha^2}
\left[\mathbf m\times\mathbf H(\mathbf m,\theta)
+\alpha\mathbf m\times(\mathbf m\times\mathbf H(\mathbf m,\theta))\right],
\quad
\mathbf H=\mathbf H_{\rm eff}(\mathbf m)+\mathbf H_c\cos\theta+\mathbf H_s\sin\theta.
```

Przed obliczeniem pochodnych solver odtwarza z zapisanej orbity
prędkość, porównuje ją z prawą stroną pełnego równania ruchu i sprawdza
obie miary błędu względem `orbit_residual_rtol`. W pierwszej mierze
dzieli normę różnicy po wszystkich fazach i spinach przez większą
z norm prędkości i prawej strony. W drugiej mierze szuka największego
błędu pojedynczego spinu w pojedynczej fazie. Lokalny mianownik to maksimum z norm lokalnej prędkości i prawej
strony oraz pierwiastka ze średniego kwadratu szybkości na całej orbicie. Każda zapisana para węzła i fazy ma w tej kontroli jednakową
wagę. Dla 2C do prawej strony wchodzi też moment prądowy przy prądzie
wybranego punktu.

W teście z dwoma spinami zmiana pola jednego z nich o $1{,}25\cdot10^{-8}$
względem pola odniesienia daje błąd globalny około
$1{,}25\cdot10^{-8}/\sqrt{2}$. Przy tolerancji $10^{-8}$ dopiero kontrola
lokalna odrzuca tę orbitę. Solver kończy wtedy pracę po jednym obliczeniu
pola na całej siatce faz, zanim zbuduje macierz wariacyjną.

Dla bazy ortonormalnej $W(\theta)$ w płaszczyźnie stycznej i $\delta\mathbf m=W\eta$ równanie wariacyjne przy ustalonej fazie RF ma postać

```{math}
:label: floquet-tangent
\dot\eta=A(\theta)\eta,\qquad
A(\theta)=W^\mathsf T D_{\mathbf m}\mathbf F(\mathbf m_\star,\theta)W-
W^\mathsf T\dot W .
```

W przypadku skończonej domeny HBM reper ma być okresowy. Wyraz $-W^\mathsf T\dot W$ uwzględnia zmianę współrzędnych stycznych w czasie. $\delta\mathbf H_{\rm eff}$ obejmuje aktywne interakcje źródłowego FEM. Pole RF pozostaje jawnie w pochodnej momentu przez $\delta\mathbf m\times\mathbf H$. Dla wymuszonej orbity faza generatora jest stałym odniesieniem. Dla autonomicznej orbity, w sektorze $Q=0$, $\dot{\mathbf m}_\star$ wyznacza rozwiązanie wariacyjne z mnożnikiem $1$.

```{math}
:label: floquet-hill
\sum_{h'=-K_F}^{K_F} A_{h-h'} \eta_{h'}
-\mathrm i h\omega_p \eta_h=\mu\eta_h,\qquad
\rho=\exp(2\pi\mu/\omega_p),\quad
-\omega_p/2\le\operatorname{Im}\mu<\omega_p/2 .
```

W skończonej geometrii HBM zaburzenie obejmuje wszystkie aktywne węzłowe stopnie swobody. W falowodzie o niezmiennym przekroju przestrzeń modulacji jest osiowa. Dla źródła TW-Bloch-S2 2A wprowadzamy fazę $\theta=\omega_p t-k_0 x$ i podstawiamy

```{math}
:label: floquet-tw-sidebands
\delta\mathbf m(x,t)
=\exp(\mu t-\mathrm i Qx)\,W(\theta)\sum_h \widehat\eta_h\exp(\mathrm ih\theta),
\qquad \kappa_h=Q+h k_0.
```

Operator liniowego przyrostu pola $\mathcal B(\kappa_h)$ działa na każdej harmonicznej **kartezjańskiego** zaburzenia, po pomnożeniu przez $W$. Dla okresowego amplitudowego pola testowego $\xi$ oznaczamy harmoniczną przez $\widehat{\xi}_h$. Macierz operatora przestrzennego przy ustalonym $Q$ spełnia

```{math}
:label: floquet-tw-field
\widehat{\delta\mathbf H}_h
=\mathcal B(\kappa_h)\widehat{(W\eta)}_h,
\qquad \mathcal L_Q\eta
=W^{\mathsf T}\delta\mathbf F
 -\omega_pW^{\mathsf T}(\partial_\theta W)\eta
 -\omega_p\partial_\theta\eta
=\mu\eta.
```

Tutaj $\delta\mathbf F$ jest pochodną pełnego momentu Gilberta względem $\delta\mathbf m$ i $\delta\mathbf H$. Pole orbity jest liczone dla $h k_0$. Przyrost pola korzysta z tej samej dyskretyzacji przekroju. W wymianie składowa osiowa drugiej pochodnej daje $-\kappa_h^2$, a równanie potencjału demagnetyzacji ma operator $-\Delta_\perp+\kappa_h^2$ z warunkami Dirichleta źródłowego modelu.

### Pasma wymiany stożka 2A w falowodzie

W teście fali biegnącej przekrój jest trójkątem prostokątnym równoramiennym
o przyprostokątnej $L_\perp=20\,\mathrm{nm}$. Swobodny brzeg i spójna
macierz masy jednego elementu P1 dają trzy wartości własne operatora
$-\Delta_\perp$. Po pomnożeniu przez $L_\perp^2$ są to $0$, $12$ i $36$.
Przy braku tłumienia i demagnetyzacji jednorodny na przekroju stożek
o kącie $\beta=0{,}8\,\mathrm{rad}$ rozwiązuje pełne LLG.
W bazie obracającej się z nośną każda wstęga i każdy mod przekroju
dają blok styczny o wymiarze dwa. Dla $\kappa_h=Q+h k_0$ otrzymujemy

```{math}
:label: floquet-tw-exchange-bands
\begin{aligned}
D_\omega &= \frac{2\gamma_0 A_{\rm ex}}{\mu_0 M_s},\qquad
\omega_p = \gamma_0 H_0+D_\omega k_0^2\cos\beta,\\
\lambda_j L_\perp^2 &\in \{0,12,36\},\qquad
a_{jh} = \lambda_j+\kappa_h^2,\\
\mu_{jh,\pm} &=
\mathrm i\left(2D_\omega k_0\kappa_h\cos\beta-h\omega_p\right)
\pm D_\omega\sqrt{a_{jh}\left(k_0^2\sin^2\beta-a_{jh}\right)} .
\end{aligned}
```

Ujemny argument pierwiastka daje dwie linie neutralne. Dla $a_{jh}=0$
blok ma dwa zerowe pierwiastki charakterystyczne i tylko jeden niezależny
wektor własny. Jest nim styczna fazowa. Drugi kierunek zmienia kąt
stożka i z czasem przesuwa fazę, ponieważ częstość zależy od amplitudy.

Indeks $h$ w tym wzorze odnosi się do bazy obracającej się z nośną.
W tym przykładzie domknięty okresowo reper transportu równoległego
obraca się względem niej o jeden pełny obrót na okres.
Współrzędne wstęgi mają zatem harmoniczne $h-1$ i $h+1$.
Do porównania obu obcięć bierzemy wstęgi spełniające $|h|+1\le K_F$.
Dla $K_F=3$ żadna wstęga z $|h|=3$ nie spełnia limitu $10^{-3}$
na względną normę skrajnych harmonicznych w paśmie $K_F+1$.

### Linearyzacja LLGS dla autonomicznej orbity 2C

Prąd $J_{\rm dc}$ jest równy prądowi zaakceptowanego punktu kontynuacji. Przy wyznaczaniu orbity Tier 2C solver rozwiązuje pełne, nieliniowe [równanie LLGS](0849-autonomous-stno-shno-current-branch.md). W Tier 3 zaburzamy wyłącznie magnetyzację tej orbity. Dla statycznego pola zewnętrznego, zerowych kwadratur RF i $\mathbf Q=0$ otrzymujemy

```{math}
:label: floquet-dc-torque
A(\theta)=W^\mathsf T
\left[
 D_{\mathbf m}\mathbf F(\mathbf m_\star,\theta)
 +D_{\mathbf m}\mathbf T_J(\mathbf m_\star,J_{\rm dc})
\right]W-W^\mathsf T\dot W,\qquad
\delta J_{\rm dc}=0 .
```

Moment $\mathbf T_J$ zawiera już przeliczenie Gilberta. Dwa znormalizowane odchylenia na sferze dostarczają pochodnej pola i pochodnej jawnego momentu. Uwzględniamy m.in. zależność sprawności Slonczewskiego od kąta oraz obie składowe SOT. Nie dodajemy do widma zmiennych korektora PALC, warunku fazowego ani więzu bilansu mocy. Przed usunięciem kierunku przesunięcia czasu solver weryfikuje pełną orbitę i residuum wektora fazowego w oryginalnym operatorze Hilla.

Mnożnik równy jedności wynika z dowolności początku czasu. Do oceny zaniku zaburzeń poprzecznych pomijamy tylko jeden odizolowany mod fazowy. Przy zlewaniu się dwóch mnożników blisko jedności znak zaniku pozostaje nierozstrzygnięty. Inny wykładnik o wyraźnie dodatniej części rzeczywistej nadal stwierdza niestabilność. Punkty po dwóch stronach minimum prądu mają różne indeksy kontynuacji, również wtedy, gdy wartości prądu są identyczne.

W teście osiowego CPP na czworościanie wszystkie cztery spiny wykonują
ten sam obrót. Częstość wynosi $\omega_p=(0{,}6+0{,}4m_z)\,\mathrm{s^{-1}}$,
a sprawność momentu jest proporcjonalna do $1/(5-3m_z)$. Współczynnik
momentu w równaniu dla $m_z$ przy ustalonym prądzie dobieramy tak,
aby zrównoważyć tłumienie $\alpha=0{,}018$ na wybranym stożku.
Po zróżniczkowaniu przy **stałym** prądzie jednorodny mod amplitudowy
ma wykładnik

```{math}
:label: floquet-dc-cpp-fold
\mu =
\frac{\alpha(1-m_z^2)}{1+\alpha^2}
\left(0{,}4\,\mathrm{s^{-1}}-\frac{3\omega_p}{5-3m_z}\right).
```

Przy $m_z=1/12$ ten wykładnik znika. Szybkość obrotu zależy od
$m_z$, więc przyrost amplitudy powoduje liniowo narastające przesunięcie
fazy. Dwa mnożniki równe jedności mają wspólny wektor własny. Na każdą
z sześciu krawędzi przypada wymiana o częstości $60\,\mathrm{s^{-1}}$.
Pozostałe sześć mnożników ma wtedy moduł około $2{,}47\cdot 10^{-19}$.
Test przy $m_z=1/12$ i po obu stronach w odległości $10^{-7}$ sprawdza,
czy żądanie dwóch wiodących wykładników nie prowadzi do zastąpienia
nierozdzielonego modu amplitudowego silnie tłumionym modem wymiennym.

### 2.1. Niezależny przestrzenny $Q$ dla wymuszonej komórki 2B

Dla wymuszonej 2B orbity na jawnie periodycznej P1-komórce zaburzenie ma niezależny od harmonicznej czasowej Blochowski wektor przestrzenny $\mathbf Q$:

```{math}
:label: floquet-periodic-cell-bloch
\delta\mathbf m(\mathbf r,t)=e^{\mu t-\mathrm i\mathbf Q\cdot\mathbf r}
W(\theta)\sum_{h=-K_F}^{K_F}\widehat\eta_h(\mathbf r)e^{\mathrm ih\theta},
\qquad \widehat\eta_h(\mathbf r+\mathbf R_a)=\widehat\eta_h(\mathbf r).
```

W dyskretyzacji nodalnej nie narzucamy fazy przez postprocessing. Operator rozszerzenia $C(\mathbf Q)$ przypisuje każdemu węzłowi klasy periodycznej fizyczną fazę względem reprezentanta klasy:

```{math}
:label: floquet-periodic-cell-seam
C(\mathbf Q)_{i,r(i)}=e^{-\mathrm i\mathbf Q\cdot(\mathbf r_i-\mathbf r_{r(i)})},\qquad
\widehat{\boldsymbol\xi}_{h,\rm full}=C(\mathbf Q)\widehat{\boldsymbol\xi}_{h,\rm cell},\qquad
\widehat{\boldsymbol\xi}_{h,b}=e^{-\mathrm i\mathbf Q\cdot\mathbf R_{ab}}
\widehat{\boldsymbol\xi}_{h,a}.
```

Wektor $\mathbf Q$ jest signed i należy do przestrzeni rozpiętej przez translacje rzeczywistych par period-pair. Dyskretny operator P1 wymiany jest składany jako $K_{\mathbf Q}=C(\mathbf Q)^\mathsf H K C(\mathbf Q)$; dla masy używanej przez projekcję pola analogicznie $M_{\mathbf Q}=C(\mathbf Q)^\mathsf H M C(\mathbf Q)$. Zapis przez kowariantną pochodną obwiedni $D_{\mathbf Q}=\nabla-\mathrm i\mathbf Q$ jest równoważny w ciągłej przestrzeni, lecz na skończonej siatce P1 może dać inną przestrzeń aproksymacji niż jawne dyskretne $C(\mathbf Q)^\mathsf H K C(\mathbf Q)$; oracle dla tej implementacji musi używać tego samego dyskretnego $C(\mathbf Q)$.

Dla wymuszonej komórki każda harmoniczna czasowa $h$ używa tego samego wektora $\mathbf Q$. Wykładniki porównuje się w głównym pasie Floqueta, a repliki czasowe dopasowuje po przesunięciu indeksu harmonicznej przy niezmienionym $\mathbf Q$. Ustalona faza RF wyklucza dopasowanie mnożnika Goldstone’a w 2B, także dla $\mathbf Q=0$. Dla otwartego obszaru powietrza z warunkiem Dirichleta i jednorodnym $M_s$ solver uwzględnia przestrzenny przyrost pola demagnetyzacyjnego. Przy $\mathbf Q\ne0$ odrzuca DMI, IPMA, wymianę międzywarstwową i exchange bias. W TW-Bloch-S2 2A obowiązuje $\kappa_h=Q+h k_0$ i solver zachowuje surowy wykładnik.

Przemnożenie amplitudy przez $\exp(\mathrm i\ell\theta)$ zachowuje pole fizyczne wraz z przekształceniem $(Q,\mu)\mapsto(Q-\ell k_0,\mu-\mathrm i\ell\omega_p)$ dla całkowitego $\ell$. Przy ustalonym $Q$ i $k_0\ne0$ przesunięcie harmonicznej oznacza inną przestrzenną wstęgę boczną. Certyfikacja porównuje widma przy tym samym $Q$ i dwóch obcięciach, zachowując położenie wstęgi w surowym wykładniku. Warunek Goldstone'a dotyczy autonomicznej orbity przy $Q=0$.


### Dynamiczna demagnetyzacja okresowej orbity 2B

Potencjał Poissona zachowuje rząd P1 lub P2 z orbity źródłowej,
a magnetyzacja używa węzłów P1. $C_\phi(\mathbf Q)$ rozwija potencjał
z pominięciem całych klas Dirichleta. $C_m(\mathbf Q)$ rozwija trzy
składowe magnetyczne na węzłach magnetycznych. Oba używają fazy
$e^{-\mathrm i\mathbf Q\cdot(\mathbf r-\mathbf r_{\mathrm{rep}})}$.
Pełna sztywność potencjału $P$ i źródło ładunku $B$ pochodzą
z operatora Poissona orbity. Dla każdej fazy stosujemy

```{math}
:label: floquet-periodic-cell-demag
P_{\mathbf Q}=C_\phi^\dagger P C_\phi,\qquad
B_{\mathbf Q}=C_\phi^\dagger B C_m,\qquad
\delta\mathbf H_{\mathrm d,\mathbf Q}
=-W_m^{-1}B_{\mathbf Q}^\dagger P_{\mathbf Q}^{-1}
 B_{\mathbf Q}\widehat{\boldsymbol\xi}.
```

Macierz $W_m$ zawiera sumy mas skupionych ważonych $M_s$ na
magnetycznych klasach periodycznych. Znak wynika z
$\mathbf H_{\mathrm d}=-\nabla\phi$. Macierz $P_{\mathbf Q}$ jest
dodatnio określona dla otwartego airboxu z jednorodnym warunkiem
Dirichleta. Gałąź pola podstawowego i kontrola residuum orbity
używają jej pierwotnego operatora przy $\Gamma$. W sektorze
zaburzenia $\mathbf Q\ne0$ zastępujemy przyrost demagnetyzacji
wyrażeniem {eq}`floquet-periodic-cell-demag`. Sztywność używa zwykłych
gradientów funkcji bazowych potencjału, a faza pojawia się w macierzach rozszerzenia.

Dla $\mathbf Q\ne0$ solver składa gęsty dopełniacz Schura dla najwyżej 1024 wolnych
klas potencjału i sprawdza residuum Poissona dla każdej kolumny
źródła. Stosuje się ten sam dopełniacz we wszystkich fazach danego
wywołania. Zakres wymaga magnetyzacji P1, potencjału z klasami periodycznymi
źródła, stałego $M_s$, jawnego airboxu Dirichleta i otwartej granicy.
Klasy krawędzi P2 przejmują translacje z redukcji statycznej.

W punkcie $\Gamma$ i dla tego samego periodycznego zadania Dirichleta
wykorzystujemy liniowość pola magnetostatycznego przy ustalonej siatce
i materiale. Kolejne kolumny wyznaczamy z przestrzennych wektorów
bazowych, które mają wartość 1 na wybranej składowej wszystkich węzłów
jednej klasy magnetycznej i 0 na pozostałych. Każda kolumna przechodzi
przez rzeczywisty solver Poissona orbity wraz z jego kontrolą residuum
i odzyskiwaniem pola. Przygotowanie operatora wymaga trzech rozwiązań
na każdą aktywną klasę. W kolejnych fazach stosujemy tę samą
macierz do rzeczywistej i urojonej części zaburzenia. Flaga ABI
`FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_BLOCH_DEMAG`
poświadcza wyłącznie projekcję dla niezerowego $\mathbf Q$.

W sektorze $\mathbf Q\ne0$ część urojona źródła na klasie bez translacji
jest dokładnie zerowa i można pominąć jej całkowanie. Każda niezerowa
część urojona wchodzi do równań niezależnie od jej amplitudy. Na siatce
testowej z trzema klasami magnetycznymi i jedną parą połączonych węzłów
daje to dziewięć rzeczywistych i trzy urojone obciążenia. Rozwiązanie
z potencjałem P2 ma cztery swobodne stopnie swobody. Kontrola porównuje
wynik z analitycznym rozwiązaniem słabego równania również po dodaniu
stałego pola poprzecznego o składowych $+5\cdot10^8$ i
$-5\cdot10^8\,\mathrm{A\,m^{-1}}$. To test utraty cyfr przy odejmowaniu
dużych pól. Pole stałe nie może zmienić pochodnej pola po magnetyzacji,
choć zmienia samą orbitę i równanie jej zaburzeń.

### Modulacja długofalowa według kryterium Lighthilla

Dla pojedynczej, izolowanej gałęzi zachowawczej rozwijamy częstość
liniową do drugiego rzędu wokół nośnej. Krzywizna $D$ jest drugą
pochodną częstości kątowej w kierunku modulacji przy nośnej.
Przesunięcie częstości doliczamy jako $N_{\rm eff}p$ w tej samej
normalizacji działania co współczynnik Kerra. Równanie obwiedni
w układzie poruszającym się z prędkością grupową ma postać
$-\mathrm i\partial_t a=-(D/2)\partial_x^2 a+N_{\rm eff}|a|^2a$.
Jednorodna obwiednia ma moduł $\sqrt p$ i obraca się z częstością
$N_{\rm eff}p$. Linearyzacja w jej układzie obrotowym daje w
składowych rzeczywistej i urojonej człony poza przekątną
$-\varepsilon_q$ oraz $\varepsilon_q+2N_{\rm eff}p$. Wiodące tempo
wzrostu dla podpisanej modulacji $q$ wynosi

```{math}
:label: floquet-lighthill-growth
\varepsilon_q=\frac{Dq^2}{2},\qquad
\lambda_{\rm grow}=\sqrt{\max\!\left(0,-\varepsilon_q
(\varepsilon_q+2N_{\rm eff}p)\right)}.
```

Przy $D N_{\rm eff}<0$ i dodatnim $p$ istnieje przedział wzrostu
$0<q^2<-4N_{\rm eff}p/D$. Maksimum wynosi $|N_{\rm eff}|p$ dla
$q^2=-2N_{\rm eff}p/D$. Zero oznacza brak wykładniczego wzrostu
w tym zachowawczym modelu obwiedni. Metoda wymaga małego działania,
gładkiej krzywizny i modulacji w długofalowym zakresie rozwinięcia
wokół nośnej. Tłumienie, RF, sąsiadujące gałęzie i dalekie wstęgi
wymagają widma Floqueta odpowiedniej orbity. [Oryginalna praca Lighthilla](https://doi.org/10.1093/imamat/1.3.269).

### Progi Suhla i przedziały utraty stabilności

W przybliżeniu rezonansowej pary modów o dodatnich tłumieniach $\Gamma_1$
i $\Gamma_2$ amplitudy jednej wstęgi i sprzężonej wstęgi przeciwnej
spełniają układ o generatorze

```{math}
:label: floquet-suhl-pair
\mathsf B =
\begin{pmatrix}
-\Gamma_1 + \mathrm{i}\Delta_n(p)/2 & g(p)\\
g(p)^* & -\Gamma_2 - \mathrm{i}\Delta_n(p)/2
\end{pmatrix},\qquad
\Delta_n(p)=\omega_1(p)+\omega_2(p)-n\omega_p(p).
```

Dla rozpadu trójmagnonowego $n=1$, $g(p)=V_3 A_{\rm p}$ i $p=|A_{\rm p}|^2$.
Dla rozpraszania czteromagnonowego $n=2$ i $g(p)=W_4 A_{\rm p}^2$.
Współczynniki $V_3$ i $W_4$ zawierają symetryzację pary w konwencji
amplitudy $A_{\rm p}$ znormalizowanej do wybranego działania odniesienia.
Podstawienie czysto urojonej wartości własnej $\mathsf B$ do jego
wielomianu charakterystycznego daje granicę wzrostu

```{math}
:label: floquet-suhl-marginality
|g(p)|^2 =
\Gamma_1\Gamma_2\left[1+
\left(\frac{\Delta_n(p)}{\Gamma_1+\Gamma_2}\right)^2\right].
```

Wzrost jest dodatni po stronie większego $|g(p)|^2$. Dla stałej
$\Delta_n$ próg działania wynosi odpowiednio prawą stronę
{eq}`floquet-suhl-marginality` dzieloną przez $|V_3|^2$ oraz jej
pierwiastek dzielony przez $|W_4|$. W drugim rzędzie przybliżenie
$\Delta_2(p)=\Delta_2(0)+d p$ przyjmuje nachylenie uwzględniające
przesunięcia własne pompy i przesunięcia krzyżowe wstęg. Równanie
progowe jest wtedy kwadratowe. Za próg przyjmuje się pierwszą granicę
otwartego przedziału wzrostu. Styczność w granicach rozdzielczości arytmetycznej oraz zerowe sprzężenie dają
nieskończony próg w zakresie modelu pary. Dla pierwszego rzędu
implementacja przyjmuje stałe odstrojenie.

(symbols-and-si-units)=

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $a$ | Wolna obwiednia o działaniu $p$. | $1$ |
| $q$ | Podpisana liczba falowa modulacji wzdłuż zadanego kierunku. | $\mathrm{rad\,m^{-1}}$ |
| $D$ | Kierunkowa krzywizna dyspersji kątowej w punkcie nośnej. | $\mathrm{rad\,m^2\,s^{-1}}$ |
| $N_{\rm eff}$ | Współczynnik Kerra w normalizacji działania $p$. | $\mathrm{rad\,s^{-1}}$ |
| $\varepsilon_q$ | Parzysta poprawka dyspersyjna wstęgi modulacji. | $\mathrm{rad\,s^{-1}}$ |
| $\lambda_{\rm grow}$ | Maksymalne wykładnicze tempo wzrostu modulacji. | $\mathrm{s^{-1}}$ |
| $\mathbf m$ | Magnetyzowanie jednostkowe. | $1$ |
| $\mathbf m_\star$ | Zbieżna orbita jednostkowa. | $1$ |
| $\delta\mathbf m$ | Zaburzenie styczne. | $1$ |
| $\gamma_0$ | Współczynnik giromagnetyczny dla pola H. | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\alpha$ | Tłumienie Gilberta. | $1$ |
| $\mathbf F$ | Prawa strona pełnego LLG. | $\mathrm{s^{-1}}$ |
| $\mathbf H$ | Pole całkowite. | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\rm eff}$ | Pole efektywne FEM. | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_c$ | Kwadratura cosinusowa RF. | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_s$ | Kwadratura sinusowa RF. | $\mathrm{A\,m^{-1}}$ |
| $\theta$ | Faza okresowego przebiegu. | $\mathrm{rad}$ |
| $t$ | Czas. | $\mathrm{s}$ |
| $W$ | Okresowa baza styczna. | $1$ |
| $\eta$ | Współrzędne zaburzenia. | $1$ |
| $A$ | Generator wariacyjny. | $\mathrm{s^{-1}}$ |
| $\mu$ | Wykładnik Floqueta. | $\mathrm{s^{-1}}$ |
| $L_Q$ | Macierz Hilla przed przesunięciem widma dla danego wektora Blocha. | $\mathrm{s^{-1}}$ |
| $\mathbf v$ | Zespolony wektor własny w pierwotnych współrzędnych harmonicznych. | $1$ |
| $\widetilde\mu$ | Wykładnik po odjęciu przesunięcia rozdzielającego sprzężone widma. | $\mathrm{s^{-1}}$ |
| $\mu_{\rm R}$ | Wykładnik obliczony ilorazem Rayleigha na pierwotnej macierzy. | $\mathrm{s^{-1}}$ |
| $\rho$ | Mnożnik Floqueta. | $1$ |
| $\omega_p$ | Częstość podstawowa. | $\mathrm{s^{-1}}$ |
| $h$ | Indeks harmonicznej wyjściowej. | $1$ |
| $h'$ | Indeks harmonicznej wejściowej. | $1$ |
| $K_F$ | Rząd obcięcia Hilla. | $1$ |
| $N$ | Liczba aktywnych węzłów skończonej orbity 2C. | $1$ |
| $\mathbf Q$ | Signed kartezjański wektor Blocha w rozpiętości aktywnych period-pair; w TW 2A osiowy. | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf R_a$ | Rzeczywista translacja pary period-pair komórki źródłowej. | $\mathrm m$ |
| $C(\mathbf Q)$ | Dyskretne nodalne rozszerzenie fazy Blocha od reprezentantów do pełnych węzłów P1. | $1$ |
| $K_{\mathbf Q}=C^H K C$ | Dyskretna P1 macierz wymiany po projekcji pełnego nodalnego operatora przez C(Q). | Zgodnie z formą źródłową |
| $M_{\mathbf Q}=C^H M C$ | Dyskretna P1 masa Ms po projekcji pełnego nodalnego operatora przez C(Q). | Zgodnie z formą źródłową |
| $D_{\mathbf Q}$ | Ciągła kowariantna pochodna obwiedni $\nabla-\mathrm i\mathbf Q$. | $\mathrm{m^{-1}}$ |
| $\mathbf r$ | Położenie węzła albo reprezentanta klasy period-pair. | $\mathrm m$ |
| $k_0$ | Osiowa liczba falowa nośnej. | $\mathrm{rad\,m^{-1}}$ |
| $x$ | Współrzędna osiowa. | $\mathrm m$ |
| $\widehat\eta_h$ | Harmoniczna współrzędnych stycznych. | $1$ |
| $a_h$ | Współczynnik unormowanej funkcji kosinusowej dla dodatniego indeksu. | $1$ |
| $b_h$ | Współczynnik unormowanej funkcji sinusowej dla dodatniego indeksu. | $1$ |
| $S_h$ | Unitarny blok zmiany bazy między parą funkcji rzeczywistych i parą harmonicznych zespolonych. | $1$ |
| $\xi$ | Okresowa amplituda kartezjańskiego zaburzenia. | $1$ |
| $\widehat{\xi}_h$ | Harmoniczna amplitudy kartezjańskiej. | $1$ |
| $\kappa_h$ | Osiowa liczba falowa $h$-tej wstęgi. | $\mathrm{rad\,m^{-1}}$ |
| $L_\perp$ | Długość przyprostokątnej przekroju falowodu. | $\mathrm m$ |
| $\beta$ | Kąt między magnetyzacją stożka a osią falowodu. | $\mathrm{rad}$ |
| $D_\omega$ | Współczynnik dyspersji wymiany w jednostkach częstości kątowej. | $\mathrm{m^2\,s^{-1}}$ |
| $\lambda_j$ | Wartość własna ujemnego laplasjanu P1 dla modu przekroju o indeksie $j$. | $\mathrm{m^{-2}}$ |
| $a_{jh}$ | Suma poprzecznej wartości własnej i kwadratu osiowej liczby falowej wstęgi. | $\mathrm{m^{-2}}$ |
| $\mu_{jh,\pm}$ | Surowy wykładnik dla modu przekroju, wstęgi i jednej z dwóch gałęzi. | $\mathrm{s^{-1}}$ |
| $\mathcal B(\kappa_h)$ | Pochodna pola FEM w sektorze wstęgi. | $\mathrm{A\,m^{-1}}$ |
| $\widehat{\delta\mathbf H}_h$ | Harmoniczna przyrostu pola efektywnego. | $\mathrm{A\,m^{-1}}$ |
| $\delta\mathbf F$ | Przyrost prawej strony pełnego równania Gilberta. | $\mathrm{s^{-1}}$ |
| $\mathcal L_Q$ | Operator Blocha–Hilla na amplitudzie stycznej. | $\mathrm{s^{-1}}$ |
| $\Delta_\perp$ | Laplasjan na przekroju. | $\mathrm{m^{-2}}$ |
| $\ell$ | Całkowity indeks przesunięcia reprezentacji. | $1$ |
| $W^\mathsf T\dot W$ | Koneksja czasowa okresowego repera. | $\mathrm{s^{-1}}$ |
| $\mathbf v_{\rm phase}$ | Współrzędne styczne wektora przesunięcia fazy autonomicznej orbity. | $\mathrm{s^{-1}}$ |
| $\dot{\mathbf v}_{\rm phase}$ | Pochodna czasowa współrzędnych wektora fazowego. | $\mathrm{s^{-2}}$ |
| $\mathsf B$ | Generator rezonansowej pary po odjęciu wspólnego obrotu. | $\mathrm{s^{-1}}$ |
| $\Gamma_1$ | Tłumienie amplitudy pierwszej wstęgi. | $\mathrm{s^{-1}}$ |
| $\Gamma_2$ | Tłumienie amplitudy drugiej wstęgi. | $\mathrm{s^{-1}}$ |
| $\Delta_n(p)$ | Odstrojenie od harmonicznej pompy. | $\mathrm{rad\,s^{-1}}$ |
| $n$ | Rząd procesu, 1 lub 2. | $1$ |
| $\omega_1(p)$ | Częstość kątowa pierwszej wstęgi. | $\mathrm{rad\,s^{-1}}$ |
| $\omega_2(p)$ | Częstość kątowa drugiej wstęgi. | $\mathrm{rad\,s^{-1}}$ |
| $\omega_p(p)$ | Częstość kątowa pompy. | $\mathrm{rad\,s^{-1}}$ |
| $A_{\rm p}$ | Znormalizowana amplituda pompy. | $1$ |
| $p$ | Działanie w normalizacji amplitudy pompy. | $1$ |
| $g(p)$ | Zespolona częstość sprzężenia w generatorze. | $\mathrm{s^{-1}}$ |
| $V_3$ | Wierzchołek trójmagnonowy w normalizacji amplitudy. | $\mathrm{s^{-1}}$ |
| $W_4$ | Wierzchołek czteromagnonowy w normalizacji amplitudy. | $\mathrm{s^{-1}}$ |
| $d$ | Pochodna odstrojenia względem działania. | $\mathrm{rad\,s^{-1}}$ |
| $P$ | Pełna sztywność Poissona. | $\mathrm{m}$ |
| $B$ | Pełny operator źródła magnetycznego. | $\mathrm{A\,m}$ |
| $P_{\mathbf Q}$ | Sztywność Poissona w sektorze Blocha. | $\mathrm{m}$ |
| $B_{\mathbf Q}$ | Źródło magnetyczne w sektorze Blocha. | $\mathrm{A\,m}$ |
| $C_\phi(\mathbf Q)$ | Rozwinięcie wolnego potencjału skalarnego. | $1$ |
| $C_m(\mathbf Q)$ | Rozwinięcie magnetyzacji wektorowej. | $1$ |
| $W_m$ | Skupiona masa magnetyczna klas periodycznych. | $\mathrm{A\,m^2}$ |
| $\delta\mathbf H_{\mathrm d,\mathbf Q}$ | Przyrost pola demagnetyzacji. | $\mathrm{A\,m^{-1}}$ |
| $\widehat{\boldsymbol\xi}$ | Kartezjańska amplituda zaburzenia w danej fazie. | $1$ |
| $\phi$ | Potencjał magnetostatyczny. | $\mathrm{A}$ |
| $M_s$ | Jednorodna magnetyzacja nasycenia. | $\mathrm{A\,m^{-1}}$ |
| $J_{\rm dc}$ | Podpisana gęstość prądu wybranego punktu orbity. | $\mathrm{A\,m^{-2}}$ |
| $\mathbf T_J$ | Jawny moment prądowy po przeliczeniu Gilberta. | $\mathrm{s^{-1}}$ |
| $a_{\rm tet}$ | Długość każdej z trzech prostopadłych krawędzi w teście P1. | $\mathrm{m}$ |
| $s_{\rm tet}$ | Wartość własna laplasjanu gwiazdy czterowęzłowej. | $1$ |
| $A_{\rm ex}$ | Sztywność wymiany jednorodnego materiału magnetycznego. | $\mathrm{J\,m^{-1}}$ |
| $H_0$ | Dodatnie pole statyczne wzdłuż osi precesji. | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni. | $\mathrm{H\,m^{-1}}$ |
| $r_{\rm ex}$ | Stosunek częstości pierwszego niejednorodnego modu wymiany do częstości Larmora. | $1$ |
| $\rho_{s_{\rm tet},\pm}$ | Para mnożników dla przestrzennego modu wymiany w teście P1. | $1$ |
| $K_{u2}$ | Stała anizotropii jednoosiowej czwartego rzędu w teście równikowym. | $\mathrm{J\,m^{-3}}$ |
| $m_z$ | Składowa jednostkowego namagnesowania wzdłuż osi precesji. | $1$ |
| $u_0$ | Stosunek częstości precesji w polu osiowym do częstości podstawowej w teście polaryzacji. | $1$ |
| $u_3$ | Bezwymiarowa amplituda trzeciej harmonicznej pochodnej pola w teście polaryzacji. | $1$ |
| $c_{ij}$ | Bezwymiarowy koszt przypisania dwóch modów między obcięciami. | $1$ |
| $d_{ij}$ | Niezgodność kierunków lub podprzestrzeni po wyrównaniu harmonicznych. | $1$ |
| $r_{\rm pol}$ | Liczba niezależnych kierunków w porównywanej podprzestrzeni. | $1$ |
| $U_{\rm c}$ | Baza ortonormalna grupy modów z mniejszego obcięcia po ograniczeniu do wspólnego pasma. | $1$ |
| $U_{\rm f}$ | Baza ortonormalna grupy modów z większego obcięcia po ograniczeniu do wspólnego pasma. | $1$ |
| $\mathsf L_{\rm pol}$ | Blok Hilla dla pary przeciwnych polaryzacji kołowych w teście dopasowania. | $\mathrm{s^{-1}}$ |

(assumptions-and-validity)=

Wynik dotyczy małych zaburzeń zbieżnej orbity w jej własnym modelu przestrzennym. Dodatni $\operatorname{Re}\mu$ opisuje wzrost wykładniczy. Mnożnik na okręgu jednostkowym może wymagać analizy krotności i bloków Jordana. Klasyfikację blisko progu należy zestawić z błędem obcięcia i rozdzielczością zapisanej orbity.

(python-api)=

`study.stages.add_floquet_stability` wskazuje wcześniejszy etap przez `orbit_stage_id`. `arc_step_selector` wybiera punkty FRC lub gałęzi prądowej 2C. `modulation_q_grid` zawiera różne wektory w $\mathrm{rad\,m^{-1}}$. Dwa wektory są równe, jeśli każda para ich składowych jest równa w FP64. Zera $-0$ i $+0$ są równoważne. Przeciwne wektory $+Q$ i $-Q$ przy $Q\ne0$ opisują osobne sektory. W falowodzie TW-Bloch-S2 2A modulacja jest osiowa. Dla wymuszonej periodycznej orbity 2B wektor kartezjański leży w przestrzeni rozpiętej przez translacje aktywnej komórki P1. Każdy punkt 2B wykorzystuje siatkę i certyfikat par periodycznych orbity źródłowej. Parametry `hill_harmonics`, `num_exponents` i `goldstone_multiplier_tol` są bezwymiarowe. Tolerancja mnożnika Goldstone’a dotyczy orbit autonomicznych 2A i 2C przy $Q=0$.

| Parametr | Typ | Domyślnie | SI | Walidacja | Znaczenie | Realizacja | IR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| StudyStagesBuilder.add_floquet_stability.orbit_stage_id | str | required | $1$ | Niepusty identyfikator wcześniejszego etapu HBM 2A, 2B, 2C albo TW-Bloch-S2 2A. | Źródło okresowego stanu FEM. Dla 2B natywny runner ponownie wiąże pełne RF quadratures, fingerprint fizyki, dokładną MeshIR i `periodic_mesh_certificate_v6`. | FEM CPU P1 FP64, FEM GPU FP64 dla HBM według 0853 | study.orbit_stage_id |
| StudyStagesBuilder.add_floquet_stability.arc_step_selector | str \| Sequence[int] | last | $1$ | last, all albo rosnąca lista indeksów FRC lub gałęzi prądowej 2C. | Wybór punktów z kontynuacji PALC. | FEM CPU P1 FP64, FEM GPU FP64 dla HBM według 0853 | study.arc_step_selector |
| StudyStagesBuilder.add_floquet_stability.modulation_q_grid | Sequence[Sequence[float]] | [(0, 0, 0)] | $\mathrm{rad\,m^{-1}}$ | Wektory muszą być skończone i różne. W falowodzie 2A TW każdy wektor jest osiowy. W skończonym HBM jedynym sektorem jest Q=0. W periodycznym 2B wektor leży w przestrzeni translacji komórki P1. | Sektor zaburzenia wykorzystuje pełną transformację węzłową $C(Q)$. W 2B Q pozostaje stałe dla wszystkich harmonicznych czasowych. | FEM CPU P1 FP64, FEM GPU FP64 dla HBM według 0853 | study.modulation_q_grid |
| StudyStagesBuilder.add_floquet_stability.hill_harmonics | int \| None | None | $1$ | 1..31, co najmniej rząd źródła, ograniczenie pamięci FEM. | Obcięcie szeregu Floqueta. | FEM CPU P1 FP64, FEM GPU FP64 dla HBM według 0853 | study.hill_harmonics |
| StudyStagesBuilder.add_floquet_stability.num_exponents | int | 12 | $1$ | 1..256 i najwyżej rozmiar przestrzeni stycznej. | Liczba wiodących wykładników. | FEM CPU P1 FP64, FEM GPU FP64 dla HBM według 0853 | study.num_exponents |
| StudyStagesBuilder.add_floquet_stability.goldstone_multiplier_tol | float | 1e-06 | $1$ | (0, 1e-2]. | Tolerancja neutralnego mnożnika dla autonomicznych 2A i 2C przy Q=0. Wymuszona 2B nigdy nie żąda mnożnika Goldstone’a, także w Γ. | FEM CPU P1 FP64, FEM GPU FP64 dla HBM według 0853 | study.goldstone_multiplier_tol |

Przykład [fem_floquet_frc_stability.py](../../examples/fem_floquet_frc_stability.py).

```python
"""FEM CPU stability on the three branches of the rotating-field FRC."""

from pathlib import Path
import runpy

# %% Compute the damped, driven nonlinear orbits by pseudo-arclength continuation.
example = Path(__file__).with_name("fem_driven_frc_foldover.py")
study = runpy.run_path(str(example))["study"]

# %% Analyze orbits on both outer branches and between the two folds.
study.stages.add_floquet_stability(
    stage_id="frc_stability",
    orbit_stage_id="frc_foldover",
    arc_step_selector=[32, 320, 460],
    modulation_q_grid=[(0.0, 0.0, 0.0)],
    hill_harmonics=5,
    num_exponents=6,
)
```


`fullmag.analysis.lighthill_sideband_growth` zwraca skalarne tempo
wzrostu w $\mathrm{s^{-1}}$ dla jednego kierunku i podpisanego $q$.
Wywołujący dostarcza krzywiznę dyspersji i współczynnik Kerra
w tej samej normalizacji działania. Funkcja pracuje poza `ProblemIR`.

`fullmag.analysis.suhl_pair_threshold` przyjmuje wymagane parametry
nazwane `order` (1 albo 2), `damping_1_per_s` i
`damping_2_per_s` (dodatnie, skończone), `detuning_rad_s`
(skończone) oraz `coupling_per_s` (skończone rzeczywiste lub zespolone).
`detuning_slope_rad_s` jest skończone, domyślnie zero, a wartość niezerowa
dotyczy drugiego rzędu. Wynikiem jest wymiarowo zgodne działanie $p$.
Parametry pochodzą z danego modelu modów i zachowują jego normalizację.
Warunek zakłada rozdzieloną parę i stałe tłumienia. W pobliżu wielu
pokrywających się rezonansów analizuje się widmo Hilla.

`fullmag.analysis.floquet_stability_crossings(artifact_folder)` czyta
zakończony artefakt `fullmag.floquet_stability.v1`. Wymaga rozpoznanego
`source_orbit_kind` i sprawdza w każdym rekordzie, że `max_growth_per_s`
jest maksimum części rzeczywistych zapisanych `exponents_per_s` z tego
samego sektora i punktu. Czytnik porównuje także każdy zespolony
mnożnik z wykładnikiem według $\rho=\exp(2\pi\mu/\omega_p)$.
Dla HBM obowiązuje pas główny. W TW czytnik zachowuje surowy wykładnik.
Przy ocenie certyfikatu fazy sprawdza jego tolerancję i uwzględnia
możliwość zapisania tylko wiodącej części widma. W TW przy $\Gamma$
mnożnik z innej wstęgi może być równy jedności po wykładniczym
odwzorowaniu. Weryfikacja fazy dotyczy wstęgi przy
$|\operatorname{Im}\mu|<\omega_p/2$.
Dla autonomicznej orbity przy $Q=0$ certyfikat Goldstone'a jest wymagany
także wtedy, gdy lista wiodących wykładników pomija kierunek fazy.
Przy niezerowym $Q$ czytnik odrzuca ten certyfikat. Dla `driven_frc` i
`periodic_driven_frc_2b` obecność certyfikatu przerywa analizę, również
przy $Q=0$. `goldstone_policy` jest sprawdzane, jeśli pole występuje.
Jego brak pozostaje zgodny z zapisanymi artefaktami TW-Bloch-S2.

Dla pełnego zapisu 2C porównujemy rząd źródła, żądane $K_F$,
rzędy obu rozwiązań i wymiar $2N[2(K_F+1)+1]$. Liczba faz operatora to
najmniejsza liczba nieparzysta nie mniejsza od liczby zapisanych faz
ani od $4(K_F+1)+1$. Każdej fazie odpowiada jedno
obliczenie pola orbity. Dla $N$ aktywnych węzłów różnicowanie centralne
na CPU wymaga dodatkowo $4N$ obliczeń pola. Pochodna kierunkowa na GPU
wymaga $2N$ działań. Skończony układ 2C wyklucza przestrzenną fazę Blocha.
Czytnik zachowuje zgodność ze skróconymi wynikami CPU bez metadanych pasma.
Wynik GPU musi zawierać potwierdzenie każdego wywołania, zgodne z urządzeniem
i rodzajem orbity. Identyfikator urządzenia pozostaje stały w całej serii.

Dla każdego wektora $\mathbf Q$ czytnik odtwarza rozdzielczość znaku
wzrostu $\max(\omega_p,1\,\mathrm{s}^{-1})(10^{-8}+e)$ i porównuje ją
z wartością zapisaną przez solver. Wielkość $e$ to największa z czterech
względnych miar błędu obejmujących residuum orbity, błąd wsteczny pary
własnej, zmianę widma po zwiększeniu obcięcia i przesunięcie repliki.
W TW ostatni składnik pomijamy. Residuum orbity musi być mniejsze
od jedności i mieścić się w tolerancji źródłowej, jeśli zapisano ją
w metadanych. Starsze wyniki TW pomijają tę tolerancję. Składnik $10^{-8}$ uwzględnia szerokość
grupowania bliskich temp wzrostu przy wyborze wiodących modów.

Analizator zwraca oba końce każdego przedziału o przeciwnych
rozstrzygniętych znakach wzrostu, wraz z
indeksami i certyfikatami oryginalnych punktów. Nierozstrzygnięte punkty
mogą znaleźć się wewnątrz przedziału. Kolejność kontynuacji stosuje indeks
przyjętego punktu. Na zagięciu częstość może maleć. Przedziały opisują
przejścia w opublikowanych widmach, a dokładny próg wymaga gęstszych
punktów źródłowych. Rozpoznanie procesu Suhla wymaga dodatkowo
identyfikacji rezonansowej pary i jej sprzężenia. Obecność neutralnego modu
Goldstone'a sama w sobie nie rozstrzyga o stabilności poprzecznej. Narzędzia analizy czytają wyniki po zakończeniu
symulacji i działają poza `ProblemIR`.

| Parametr | Typ | Domyślnie | SI | Walidacja | Znaczenie | Realizacja | IR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| fullmag.analysis.lighthill_sideband_growth.frequency_curvature_rad_m2_per_s | float | required | $\mathrm{rad\,m^2\,s^{-1}}$ | Skończona. | Kierunkowa krzywizna częstości kątowej. | Analiza wyniku w Pythonie | Poza ProblemIR |
| fullmag.analysis.lighthill_sideband_growth.kerr_coefficient_rad_per_s | float | required | $\mathrm{rad\,s^{-1}}$ | Skończony. | Współczynnik Kerra w normalizacji $p$. | Analiza wyniku w Pythonie | Poza ProblemIR |
| fullmag.analysis.lighthill_sideband_growth.action | float | required | $1$ | Skończone i nieujemne. | Działanie obwiedni. | Analiza wyniku w Pythonie | Poza ProblemIR |
| fullmag.analysis.lighthill_sideband_growth.q_rad_per_m | float | required | $\mathrm{rad\,m^{-1}}$ | Skończona wartość ze znakiem. | Liczba falowa modulacji. | Analiza wyniku w Pythonie | Poza ProblemIR |
| fullmag.analysis.suhl_pair_threshold.order | int | required | $1$ | 1 albo 2. | Rząd procesu. | Analiza wyniku w Pythonie | Poza ProblemIR |
| fullmag.analysis.suhl_pair_threshold.damping_1_per_s | float | required | $\mathrm{s^{-1}}$ | Skończone i dodatnie. | Tłumienie pierwszej wstęgi. | Analiza wyniku w Pythonie | Poza ProblemIR |
| fullmag.analysis.suhl_pair_threshold.damping_2_per_s | float | required | $\mathrm{s^{-1}}$ | Skończone i dodatnie. | Tłumienie drugiej wstęgi. | Analiza wyniku w Pythonie | Poza ProblemIR |
| fullmag.analysis.suhl_pair_threshold.detuning_rad_s | float | required | $\mathrm{rad\,s^{-1}}$ | Skończone. | Odstrojenie przy zerowym działaniu. | Analiza wyniku w Pythonie | Poza ProblemIR |
| fullmag.analysis.suhl_pair_threshold.coupling_per_s | complex | required | $\mathrm{s^{-1}}$ | Skończony moduł. | Wierzchołek normalizowanej pary. | Analiza wyniku w Pythonie | Poza ProblemIR |
| fullmag.analysis.suhl_pair_threshold.detuning_slope_rad_s | float | 0.0 | $\mathrm{rad\,s^{-1}}$ | Skończone, niezerowe wyłącznie dla rzędu 2. | Nachylenie odstrojenia względem działania. | Analiza wyniku w Pythonie | Poza ProblemIR |
| fullmag.analysis.floquet_stability_crossings.artifact_folder | str lub Path | required | $1$ | Katalog zakończonego artefaktu v1 z kompletem sektorów. | Zapis widm Floqueta. | Analiza wyniku w Pythonie | Poza ProblemIR |

```python
# %% Próg znormalizowanej pary o stałych tłumieniach
from fullmag.analysis import suhl_pair_threshold

threshold = suhl_pair_threshold(
    order=1, damping_1_per_s=2.0e6, damping_2_per_s=2.0e6,
    detuning_rad_s=0.0, coupling_per_s=20.0e6,
)
assert abs(threshold - 0.01) < 1.0e-12
```

(problem-ir)=

`StudyIR::FloquetStability` przechowuje wybór orbity i parametry spektralne. Dla toru referencyjnego plan wskazuje natywny FEM CPU P1 FP64. Jawne żądanie GPU w trybie ścisłym wiąże wspierane etapy HBM z orbitą rozwiązaną na tym samym urządzeniu. Dla 2B plan przechowuje Q jako signed wektor kartezjański; źródłowy fingerprint i dokładny `MeshIR` wraz z `periodic_mesh_certificate_v6` muszą być zgodne z planem Floqueta. Orbitę wymuszoną przechowuje się jako pełne próbki [faza][węzeł][xyz], równe na klasach period-pair przy Q=0. Zapis wyniku przypina plan i punkt źródłowy. Dla źródła 2C zapisujemy dodatkowo podpisany prąd `source_current_density_a_per_m2`, częstość orbity `source_angular_frequency_rad_s`, certyfikowane residuum `source_relative_llgs_residual` oraz informację `dc_torque_linearized` o uwzględnieniu pochodnej momentu.

(round-trip-and-failure-semantics)=

Źródło musi być ukończonym etapem z tego samego przebiegu, mieć zgodny plan i siatkę oraz reprezentować pełny okres bez powtórzonej próbki końcowej. Wymuszony przebieg zachowuje częstość i obie laboratoryjne kwadratury z wybranego punktu. Dla 2C sprawdzamy historię gałęzi, moce, zgodność planu, sumy SHA-256 próbek i punktu. Zmiana prądu przez PALC nie zmienia pozostałych parametrów modelu ani polaryzacji. Każde widmo wyznacza się dla prądu odczytanego z odpowiedniego punktu.

Rząd Hilla musi pokrywać rząd zapisanej orbity. Liczba próbek `output_phase_count` musi mieścić się w zakresie od $2K+1$ do 128. Gdy w skrypcie pominięto `hill_harmonics`, domyślne pięć harmonicznych zwiększa się do rzędu źródła lub zmniejsza do pasma rozróżnialnego na krótszej siatce. Przykładowo domyślna orbita 2A daje osiem harmonicznych, a orbita o jednej harmonicznej zapisana na trzech fazach daje jedną. Po ustaleniu rzędu zapisujemy konkretną liczbę w ProblemIR. Operator kontrolny wymaga nieparzystej siatki o co najmniej $4(K+1)+1$ punktach. Dla $K=31$ albo dla 128 faz wejściowych powstaje wewnętrzna siatka 129 punktów.

Żądanie urządzenia i metody (requested intent) pozostaje w metadanych. Zrealizowany tor (resolved execution) podaje backend, urządzenie i precyzję. Błędy walidacji (validation errors) wskazują wejście i przyczynę przerwania. Niedopuszczone kombinacje (unsupported combinations) są jawnie odrzucane.

(discrete-realization)=

Nowe punkty wymuszonej gałęzi 2B w pliku `points.jsonl` zawierają `phase_samples_sha256`. Skrót obejmuje bajty wszystkich próbek namagnesowania w kolejności faz, węzłów i składowych, zapisane w formacie FP64 little-endian. Przed obliczeniem stabilności solver sprawdza zgodność odczytanych próbek z tym skrótem. Dla starszych gałęzi 2B bez skrótu zachowuje kontrolę struktury zapisu i ponownie oblicza pełne residuum orbity.

Operator wariacyjny korzysta z tych samych aktywnych węzłów i jednostek co solver orbity. Pochodna ramy stycznej jest liczona spektralnie na siatce fazowej operatora. Koneksja jest częścią antysymetryczną $W^\top\dot W$. W skończonej domenie HBM reprezentacje mają środek masy współczynników Fouriera w przedziale od $-1/2$ do $1/2$ indeksu harmonicznej. Certyfikat porównuje wynik przy dwóch obcięciach i sprawdza obie repliki HBM przesunięte o jedną harmoniczną tej samej linii własnej. W falowodzie TW dobór i porównanie wektorów własnych są przeprowadzane przy ustalonym $Q$ z zachowaniem przestrzennych wstęg. Wynik obejmuje $\mu$, $\rho$ i rozdzielczość oceny znaku wzrostu. Obejmuje ona szerokość grupy bliskich wykładników przy obcięciu listy oraz oszacowanie błędu spektralnego. Dla 2B operator pola używa pełnego, laboratoryjnego prawa Gilberta i obu zapisanych quadratures RF. Przy niezerowym Q native tworzy dyskretne $C(Q)^\mathsf H K C(Q)$ oraz $C(Q)^\mathsf H M C(Q)$ z rzeczywistych P1 form źródłowego FEM; `use_consistent_mass=true` wybiera spójną masę $M_s$, a `false` lub brak ustawienia wybiera zważoną masę skupioną.

Dla wymiany w komórce okresowej solver przygotowuje raz dla danego $\mathbf Q$ odwzorowanie $-(2/\mu_0)M_{\mathbf Q}^{-1}K_{\mathbf Q}$, wyrażone w $\mathrm{A\,m^{-1}}$. Dla masy spójnej rozwiązuje układy z kolejnymi kolumnami macierzy sztywności za pomocą rozkładu Cholesky’ego. Dla masy skupionej dzieli każdy wiersz przez masę odpowiedniej klasy okresowej. To samo odwzorowanie działa na trzy składowe zaburzenia we wszystkich fazach orbity.

Pochodną lokalnego pola anizotropii jednoosiowej i kubicznej solver oblicza analitycznie w każdym reprezentancie. Rzeczywista macierz pochodnych mnoży zespolone zaburzenie. Węzły połączone warunkiem okresowym muszą mieć zgodne osie łatwe, z dokładnością do znaku. Stałe pole zewnętrzne i zadane pole RF mają zerową pochodną po namagnesowaniu, lecz wchodzą do wariacji momentu siły przez zmianę kierunku namagnesowania. Przy $\mathbf Q=0$ solver stosuje opisany wyżej operator pola Dirichleta przy braku dodatkowych sprzężeń nielokalnych. Gdy występuje DMI, IPMA, wymiana międzywarstwowa, exchange bias albo inna realizacja demagnetyzacji, oblicza pochodną pełnego pola komórki przez różnice centralne. Normalizuje osobno część rzeczywistą i urojoną kierunku, stosuje bezwymiarowy krok $10^{-5}$ i przywraca skalę zaburzenia.

Przy ustalonym $Q\ne 0$ zespolona macierz Hilla $L_Q$ i jej sprzężenie mogą mieć prawie pokrywające się widma. Rzeczywista reprezentacja zawiera obie kopie. Blisko punktu $\Gamma$ nawet mała domieszka drugiej kopii po normalizacji może spełnić test residuum i zmienić listę dominujących modów. Przed przejściem do reprezentacji rzeczywistej solver dodaje do przekątnej $i s$, gdzie $s=2\max(\|L_Q\|_\infty,\omega)$ ma jednostkę $\mathrm{s^{-1}}$. Normę oblicza po ewentualnym wydzieleniu kierunku fazowego. Ponieważ $|\operatorname{Im}\mu|\leq\|L_Q\|_\infty$, wartości $\mu+i s$ leżą w górnej półpłaszczyźnie, a $\overline{\mu}-i s$ w dolnej. Solver odzyskuje dokładnie tyle par z górnej półpłaszczyzny, ile wynosi wymiar zespolony. Odejmuje $i s$ przed obliczeniem residuum na pierwotnej macierzy, sprowadzeniem wykładników do pasma podstawowego i porównaniem obcięć. Oba znaki $Q$ wymagają osobnych obliczeń.

Przesunięcie służy wyłącznie do rozdzielenia kopii widma.
Gdy częstość szybkiego modu jest bardzo duża, odjęcie $i s$
może zatrzeć część częstości wolnego modu. W torze FEM CPU dla
$Q\ne 0$ solver najpierw sprawdza otrzymaną parę na macierzy bez
przesunięcia. Dla pary spełniającej ten warunek oblicza poprawkę
z iloczynu skalarnego wektora z jego residuum.

```{math}
:label: floquet-shift-recovery
\mu_{\rm R}=\widetilde\mu+
\frac{\mathbf v^{\mathsf H}(L_Q\mathbf v-\widetilde\mu\,\mathbf v)}
     {\mathbf v^{\mathsf H}\mathbf v}
=\frac{\mathbf v^{\mathsf H} L_Q\mathbf v}{\mathbf v^{\mathsf H}\mathbf v}.
```

Wektor $\mathbf v$ ma niezerową normę, a wykładnik $\widetilde\mu$
jest wartością po odjęciu przesunięcia. Po poprawce residuum jest
w dokładnej arytmetyce prostopadłe do $\mathbf v$. Dlatego iloraz
Rayleigha minimalizuje normę residuum dla tego samego wektora.
Dla macierzy nienormalnej małe residuum samo w sobie nie wyznacza
błędu wartości własnej. Solver zachowuje poprawkę tylko wtedy,
gdy wynik jest skończony i względne residuum na $L_Q$ nie wzrosło.
Oba testy używają tego samego iloczynu $L_Q\mathbf v$.
Nie zmienia się koszt złożenia operatora ani liczba wywołań pola.
Weryfikacja obcięć i replik korzysta już z wybranej pary.
Przy $Q=0$ solver nie stosuje tej korekty.

Test dwóch niezależnych spinów sprawdza utratę cyfr przy odejmowaniu
przesunięcia. Oba spiny pozostają wzdłuż osi $z$. Wzdłużna pompa
o zerowej średniej komutuje z generatorem kołowych polaryzacji,
więc po całym okresie nie zmienia wykładników. Pole pierwszego spinu
po przemnożeniu przez $\gamma_0/\omega_p$ wynosi $0{,}37$, a drugiego
$0{,}37+2^{18}$. Dla każdej polaryzacji dodatek do pola przywracającego
jest równy $+10^{-9}$ albo $-10^{-9}$ w tej samej skali. Zmiana znaku
$Q$ zamienia te dwa dodatki. Przy $\alpha=0{,}024$ wykładniki pierwszego
spinu podzielone przez $\omega_p$ są równe
$(-\alpha\pm\mathrm i)(0{,}37\pm 10^{-9})/(1+\alpha^2)$
dla dodatniego $Q$. Dla ujemnego $Q$ odwracamy znak wyłącznie
w drugim nawiasie. Oba wyniki muszą zachować dokładność $10^{-11}$
również po dołączeniu drugiego spinu.

W tym teście odstęp liczb FP64 w pobliżu przesuniętej częstości
wynosi $2^{-33}\omega_p$. Dla obu wolnych linii odległość ich
częstości od najbliższej wielokrotności tego odstępu przekracza
$4\cdot10^{-11}\omega_p$. Samo odjęcie przesunięcia nie może więc
spełnić tego kryterium, nawet gdyby wartość przesunięta została
zaokrąglona prawidłowo.

Dokładnie w punkcie $\Gamma$ zachodzi $P\overline{L_0}P=L_0$, gdzie
$P$ odwraca kolejność harmonicznych. Rzeczywista reprezentacja
o podwojonym wymiarze może dać dwie niemal równoległe kopie wektora.
Przy dużej rozpiętości częstości normalizacja małego rzutu wzmacnia
błąd zaokrąglenia. W efekcie test rzędu może policzyć dodatkowy kierunek.

Dla wymuszonej orbity 2B w skończonym obszarze i przy $\mathbf Q=0$
w komórce periodycznej solver używa rzeczywistej bazy funkcji
$1$, $\sqrt 2\cos(h\theta)$ i $\sqrt 2\sin(h\theta)$.
Zerowa harmoniczna pozostaje bez zmian. Dla $1\le h\le K_F$ przejście
do współczynników wykładniczych ma postać

```{math}
:label: floquet-driven-real-basis
\begin{pmatrix}\widehat\eta_{-h}\\ \widehat\eta_{+h}\end{pmatrix}
= S_h \begin{pmatrix}a_h\\ b_h\end{pmatrix},\qquad
S_h=\frac{1}{\sqrt{2}}\begin{pmatrix}1&\mathrm i\\1&-\mathrm i\end{pmatrix}.
```

Macierz $S$ złożona z bloków $S_h$ i jednostkowego bloku stałego
jest unitarna. Macierz $S^\dagger L_0 S$ jest rzeczywista i ma wymiar
równy zespolonemu wymiarowi $L_0$. Każdy element przechodzi kontrolę
części urojonej względem skali lokalnych składników i częstości orbity
z tolerancją 64-krotności epsilonu FP64. Wykładniki i współczynniki
$a_h,b_h$ mogą być zespolone. Po odtworzeniu obu znaków harmonicznych
solver oblicza residuum na pierwotnej macierzy $L_0$. Tę samą procedurę
stosuje dla obu obcięć. Dla dowolnego niezerowego $\mathbf Q$ zachowuje
pełną macierz zespoloną i rozdzielenie kopii opisane wyżej.

Dla autonomicznych 2A i 2C w $\Gamma$ solver zachowuje macierz bez
przesunięcia, odwraca harmoniczne drugiej kopii i sprawdza oba rzuty
na macierzy $L_0$. Pozwala to uniknąć sztucznego rozszczepienia
neutralnego bloku Jordana przez błędy zaokrągleń. W teście równikowej
fali biegnącej blok $h=0$ ma dwie zerowe wartości własne i jeden
niezależny wektor. Kolejny niezależny mod pochodzi z $|h|=1$ i przed
redukcją do pasma podstawowego ma $|\operatorname{Im}\mu|=\omega$.

W obu rzutach mogą wystąpić różne kombinacje tych samych wektorów
przy wielokrotnej wartości własnej. Po sprawdzeniu zgodności
parami solver wyznacza liczbę niezależnych kierunków w grupie.
Dla HBM najpierw wyrównuje wykładniki o całkowitą wielokrotność
$\mathrm i\omega_p$. Przy przesunięciu wykładnika o $+\mathrm i\ell\omega_p$
współczynniki trzeba przesunąć o $-\ell$ indeksów. Rozszerzenie zakresu
harmonicznych zerami pozwala zachować również współczynniki brzegowe.
Dla TW przy ustalonym $Q$ porównanie obejmuje wyłącznie surowe
wykładniki bez przesunięcia.

Względna tolerancja grupowania wynosi $10^{-8}$ w skali częstości orbity.
Po dwukrotnej ortogonalizacji względem zachowanych kierunków nowy wektor
wnosi niezależny mod, jeśli zachował ponad $10^{-12}$ kwadratu normy.
Do widma wchodzi pierwotna para własna sprawdzona na macierzy Hilla.
Ortogonalizacja służy wyłącznie do pomiaru wymiaru podprzestrzeni.
To kryterium sprawdza krotność geometryczną z dokładnością numeryczną.
Wyznaczenie długości łańcuchów Jordana wymaga osobnej analizy.

Przypisanie modów pomiędzy obcięciami $K_F$ i $K_F+1$ obejmuje po
obu stronach tę samą liczbę wiodących wykładników. W geometrii skończonej
2A, 2B i 2C oraz w komórce okresowej 2B używamy tej samej miary
polaryzacji. Solver minimalizuje sumę bezwymiarowych kosztów przy
przypisaniu jeden do jednego. Dla pary o indeksach $i,j$ koszt wynosi

```{math}
:label: floquet-cell-matching
c_{ij}=\frac{1}{\omega_p}\min_{\ell\in\mathbb Z}
\left|\mu_j^{(K_F+1)}-\mu_i^{(K_F)}-\mathrm i\ell\omega_p\right|+d_{ij}.
```

Podzielenie odległości wykładników przez $\omega_p$ zapewnia zgodność
jednostek z miarą kierunku. W TW przy ustalonym $Q$ dopuszczamy jedynie
$\ell=0$. W geometrii skończonej i w komórce okresowej 2B zmiana
reprezentanta o $\mathrm i\ell\omega_p$ wymaga przesunięcia indeksów
współczynników Fouriera o $-\ell$. Samo porównanie wykładników
w strefie głównej może pominąć zamianę dwóch polaryzacji.

Szerokość grupy zespolonych wykładników przy porównaniu podprzestrzeni
wynosi $10^{-8}\omega_p$. Również w końcowym teście zbieżności różnicę
wykładników dzielimy przez $\omega_p$. Dotyczy to każdej dodatniej
częstości. Dolna granica $1\,\mathrm{s^{-1}}$ w skali oceny znaku wzrostu
służy do porządkowania bliskich części rzeczywistych i do określenia
rozdzielczości ich znaku. Przy równych częściach rzeczywistych różne
częstości mogą nadal odpowiadać dwóm rozdzielonym polaryzacjom.

Po wyrównaniu indeksów harmonicznych i ograniczeniu do wspólnego pasma
dla pojedynczego modu $d_{ij}$ jest równe jedności pomniejszonej o moduł
iloczynu skalarnego unormowanych wektorów. Dla wielokrotnej wartości
własnej solver porównuje całe podprzestrzenie, również gdy granica listy
wiodących modów przecina grupę. Dla dwóch baz ortonormalnych o wspólnym
wymiarze $r_{\rm pol}>1$ stosuje

```{math}
:label: floquet-cell-cluster-cost
d_{ij}=1-\frac{\left\|U_{\rm c}^{\dagger} U_{\rm f}\right\|_F^2}{r_{\rm pol}}.
```

Każdy kierunek wnosi własne pasmo harmonicznych w tej samej strefie
odniesienia. Po każdej stronie bierzemy sumę mnogościową tych pasm,
a następnie część wspólną obu zbiorów. Pokrywające się harmoniczne
liczymy raz. Rozłączne przedziały są wzajemnie ortogonalne, nawet
gdy po sprowadzeniu do strefy głównej wykładniki są równe.
Liczba przechowywanych współczynników zależy od szerokości pasm
i krotności grupy, niezależnie od odległości między przedziałami.

Niezgodność wymiarów, utrata rzędu po ograniczeniu pasma lub zachowanie
mniej niż połowy kwadratu normy daje $d_{ij}=1$. W każdej parze grup
solver liczy tę miarę raz i używa jej zarówno przy wyborze przypisania,
jak i w późniejszym teście zbieżności. Zmiana bazy w podprzestrzeni nie
zmienia kosztu. Ostateczny błąd zbieżności jest maksimum błędu
wykładników i błędu kierunków. Suma służy wyłącznie do wyboru par.

Przed interpolacją solver odejmuje pierwszą próbkę każdej składowej. Dzięki temu stałe namagnesowanie ma dokładnie zerową pochodną fazową. Rozwiązanie stacjonarne może opisywać wymuszenie podłużne w 2B. Autonomiczna orbita 2A musi mieć niezerową styczną fazową. Sam mnożnik równy jedności w punkcie równowagi nie dowodzi istnienia takiej orbity.

W autonomicznym HBM pole zależy od fazy przez namagnesowanie.
Reguła łańcuchowa daje $D_{\mathbf m}\mathbf H_{\rm eff}\,\partial_\theta\mathbf m_\star=\partial_\theta\mathbf H_{\rm eff}$.
W 2C ta sama tożsamość dotyczy momentu prądowego przy ustalonym prądzie
danego punktu. Solver różniczkuje próbki obu wielkości na nieparzystej
siatce faz i porównuje otrzymaną wariację prawej strony równania ruchu
z niezależnymi różnicami centralnymi. Domyślny krok
`field_difference_step` wynosi $10^{-5}$.

Dla zachowawczego HBM 2A z samą wymianą o masie skupionej
i ewentualnym statycznym polem Zeemana odwzorowanie namagnesowania
w pole efektywne jest afiniczne. Wyrazy stałe znoszą się w różnicy,
a część liniowa daje dokładną pochodną dla dowolnego niezerowego kroku.
Dla jednostkowego kierunku stycznego przyjmujemy krok równy jeden.

```{math}
:label: floquet-affine-field
D_{\mathbf m}\mathbf H_{\rm eff}(\mathbf m_\star)\,\delta\mathbf m
=\frac{\mathbf H_{\rm eff}(\mathbf m_\star+\delta\mathbf m)
       -\mathbf H_{\rm eff}(\mathbf m_\star-\delta\mathbf m)}{2}.
```

Oba argumenty służą wyłącznie do obliczenia pola w przestrzeni
kartezjańskiej. Orbita pozostaje na sferze. Solver oblicza pochodną
momentu Gilberta w punkcie orbity, włącznie z wpływem stałego pola
na moment. Dzięki temu błędy zaokrąglenia w obliczeniu pola wymiany
nie są wzmacniane przez dzielenie przez mały krok. Przy kontroli
stycznej fazowej znika też składnik błędu obcięcia różnicy centralnej.
Masa spójna z iteracyjnym rozwiązaniem układu, dodatkowe oddziaływania,
orbita wymuszona 2B i momenty prądowe 2C pozostają poza tym przypadkiem.

Przy wspólnym obrocie spinów sprzężonych wymianą duże składniki
pochodnej mogą się znosić. Dla unormowanego kierunku fazowego $v$
i macierzy pochodnych $J$ w lokalnych bazach stycznych solver ocenia
błąd zaokrąglenia wiersza $i$ względem sumy $\sum_j |J_{ij}v_j|$.
Współczynnik tej sumy to mniejsza z wartości $8\epsilon_{\rm FP64}/h$
i tolerancji residuum Hilla, gdzie $h$ jest krokiem różnicowania.
Normę pozostałej rozbieżności kontrolujemy względem częstości orbity
i normy wariacji spektralnej. Dla ogólnego pola uwzględniamy także
błąd obcięcia rzędu $h^2$.
Po pozytywnej weryfikacji solver stosuje pochodną spektralną wzdłuż
stycznej do orbity. Działanie operatora na kierunkach prostopadłych
pozostaje bez zmian. Przy zerowej szybkości fazowej lub niespójnych
oszacowaniach zachowujemy pełny wynik różnic centralnych.
Reguła dotyczy autonomicznego HBM. Wymuszona orbita 2B i przestrzenne
wstęgi TW mają odrębne operatory.

Dla autonomicznych orbit HBM i TW przy $Q=0$ kierunek zmiany fazy może należeć do bloku Jordana. Błędy zaokrągleń potrafią wtedy rozszczepić neutralną wartość własną i zmienić kolejność modów. Solver rzutuje pochodną orbity na okresowy reper i sprawdza energię zachowaną w paśmie według tożsamości Parsevala. Jeżeli względny ubytek energii i błąd wsteczny $\|L_0 v\|_2/(\|L_0\|_F\|v\|_2)$ kierunku fazowego $v$ dla zerowego wykładnika nie przekraczają 64-krotności epsilonu maszynowego FP64, solver wydziela ten kierunek odbiciem Householdera. Zachowuje obliczony element diagonalny i zeruje tylko część pierwszej kolumny poniżej przekątnej. Po odwróceniu transformacji sprawdza wektory własne na pierwotnej macierzy Hilla.

Sprawdzenie kierunku przesunięcia czasu jest obowiązkowe dla 2A i 2C
przy $Q=0$, również gdy dokładność nie wystarcza do wydzielenia bloku.
Dla obu obcięć solver sprawdza ubytek energii rzutu względem
`max_outer_harmonic_fraction` i względne residuum wektora fazowego
$\|L_0 v\|_2/(\omega_p\|v\|_2)$ względem `hill_residual_rtol`.
Częstość orbity $\omega_p$ wyznacza stałą skalę w $\mathrm{s}^{-1}$.
Norma Frobeniusa macierzy rośnie z liczbą harmonicznych przez składniki
$-\mathrm i h\omega_p$ także wtedy, gdy $v$ ma tylko składową $h=0$.
Dlatego mały błąd wsteczny wystarcza do oceny dokładności operacji
macierzowej, ale sam nie potwierdza neutralności fazy.

Przykładem kontrolnym jest precesja równikowa w polu
$H_z=H_0+a\sin(\theta-\varphi)$, gdzie $\theta$ to faza narzucona z zewnątrz,
a $\varphi$ to azymut namagnesowania. Na zapisanej orbicie $\varphi=\theta$.
Małe przesunięcie azymutu zanika z mnożnikiem $\exp(-2\pi a/H_0)$,
podczas gdy zaburzenie szerokości ma mnożnik równy jedności.
Przy $H_0=2000\,\mathrm{A/m}$ i $a=0{,}004\,\mathrm{A/m}$ defekt fazy
wynosi $2\cdot10^{-6}$ dla obu obcięć $K=31,32$. Błąd wsteczny spada
w obu przypadkach poniżej $10^{-8}$. Taka orbita nie może otrzymać
certyfikatu autonomicznego 2A.

Dla zachowawczego HBM 2A wydzielony blok skalarny daje parę własną
$(B_{00}, H e_0)$ w pierwotnej bazie, gdzie $H$ jest odbiciem,
a $B=H L_0 H$ po wyzerowaniu błędu zaokrąglenia w pierwszej kolumnie pod przekątną.
Przy bloku Jordana dwie niemal równoległe kopie wektora mogą mieć
małe residua i różne wykładniki. Po grupowaniu solver zachowuje wynik
z bloku skalarnego tylko dla jednego jednoznacznie pasującego kierunku
z EPS. Wymaga zgodności surowych wykładników w granicach tolerancji
grupowania, zgodności wektorów bez przesunięcia harmonicznych oraz
ponownej kontroli residuum na $L_0$. Wartość $B_{00}$ pochodzi z obliczeń.
Surowe repliki pozostają dostępne do niezależnego sprawdzenia.

Dla precesji na równiku w polu $H_z\hat{\mathbf z}-A\mathbf m_\perp$
prędkość azymutu wynosi $\gamma_0(H_z+A m_z)$. Po jednym obrocie
zmiana składowej osiowej daje przesunięcie fazy $2\pi A\,\delta m_z/H_z$.
Przy $A/H_z=1/2$ współczynnik wynosi $\pi$. Mnożnik podwójny równy
jedności ma tylko jeden niezależny kierunek własny. Regresja sprawdza
odległość od jedności poniżej $10^{-11}$ dla 128 zapisanych faz i trzech
początków czasu, przy obcięciach $K=31$ oraz $K+1=32$.

W HBM oraz dla ustalonego $Q$ w TW oba obcięcia korzystają z tej samej siatki faz i tego samego operatora pola. Macierz dla $K$ jest środkowym blokiem głównym macierzy dla $K+1$. W TW po jednym próbkowaniu pola orbity wystarcza $2K+3$ wywołań operatora pola na każdą współrzędną styczną. Oba zagadnienia własne są rozwiązywane niezależnie.

Przed publikacją widma warstwa Rust sprawdza zamówioną liczbę wykładników, rzędy, siatkę operatora i każdy związek $\rho=\exp(2\pi\mu/\omega_p)$. Macierz kontrolna ma $2(2K+3)$ wierszy na niezależny węzeł magnetyczny. W okresowej komórce o 30 węzłach magnetycznych i 25 niezależnych klasach przy $K=3$ jej wymiar wynosi 450. Rust oraz skrypt kontrolny niezależnie wyznaczają liczbę klas z par na szwie i maski magnetycznej. Każdy niezwiązany węzeł magnetyczny tworzy oddzielną klasę. W HBM obowiązuje $-\omega_p/2\leq\operatorname{Im}\mu<\omega_p/2$, ponieważ przesunięcie o całkowitą wielokrotność $\mathrm i\omega_p$ zachowuje mnożnik. W TW wykładniki pozostają w pierwotnych wstęgach. Odczyt starszych wyników TW uwzględnia też rzeczywistą liczbę próbek pola przy osobnym składaniu obu macierzy w ABI v1.

Dla autonomicznych 2A i 2C w $\Gamma$ odległość $d$ od mnożnika
fazowego do jedności jest wyznaczana w pełnym widmie z uwzględnieniem
ograniczenia do centralnej wstęgi dla TW. W żadnym z zapisanych
modów tej wstęgi odległość od jedności nie może być mniejsza niż $d$
z dokładnością do błędów zaokrągleń. Do pliku mogą trafić tylko mody wiodące. Ponieważ
$1-d\leq|\rho|\leq1+d$, tempo wzrostu tego modu mieści się między
$\omega\log(1-d)/(2\pi)$ i $\omega\log(1+d)/(2\pi)$. Mnożnika fazowego
wymagamy także w pliku, jeżeli zapisano wszystkie $2N$ kierunków
stycznych HBM lub którykolwiek zwrócony mod zanika szybciej, niż pozwala
dolna granica z uwzględnieniem rozdzielczości widma. Gdy zwracane są
tylko najszybciej rosnące zaburzenia, faza może pozostać poza tą listą.
W TW limit $2N$ nadal może pominąć część widma surowych wstęg.
W 2C górna granica pozwala wykryć wzrost przekraczający rozdzielczość również
wtedy, gdy niestabilny mnożnik wpada w tolerancję akceptacji fazy.
Rozstrzygnięcie o zaniku poprzecznym wymaga pojedynczego rozpoznanego
modu fazowego.

Dla 2C w obu obcięciach solver liczy surowe wartości własne spełniające
$|\mu|\leq 10^{-8}\omega_p$. Uwzględnia tylko wartości, których wszystkie
przyjęte rzuty są wycentrowane w paśmie harmonicznych. Jeden indeks
rzeczywistego problemu własnego liczymy raz, nawet jeśli oba rzuty są
niezerowe. Przed sprowadzeniem do pasma głównego obszar wokół zera
nie zawiera przesuniętych o $\pm\mathrm i\omega_p$ kopii modu fazowego.
W rzeczywistej reprezentacji macierzy zespolonej każdej wartości
odpowiada także sprzężona kopia. Liczba indeksów w tym dysku powinna
więc wynosić najwyżej dwukrotność liczby zachowanych w nim niezależnych
modów fizycznych.

Przekroczenie tej granicy oznacza nierozdzieloną krotność. Jeżeli do
zapełnienia żądanej listy trzeba byłoby włączyć mod o
$\operatorname{Re}\mu<-10^{-8}\omega_p$, solver odrzuca certyfikację.
Krótsza lista może kończyć się w grupie neutralnej. Test dwóch niezależnych
oscylatorów z $m_z=1/4$ bez wymiany wymaga zachowania obu kierunków
fazowych i obu wykładników amplitudowych. Kontrola dotyczy rozdzielczości
numerycznej. Nie wyznacza długości łańcucha Jordana.

Dla niestacjonarnej orbity autonomicznej wektor przesunięcia fazy w reperze stycznym to $\mathbf v_{\rm phase}=W^\mathsf T\dot{\mathbf m}_\star$. Różniczkując go w poruszającym się reperze dostajemy

```{math}
:label: floquet-phase-vector-transport
\dot{\mathbf v}_{\rm phase}=
\left(W^\mathsf T DF[\mathbf m_\star]W-W^\mathsf T\dot W\right)
\mathbf v_{\rm phase}.
```

Test kontraktowy `larmor_phase_vector_requires_connection_subtraction` niezależnie składa pochodną pola, koneksję i wektor fazowy z próbek stożka Larmora. Sprawdza równanie dla 60° i 53° oraz odrzuca przeciwny znak członu koneksji. Ten sam test C++ sprawdza mnożnik autonomicznej orbity przez solver przy 53°, 60° i 0,37 rad. Wektor nie jest odczytywany z publicznego interfejsu solvera, więc ten zakres kwalifikuje równanie i natywne mnożniki na analitycznej orbicie Larmora. Pełną orbitę FEM trzeba sprawdzić w osobnym przebiegu. Znak w produkcyjnej formule pozostaje $-W^\mathsf T\dot W$.

(implementation-mapping)=

Natywny wariant `fullmag_fem_backend_solve_periodic_floquet_hill_v1` przyjmuje istniejący `fullmag_fem_floquet_hill_request_v1` oraz signed `q_xyz_rad_per_m[3]`; layout request/certificate v1 pozostaje niezmieniony. Bit `PERIODIC_CELL_BLOCH` (bit 7) potwierdza tor. Bit `PERIODIC_BLOCH_DEMAG` (bit 8) potwierdza sprawdzony operator demagnetyzacji dla signed niezerowego Q. Certificate `active_node_count` zachowuje liczbę pełnych aktywnych węzłów maski, a `goldstone_multiplier_distance=-1` sygnalizuje brak kontroli Goldstone'a. Natywny wariant w `backends/fem/cpu/frequency_domain/nonlinear` wykorzystuje operator pola i maskę magnetyczną źródłowej orbity. Runner wiąże go z certyfikatem orbity i zgłasza przerwanie przez ten sam sygnał co pozostałe etapy FEM. Artefakt Floqueta publikuje `output_dir/floquet_stability/manifest.json` i `spectra.jsonl` ze źródłem `nonlinear_frc.zarr`.

(validation)=

Test `fem_periodic_orbit_field_contract` porównuje pochodną z niezależnym różniczkowaniem pól węzłowych dla osi zmiennych w przestrzeni. Sprawdza liniowość zespoloną przy skalach od $10^{-15}$ do $10^4$, zgodność osi na granicy komórki oraz odrzucenie powierzchniowego operatora IPMA przy $\mathbf Q\ne0$. Test `fem_floquet_hill_contract` obejmuje obrót bazy zdegenerowanego dubletu, zmianę wymiaru podprzestrzeni, wymuszenie podłużne, odrzucenie stacjonarnej 2A i analityczne widmo równikowej precesji wymiennej. Dodatkowy test przykłada pole zależne jawnie od fazy, które znika na orbicie i zmienia pochodną poza nią. Ten przypadek musi utracić certyfikat neutralności.

Test `verify_larmor_exchange_spectrum` porównuje wynik ABI FEM CPU z pełnym
widmem wymiany na jednym magnetycznym czworościanie P1. Trzy wzajemnie
prostopadłe krawędzie wychodzące z jednego wierzchołka mają długość
$a_{\rm tet}=12\,\mathrm{nm}$. Sąsiedni czworościan powietrza nie wnosi
masy magnetycznej. Przy swobodnym warunku brzegowym dla wymiany,
po podzieleniu macierzy sztywności geometrycznej przez masę skupioną
otrzymujemy laplasjan grafu gwiazdowego pomnożony przez $4/a_{\rm tet}^2$.
Laplasjan gwiazdy ma wartości własne $s_{\rm tet}=0,1,1,4$.

Przy $M_s=8\cdot10^5\,\mathrm{A\,m^{-1}}$, sztywności wymiany
$A_{\rm ex}=13\,\mathrm{pJ\,m^{-1}}$ i zerowym tłumieniu
jednorodny stożek o kącie $0{,}83$ rad obraca się z częstością
$\omega_p=\gamma_0 H_0$. W układzie obracającym się wkład pola $H_0$
znosi się z członem związanym z obrotem bazy. Każdy mod daje parę mnożników

```{math}
:label: floquet-larmor-tetrahedron
r_{\rm ex}=\frac{8 A_{\rm ex}}{\mu_0 M_s a_{\rm tet}^2 H_0},
\qquad \rho_{s_{\rm tet},\pm}=\exp(\pm2\pi\mathrm i\,s_{\rm tet} r_{\rm ex}).
```

Dla $r_{\rm ex}=1000{,}1$ oraz $r_{\rm ex}=50000{,}1$ test sprawdza
osiem wartości wraz z krotnościami, w tym dwa kierunki neutralne.
Zarówno $|\operatorname{Re}\mu|/\omega_p$, jak i błąd częstości
w strefie głównej w jednostkach $\omega_p$ mają być mniejsze niż
$10^{-8}$. Odległość zespolonego mnożnika od wzorca ma być mniejsza
niż $2\pi\cdot10^{-8}$. Kontrola częstości wykrywa również przesunięcie
o całą strefę, które pozostawiłoby mnożnik bez zmian.

Trzeci przypadek sprawdza ograniczenie metody do pól afinicznych.
Dla $r_{\rm ex}=1{,}1$ orbita biegnie po równiku. Do energii dodajemy
$-K_{u2}m_z^4$ z $K_{u2}=0{,}05\,\mu_0 M_s H_0$. Wkład do pola
wzdłuż osi precesji wynosi $0{,}2 H_0 m_z^3$. Przy $m_z=0$ znikają
zarówno to pole, jak i jego pochodna. Dokładne widmo pozostaje więc
takie samo. Różnica centralna o jednostkowym kroku wzdłuż osi dałaby
pozorną pochodną $0{,}2 H_0$.

W teście ujemnym pole osiowe otrzymuje przyrost
$80\,\mathrm{A\,m^{-1}}(m_x\sin\theta-m_y\cos\theta)$ przy polu
stałym $2000\,\mathrm{A\,m^{-1}}$. Na równiku przyrost znika dla
azymutu równego $\theta$. Pochodna przyrostu po azymucie wynosi
$-80\,\mathrm{A\,m^{-1}}$, więc zaburzenie fazy po jednym okresie
maleje o czynnik $\exp(-2\pi\,80/2000)\simeq 0{,}777768$.
Składowa osiowa jest zachowana i daje niezależny mnożnik równy
jedności. Solver ma odrzucić taką linearyzację orbity 2A.

W teście `refinement_preserves_polarization_under_time_rescaling`
porównujemy ten sam zadany operator w dwóch geometriach.
W skończonej próbce różniczkujemy rzeczywiste pole działające na
namagnesowanie. W komórce okresowej stosujemy jego zespoloną pochodną
przy ustalonym niezerowym $\mathbf Q$. Pełne LLG z tłumieniem ma
stacjonarne rozwiązanie $\mathbf m_\star=(0,0,1)$ w polu osiowym
$H_0=u_0\omega_p/\gamma_0$. W płaszczyźnie poprzecznej pochodna pola
działa na zaburzenie przez macierz o wierszach
$(\cos 3\theta,-\sin 3\theta)$ i $(-\sin 3\theta,-\cos 3\theta)$
pomnożoną przez $u_3\omega_p/\gamma_0$.

W bazie kołowej składowa o indeksie $h=0$ sprzęga się tylko z przeciwną
polaryzacją przy $h=3$. Dla $u_0=1{,}5\cdot 10^{-6}$ i
$u_3=3\cdot 10^{-3}$ zachodzi $u_3^2=6u_0$. Po uwzględnieniu
tłumienia Gilberta $\alpha=0{,}02$ blok ma postać

```{math}
:label: floquet-polarization-crossing
\mathsf L_{\rm pol}=\frac{\omega_p}{1+\alpha^2}
\begin{pmatrix}
(\mathrm i-\alpha)u_0 & -(\mathrm i-\alpha)u_3\\
(\mathrm i+\alpha)u_3 & -(\mathrm i+\alpha)u_0-3\mathrm i(1+\alpha^2)
\end{pmatrix}.
```

Przy $K_F=2$ pozostaje tylko element diagonalny
$(\mathrm i-\alpha)\omega_p u_0/(1+\alpha^2)$.
Przy $K_F=3$ bliski zeru wykładnik tego bloku wynosi
$(-\mathrm i-\alpha)\omega_p u_0/(1+\alpha^2)$.
W drugiej polaryzacji część urojona zmienia znak w przeciwnym kierunku.
Obie polaryzacje zanikają w tym samym tempie. Zbiór wykładników pozostaje
taki sam, a względna różnica dla każdej zachowanej polaryzacji wynosi
$2u_0/(1+\alpha^2)\simeq 2{,}99880048\cdot10^{-6}$.
Przy żądaniu obu modów test wymaga tego wyniku dla $\omega_p$ równego
kolejno $10^{-3}$, $0{,}5$, $1$ i $10^9\,\mathrm{s^{-1}}$ przy tym samym
stosunku $\omega_p/\gamma_0=1\,\mathrm{A\,m^{-1}}$.

Przy żądaniu jednego modu w obu obcięciach pierwszeństwo ma ujemna
część urojona. Zmiana polaryzacji daje wtedy $d_{ij}=1$. Solver powinien
odrzucić certyfikat w każdej z czterech skal czasu. Dla
$\omega_p=10^{-3}\,\mathrm{s^{-1}}$ odległość obu wykładników wynosi
około $3\cdot10^{-9}\,\mathrm{s^{-1}}$, czyli około 300 razy więcej
niż szerokość grupy $10^{-11}\,\mathrm{s^{-1}}$. Przyjęcie stałego
progu $10^{-8}\,\mathrm{s^{-1}}$ połączyłoby obie polaryzacje.
Porównanie całych płaszczyzn pominęłoby utratę wybranego kierunku.

Druga część testu powtarza układ dla dwóch niezależnych spinów.
Każdy z dwóch wykładników ma wówczas krotność dwa. Przy żądaniu
jednego modu w teście zbieżności nadal biorą udział oba kierunki
pierwszego dubletu. Gdy trzecia harmoniczna działa kolejno na zero,
jeden lub dwa spiny, w porównywanych podprzestrzeniach pozostają
odpowiednio dwa, jeden lub zero wspólnych kierunków. Oczekiwane
$d_{ij}$ wynosi wtedy $0$, $1/2$ i $1$. Tylko pierwszy przypadek
spełnia tolerancję $10^{-4}$. Przy żądaniu wszystkich czterech modów
i wymuszeniu obu spinów solver może zamienić kolejność dubletów,
zachować obie polaryzacje i uzyskać błąd $2u_0/(1+\alpha^2)$.

W kolejnym wariancie trzeci, niewymuszany spin ma taką samą szybkość
zaniku i częstość precesji większą o $50\,000\omega_p$. Dla
$u=u_0/(1+\alpha^2)$ wybieramy tłumienie $\alpha u/(50\,000+u)$
i pole osiowe równe $(50\,000+u)\omega_p/\gamma_0$ pomnożone przez
jeden plus kwadrat tego tłumienia. Jego wykładniki w strefie głównej
pokrywają się z wykładnikami pierwszych dwóch spinów. Fizycznie
jest to trzeci niezależny kierunek, odległy w indeksach Fouriera.
Przy żądaniu jednej linii trzy zachowane kierunki dają $d_{ij}=0$,
a zamiana polaryzacji jednego z nich daje $d_{ij}=1/3$.
Kontrola obejmuje też obie polaryzacje wszystkich trzech spinów
w skończonej próbce. Dla wymuszonej komórki z $\mathbf Q=0$ domieszka
urojona w odpowiedzi pola na rzeczywisty kierunek musi uniemożliwić
certyfikację, jeśli przekracza błąd zaokrągleń.

Kontrole obejmują autonomiczną precesję w polu jednorodnym oraz stabilne i niestabilne rozwiązania na zagiętej krzywej RF. Dla [periodycznej komórki 2B](../../examples/validation/fem_forced_2b_periodic_q.py) o okresie 40 nm badamy cztery punkty PALC (32, 140, 320, 460). W każdym z nich źródłem jest ta sama orbita przy $\Gamma$. Dla zaburzeń uwzględniamy sektor $\Gamma$ oraz oba znaki $Q$ dla długości fali 480 nm i 160 nm. Odpowiada to pierwszej i trzeciej harmonicznej przestrzennej pierścienia złożonego z 12 komórek. Znak w warunku na granicy komórki jest zgodny z fazą $\exp(-\mathrm i\mathbf Q\cdot\mathbf R_a)$.

[Skrypt kontrolny](../../examples/validation/check_fem_forced_2b_oracle.py) odtwarza z zapisanego planu pełne widmo uogólnionego problemu wymiany P1. Jednorodne kołowe wymuszenie i anizotropia osiowa pozwalają rozdzielić równanie wariacyjne w bazie przestrzennych modów wymiany. W układzie obracającym się każdy z 25 modów daje dwa mnożniki pełnego LLG. Skrypt porównuje wszystkie sześć opublikowanych mnożników z 50 wartościami odniesienia, przyporządkowując każdą wartość co najwyżej raz. Sprawdza też, czy moduły odpowiadają sześciu największym wartościom, przy tolerancji względnej $10^{-7}$. Degeneracja zachowuje swoją krotność. Podstawienie słabszej pary lub kopii innej pary musi zostać wykryte.

| Punkt PALC | $\Gamma$ | Fala 480 nm | Fala 160 nm |
| ---: | ---: | ---: | ---: |
| 140 | 0,909863 | 1,185845 | 0,868277 |

Tabela podaje największy moduł mnożnika po jednym okresie według niezależnego wzorca P1. Spadek amplitudy małego zaburzenia jednorodnego w punkcie 140 współistnieje ze wzrostem zaburzenia o długości 480 nm o około 18,6% na okres. Dotyczy to jednorodnej komórki z wymianą i anizotropią, bez pola demagnetyzacyjnego. Ocena jednego sektora lub kilku dyskretnych sektorów pozostawia otwartą kwestię stabilności względem pozostałych długości fal.

Opcja `--original-grid` sprawdza wcześniejsze wyniki zawierające tylko punkty 32, 320 i 460 w sektorze $\Gamma$ i dla obu znaków $Q$ fali 160 nm.

Dla jednowarstwowego filmu odniesienia o grubości $60\,\mathrm{nm}$,
$M_s=140\,\mathrm{kA\,m^{-1}}$, $A_{\rm ex}=3.7\,\mathrm{pJ\,m^{-1}}$
i polu w płaszczyźnie $80\,\mathrm{kA\,m^{-1}}$ test porównuje
kierunki równoległy i poprzeczny przy $k_0=10^7\,\mathrm{rad\,m^{-1}}$.
Krzywiznę oblicza z niezależnej dyspersji dipolo-wymiennej,
a nachylenie Kerra sprawdza na orbicie pełnego LLG dla
$p=2\cdot10^{-5}$. Różnica nachyleń wynosi poniżej $10^{-5}$
względnie. Przy $q=10^4\,\mathrm{rad\,m^{-1}}$ model obwiedni daje
tempo wzrostu $2.56\cdot10^4\,\mathrm{s^{-1}}$ w przypadku
równoległym i zero w przypadku poprzecznym. To przypadki
referencyjne CPU z lokalną krzywizną i uśrednieniem przez grubość.

W tym wcześniejszym wykonaniu FEM CPU obcięcia $K=3$ i $K+1$ porównano dla
trzech punktów gałęzi i trzech sektorów. Układ kontrolny miał 450 zespolonych
niewiadomych. Maksymalny błąd wsteczny Hilla wyniósł $3{,}97\times10^{-15}$.
Porównanie mnożników z niezależnym generatorem pełnego LLG w układzie
obracającym się dało względny błąd do $5{,}49\times10^{-11}$.
Promienie spektralne w sektorze $\Gamma$ wyniosły 0,90037, 1,08088 i 0,88967
odpowiednio na pierwszej, środkowej i końcowej gałęzi.

[Przykład falowodu 2A](../../examples/validation/fem_floquet_waveguide_bloch_exchange.py)
używa $M_s=800\,\mathrm{kA\,m^{-1}}$, $A_{\rm ex}=13\,\mathrm{pJ\,m^{-1}}$,
$\mu_0 H_0=18\,\mathrm{mT}$, $\gamma_0=2{,}211\cdot10^5\,\mathrm{m\,A^{-1}\,s^{-1}}$
oraz $k_0=-5\cdot10^7\,\mathrm{rad\,m^{-1}}$.
[Skrypt kontrolny](../../examples/validation/check_fem_bloch_oracles.py)
sprawdza, czy wszystkie pięć sektorów odwołuje się do tego samego
punktu orbity, certyfikatu i zestawu 24 próbek fazowych.
W każdym sektorze porównuje oba surowe wykładniki z pasmami wymiany.
Dopuszczalny błąd bezwzględny wynosi $10^{-8}\omega_p$.
W pięciu badanych sektorach odstęp między dwiema różnymi liniami
tego samego sektora przekracza $0{,}086\,\omega_p$. Dopasowanie
do najbliższej linii jest zatem jednoznaczne. Każdy niezależny
mod odniesienia może wystąpić tylko raz.
Przy równym wzroście wybór linii neutralnych jest dowolny.

| Osiowe $Q$ w $\mathrm{rad\,m^{-1}}$ | Dwa największe tempa wzrostu w $\mathrm{s^{-1}}$ |
| --- | --- |
| $0$ | $0$ i $0$ |
| $\pm 10^7$ | $1{,}96968\cdot10^9$ i $0$ |
| $\pm 2\cdot10^7$ | $3{,}40511\cdot10^9$ i $3{,}37255\cdot10^9$ |

Przesunięcie neutralnej linii o $\mathrm i\omega_p$ zachowuje mnożnik
i tempo wzrostu. Przy ustalonym $Q$ taki wynik musi jednak odpowiadać
rzeczywistej wstędze tego samego sektora. Podmiana jednej linii na
kopię drugiej również narusza warunek zgodności widma.


Próg pary porównano z niezależnymi wartościami własnymi macierzy $2\times2$ dla obu rzędów, nierównych tłumień i różnych odstrojeń. Weryfikacja obejmuje okno wzrostu przy zmiennym odstrojeniu oraz styczność jego granicy. Na zapisanym wyniku okresowej 2B analiza przedziałów wskazała w sektorze Γ przejścia między punktami 32–320 i 320–460. W sektorach $Q=\pm\pi/(2L)$ wszystkie trzy próbki pozostały po tej samej stronie granicy.

Scenariusz [fem_forced_2b_bloch_demag.py](../../examples/validation/fem_forced_2b_bloch_demag.py)
buduje okresową komórkę P1 z otwartym airboxem Dirichleta. Dla
kontynuacji PALC początek gałęzi ustawiono na 13,9 GHz, a Floquet wybiera
jawnie `[0]`; checker wymaga tego punktu i porównuje jego częstość
kątową z $2\pi\cdot13{,}9\,\mathrm{GHz}$ z tolerancją względną
$10^{-12}$. Nie zakłada, że PALC zakończył na dokładnej częstości
końcowej.

Dodatkowy test elementowy wykorzystuje czworościan magnetyczny i czworościan
powietrza ze wspólną ścianą. Po nałożeniu warunku Dirichleta potencjał
kwadratowy zachowuje cztery stopnie swobody. Są to wierzchołek poza brzegiem
Dirichleta i środki trzech dochodzących do niego krawędzi.
Test korzysta z dokładnych całek barycentrycznych i jawnej odwrotności
macierzy $4\times 4$. Dla każdej składowej zespolonego przyrostu
porównuje wynik z polem wymiany i demagnetyzacji przy $Q=0$, małym $Q$
i obu znakach skończonego $Q$. Zmiana skali przyrostu sprawdza liniowość.

Niezależne promienie spektralne dla pełnego przykładu pochodzą ze złożenia
P1 dla magnetyzacji, P2 dla potencjału z warunkiem Dirichleta oraz
całkowania monodromii dla tej samej
geometrii i fizyki. Checker wiąże go z rozmiarem komórki
$40\times8\times8\,\mathrm{nm^3}$, halo $8\,\mathrm{nm}$,
$h_{\max}=14\,\mathrm{nm}$, planem materiału i pola, obiema
kwadraturami RF, certyfikatem punktu zero oraz wszystkimi zapisanymi
próbkami fazowymi. Kontrakt siatki wymaga 66 węzłów, 220 tet4, 60
magnetycznych tet4 i 30 magnetycznych węzłów. Na obu końcach komórki
są dwa rodzaje ścian, magnetyka i powietrza. Każdy ma osobną parę
znaczników, a obie pary realizują tę samą translację o $+L$ wzdłuż osi
$x$. Weryfikacja obejmuje położenia ścian, identyfikatory znaczników
i ich zgodność w planie i manifeście Floqueta.

| Sektor | Promień z monodromii | Promień FEM CPU | Górna granica błędu 6 mnożników |
| --- | ---: | ---: | ---: |
| $Q=0$ | 0,917244672217 | 0,917244672217 | $5{,}70\cdot10^{-13}$ |
| $Q=100\,\mathrm{rad/m}$ | 0,917244672233 | 0,917244672233 | $2{,}95\cdot10^{-11}$ |
| $Q=+\pi/(2L)$ | 0,894639255042 | 0,894639255042 | $2{,}37\cdot10^{-11}$ |
| $Q=-\pi/(2L)$ | 0,894639255042 | 0,894639255042 | $3{,}42\cdot10^{-11}$ |

Dla promieni spektralnych checker wymaga błędu bezwzględnego nie większego niż $5\cdot10^{-4}$.
W tym przebiegu różnica między promieniami FEM CPU i bezpośrednio całkowanej
monodromii wyniosła najwyżej $2{,}33\cdot10^{-13}$.
Podwojenie operatora demagnetyzacji zmienia promień o $0{,}009762$,
czyli około 19 razy więcej niż dopuszczalny błąd.
Dla tej siatki i tego punktu PALC porównujemy po sześć zespolonych
mnożników w każdym z czterech sektorów. Przyporządkowanie jeden do
jednego uwzględnia krotności. Zbiór wektorów modulacji w wynikach musi
odpowiadać żądanej siatce $Q$ w manifeście, niezależnie od kolejności
wierszy. Dopuszczalny błąd bezwzględny pojedynczego mnożnika wynosi
$2{,}5\cdot10^{-10}$. Ta granica dotyczy porównania z niezależnym
odniesieniem dla konkretnego przykładu. Tolerancje korektora LLG
i rozwiązywania problemu Hilla pozostają bez zmian.

Rozróżnienie $\Gamma$ i $Q=100\,\mathrm{rad/m}$ wymaga kontroli fazy.
Przy $L=40\,\mathrm{nm}$ przesunięcie $QL$ wynosi zaledwie
$4\cdot10^{-6}\,\mathrm{rad}$. Najmniejsza odległość między odpowiadającymi
sobie mnożnikami obu widm wynosi $6{,}79\cdot10^{-10}$, a największa
$4{,}64\cdot10^{-7}$. Poprzedni próg $10^{-6}$ dopuszczał podstawienie
całego widma $\Gamma$ oraz odwrócenie znaku małego $Q$. Nowy próg jest
mniejszy od połowy najmniejszej odległości i ponad siedmiokrotnie większy
od największego zaobserwowanego błędu poprawnego wyniku FEM CPU.

W dodatkowej kontroli zachowaliśmy orbitę przy $\Gamma$ i wymianę dla
$Q=100\,\mathrm{rad/m}$. W równaniu wariacyjnym podstawiliśmy wyłącznie
przyrost demagnetyzacji z sektora $\Gamma$. Po scałkowaniu przez okres
promień zmienił się o $2{,}78\cdot10^{-11}$, a największa odległość
mnożników wyniosła $1{,}83\cdot10^{-9}$. Porównanie zespolone wykrywa
tę podmianę. Testy obejmują też zmianę argumentu bez zmiany modułu,
powtórzenie pierwiastka, opuszczenie ściany powietrza, niespójny wzrost,
błąd próbki orbity i skale 0, $-1$ oraz 2 operatora demagnetyzacji.

Opcja `--recompute` w `check_fem_forced_2b_bloch_demag.py` odtwarza
macierze P1 i P2 z zapisanej siatki, rozwiązuje pełne nieliniowe LLG
metodą kolokacji kartezjańskiej i sprawdza zamknięcie orbity przez
bezpośrednie całkowanie. Każda z 32 zapisanych faz musi odpowiadać
tej orbicie z błędem składowych do $2\cdot10^{-8}$. Następnie dla
każdego $Q$ metoda DOP853 propaguje 50 niezależnych perturbacji
stycznych po całym okresie. Linearyzacja w tym kroku dotyczy
perturbacji wokół znalezionej orbity. Wynik referencyjny jest niezależny
od macierzy Hilla i od przyjętej w solverze bazy Fouriera.

Profil `floquet-modal-slepc` obejmuje też natywny test
`fem_driven_orbit_abi_contract`. Zaczyna on od jednorodnego
namagnesowania wzdłuż osi $z$ i rozwiązuje pełne LLG z obiema
kwadraturami pompy aż do przekroczenia 14 GHz na gałęzi PALC.
Z punktu 0 przy 13,9 GHz pobiera 32 fazy, sprawdza długość
namagnesowania, ciągłość na szwie i zerowe próbki w powietrzu.
Dopiero wtedy wywołuje rozwiązanie Hilla w czterech sektorach.
Porównanie obejmuje wszystkie 24 mnożniki z powyższą tolerancją
oraz ich związek z wykładnikami. Wymuszona orbita 2B nie może
otrzymać certyfikatu Goldstone’a.

Dane do testu można odtworzyć poleceniem
`OPENBLAS_NUM_THREADS=1 python3 examples/validation/export_fem_forced_2b_fixture.py <plan> --check`,
gdzie `<plan>` wskazuje `resolved_fem_orbit_plan.json` w grupie
`nonlinear_frc.zarr` tego przykładu. Eksporter odczytuje geometrię
i topologię siatki. Zanim zapisze stałe z referencji Pythona,
niezależnie oblicza orbitę i monodromię. Nagłówek
`backends/fem/tests/frequency_domain/forced_bloch_demag_fixture.hpp`
zawiera siatkę i tabelę mnożników. Test natywny nie wczytuje
próbek orbity ani widm z przebiegu CLI.

Pierwszy pełny przebieg przeszedł na wersji `1fc06969ca11395bd1e37497c06e4275801651e2`.
Wyniki w tabeli pochodzą z powtórzenia na wersji `a2cf038d17d40eca28c101799b9665cb36918f5d`
w zarządzanym środowisku MFEM/SLEPc 12 grudnia 2026 r. Ponownie sprawdziliśmy
także operator pola na dwóch czworościanach. FEM CPU wyznaczył pięć
punktów FRC. Wśród nich największe względne residuum pełnego LLG
nie przekroczyło $8{,}38\cdot10^{-11}$. Uwzględnia ono błąd ważony
objętościami oraz największy błąd lokalny. Dla punktu 0 przy
$13{,}9\,\mathrm{GHz}$ niezależne rozwiązanie odtwarza każdą składową
zapisanej orbity z błędem do $6{,}66\cdot10^{-14}$. Błąd zamknięcia w czasie
nie przekroczył $3{,}84\cdot10^{-13}$. Maksymalna względna różnica
widm dla obcięć Hilla 3 i 4 wyniosła najwyżej $5{,}55\cdot10^{-12}$.
Przy każdym niezerowym $Q$ natywny certyfikat potwierdził obecność
przyrostu demagnetyzacji z okresowego Poissona z zewnętrznym warunkiem
Dirichleta. Wszystkie cztery promienie są mniejsze od jedności.
Wniosek o zaniku perturbacji dotyczy tego punktu, czterech wektorów
modulacji i badanej dyskretyzacji.

W dodatkowym sprawdzeniu cztery kopie tej samej komórki połączyliśmy
w pierścień z 880 czworościanami, 100 spinami i 968 swobodnymi stopniami
potencjału P2. Pole i pełne LLG obliczyliśmy w przestrzeni rzeczywistej.
W jednej komórce zadaliśmy po 50 niezależnych obrotów stycznych w obu
kierunkach, z kątami $4\cdot10^{-4}$ i $2\cdot10^{-4}$ rad.
Razem z przebiegiem bez zaburzenia dla każdego kroku dało to 202
trajektorie. Dopiero po jednym okresie rozłożyliśmy przyrosty po
komórkach na składowe Fouriera i ekstrapolowaliśmy po kroku obrotu.
Dla $Q=0$ oraz $Q=\pm\pi/(2L)$ błąd promienia względem FEM CPU
nie przekroczył $7{,}08\cdot10^{-13}$, a największa różnica
spośród 18 zespolonych mnożników nie przekroczyła $3{,}52\cdot10^{-11}$.
Sektor $100\,\mathrm{rad/m}$ nie spełnia warunku okresowości
czterech komórek. Dla niego obowiązuje porównanie z monodromią
pojedynczej komórki w tabeli.

(limitations)=

FEM CPU P1 FP64 obsługuje skończone domeny HBM przy $Q=0$ dla 2A, 2B
i 2C. Dla wymuszonej periodycznej orbity 2B używa komórki źródłowej
i kartezjańskiego wektora $Q$ w przestrzeni rozpiętej przez translacje
par periodycznych. Przy $Q\ne0$ dopuszcza wymianę P1, pola lokalne
oraz operator demagnetyzacji dla jednorodnego $M_s$ i obszaru powietrza
z zewnętrznym warunkiem Dirichleta. W tym przypadku odrzuca DMI, IPMA,
wymianę międzywarstwową i pole przesunięcia pętli histerezy (exchange bias).
Wymuszenie 2B ustala fazę dla każdego $Q$.

W konserwatywnym falowodzie TW-Bloch-S2 2A z niezerową liczbą falową
nośnej dopuszczamy jednowymiarową modulację osiową. Przy zerowej liczbie
falowej nośnej przesunięcie harmonicznej dawałoby replikę czasową
w tym samym sektorze. Dla wymuszonej 2B indeks harmonicznej czasowej
nie przesuwa przestrzennego $Q$. Baza materiałowa i magnetostatyka
dziedziczą ograniczenia właściwego operatora pola.

Wnioski dotyczą certyfikowanej części widma. Gęsty solver CPU dopuszcza
do 512 zespolonych stopni swobody w obcięciu kontrolnym, do 128
zapisanych faz orbity i do 129 wewnętrznych faz operatora.
Budżet pola wynosi 4096 próbek. W wariancie różnic centralnych
na same sondy przypada limit 2048 próbek. Dla gęstego operatora FEM GPU
obowiązują odrębne granice pamięci i wymiary interfejsu cuSOLVER podane
w nocie 0853. Oba tory FDM wymagają własnego operatora i kwalifikacji.

(scientific-bibliography)=

- [Suhl, The theory of ferromagnetic resonance at high signal powers](https://doi.org/10.1016/0022-3697(57)90010-0).
- [Körber i in., Finite-element dynamic-matrix approach for spin-wave dispersions in magnonic waveguides](https://arxiv.org/abs/2104.06943).
- [Deconinck i Kutz, Computing spectra of linear operators using the Floquet–Fourier–Hill method](https://doi.org/10.1016/j.jcp.2006.03.020).
- [J. Solomon, Numerical Algorithms, rozdział o wektorach własnych](https://people.csail.mit.edu/jsolomon/share/book/numerical_book.pdf#page=139).

(source-code-index)=

| Plik | Symbol | Odpowiedzialność |
| --- | --- | --- |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `solve_floquet_hill` | Składa i certyfikuje operator wariacyjny i widmo Hilla; rozdziela raw Q+h k0 dla 2A TW od principal-strip i temporalnych replik przy tym samym Q dla 2B. |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `phase_reflector` | Sprawdza ubytek energii i defekt fazy w skali częstości orbity. Wydzielenie bloku wymaga dodatkowo małego błędu wstecznego. |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `void recover_isolated_phase_line` | Odtwarza parę własną z wydzielonego bloku fazowego 2A po zgodnym dopasowaniu kierunku i wykładnika. |
| `backends/fem/tests/frequency_domain/floquet_hill_contract.cpp` | `bool phase_band_endpoints_and_autonomous_shear` | Sprawdza blok Jordana przy różnych początkach czasu i odrzuca zanik fazy maskowany przez inny neutralny kierunek przy K = 1 i K = 31. |
| `backends/fem/cpu/mfem/interactions/effective_field.cpp` | `bool has_only_lumped_exchange_and_static_bias` | Rozpoznaje wymianę o masie skupionej z opcjonalnym statycznym polem Zeemana. |
| `backends/fem/src/frequency_domain/floquet_hill_abi.cpp` | `static int solve_floquet_hill_impl` | Włącza dokładną różnicę pola afinicznego wyłącznie dla skończonego HBM 2A. |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `bool assemble_tangent_generators` | Oblicza pochodną pola oraz momentu Gilberta w bazie stycznej do orbity. |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_spectral.hpp` | `void retain_independent_gamma_modes` | Sprawdza niezależność rzutów wektorów własnych po wyrównaniu replik w punkcie Γ. |
| `backends/fem/tests/frequency_domain/floquet_hill_contract.cpp` | `bool refinement_preserves_polarization_under_time_rescaling` | Sprawdza polaryzacje w obu geometriach dla czterech skal czasu, dubletu i trzech kierunków o wspólnym mnożniku. |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_refinement.hpp` | `minimum_cost_spectrum_matching` | Dopasowuje mody między kolejnymi obcięciami Hilla z zachowaniem przypisania jeden do jednego. |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_refinement.hpp` | `double polarization_vector_mismatch` | Mierzy różnicę kierunków po wyrównaniu indeksów harmonicznych na wspólnym paśmie. |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_refinement.hpp` | `spectral_cluster_indices` | Grupuje zespolone wykładniki w skali częstości orbity niezależnie od progu oceny znaku wzrostu. |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_refinement.hpp` | `double polarization_cluster_mismatch` | Sprawdza wspólne pasmo i zachowanie wymiaru grupy zdegenerowanych modów. |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_spectral.hpp` | `double basis_invariant_subspace_mismatch` | Oblicza błąd między podprzestrzeniami na podstawie iloczynów skalarnych baz ortonormalnych. |
| `backends/fem/tests/frequency_domain/floquet_hill_contract.cpp` | `bool degenerate_eigenspace_matching_is_basis_invariant` | Sprawdza obrót bazy, utratę kierunku i różnicę między podprzestrzeniami. |
| `backends/fem/cpu/mfem/interactions/anisotropy_uniaxial.cpp` | `void compute_uniaxial_anisotropy_field` | Oblicza pole anizotropii czwartego rzędu użyte w teście równikowym. |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `refine_autonomous_phase_jvp` | Sprawdza pochodną w kierunku fazy względem niezależnej różnicy centralnej z uwzględnieniem znoszenia składowych wymiany. |
| `crates/fullmag-runner/src/native_fem/floquet_hill.rs` | `decode_floquet_spectrum` | Sprawdza rozmiar widma, siatkę, pracę operatora, residua, pary wykładników i mnożników oraz zgodność fazy w zapisanym podzbiorze widma. |
| `crates/fullmag-runner/src/native_fem/floquet_hill.rs` | `native_spectrum_must_bind_the_requested_grid_band_and_multipliers` | Odrzuca brak fazy w pełnym widmie HBM i sprzeczne odległości od jedności. W TW odróżnia wstęgę centralną od pozostałych. |
| `examples/validation/_fem_spectral_certificates.py` | `check_hill_certificates` | Sprawdza spójność zapisanego widma i znaku wzrostu bez użycia biblioteki solvera. |
| `scripts/test_fem_spectral_certificates.py` | `test_hill_certificates_distinguish_fixed_q_and_forced_response` | Sprawdza niezależny odczyt certyfikatu fazy w pełnym i obciętym widmie oraz przypadek wymuszonej orbity. |
| `examples/validation/check_fem_forced_2b_oracle.py` | `p1_bloch_exchange_eigenvalues` | Odtwarza wszystkie pasma wymiany P1 dla zadanego sektora Blocha. |
| `examples/validation/check_fem_forced_2b_oracle.py` | `check_leading_multipliers` | Sprawdza kolejność według modułu i krotność wszystkich publikowanych mnożników. |
| `examples/validation/fem_forced_2b_periodic_q.py` | `Q_LONG_RAD_PER_M` | Dodaje zaburzenia o długości 480 nm oraz punkt 140 stabilny w sektorze jednorodnym. |
| `backends/fem/src/frequency_domain/floquet_hill_abi.cpp` | `fullmag_fem_backend_solve_periodic_floquet_hill_v1` | Wiąże wymuszoną orbitę 2B i signed Q z tym samym native FEM handle oraz publikuje certyfikat period-cell Blocha. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `prepare_periodic_cell_bloch` | Waliduje signed Q względem translacji period-pair i składa dyskretne nodalne P1 C(Q)^H K C(Q) oraz wybraną masę. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `evaluate_periodic_cell_bloch` | Dołącza Blochową wymianę i wariację lokalnego pola do zespolonego zaburzenia każdej fazy. |
| `backends/fem/cpu/mfem/interactions/local_anisotropy_jacobian.hpp` | `add_uniaxial_anisotropy_jacobian`, `add_cubic_anisotropy_jacobian` | Obliczają pochodne pól węzłowych używane przez relaksację i operator Floqueta. |
| `backends/fem/tests/frequency_domain/autonomous_orbit_abi_contract.cpp` | `void verify_larmor_exchange_spectrum` | Porównuje osiem wykładników w strefie głównej i odpowiadające im mnożniki z analitycznym widmem wymiany P1 na czworościanie. |
| `backends/fem/tests/frequency_domain/periodic_orbit_field_contract.cpp` | `main` | Sprawdza skalowanie zespolonej pochodnej względem niezależnej próby różnicowej i spójność osi anizotropii. |
| `backends/fem/src/frequency_domain/driven_orbit_abi.cpp` | `fullmag_fem_backend_trace_driven_orbit_v1` | Rozwija zredukowane klasy periodyczne do pełnej, Γ-seam-equal orbity źródłowej. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.hpp` | `FemOrbitField` | Ewaluuje aktualne pole efektywne modelu źródłowego FEM. |
| `crates/fullmag-runner/src/floquet_orbit_source.rs` | `StoredOrbitSource` | Weryfikuje tożsamość modelu i wczytuje zbieżne punkty orbity. |
| `packages/fullmag-py/src/fullmag/world.py` | `add_floquet_stability` | Autoryzuje wybór orbity i parametrów widma. |
| `crates/fullmag-application/src/script_stage_materialization.rs` | `validate_floquet_orbit_sources` | Sprawdza kolejność etapów, zgodność pasma z orbitą i kierunek modulacji. |
| `crates/fullmag-ir/src/spectral_stability.rs` | `FloquetStabilityParametersIR` | Waliduje kanoniczne żądanie. |
| `examples/fem_floquet_frc_stability.py` | `study` | Definiuje trzy punkty kwalifikacyjne na gałęziach FRC. |
| `backends/fem/cpu/frequency_domain/nonlinear/waveguide_orbit_field.hpp` | `evaluate_bloch_linearized_batch` | Używa operatorów pola przekroju dla wstęg fali biegnącej. |
| `examples/validation/fem_floquet_waveguide_bloch_exchange.py` | `study` | Definiuje stożek wymiany, przekrój P1 i pięć sektorów osiowych 2A. |
| `examples/validation/check_fem_bloch_oracles.py` | `check_floquet` | Wiąże sektory z jedną orbitą i przyporządkowuje oba wykładniki niezależnym modom wymiany. |
| `scripts/test_fem_spectral_certificates.py` | `class WaveguideExchangeTests` | Sprawdza linie neutralne, wzrost, krotność i zgodność sektorów z żądaniem dla falowodu. |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `lighthill_sideband_growth` | Oblicza wzrost wąskopasmowych modulacji zachowawczych. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_lighthill_growth_matches_envelope_eigenvalues` | Sprawdza oba znaki modulacji i niezależną macierz wstęg. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_lighthill_on_in_plane_film_uses_finite_amplitude_kerr_slope` | Sprawdza znak kryterium w dwóch kierunkach z krzywizny filmu oraz porównuje Kerra z pełnym LLG. |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `suhl_pair_threshold` | Oblicza próg z tłumienia, sprzężenia i odstrojenia pary. |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `floquet_stability_crossings` | Waliduje pochodzenie artefaktu, spójność wzrostu z wykładnikami i wyłączne użycie Goldstone'a dla autonomicznego źródła. |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `_floquet_pairs` | Weryfikuje powiązanie mnożnika z wykładnikiem i zachowuje surowe pasma fali biegnącej. |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `_spectral_error_resolution` | Odtwarza rozdzielczość znaku z certyfikatów residuum i obcięcia oraz odrzuca zbyt duży błąd orbity względem zapisanej tolerancji. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_forced_source_rejects_a_gamma_goldstone_certificate` | Odrzuca certyfikat Goldstone'a dla wymuszonej orbity przy Γ i sprawdza zgodność wzrostu z emitowanym widmem. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_autonomous_gamma_requires_a_phase_certificate` | Odrzuca usunięcie certyfikatu fazy w Γ dla autonomicznej orbity HBM oraz fali biegnącej. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_hbm_exponents_must_use_the_principal_floquet_strip` | Odrzuca wykładnik przesunięty o pełną częstość podstawową w HBM, mimo zgodności odpowiadającego mu mnożnika. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_non_dc_spectrum_binds_multipliers_to_exponents` | Odrzuca mnożnik niespójny z wykładnikiem nawet przy poprawnie podanym maksymalnym wzroście. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_growth_resolution_is_recomputed_from_spectral_error_certificates` | Sprawdza, czy rozdzielczość znaku wzrostu wynika z zapisanych błędów numerycznych. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_goldstone_certificate_is_bound_to_tolerance_and_emitted_spectrum` | Weryfikuje zadaną tolerancję fazy i odrzuca wynik sprzeczny z zapisanym widmem. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `bool prepare_periodic_bloch_demag` | Redukuje źródło Poissona przez fazy węzłowe i certyfikuje odpowiedź dopełniacza. |
| `examples/validation/fem_forced_2b_bloch_demag.py` | `study` | Ustawia początek PALC na 13,9 GHz i wybiera punkt zero do fixture Floqueta. |
| `examples/validation/check_fem_forced_2b_bloch_demag.py` | `check_bloch_demag` | Porównuje 24 mnożniki w czterech sektorach i wiąże je z punktem zero źródła. |
| `examples/validation/_fem_forced_2b_monodromy.py` | `recompute` | Wyznacza nieliniową orbitę z kolokacji kartezjańskiej i całkuje monodromię po jednym okresie pompy. |
| `packages/fullmag-py/tests/test_fem_forced_2b_bloch_demag_checker.py` | `test_checker_distinguishes_near_gamma_bloch_sectors` | Odrzuca podmianę widma między Γ a małym Q, odwrócenie znaku Q oraz użycie samego Poissona z Γ. |
| `packages/fullmag-py/tests/test_fem_forced_2b_bloch_demag_checker.py` | `test_checker_rejects_the_three_audited_demag_operator_scale_mutations` | Odrzuca niezależnie obliczone mutacje skali operatora 0, -1 i 2 oraz weryfikuje częstość punktu źródłowego. |
| `backends/fem/tests/frequency_domain/floquet_hill_contract.cpp` | `larmor_phase_vector_requires_connection_subtraction` | Sprawdza transport wektora fazowego z poprawnym i odwróconym znakiem koneksji oraz mnożniki przy dwóch kątach. |
| `backends/fem/tests/frequency_domain/driven_orbit_abi_contract.cpp` | `void test_periodic_demag_branch_spectra` | Wyznacza gałąź PALC z pełnego LLG i porównuje widma czterech sektorów z monodromią. |
| `examples/validation/export_fem_forced_2b_fixture.py` | `render_fixture` | Sprawdza siatkę, domknięcie orbity i monodromię przed zapisaniem danych testu ABI. |
| `scripts/ci/run_fem_positive_mass_contract.py` | `CONTRACT_PROFILES` | Dołącza test ABI wymuszonej orbity do profilu MFEM/SLEPc i wymaga potwierdzenia po sprawdzeniu wszystkich sektorów. |
| `backends/fem/tests/frequency_domain/driven_orbit_abi_contract.cpp` | `void test_periodic_demag_weak_form` | Sprawdza przyrost pola P1 i P2 z dokładnych całek elementowych dla Γ, małego Q i obu znaków Q. |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `void refine_separated_exponent` | Koryguje wykładnik na nieprzesuniętej macierzy Hilla i ponownie sprawdza względne residuum. |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `real_harmonic_basis` | Tworzy rzeczywistą bazę 2B w punkcie Γ do rozwiązania problemu Hilla bez podwojenia wymiaru. |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `FloquetHillStatus solve_dense_spectrum` | Rozdziela sprzężone kopie dla niezerowego Q, weryfikuje pary na pierwotnym operatorze i sprawdza krotność wokół fazy 2C. |
| `backends/fem/tests/frequency_domain/floquet_hill_contract.cpp` | `near_gamma_preserves_signed_complex_bloch_exponents` | Sprawdza obie kołowe polaryzacje przy małych dodatnich i ujemnych Q, także po dołączeniu niezależnego szybkiego spinu. |
| `crates/fullmag-runner/src/orbit_branch.rs` | `phase_samples_sha256` | Wiąże punkt kontynuacji z próbkami namagnesowania za pomocą SHA-256. |
| `backends/fem/tests/frequency_domain/floquet_hill_contract.cpp` | `bool fixed_q_tw_operator_keeps_raw_modes_and_checks_goldstone_only_at_gamma` | Sprawdza blok Jordana w Γ, odrzuca błędną pochodną wymiany w kierunku fazy i zachowuje surowe wykładniki dla niezerowego Q. |
| `backends/fem/src/frequency_domain/floquet_hill_abi.cpp` | `fullmag_fem_backend_solve_dc_floquet_hill_v1` | Wiąże perturbacje z prądem wybranego punktu i jawnym momentem LLGS. |
| `backends/fem/tests/frequency_domain/floquet_hill_contract.cpp` | `auto_oscillator_checks_full_llgs_before_linearizing` | Sprawdza kierunek fazowy, współistnienie dwóch mnożników przy minimum prądu CPP, zmianę znaku wzrostu oraz błędną pochodną momentu. |
| `examples/validation/check_fem_autonomous_2c_floquet.py` | `reference_spectrum` | Porównuje niezależny jakobian w obracającym się układzie z całkowaniem przez okres dla jednorodnej orbity osiowej. |
| `packages/fullmag-py/tests/test_fem_autonomous_2c_floquet_checker.py` | `test_cartesian_jacobian_includes_spin_efficiency_and_damping` | Weryfikuje analityczną pochodną momentu CPP i SOT krokiem zespolonym. |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `_dc_sample` | Weryfikuje położenie modu przesunięcia czasu w zwróconym widmie i określa znak wzrostu poprzecznego. |
| `backends/fem/cpu/frequency_domain/nonlinear/orbit_residual.hpp` | `local_relative_defect` | Mierzy względny błąd pełnego równania ruchu osobno dla każdej pary węzła i fazy. |
| `backends/fem/tests/frequency_domain/floquet_hill_contract.cpp` | `bool reject_local_orbit_error_before_linearization` | Wykrywa błąd lokalny przed wyznaczeniem pochodnej pola. |
| `backends/fem/cpu/frequency_domain/nonlinear/orbit_residual.hpp` | `relative_radial_torque` | Wyznacza względną składową radialną po przeskalowaniu momentu prądowego. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `bool prepare_periodic_gamma_demag` | Składa rzeczywistą macierz pochodnych w punkcie Γ za pomocą operatora orbity. |
| `backends/fem/cpu/mfem/interactions/demag.cpp` | `bool compute_fresh_demag_field_for_magnetization` | Wyznacza pole dla podanego źródła bez użycia zamrożonego pola. |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu` | `select_gpu_hill_mode_indices` | Oddziela wybór wiodących linii fizycznych od pobrania ich obu sąsiednich replik. |
| `backends/fem/tests/frequency_domain/forced_bloch_demag_contract.hpp` | `void check_periodic_demag_branch` | Uruchamia ten sam test gałęzi i 24 mnożników przez oba ABI, z licznikami właściwymi dla urządzenia. |
| `backends/fem/tests/frequency_domain/gpu_driven_orbit_contract.cpp` | `static void verify` | Weryfikuje tożsamość CUDA oraz liczby rzeczywistych i zespolonych prawych stron Poissona. |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `_gpu_hill_identity` | Porównuje urządzenie, funkcję wykonawczą i natywne potwierdzenie obliczeń wszystkich widm. |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `_dc_hill_dimensions` | W pełnym rekordzie wiąże liczby próbek i kierunków z pasmem Hilla przy ustalonym prądzie. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_complete_dc_spectrum_binds_band_and_field_work` | Odrzuca niezgodne pasma, liczniki i przestrzenną fazę Blocha w 2C. |
