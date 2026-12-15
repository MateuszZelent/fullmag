# Autonomiczne orbity STNO/SHNO przy sterowaniu gęstością prądu w FEM CPU

- Status: wzorzec NumPy/SciPy oraz kontrakt etapu FEM CPU. Kwalifikację obu realizacji podano oddzielnie w sekcji 8.
- Właściciel kontraktu: dynamika magnetyzacji, autonomiczny reżim cyklu granicznego Tier 2C.
- Podstawa planu: docs/nonlinear-spinwave-eigensolver-2026-12-10/02-pelna-dokumentacja-fizyczna-i-wyprowadzenia-rownan.md, §3.5; architektura: docs/nonlinear-spinwave-eigensolver-2026-12-10/00-README-architektura-i-mapa-dokumentacji.md.
- Powiązane: [0842 — zachowawcze nieliniowe mody własne](0842-conservative-nonlinear-spin-wave-eigenmodes.md), [0843 — wymuszona odpowiedź FRC](0843-driven-nonlinear-frequency-response-frc.md), [konwencje LLG](llg_conventions.md), [jednostki](units.md).

(problem-statement)=
## 1. Domena fizyczna i cel

Reżim 2C szuka autonomicznej, okresowej orbity magnetyzacji podtrzymywanej przez stały prąd spinowo spolaryzowany i równoważonej tłumieniem Gilberta. Dla każdej kotwicy zadana jest podpisana gęstość prądu stałego $J_{\rm dc}$; kształt orbity, jej amplituda i częstość kątowa $\omega$ są niewiadomymi. Faza czasowa jest symetrią rozwiązania, dlatego układ zawiera jeden warunek fazowy. Nie ma pola RF, więzu działania ani zadanego więzu amplitudy.

Nowy moduł <code>packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py</code> dostarcza gęsty, niezależny wzorzec NumPy/SciPy dla małych układów. Przyjmuje callback pola statycznego i callback bezpośredniego momentu, mapuje orbitę dokładnie na $(S^2)^N$, rozwiązuje harmonic balance, a następnie certyfikuje pełną jawną LLGS poza węzłami projekcji i bilans mocy. Dwa kotwiczące cykle obliczane są osobnymi rozwiązaniami przy dwóch wartościach $J_{\rm dc}$; ich fazy są wyrównywane przed kontynuacją pseudołukową (PALC). Wzorzec działa niezależnie od natywnego etapu FEM CPU.

Opisany tu natywny tor odniesienia działa na FEM CPU. Przyjmuje siatkę, materiał, warunki brzegowe i źródło momentu z rozwiązanego planu. Pole i moment są wyznaczane ponownie dla każdej próbnej magnetyzacji. Wyniki pięciu przykładów obliczonych na GPU i porównanie 22 orbit oraz 176 mnożników zawiera [nota 0853](0853-fem-gpu-nonlinear-orbits-and-floquet.md).

## 2. Równania i interpretacja numeryczna

(governing-equations)=

### 2.1. Jawne LLGS z prądem stałym

Dla każdego aktywnego spinu $i$, $|\mathbf m_i|=1$. Jawna postać LLG oraz moment bezpośredni zapisany jako już przeliczona pochodna magnetyzacji mają postać

```{math}
:label: eq-autonomous-llgs
\partial_t\mathbf m =
-\frac{\gamma_0}{1+\alpha^2}\left[
\mathbf m\times\mathbf H_{\rm eff}(\mathbf m)
+\alpha\,\mathbf m\times\bigl(\mathbf m\times\mathbf H_{\rm eff}(\mathbf m)\bigr)
\right]
+\boldsymbol\tau_J(\mathbf m;J_{\rm dc}),
\qquad |\mathbf m|=1.
```

Pole $\mathbf H_{\rm eff}$ zakłada się statyczne w czasie i ma jednostkę $\mathrm{A\,m^{-1}}$. Interfejs callbacku otrzymuje tablicę faz dla wektoryzacji; solver nie wykrywa samodzielnie zależności pola od fazy ani jego niedeterministyczności. Callback $\boldsymbol\tau_J$ zwraca już Gilbert-converted $\partial_t\mathbf m$ w $\mathrm{s^{-1}}$; solver nie przelicza go ponownie przez $(1+\alpha^2)^{-1}$. Ta granica odpowiada istniejącym lokalnym kernelom FEM CPU Slonczewskiego i SOT. Nie wolno przekazać momentu w konwencji surowej, przed konwersją Gilberta.

Przykładowy model Slonczewskiego v2 używany przez callback ma postać

```{math}
:label: eq-autonomous-cpp
\begin{aligned}
\boldsymbol\tau_{\rm CPP} &=
D\,\mathbf m\times(\mathbf m\times\mathbf p)
+F\,\mathbf m\times\mathbf p,\\
D&=\frac{J_{\rm dc}w_J\hbar\gamma_0}{e\mu_0 M_s t_{\rm F}}
  \frac{g+\alpha\epsilon'}{1+\alpha^2},
\qquad
F=\frac{J_{\rm dc}w_J\hbar\gamma_0}{e\mu_0 M_s t_{\rm F}}
  \frac{\epsilon'-\alpha g}{1+\alpha^2},\\
g&=\frac{P\lambda^2}{(\lambda^2+1)+(\lambda^2-1)\mathbf m\cdot\mathbf p}.
\end{aligned}
```

W referencji <code>SlonczewskiCPP</code> parametr $P$ to iloczyn
<code>degree</code> i <code>polarization_efficiency</code>. W natywnym
kernelu FEM v2 jego odpowiednikiem jest jedna wartość <code>ctx.stt.degree</code>.
Ten czynnik wchodzi tylko do $g$. Nie mnoży niezależnego $\epsilon'$.
Profil <code>drive_weights</code> skaluje lokalnie oba człony przez
$J_{\rm dc}w_J$ z zachowaniem znaku prądu. Wagi są bezwymiarowe,
należą do $[0,1]$ i co najmniej jedna jest aktywna. Solver nie normalizuje
ich sumy. Wartość $M_s$ może być wspólna lub lokalna.

Dla SHNO callback <code>SpinHallSOT</code> stosuje jawny moment
damping-like i field-like według konwencji FEM v1. Dla podpisanego
prądu $J_{\rm dc}$, jednostkowej polaryzacji $\boldsymbol\sigma$
i lokalnej wagi $w_J\in[0,1]$ otrzymujemy

```{math}
:label: eq-autonomous-sot
\begin{aligned}
\Omega_{\mathrm{DL,FL}} &=
\frac{\gamma_0\hbar J_{\rm dc}w_J}{2e\mu_0 M_s t_{\rm F}}
\xi_{\mathrm{DL,FL}},\\
\boldsymbol\tau_{\rm SOT}&=
\frac{-(\Omega_{\rm DL}-\alpha\Omega_{\rm FL})
\mathbf m\times(\mathbf m\times\boldsymbol\sigma)
+(\Omega_{\rm FL}+\alpha\Omega_{\rm DL})\mathbf m\times\boldsymbol\sigma}
{1+\alpha^2}.
\end{aligned}
```

Współczynniki $\xi_{\rm DL}$ i $\xi_{\rm FL}$ mogą mieć oba znaki.
Wywołujący definiuje stałą polaryzację i profil napędu.
Konwersja Gilberta działa na oba momenty. Pole Oersteda można
uwzględnić w statycznym callbacku pola dla ustalonego prądu.
Test poniżej używa zadanego pola osiowego. Fizyczne pochodzenie
momentu spinowego opisują [Liu i współautorzy](https://doi.org/10.1103/PhysRevLett.106.036601).

### 2.2. Dokładna mapa $S^2$ i harmonic balance

Solver aproksymuje dwie styczne współrzędne $\mathbf q_i(\tau)$ w rzeczywistej bazie $1,\sqrt2\cos(h\tau),\sqrt2\sin(h\tau)$ dla $1\le h\le K$, gdzie $\tau=\omega t$. Kierunek odniesienia $\mathbf m_{{\rm ref},i}$ i ortonormalna rama styczna $\mathbf E_i\in\mathbb R^{3\times2}$ określają mapę Lamberta

```{math}
:label: eq-autonomous-lambert
\mathbf m_i(\tau)=s_i(\tau)\,\mathbf E_i\mathbf q_i(\tau)
+\left(1-\frac{\|\mathbf q_i(\tau)\|^2}{2}\right)\mathbf m_{{\rm ref},i},
\qquad
s_i(\tau)=\sqrt{1-\frac{\|\mathbf q_i(\tau)\|^2}{4}},
\qquad \|\mathbf q_i(\tau)\|<2.
```

Ta mapa zachowuje $|\mathbf m_i|=1$ algebraicznie w całym obszarze wykresu. Jej dokładny różniczkowy jakobian ma postać

```{math}
:label: eq-autonomous-chart-differential
\mathbf J_i(\mathbf q)=
s_i\mathbf E_i
-\frac{(\mathbf E_i\mathbf q_i)\mathbf q_i^{\mathsf T}}{4s_i}
-\mathbf m_{{\rm ref},i}\mathbf q_i^{\mathsf T}.
```

W korektorze harmonicznym prawa strona LLGS jest rzutowana na przestrzeń styczną przez $\Pi_{\mathbf m}=I-\mathbf m\mathbf m^{\mathsf T}$, a następnie cofana przez mapę:
$\dot{\mathbf q}_i=(\mathbf J_i^{\mathsf T}\mathbf J_i)^{-1}\mathbf J_i^{\mathsf T}\Pi_{\mathbf m_i}\mathbf F_{\rm LLGS}$. Dostarczony callback $\boldsymbol\tau_J$ musi być styczny względem swojej skali; nadmierna składowa radialna przerywa certyfikację. Końcowy certyfikat na niezależnej siatce faz używa nieprojektowanej, trójskładowej prawej strony LLGS, więc projekcja korektora nie może ukryć błędu callbacku. Równanie punktowe i rzut harmoniczny to

```{math}
:label: eq-autonomous-hb
\begin{aligned}
\mathbf r_i(\tau;\mathbf U,\omega,J_{\rm dc})
&=\omega\,\partial_\tau\mathbf q_i(\tau;\mathbf U)
-\dot{\mathbf q}_i\!\left(\mathbf m(\tau;\mathbf U),J_{\rm dc}\right),\\
\mathbf R_{{\rm HB},n,i}
&=\frac{1}{M_t\,\omega_{\rm scale}}
\sum_{\ell=0}^{M_t-1}b_n(\tau_\ell)\,
\mathbf r_i(\tau_\ell;\mathbf U,\omega,J_{\rm dc})=\mathbf0,\qquad
\tau_\ell=\frac{2\pi\ell}{M_t}.
\end{aligned}
```

$\mathbf U$ zawiera $(2K+1)2N$ rzeczywistych współczynników, $M_t\ge4K+1$, a dodatnia $\omega_{\rm scale}$ jest skalą numeryczną z kotwicy. Dla stałego $J_{\rm dc}$ niewiadomymi są $(\mathbf U,\omega)$, a równaniami $(\mathbf R_{\rm HB},c_\phi)$. Warunek fazowy wykorzystuje niezerową styczną seed-orbity $\mathbf q'_{\rm ref}$:
$c_\phi=\langle(\mathbf q-\mathbf q_{\rm ref})\cdot\mathbf q'_{\rm ref}\rangle_w/
\sqrt{\langle\|\mathbf q'_{\rm ref}\|^2\rangle_w}=0$.
Wagi $w_i=V_iM_{s,i}/\sum_jV_jM_{s,j}$ służą wyłącznie tej średniej, normie residuum i metryce PALC; nie są więzem fizycznej amplitudy.

Na niezależnej, przesuniętej siatce faz walidacyjnych sprawdzamy
wszystkie trzy składowe LLGS. W poniższym wzorze
$\mathbf v=\omega\partial_\tau\mathbf m$ oznacza prędkość,
$\mathbf F=\mathbf F_{\rm LLGS}$ prawą stronę, a $\|\cdot\|_w$
pierwiastek ze średniej kwadratów po fazach i spinach z wagami $w_i$.
Obie prędkości mają jednostkę $\mathrm{s^{-1}}$.

```{math}
:label: eq-autonomous-local-llgs
\eta_{\rm LLGS}=\max\left\{
\frac{\|\mathbf v-\mathbf F\|_w}
     {\max(\|\mathbf v\|_w,\|\mathbf F\|_w)},
\max_{i,\ell}
\frac{\|\mathbf v_{i\ell}-\mathbf F_{i\ell}\|}
     {\max(\|\mathbf v_{i\ell}\|,\|\mathbf F_{i\ell}\|,\|\mathbf v\|_w)}
\right\}.
```

Drugi iloraz ogranicza błąd w każdym węźle i w każdej fazie.
Minimalna skala $\|\mathbf v\|_w$ zapobiega dzieleniu przez niemal zerową
prędkość w węźle chwilowo nieruchomym. Nie wprowadzamy bezwzględnego
progu prędkości dla słabej precesji. Przy zerowym liczniku i mianowniku
wkład wynosi zero. Odrębna kontrola okresu wyklucza stan statyczny.
W obliczeniach natywnych defekt mieszczący się w oszacowaniu błędu
zaokrągleń sumowanych składników LLGS traktujemy jako zero.

Dla każdego niezerowego momentu prądowego dzielimy jego trzy składowe
przez największą z ich wartości bezwzględnych. Dopiero dla tego wektora
obliczamy iloczyn skalarny z magnetyzacją i normę potrzebną do kontroli
styczności. Dzięki temu na nieruchomym spinie wykrywamy także moment
radialny o normie $10^{-190}\,\mathrm{s^{-1}}$. Jego kwadrat zaokrągliłby
się w FP64 do zera. Dokładnie zerowy moment spełnia warunek styczności.

W teście z dwoma spinami o stosunku wag $10^{-24}$ dodatkowy styczny
moment azymutalny znika na 64 fazach projekcji. Na 129 fazach kontrolnych
błąd ruchu słabiej ważonego spinu sięga $10\%$. Sama norma ważona daje
około $7{,}1\cdot10^{-14}$ i bilans mocy się zamyka. W osobnym teście
moment biegunowy w statycznym polu zachowawczym daje błąd LLGS
poniżej $10^{-8}$ i względny defekt mocy powyżej $10^{-8}$. Test
wymaga odrzucenia tej orbity przy progu mocy $10^{-10}$.

### 2.3. Niezależne kotwice i kontynuacja PALC po prądzie

Dwie zadane kotwice $(J_0,J_1)$ są najpierw rozwiązywane niezależnie jako dwa zadania przy ustalonym prądzie. Następnie solver obraca fazę drugiej orbity, minimalizując ważoną odległość jej współrzędnych $\mathbf q$ od pierwszej. Styczna i hiperpłaszczyzna są definiowane w stanie znormalizowanym $\mathbf x=(\mathbf U,\widehat\omega,\widehat J)$, gdzie $\widehat\omega=\omega/\omega_{\rm scale}$ i $\widehat J=J_{\rm dc}/J_{\rm scale}$:

```{math}
:label: eq-autonomous-palc
\begin{aligned}
\mathcal F_{\rm 2C}(\mathbf x)&=
\begin{bmatrix}
\mathbf R_{\rm HB}(\mathbf U,\omega,J_{\rm dc})\\
c_\phi(\mathbf U)\\
\langle\mathbf x-\mathbf x_{\rm pred},\dot{\mathbf x}\rangle_W/\Delta s
\end{bmatrix}
=\mathbf0,\\
\mathbf x_{\rm pred}&=\mathbf x_n+\Delta s\,\dot{\mathbf x}_n,\qquad
\|\dot{\mathbf x}_n\|_W=1.
\end{aligned}
```

Układ ma $(2K+1)2N+2$ niewiadomych i równań. Wagi $W$ używają średniej RMS po współczynnikach i spinach dla $\mathbf U$, a częstość i gęstość prądu dzielą przez jawne skale. Korektor rozwiązuje jednocześnie profil orbity, $\omega$ i podpisany $J_{\rm dc}$; może zatem przejść przez prosty fold w $J_{\rm dc}$, w którym zwykły sweep po prądzie zawraca. Kolejność wyjściowych punktów zachowuje orientację kontynuacji i nie jest sortowana po prądzie.

Ta sama metryka obowiązuje przy wyznaczaniu długości siecznej, w równaniu hiperpłaszczyzny i przy sprawdzaniu orientacji przed publikacją. Każda z dwóch współrzędnych harmonicznej w węźle $i$ ma wagę $w_i/(2K+1)$. Współrzędne $\widehat\omega$ i $\widehat J$ mają wagę jeden. Rozdzielenie objętości na części poruszające się identycznie nie zmienia więc długości kroku. W teście dwóch spinów o objętościach w proporcji 1 do 3 sprzężenie wymienne zeruje się na wspólnej orbicie. Porównujemy wszystkie punkty, odległości i przedział punktu zwrotnego z wynikiem dla jednego spinu.

### 2.4. Bilans mocy i certyfikaty

Dla statycznego, zachowawczego pola, objętości $V_i$ i nasycenia $M_{s,i}$ średni wkład pracy tłumienia Gilberta i prądu do energii swobodnej wynosi

```{math}
:label: eq-autonomous-power-balance
\begin{aligned}
P_G&=-\mu_0\sum_i V_iM_{s,i}
\left\langle\frac{\gamma_0\alpha_i}{1+\alpha_i^2}
\|\mathbf m_i\times\mathbf H_{{\rm eff},i}\|^2\right\rangle_\tau,\\
P_J&=-\mu_0\sum_iV_iM_{s,i}
\left\langle\mathbf H_{{\rm eff},i}\cdot\boldsymbol\tau_{J,i}\right\rangle_\tau,\qquad
\epsilon_P=\frac{|P_G+P_J|}{\max(|P_G|,|P_J|)}.
\end{aligned}
```

$P_G$ jest ujemną pracą oddaną przez tłumienie, $P_J$ podpisaną pracą bezpośredniego momentu, a oba człony mają jednostkę watów. Solver zawsze raportuje te wielkości i sprawdza ich znaki oraz próg $\epsilon_P$, lecz nie wykrywa jawnej zależności callbacku od fazy ani nie weryfikuje pochodzenia pola z energii. Wartość $\epsilon_P$ jest bilansem pracy cyklu tylko przy statycznym, deterministycznym i zachowawczym $\mathbf H_{\rm eff}$; dla pola zależnego od fazy wzór pomija jego jawny dopływ pracy. Interfejs callbacków dopuszcza argument fazy, więc to ograniczenie jest warunkiem interpretacji wyniku, a nie odrzuceniem przez solver. Odległość od rozwiązań o krótszym okresie jest kontrolowana przez NWD indeksów niezerowych harmonicznych.

### 2.5. Dyskretyzacja FEM CPU i prąd kontynuacji

W reżimie <code>auto_oscillator</code> stosujemy liniowe elementy tetraedryczne i diagonalną masę węzłową. Wagi fizyczne we wzorach na moc są całkami z iloczynu $M_s$ i funkcji bazowej danego węzła. Suma wag daje moment magnetyczny próbki w $\mathrm{A\,m^2}$. Do norm i obliczania warunku fazowego używamy wag podzielonych przez ich sumę. Zastąpienie wag fizycznych tymi ilorazami w obliczeniu mocy zmieniłoby jej jednostkę.

Dopuszczamy dokładnie jeden stały moment prądowy. Dla cienkiej warstwy CPP v2 pierwsza gęstość prądu $J_0$ jest rzutem wektora gęstości prądu na jednostkową normalną stosu. Wymagamy także równoległości całego wektora do tej normalnej. Sprawdzamy normę różnicy wektorów po odjęciu rzutu. Obliczenie różnicy dwóch kwadratów norm gubi informację o małej składowej poprzecznej. Dla SOT v1 jest skalarem ze znakiem w źródle o stałej polaryzacji. Kontrolujemy zgodność $J_0$ z pierwszą kotwicą. Dla każdej próbnej magnetyzacji obliczamy moment natywnym operatorem przy $J_0$ i mnożymy go przez $J_{\rm dc}/J_0$. Polaryzacja, profil przestrzenny, grubość, tłumienie i materiały pozostają stałe. Oba operatory są liniowe względem prądu przy ustalonej magnetyzacji. Współczynnik $g$ w CPP zależy od aktualnej magnetyzacji i podlega ponownemu obliczeniu. Drugi raz nie stosujemy przeliczenia Gilberta.

CPP i SOT korzystają z tych samych masek węzłowych co integrator czasowy
FEM CPU. Identyfikator warstwy wyznacza elementy docelowe, a ich
wierzchołki tworzą zbiór węzłów objętych momentem. Przy węźle wspólnym
z innym materiałem moment działa na całą węzłową zmienną magnetyzacji.
Model nie waży momentu udziałem objętościowym materiałów w otoczeniu tego
węzła. Kontrola maski wyklucza węzły należące wyłącznie do powietrza.
W przypadku CPP dodatkowo sprawdzamy maskę elementów.

Korektor przy ustalonym $J_{\rm dc}$ rozwiązuje równanie LLGS i jeden warunek fazowy. Kąt stożka i dodatnia częstość kątowa inicjują iterację. Wyznaczona amplituda może różnić się od zadanej w przybliżeniu początkowym. Przy kontynuacji oba rozwiązania przy ustalonych prądach muszą spełnić te same testy. PALC dopuszcza zmianę kierunku przyrostu prądu, zachowuje jego znak i wykonuje zadaną liczbę kroków. Zmiana znaku kolejnych przyrostów wyznacza przedział zawierający potencjalny punkt zwrotny. Ustalenie jego położenia wymaga sprawdzenia zbieżności względem długości kroku.

Kryterium odbioru obejmuje wszystkie trzy składowe $\omega\,\partial_\tau\mathbf m-\mathbf F_{\rm LLGS}$ na oddzielnej siatce faz. Sprawdzamy także styczność lokalnego momentu, okres podstawowy, $P_G<0$, $P_J>0$ i względny błąd bilansu. Użycie pochodnej do korekty Newtona zachowuje pełne nieliniowe równanie. [Etap stabilności Tier 3](0844-fem-periodic-orbit-floquet-stability.md) różniczkuje też moment prądowy wokół tej orbity przy ustalonym prądzie zaakceptowanego punktu.

### 2.6. Skala residuum w natywnym korektorze 2C

Dla stałego prądu i ustalonego kształtu orbity pole oraz moment nie zależą od częstości. Początkowa korekta dobiera dodatnią częstość minimalizującą ważoną sumę kwadratów równań zrzutowanych na zachowane harmoniczne. Pochodna tych równań względem $\widehat\omega$ jest dokładnie wektorem współczynników $\partial_\tau\mathbf q$ początkowej orbity. Jeśli minimum wypada poza zakresem dodatnich częstości, pozostaje podane przybliżenie. To jednorazowe dopasowanie pomaga przy małych wychyleniach i dużym błędzie częstości. Pozostałe równania nadal wiążą wszystkie harmoniczne oraz częstość, a warunek mocy sprawdzamy niezależnie.

Zanik ruchu zmniejsza bezwzględny błąd projekcji przy dowolnej częstości.
Z drugiej strony, jeśli predyktor PALC leży blisko orbity, żądanie dalszej
redukcji o stały czynnik względem pierwszej iteracji może wymagać dokładności
poniżej rozdzielczości FP64. W obu przypadkach użyteczną skalą jest
średnia kwadratowa prędkości na sferze. Dla $w_i$ z §2.2 i faz projekcji
natywny korektor sprawdza

```{math}
:label: eq-autonomous-native-convergence
\begin{aligned}
s_m^2 &= \frac{1}{M_t}
  \sum_{\ell=0}^{M_t-1}\sum_i w_i
  \left(\frac{\omega}{\omega_{\rm scale}}\right)^2
  \left\|\partial_\tau\mathbf m_i(\tau_\ell)\right\|^2,\\
\eta_{\rm proj} &= \max\left\{
  \frac{\|\mathbf R_{\rm HB}\|_\infty}{s_m},\,
  \frac{|c_\phi|}{s_m},\,
  \frac{|\langle\mathbf x-\mathbf x_{\rm pred},\dot{\mathbf x}\rangle_W|}{\Delta s}
  \right\}.
\end{aligned}
```

Normowanie warunku fazowego tą samą skalą pozwala wykryć błąd fazy także dla
małych amplitud. Przy stałym prądzie pomija się ostatni składnik. Solver odrzuca zanikający
ruch, dla którego nie da się ustalić fazy w arytmetyce FP64. Granicą
$\eta_{\rm proj}$ jest minimum z tolerancji Newtona, jednej setnej tolerancji
pełnego LLGS oraz jednej setnej tolerancji bilansu mocy. Normalizacja
służy ocenie zbieżności. Różniczkujemy równania §2.2–2.3.
Końcowa akceptacja nadal wymaga pełnego certyfikatu z §2.4.

W układzie o co najwyżej 384 niewiadomych PETSc SNES korzysta z gęstej macierzy
pochodnych centralnych i rozkładu LU. Macierz FP64 o wymiarach
$384\times384$ zajmuje $1{,}125\,\mathrm{MiB}$ przed faktoryzacją.
Obejmuje to także przykład z polem poprzecznym, mający 10 węzłów
magnetycznych, $K=5$ oraz 221 niewiadomych. Powyżej tej granicy
solver stosuje GMRES bez jawnego składania macierzy. Próg wyznacza
sposób rozwiązania równania liniowego w iteracji Newtona. W obu
przypadkach szukamy orbity pełnego nieliniowego LLGS.

W modelu FEM CPU pole i moment w danej fazie zależą od magnetyzacji
w tej samej fazie. Sprzężenie przestrzenne, w tym przez potencjał
magnetostatyczny, pozostaje pełne. Dla każdej współrzędnej wykresu
liczymy dwie sondy centralne na całej siatce faz. Zmiana współczynnika
stałego przesuwa tę współrzędną jednakowo w każdej próbce. Pochodną
dla dowolnej innej kolumny otrzymujemy, mnożąc lokalną odpowiedź
przez funkcję bazy przed projekcją Fouriera. Osobno dodajemy dokładną
pochodną składnika prędkości, warunku fazowego i płaszczyzny PALC.
Dla układów z pamięcią między fazami taka zamiana byłaby błędna.
Wymagamy jawnej deklaracji lokalności obu operatorów.

Dla dziesięciu spinów i pięciu harmonicznych gęsta macierz przy stałym
prądzie wymaga w ten sposób 43 ewaluacji residuum zamiast 443. Obie
liczby obejmują sondy częstotliwości i powrót do stanu niezakłóconego
po wyznaczeniu pochodnych. Wartości dotyczą pojedynczego złożenia
macierzy bez ponawiania sond. Test z dwoma spinami o różnych wagach
porównuje częstość i wszystkie fazy rozwiązania z bezpośrednim
różniczkowaniem pełnego residuum oraz liczy rzeczywiste wywołania pola.

## 3. Symbole i jednostki SI

(symbols-and-si-units)=

| Dokładny token LaTeX | Znaczenie | Jednostka SI |
|---|---|---|
| $\mathbf m$ | Zredukowana magnetyzacja pojedynczego spinu, $|\mathbf m|=1$ | $1$ |
| $t$ | Czas laboratoryjny | $\mathrm s$ |
| $\tau$ | Faza orbitalna $\omega t$ | $\mathrm{rad}$ |
| $\partial_t\mathbf m$ | Pochodna magnetyzacji po czasie | $\mathrm{s^{-1}}$ |
| $\gamma_0$ | Dodatni współczynnik żyromagnetyczny dla pola $H$ | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\alpha$ | Współczynnik tłumienia Gilberta | $1$ |
| $\mathbf H_{\rm eff}$ | Statyczne zachowawcze pole efektywne | $\mathrm{A\,m^{-1}}$ |
| $\mathbf F_{\rm LLGS}$ | Jawna prawa strona LLGS | $\mathrm{s^{-1}}$ |
| $\boldsymbol\tau_J$ | Bezpośredni moment prądowy po konwersji Gilberta | $\mathrm{s^{-1}}$ |
| $J_{\rm dc}$ | Podpisana gęstość prądu stałego | $\mathrm{A\,m^{-2}}$ |
| $\omega$ | Nieznana częstość kątowa autonomicznej orbity | $\mathrm{rad\,s^{-1}}$ |
| $\mathbf q$ | Dwie styczne współrzędne mapy Lamberta | $1$ |
| $\mathbf m_{\rm ref}$ | Kierunek odniesienia mapy sferycznej | $1$ |
| $\mathbf E$ | Ortonormalna rama styczna | $1$ |
| $s$ | Skalarna składowa mapy Lamberta | $1$ |
| $\mathbf J$ | Jakobian $\partial\mathbf m/\partial\mathbf q$ | $1$ |
| $\Pi_{\mathbf m}$ | Rzut na płaszczyznę styczną do sfery | $1$ |
| $\mathbf U$ | Rzeczywiste współczynniki Fouriera pola $\mathbf q$ | $1$ |
| $K$ | Najwyższy zachowany rząd harmoniczny | $1$ |
| $M_t$ | Liczba próbek fazowych użytych w projekcji | $1$ |
| $b_n$ | Funkcja bazowa harmonicznej Fouriera | $1$ |
| $\mathbf r$ | Punktowe residuum równania chart | $\mathrm{s^{-1}}$ |
| $\mathbf R_{\rm HB}$ | Znormalizowane residuum harmonic balance | $1$ |
| $c_\phi$ | Znormalizowany warunek fazowy | $1$ |
| $\mathbf v$ | Prędkość zredukowanej magnetyzacji | $\mathrm{s^{-1}}$ |
| $\eta_{\rm LLGS}$ | Względny błąd pełnego LLGS poza siatką projekcji | $1$ |
| $V_i$ | Objętość magnetyczna przypisana spinowi $i$ | $\mathrm{m^3}$ |
| $M_{s,i}$ | Magnetyzacja nasycenia spinu $i$ | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $P_G$ | Ujemna średnia moc pracy tłumienia | $\mathrm W$ |
| $P_J$ | Podpisana średnia moc pracy bezpośredniego momentu | $\mathrm W$ |
| $\epsilon_P$ | Względna niezgodność średniego bilansu mocy | $1$ |
| $\hbar$ | Zredukowana stała Plancka | $\mathrm{J\,s}$ |
| $e$ | Dodatnia wartość ładunku elementarnego | $\mathrm C$ |
| $P$ | Efektywna polaryzacja CPP, iloczyn obu współczynników referencji | $1$ |
| $\lambda$ | Bezwymiarowy parametr asymetrii Slonczewskiego | $1$ |
| $\epsilon'$ | Parametr składowej momentu field-like | $1$ |
| $t_{\rm F}$ | Grubość swobodnej warstwy CPP | $\mathrm m$ |
| $\mathbf p$ | Jednostkowy kierunek polaryzacji spinu | $1$ |
| $g$ | Kątowa sprawność Slonczewskiego | $1$ |
| $D,F$ | Współczynniki momentu damping-like i field-like | $\mathrm{s^{-1}}$ |
| $J_{\rm scale}$ | Skala normalizująca gęstość prądu w PALC | $\mathrm{A\,m^{-2}}$ |
| $\omega_{\rm scale}$ | Skala normalizująca częstość w HBM/PALC | $\mathrm{rad\,s^{-1}}$ |
| $\Delta s$ | Dodatni długościowy krok pseudołuku | $1$ |
| $\mathbf x$ | Znormalizowany stan PALC $(\mathbf U,\widehat\omega,\widehat J)$ | $1$ |
| $\dot{\mathbf x}$ | Jednostkowa styczna gałęzi w metryce PALC | $1$ |
| $\boldsymbol\sigma$ | Jednostkowa polaryzacja wstrzykiwanego spinu | $1$ |
| $w_J$ | Lokalna waga gęstości prądu | $1$ |
| $\xi_{\mathrm{DL,FL}}$ | Sprawności momentu damping-like i field-like | $1$ |
| $\Omega_{\mathrm{DL,FL}}$ | Częstości przed konwersją Gilberta | $\mathrm{s^{-1}}$ |
| $\boldsymbol\tau_{\rm SOT}$ | Bezpośredni moment spin–orbita po konwersji Gilberta | $\mathrm{s^{-1}}$ |
| $s_m$ | Bezwymiarowa skala prędkości na orbicie | $1$ |
| $w_i$ | Waga węzła proporcjonalna do jego momentu magnetycznego | $1$ |
| $\eta_{\rm proj}$ | Względny błąd projekcji wraz z warunkiem fazy i krokiem PALC | $1$ |

(assumptions-and-validity)=
## 4. Założenia i granice ważności

- Dla każdego aktywnego spinu wymagamy dodatniego tłumienia. Prąd obu kotwic jest niezerowy i ma ten sam znak. Pole zewnętrzne pozostaje statyczne, bez RF.
- Efektywne pole zakłada się statyczne, deterministyczne i pochodzące z energii swobodnej, aby interpretacja $P_G+P_J=0$ była bilansem energii cyklu. W referencji oba callbacki dostają fazę i mogą zależeć od niej; solver nie sprawdza niezależności od fazy, determinizmu ani pochodzenia energetycznego pola. Jawna praca pola zależnego od fazy nie jest osobnym składnikiem raportowanego bilansu.
- Mapa Lamberta pokrywa całą sferę poza antypodem wybranego $\mathbf m_{\rm ref}$. Próba osiągnięcia $\|\mathbf q\|\ge2$ przerywa korektor z błędem mapy; należy wtedy zmienić biegun i ponownie rozwiązać, nie zaciskać promienia.
- Python/SciPy używa gęstego korektora Newtona z centralnym różnicowaniem, sondami adaptowanymi do granicy wykresu i backtrackingiem odrzucającym kroki poza mapą Lamberta; przeznaczenie ogranicza się do testów makrospinowych i małych układów. Nie ma twierdzenia o skalowalności do rzeczywistego STNO 3D.
- Pełny LLGS i bilans mocy nie klasyfikują stabilności cyklu. Bez obliczenia mnożników Floqueta wynik nie jest dowodem stabilnego generatora.
- Zbieżność trzeba sprawdzić względem $K$, $M_t$ i osobnej siatki walidacyjnej. Warunek gcd odrzuca niefundamentalny okres reprezentowany przez podharmoniczne współczynniki, ale nie dowodzi kompletności wszystkich gałęzi.

(python-api)=
## 5. Referencja NumPy/SciPy i publiczny etap FEM CPU

Moduł zawiera analizę offline, nie element publicznego DSL. Funkcja <code>solve_autonomous_current_orbit</code> rozwiązuje jedną kotwicę; <code>continue_autonomous_current_branch</code> bierze dwa osobne seed-orbity i dwa różne prądy, wyrównuje ich fazy i wykonuje korektory PALC. <code>AutonomousOrbit</code> udostępnia <code>angular_frequency_rad_s</code>, <code>period_s</code>, <code>current_density_a_per_m2</code>, <code>relative_llgs_residual</code>, <code>projected_residual</code>, <code>gilbert_work_power_w</code>, <code>current_work_power_w</code>, <code>relative_power_imbalance</code>, <code>fundamental_period_verified</code> i <code>magnetization(phase_rad)</code>. Dla fazy skalarnej magnetyzacja ma kształt $(N,3)$, dla wektora faz $(M,N,3)$.

Główne argumenty <code>solve_autonomous_current_orbit</code> (odpowiednie argumenty kotwicy są również przekazywane do funkcji PALC):

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| <code>solve_autonomous_current_orbit.effective_field</code> | Callable[[FloatArray, FloatArray], FloatArray] | required | $\mathrm{A\,m^{-1}}$ | Skończone pole tego samego kształtu co magnetyzacja; model statyczny i zachowawczy. | Statyczne pole efektywne do jawnego LLGS. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.direct_torque</code> | Callable[[FloatArray, float, FloatArray, float, FloatArray], FloatArray] | required | $\mathrm{s^{-1}}$ | Kształt magnetyzacji, skończone wartości i konwencja po konwersji Gilberta; maksymalny po fazach i spinach stosunek $\frac{\lvert\mathbf m\cdot\boldsymbol\tau_J\rvert}{\lVert\boldsymbol\tau_J\rVert}$ nie przekracza `max(128 * np.finfo(float).eps, min(1e-10, residual_rtol))`; dla zerowego momentu stosunek wynosi zero. | Bezpośredni moment STT/SOT jako wkład do dmdt. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.seed_m</code> | FloatArray | required | $1$ | Kształt $(M_{\rm seed},N,3)$, skończone jednostkowe wektory, co najmniej $2K+1$ faz. | Seed harmonic balance; nie jest więzem amplitudy. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.reference_m</code> | FloatArray | required | $1$ | Kształt $(N,3)$ i wektory jednostkowe; bez antypodu w seedzie. | Biegun exact chart $S^2$. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.gamma0_m_per_a_s</code> | float | required | $\mathrm{m\,A^{-1}\,s^{-1}}$ | Skończone i dodatnie. | Dodatni współczynnik żyromagnetyczny dla pola H. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.alpha</code> | float or FloatArray | required | $1$ | Skalar albo wektor długości N; każdy aktywny element skończony i dodatni. | Lokalny współczynnik tłumienia Gilberta. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.current_density_a_per_m2</code> | float | required | $\mathrm{A\,m^{-2}}$ | Skończony podpisany prąd różny od zera. | Parametr kotwicy 2C; znak jest zachowany. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.frequency_seed_rad_s</code> | float | required | $\mathrm{rad\,s^{-1}}$ | Skończona i dodatnia skala inicjalizująca. | Seed częstości; nie pozostaje więzem. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.saturation_magnetization_a_per_m</code> | float or FloatArray | required | $\mathrm{A\,m^{-1}}$ | Skalar albo wektor długości N; wartości skończone i dodatnie. Wartości wbudowanego CPP/SOT muszą być zgodne po rozwinięciu skalarów. | Magnetyzacja nasycenia używana w momentach wbudowanych i bilansie mocy. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.spin_volumes_m3</code> | float or FloatArray | required | $\mathrm{m^3}$ | Skalar albo wektor długości N; wartości skończone i dodatnie. | Objętości spinów do fizycznego bilansu mocy. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.harmonics</code> | int | 8 | $1$ | Dodatnia liczba całkowita K. | Najwyższa harmoniczna Fouriera. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.phase_samples</code> | int or None | None | $1$ | None wybiera max(8K+1, 64); jawna liczba całkowita co najmniej 4K+1. | Liczba równomiernych faz projekcji HBM. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.validation_samples</code> | int or None | None | $1$ | None wybiera co najmniej 2M+1; jawna liczba całkowita co najmniej 4K+1. | Gęstość niezależnej, przesuniętej siatki certyfikacji. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.residual_rtol</code> | float | 1e-8 | $1$ | Skończona wartość w (0,1). | Próg pełnego residuum LLGS poza siatką projekcji. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.power_balance_rtol</code> | float | 1e-6 | $1$ | Skończona wartość w (0,1). | Żądany próg względnej niezgodności średniego bilansu; zaostrza tolerancję korektora i jest sprawdzany na pełnej orbicie. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>solve_autonomous_current_orbit.max_evaluations</code> | int | 2000 | $1$ | Dodatnia liczba całkowita. | Limit ewaluacji residuum centralnego Jacobiana i line search. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |

Argumenty specyficzne dla <code>continue_autonomous_current_branch</code>:

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| <code>continue_autonomous_current_branch.second_seed_m</code> | ArrayLike | required | $1$ | Seed drugiego anchoru o tym samym N i co najmniej $2K+1$ fazach. | Niezależnie rozwiązany drugi anchor gałęzi. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>continue_autonomous_current_branch.second_current_density_a_per_m2</code> | float | required | $\mathrm{A\,m^{-2}}$ | Podpisany, skończony, niezerowy i różny od pierwszego prądu. | Prąd drugiej niezależnej kotwicy. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>continue_autonomous_current_branch.second_frequency_seed_rad_s</code> | float | required | $\mathrm{rad\,s^{-1}}$ | Dodatnia, skończona częstość startowa drugiej kotwicy. | Niezależna skala inicjalizująca częstość drugiego anchoru. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>continue_autonomous_current_branch.continuation_steps</code> | int | 4 | $1$ | Nieujemna liczba całkowita. | Liczba korektorów po dwóch anchorach. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>continue_autonomous_current_branch.arclength_step</code> | float | 0.1 | $1$ | Dodatni, skończony krok długościowy. | Żądany krok predyktora PALC; może być dzielony po nieudanym korektorze. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>continue_autonomous_current_branch.current_scale_a_per_m2</code> | float or None | None | $\mathrm{A\,m^{-2}}$ | Gdy podane, dodatnie i skończone; None używa większej wartości bezwzględnej prądów kotwic. | Skala normalizacji współrzędnej signed current w metryce PALC. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |

Argumenty helpera <code>SlonczewskiCPP</code>:

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| <code>SlonczewskiCPP.saturation_magnetization_a_per_m</code> | float or FloatArray | required | $\mathrm{A\,m^{-1}}$ | Dodatni, skończony skalar albo wektor spinów; zgodny z parametrem solvera po rozwinięciu. | Lokalna magnetyzacja nasycenia we współczynniku prądowym. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SlonczewskiCPP.free_layer_thickness_m</code> | float | required | $\mathrm m$ | Dodatnia, skończona wartość. | Grubość swobodnej warstwy CPP. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SlonczewskiCPP.spin_polarization</code> | ArrayLike | required | $1$ | Jednostkowy, skończony wektor długości 3. | Kierunek polaryzacji spinu $\mathbf p$. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SlonczewskiCPP.polarization_efficiency</code> | float | required | $1$ | Dodatnia, skończona wartość. | Efektywność mnożona przez parametr degree w celu wyznaczenia $P$. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SlonczewskiCPP.lambda_</code> | float | required | $1$ | Dodatnia, skończona wartość. | Parametr asymetrii $\lambda$. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SlonczewskiCPP.epsilon_prime</code> | float | 0.0 | $1$ | Skończona wartość. | Składnik field-like $\epsilon'$. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SlonczewskiCPP.degree</code> | float | 1.0 | $1$ | Dodatnia, skończona wartość. | Mnożnik efektywności polaryzacji w $P$, niezależny od składowej polowej. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SlonczewskiCPP.drive_weights</code> | float or FloatArray | 1.0 | $1$ | Skończone wartości z zakresu $[0,1]$, co najmniej jedna aktywna; bez normalizacji. | Elementowy profil mnożący podpisany prąd. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |

Argumenty helpera <code>SpinHallSOT</code>

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| <code>SpinHallSOT.saturation_magnetization_a_per_m</code> | float or FloatArray | required | $\mathrm{A\,m^{-1}}$ | Dodatni, skończony skalar albo wektor spinów; zgodny z parametrem solvera po rozwinięciu. | Lokalna magnetyzacja nasycenia we współczynniku prądowym. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SpinHallSOT.free_layer_thickness_m</code> | float | required | $\mathrm m$ | Dodatnia, skończona wartość. | Grubość swobodnej warstwy ferromagnetycznej. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SpinHallSOT.spin_polarization</code> | ArrayLike | required | $1$ | Jednostkowy, skończony wektor długości 3. | Kierunek polaryzacji spinu $\boldsymbol\sigma$. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SpinHallSOT.drive_weights</code> | float or FloatArray | 1.0 | $1$ | Skończone wartości z zakresu $[0,1]$, co najmniej jedna aktywna; bez normalizacji. | Elementowy profil mnożący podpisany prąd. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SpinHallSOT.damping_like_efficiency</code> | float | required | $1$ | Skończona podpisana wartość. | Współczynnik damping-like. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SpinHallSOT.field_like_efficiency</code> | float | 0.0 | $1$ | Skończona podpisana wartość. | Współczynnik field-like. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |

Kontynuacja używa tych samych pól fizycznych i wymaga niezależnych parametrów <code>frequency_seed_rad_s</code> oraz <code>second_frequency_seed_rad_s</code>, bo fazowa skala harmoniczna nie wyznacza częstości SI. Dwie kotwice muszą mieć różne, skończone, niezerowe signed current. <code>continuation_steps</code> może wynosić zero, wtedy zwracane są dwie niezależnie rozwiązane kotwice. Brak ProblemIR mapowania dotyczy całej funkcji offline; te argumenty nie są publiczną symulacją.
Helper <code>SlonczewskiCPP</code> odtwarza CPP v2; <code>drive_weights</code> są lokalne i nie są renormalizowane.

W symulacji FEM etap dodaje metoda <code>StudyStagesBuilder.add_nonlinear_auto_oscillator</code>. Wywołanie bez drugiej kotwicy daje jedną orbitę. Do kontynuacji wymagane są jednocześnie wszystkie trzy parametry drugiej kotwicy i polityka <code>continuation</code>.

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.stage_id</code> | str or None | None | 1 | Jeśli podano, niepusty i unikalny w studium. | Identyfikator etapu i jego artefaktów. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | Metadane etapu |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.seed_angle_rad</code> | float | required | $\mathrm{rad}$ | Kąt skończony w $(0,\pi)$. | Kąt stożka startowego pierwszej kotwicy. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.seed_angle_rad |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.frequency_seed_rad_s</code> | float | required | $\mathrm{rad\,s^{-1}}$ | Wartość skończona i dodatnia. | Przybliżona częstość kątowa pierwszej kotwicy. Solver dobiera częstość orbity. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.frequency_seed_rad_s |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.current_density_a_per_m2</code> | float | required | $\mathrm{A\,m^{-2}}$ | Skończona, niezerowa i zgodna z wybranym źródłem momentu. | Gęstość prądu stałego ze znakiem w pierwszej kotwicy. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.auto_oscillator.current_density_a_per_m2 |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.power_balance_rtol</code> | float | 1e-6 | 1 | Wartość skończona w $(0,1)$. | Górna granica względnego niezbilansowania mocy. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.auto_oscillator.power_balance_rtol |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.second_current_density_a_per_m2</code> | float or None | None | $\mathrm{A\,m^{-2}}$ | Skończona, niezerowa, inna niż pierwsza, o tym samym znaku. | Gęstość prądu w drugiej, niezależnej kotwicy. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.auto_oscillator.second_current_density_a_per_m2 |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.second_seed_angle_rad</code> | float or None | None | $\mathrm{rad}$ | Kąt skończony w $(0,\pi)$. | Kąt startowy drugiej kotwicy. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.auto_oscillator.second_seed_angle_rad |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.second_frequency_seed_rad_s</code> | float or None | None | $\mathrm{rad\,s^{-1}}$ | Wartość skończona i dodatnia. | Przybliżona częstość kątowa drugiej kotwicy. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.auto_oscillator.second_frequency_seed_rad_s |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.continuation</code> | PalcContinuationPolicy or Mapping or None | None | 1 | Wymaga kompletu parametrów drugiej kotwicy i poprawnych granic kroków. | Korektor pseudołukowy i sterowanie krokiem. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.auto_oscillator.continuation |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.harmonics</code> | int | 8 | 1 | Liczba całkowita $K\geq 1$. | Liczba zachowanych harmonicznych dodatnich współrzędnych na sferze. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.harmonics |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.phase_samples</code> | int or None | None | 1 | $M\geq 4K+1$. Domyślnie $\max(8K+1,64)$. | Liczba faz projekcji harmonicznej. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.phase_samples |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.validation_samples</code> | int or None | None | 1 | Co najmniej $2M+1$, domyślnie $2M+1$. | Liczba niezależnych próbek do sprawdzenia pełnego LLGS. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.validation_samples |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.output_phase_count</code> | int | 64 | 1 | Co najmniej $2K+1$. | Liczba zapisanych równomiernych faz bez powtórzenia początku okresu. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.output_phase_count |
| <code>StudyStagesBuilder.add_nonlinear_auto_oscillator.llg_residual_rtol</code> | float | 1e-8 | 1 | Wartość skończona w $(0,1)$. | Próg względnego residuum pełnego trójskładowego LLGS. | FEM CPU P1 FP64, FEM GPU P1 FP64 według 0853 | study.llg_residual_rtol |

W <code>PalcContinuationPolicy</code> kroki są bezwymiarowe i spełniają $0 < \mathrm{min\_arc\_step} \le \mathrm{initial\_arc\_step} \le \mathrm{max\_arc\_step} \le 2$. Domyślne wartości to odpowiednio $10^{-5}$, $0{,}01$ i $0{,}05$. Liczba kroków <code>max_steps</code> mieści się w przedziale od 1 do 10 000 i domyślnie wynosi 160. Tolerancja <code>newton_rtol</code> należy do $(0,1)$, domyślnie $10^{-10}$. Limit <code>max_newton_iterations</code> wynosi od 1 do 200, domyślnie 20.

Poniższy skrypt buduje przybliżenie stożkowe i sprawdza autonomiczną kotwicę przy prądzie obliczonym analitycznie. Zastosowano tu tablicowe API referencyjne. Warianty uruchamiane przez etap symulacji opisano w §5.1.

```python

# %%
import numpy as np
from fullmag.analysis.nonlinear_autonomous_oscillators import (
    SlonczewskiCPP,
    solve_autonomous_current_orbit,
)

MU0 = 1.2566370614359173e-6
HBAR = 1.054571817e-34
ELEMENTARY_CHARGE = 1.602176634e-19
GAMMA0 = 2.211e5
ALPHA = 0.018
MS = 8.0e5
THICKNESS = 2.0e-9
H0 = 6.0e4
H2 = 4.0e4
POLARIZATION = 0.4
LAMBDA = 2.0
THETA = np.deg2rad(30.0)

def axial_field(m, phase):
    del phase
    field = np.zeros_like(m)
    field[..., 2] = H0 + H2 * m[..., 2]
    return field

torque = SlonczewskiCPP(
    saturation_magnetization_a_per_m=MS,
    free_layer_thickness_m=THICKNESS,
    spin_polarization=(0.0, 0.0, -1.0),
    polarization_efficiency=POLARIZATION,
    lambda_=LAMBDA,
)
g = POLARIZATION * LAMBDA**2 / (
    LAMBDA**2 + 1.0 - (LAMBDA**2 - 1.0) * np.cos(THETA)
)
hz = H0 + H2 * np.cos(THETA)
current = -ALPHA * ELEMENTARY_CHARGE * MU0 * MS * THICKNESS * hz / (HBAR * g)

phase = 2.0 * np.pi * np.arange(64) / 64
seed = np.empty((len(phase), 1, 3))
seed[..., 0] = np.sin(THETA) * np.cos(phase[:, None])
seed[..., 1] = np.sin(THETA) * np.sin(phase[:, None])
seed[..., 2] = np.cos(THETA)

orbit = solve_autonomous_current_orbit(
    axial_field,
    torque,
    seed_m=seed,
    reference_m=[[0.0, 0.0, 1.0]],
    gamma0_m_per_a_s=GAMMA0,
    alpha=ALPHA,
    current_density_a_per_m2=current,
    frequency_seed_rad_s=GAMMA0 * hz,
    saturation_magnetization_a_per_m=MS,
    spin_volumes_m3=2.0e-24,
    harmonics=1,
)
print(orbit.angular_frequency_rad_s, orbit.current_density_a_per_m2)
print(orbit.relative_llgs_residual, orbit.relative_power_imbalance)
```

Dla kotwicy oracle oczekuje się $J_{\rm dc}\simeq-7.8119\times10^9\,\mathrm{A\,m^{-2}}$ i $\omega\simeq2.0925\times10^{10}\,\mathrm{rad\,s^{-1}}$. Skrypt nie dopisuje amplitudy jako niewiadomego więzu: kąt $30^\circ$ występuje wyłącznie w seedzie analitycznego testu.

(problem-ir)=
### 5.1. Etap FEM CPU, ProblemIR i pochodzenie wyniku

Referencja NumPy/SciPy operuje bezpośrednio na tablicach i funkcjach pola. W symulacji używa się etapu `study.stages.add_nonlinear_auto_oscillator(...)`. Wykonywalne modele z pełną definicją materiałów i źródeł to gałąź CPP (`examples/validation/fem_autonomous_2c_cpp_fold.py`), CPP z gradientem anizotropii (`examples/validation/fem_autonomous_2c_cpp_gradient.py`), CPP z polem poprzecznym (`examples/validation/fem_autonomous_2c_cpp_tilted.py`), SOT (`examples/validation/fem_autonomous_2c_sot.py`) oraz CPP z demagnetyzacją (`examples/validation/fem_autonomous_2c_cpp_demag.py`).

Etap trafia do ProblemIR jako `kind="nonlinear_dispersion"`, `method="hbm_s2"` i `regime="auto_oscillator"`. Parametry prądowe zawiera `study.auto_oscillator`. Użytkownik podaje stały prąd pierwszej kotwicy, kąt początkowy i przybliżoną częstość. Zadanie kontynuacji wymaga kompletu czterech dodatkowych argumentów, czyli drugiego prądu, drugiego kąta, drugiej częstości początkowej i `continuation`. Po dwóch niezależnych rozwiązaniach dla stałego prądu solver ma wykonać dokładnie `continuation.max_steps` zaakceptowanych korekcji. Próba ponowienia odrzuconego kroku nie zwiększa liczby rozwiązanych punktów.

Dozwolony tor obliczeń to FEM CPU, liniowe elementy P1 i podwójna precyzja. Plan musi zawierać jeden obsługiwany stały moment prądowy i brak napędu RF. Wartość prądu w źródle i pierwsza kotwica mają ten sam znak, kierunek oraz wartość. Granica ABI zachowuje plan przy pierwszym prądzie. Współczynnik skalowania momentu jest lokalny dla danego punktu.

Etap zapisuje `nonlinear_auto_oscillator.zarr`. Plik `auto_oscillator_manifest.json` zawiera stan gałęzi, liczbę zaakceptowanych punktów, maksima błędów, trójki punktów otaczających ekstrema prądu i dane o wykonaniu. Plik `resolved_fem_orbit_plan.json` jest przypięty przez SHA-256. Osobny identyfikator fizyki wykorzystuje kopię planu z prądem znormalizowanym do $1\,\mathrm{A\,m^{-2}}$, co pozwala porównać ustawienia fizyczne różnych punktów gałęzi. Dla SOT zmieniają się oba miejsca, w których zapisano ten sam prąd.

`points.jsonl` zawiera po jednym rekordzie na zaakceptowany punkt, w kolejności łuku. Każdy wskazuje tablicę `stages/stage_NNNN_orbit/fields/m` o wymiarach liczba faz razy $3N$ i podaje podpisaną gęstość prądu, częstość, okres, numer kroku, liczbę ponowień, pracę prądu, straty i błędy. W próbkach magnetyzacji węzły magnetyczne mają długość jeden, a pozostałe są zerowe. Wynikiem jest orbita po fazie. Etap nie zastępuje stanu początkowego symulacji jedną arbitralnie wybraną klatką.

(round-trip-and-failure-semantics)=
### 5.2. Round-trip i błędy

| Co zachowujemy | Zachowanie etapu |
| --- | --- |
| Intencja użytkownika (requested intent) | Eksport i ponowny odczyt zachowują znak prądu, oba przybliżenia początkowe, liczbę faz, tolerancje i ustawienia PALC. Przy pojedynczej orbicie drugiej kotwicy nie ma. |
| Rzeczywiste wykonanie (resolved execution) | Manifest rejestruje FEM CPU FP64, plan siatki P1 i dyskretyzację masy. Każdy punkt podaje uzyskany prąd i częstość. |
| Błędy walidacji (validation errors) | DSL i ProblemIR odrzucają niekompletną drugą kotwicę, zerowy prąd, nieskończone wartości i niespójne tolerancje. Nie wolno zmieniać znaku prądu między kotwicami. |
| Nieobsługiwane połączenia (unsupported combinations) | Plan odrzuca napęd RF, zależność prądu od czasu, niedozwolone momenty i niezgodne urządzenie. Niespójna maska oddziaływania albo inny prąd początkowy przerywają obliczenia. |

Niepowodzenie korektora, wyjście poza mapę, przekroczenie tolerancji pełnego LLGS lub bilansu mocy oraz przerwanie przez użytkownika nie dają statusu ukończonej gałęzi. Zapis dotychczas zaakceptowanych punktów pozostaje dostępny z informacją o wyniku etapu. W referencji tablicowej błędne wejście albo nieudany korektor zgłaszają wyjątek.

## 6. Macierz realizacji i granica backendu

(discrete-realization)=

Nowe punkty gałęzi 2C w pliku `points.jsonl` zawierają `phase_samples_sha256`. Skrót obejmuje bajty wszystkich próbek namagnesowania w kolejności faz, węzłów i składowych, zapisane w formacie FP64 little-endian. Każda podmiana próbek zmienia skrót, także gdy długości spinów pozostają równe jedności.

| Tor | Status | Granica dowodu |
|---|---|---|
| FEM CPU | Natywny etap P1 FP64 | Model ze skupioną masą węzłową, stały prąd CPP v2 albo SOT v1 i pełne LLGS. Stan weryfikacji podano w §8.6. |
| FEM GPU | Natywny etap P1 FP64 | Jawne żądanie GPU w trybie ścisłym. Oddzielne wyniki CLI, próby CPP i SOT oraz granice wykonania opisuje [nota 0853](0853-fem-gpu-nonlinear-orbits-and-floquet.md). |
| FDM CPU | Nieobsługiwany | Brak solvera harmonic balance 2C w runtime FDM. |
| FDM GPU | Nieobsługiwany | Brak solvera 2C i kwalifikacji urządzeniowej. |

Wzorzec NumPy/SciPy używa własnego korektora Newtona z centralnym różnicowaniem i doborem długości kroku. Jest niezależny od natywnego rozwiązywania orbity.

## 7. Implementacja i mapa źródeł

(implementation-mapping)=

Sąsiedni plik <code>0849-autonomous-stno-shno-current-branch.source-map.json</code> łączy symbole i równania z implementacją. Referencja tablicowa i etap FEM mają odrębne punkty wejścia, korektory oraz testy. Do sprawdzenia całego przebiegu służą modele i kontrola z §8.6.

## 8. Walidacja i dowody

(validation)=

### 8.1. Analityczna kotwica makrospinowa

Dla $\mathbf H_{\rm eff}=(H_0+H_2m_z)\hat{\mathbf z}$, $\alpha=0.018$, CPP z $\mathbf p=-\hat{\mathbf z}$, $P=0.4$, $\lambda=2$, $\epsilon'=0$, $t_{\rm F}=2\,\mathrm{nm}$, $M_s=800\,\mathrm{kA\,m^{-1}}$ i $\theta=30^\circ$ prąd przeciwdziałający tłumieniu wynika bezpośrednio z zerowego średniego dryfu promieniowego. Spodziewana częstość jest $\omega=\gamma_0(H_0+H_2\cos\theta)$. Test sprawdza znak i wartość $J$, częstość, jednostkowość magnetyzacji, pełne residuum poza siatką projekcji i $P_G+P_J=0$.

Niezależna kontrola CPP i SOT odwraca lokalnie macierz Gilberta
dla dwóch znaków prądu, niejednorodnych $M_s$, $\alpha$ i $w_J$
oraz niezerowych składników polowych. Dla CPP test obejmuje
<code>degree</code> różne od jedności.

### 8.2. Kontynuacja przez minimum prądu

Pierwszy przebieg sprawdza monotoniczną zmianę kąta stożka po wyrównaniu
faz dwóch orbit. W drugim przypadku pole zachowawcze ma postać
$\mathbf H=(H_0+H_2m_z+H_4m_z^2)\hat{\mathbf z}$. Obie kotwice,
$60^\circ$ i $80^\circ$, leżą przed minimum podpisanej gęstości prądu
przy około $82{,}43^\circ$. Dopiero kolejne kroki PALC przechodzą przez
minimum. Test wymaga monotonicznego spadku $m_z$ i zgodności każdego
punktu z analitycznym $J_{\rm dc}(m_z)$. Po zmniejszeniu kroku
z $0{,}04$ do $0{,}02$ błąd położenia minimum musi zmaleć ponad
czterokrotnie zarówno dla $m_z$, jak i dla $J_{\rm dc}$.

### 8.3. Przykład P1 z wymianą i niezależnym domknięciem

Wykonywalny przykład <code>examples/validation/fem_autonomous_2c_p1_cpu_reference.py</code> składa operator wymiany P1 na pięciu węzłach i dwóch tetraedrach, dodaje lekko niejednorodne pole osiowe, rozwiązuje 2C z callbackiem CPP, a potem niezależnie integruje jawny LLGS metodą DOP853 przez jeden okres. W badanym przypadku wynik ma $\omega=2.09237449374958\times10^{10}\,\mathrm{rad\,s^{-1}}$, względne LLGS $6.12\times10^{-13}$, względny bilans mocy $6.23\times10^{-13}$, błąd domknięcia względem orbity $1.45\times10^{-12}$ oraz przestrzenne zróżnicowanie magnetyzacji $3.32\times10^{-4}$. Jest to pomiar niezależnego operatora P1 w Pythonie. Wyniki natywne opisuje §8.6.

### 8.4. Kotwica SHNO z momentem field-like

Dla $H_z=60\,000-40\,000\,m_z$ w $\mathrm{A\,m^{-1}}$,
$\boldsymbol\sigma=+\hat{\mathbf z}$, $\alpha=0.018$,
$\xi_{\rm DL}=0.18$, $\xi_{\rm FL}=0.07$ i $\theta=40^\circ$
analityczny stożek spełnia
$\Omega_{\rm DL}-\alpha\Omega_{\rm FL}=-\alpha\gamma_0 H_z$.
Częstość wynosi $\omega=\gamma_0H_z-\Omega_{\rm FL}$.
Test przy podpisanym prądzie porównuje częstość i cały przebieg
orbity oraz sprawdza moc Gilberta i prądu.

### 8.5. Ograniczenia dowodu

Testy referencji opisane w §§8.1–8.4 oceniają małe układy NumPy/SciPy. Dla natywnego etapu wymagamy osobnego przebiegu CLI i odczytu zamkniętego wyniku Zarr.

### 8.6. Sprawdzenie natywnej orbity na siatce źródła

Niezależna kontrola `examples/validation/check_fem_autonomous_2c.py` wyznacza gradienty P1 z położeń wierzchołków, ponownie składa wymianę i całkuje objętości elementów magnetycznych. Dla trzech przykładów osiowych rozwiązuje równanie ruchu w obracającym się układzie, pozwalając zmieniać się kątom biegunowym i względnym fazom wszystkich spinów. Dopasowanie zapisanych próbek dopuszcza tylko jedno wspólne przesunięcie fazy całej orbity. W drugim teście skrypt odtwarza wszystkie składowe magnetyzacji i pochodnej z 32 zapisanych faz i wylicza pełne LLGS oraz bilans mocy na 103 przesuniętych fazach. Trzeci test całkuje bezpośrednio pełne LLGS metodą DOP853 przez jeden okres. Dla gałęzi sprawdza pierwszą kotwicę, otoczenie minimum i ostatni punkt.

Dla jednorodnej kolumny CPP przy $u=m_z$ analityczna gęstość prądu jest proporcjonalna do $-(6+4u)(5-3u)$. Pochodna zeruje się przy $u=1/12$, czyli przy kącie około $85{,}22^\circ$. Minimalna gęstość prądu wynosi $-1{,}0338143542\cdot10^{10}\,\mathrm{A\,m^{-2}}$. Po obu stronach minimum występują różne orbity dla tego samego prądu. Porównujemy cały profil oraz częstość, a także sprawdzamy, czy przedział wyliczony z trzech kolejnych rozwiązań zawiera analityczny punkt zwrotny.

W drugim przykładzie współczynnik anizotropii zmienia się o $1\%$ na całej szerokości magnetyka. Jednorodny stożek nie spełnia wtedy lokalnych równań. W trzecim przykładzie moment SOT ma obie składowe, a niezależna prognoza częstości obejmuje przesunięcie od składowej polowej. Czwarty przykład zawiera dodatkowe stałe pole poprzeczne $8\,\mathrm{kA\,m^{-1}}$. Łamie ono symetrię osiową. Wzorzec wyznacza metodą strzałów okres i wartość $m_z$ w przekroju $m_y=0$, $m_x>0$. Całkowanie pełnego LLGS daje $m_z$ od około $0{,}836$ do $0{,}916$. Próbki porównujemy z tą trajektorią po jednym wspólnym przesunięciu fazowym. Żadna ze składowych nie jest dopasowywana osobno. W tym przypadku używamy pięciu harmonicznych, 25 faz projekcji i 51 faz walidacji.

W niezależnej integracji układu przestrzennego ograniczamy również maksymalny krok na podstawie największej wartości bezwzględnej wartości własnej operatora wymiany. Dzięki temu do kontroli nawet jednorodnej orbity używamy kroku wystarczającego dla szybkich perturbacji przestrzennych.

We wszystkich czterech przykładach wymagamy względnego błędu bilansu mocy najwyżej $10^{-10}$.

### 8.6.1. Kwalifikacja czterech samodzielnych etapów

Na wersji `5b9383eeda30aee7c8fd84a3dfef0f611007c976` zarządzana
kompilacja przeszła 78 testów Rust i 12 kontraktów natywnych. Cztery
niezależne uruchomienia przez CLI z jednym procesem MPI i jednym wątkiem
OpenMP zapisały 21 zaakceptowanych orbit z 32 fazami na punkt.
Skrót SHA-256 źródeł kompilacji wynosi
`1db497705f3242ee4ed54fb662b31c8f338e91c8cd99207bdc12ba7ec4c8a7b0`.
Biblioteka FEM w kompilacji i pakiecie ma identyczny SHA-256
`299f327cb3cfb3a49027e1d495081270725bbef571a00319f79c7c832b340460`.

| Przypadek | Orbity | Ważony błąd LLGS w solverze | Błąd LLGS z kontrolą lokalną po odczycie | Względny błąd mocy w solverze |
|---|---:|---:|---:|---:|
| CPP, minimum prądu | 18 | 1,13e−13 | 4,96e−13 | 1,61e−13 |
| SOT | 1 | 1,09e−13 | 5,69e−13 | 6,99e−14 |
| CPP, gradient anizotropii | 1 | 7,58e−14 | 2,87e−13 | 1,28e−13 |
| CPP, pole poprzeczne | 1 | 6,45e−10 | 6,67e−10 | 1,66e−14 |

W kolumnach błędów podano maksima na każdej gałęzi. W tej kompilacji
solver oceniał ważone residuum. Skrypt niezależny sprawdził następnie
te same zapisane orbity także według lokalnego kryterium z §2.2.
Największa różnica względna częstości względem wzorca wyniosła
$2{,}22\cdot10^{-12}$. Dla punktów 0, 7 i 17 gałęzi CPP oraz dla każdego
z trzech pozostałych przykładów sprawdzono domknięcie w czasie. Maksymalny
błąd domknięcia wyniósł $1{,}57\cdot10^{-11}$. W gałęzi CPP kolejne
przyrosty prądu zmieniły znak wewnątrz trójki 6, 7, 8. Najniższa
wartość próbkowana, $-1{,}033788956\cdot10^{10}\,\mathrm{A\,m^{-2}}$,
różni się od dokładnego minimum o około $2{,}46\cdot10^{-5}$ względnie.
Rozdzielczość punktu zwrotnego zależy od kroku kontynuacji.

Polecenie `python3 examples/validation/check_fem_autonomous_2c.py WYNIK.zarr`
odczytuje jeden opublikowany zbiór `nonlinear_auto_oscillator.zarr`
z `artifacts/` dla pojedynczego etapu lub z podkatalogu `stages/`
dla źródła Floqueta. W obu przypadkach skrypt sprawdza jego ścieżkę
w `fullmag-run.json`.

### 8.7. Skończona próbka z polem demagnetyzacji

Przykład `fem_autonomous_2c_cpp_demag.py` rozwiązuje LLGS dla
warstwy o wymiarach 8 × 8 × 2 nm w obszarze obliczeniowym
20 × 20 × 10 nm. Uwzględnia rzeczywistą anizotropię jednoosiową
z polem 386 kA/m i potencjał o zerowym śladzie na zewnętrznym brzegu.
Wartość 40 kA/m służy wyłącznie do wyboru prądu i częstości startowej.
Właściwy operator obejmuje wymianę P1 oraz potencjał P2 od magnetyzacji
we wszystkich dziesięciu węzłach warstwy. W części magnetycznej jest
12 z 76 tetraedrów. Po narzuceniu warunku Dirichleta pozostaje
85 niewiadomych potencjału. Korygujemy dziewięć harmonicznych
i częstość, łącznie 381 niewiadomych, na 37 fazach. Warunki odbioru
sprawdzamy na 75 fazach.

Skrypt odniesienia wylicza brzeg z krotności ścian i sprawdza oznaczenia
z siatki. Niezależnie składa macierze potencjału, źródła i słabej
rekonstrukcji pola. Kontroluje równanie Poissona, samosprzężoność
w metryce objętości i znak energii. Współrzędne kartezjańskie na półkuli
północnej i warunek zerowej średniej składowej poprzecznej w pierwszej
fazie pozwalają wyznaczyć cały okres bez dostępu do natywnych
współczynników orbity. Porównanie dopuszcza jedno wspólne przesunięcie
fazy. Dla stabilności całkujemy pełne LLGS wraz z 20 niezależnymi
zaburzeniami stycznymi. Próg bilansu mocy jest taki sam jak w §8.6.

To sprawdzenie dotyczy dyskretyzacji na małej, ustalonej siatce.
Nie określa błędu względem otwartej przestrzeni ani zbieżności przy
zwiększaniu obszaru powietrza.

### 8.8. Pełny przebieg od LLGS do widma Floqueta

12 grudnia 2026 r. w zarządzanym środowisku MFEM/SLEPc uruchomiliśmy
wersję `a2cf038d17d40eca28c101799b9665cb36918f5d`.
Przeszły 83 testy Rust i 12 testów natywnych.
Pięć uruchomień przez CLI na FEM CPU w podwójnej precyzji dało
22 orbity. Dla każdej zapisaliśmy 32 fazy i osiem wiodących
mnożników. SHA-256 źródeł kompilacji wynosi
`a63a0b95c23ce40e9fbe070b64ce3c15b99128d1a024b0e464ceacd0be14cce6`.
Biblioteka FEM w kompilacji i w pakiecie ma identyczny SHA-256
`a88f16ec15c60b0e6a08095699b26ef2fcfa7b2cc79b0733356c65ad974bdac8`.

W tabeli podajemy górne granice największych błędów w danym przebiegu.
Obie kontrole LLGS obejmują błąd ważony i lokalny. Pierwszą wykonuje
solver przy odbiorze orbity, drugą skrypt odniesienia po odczycie
danych. Błędy LLGS i mocy są względne. Ostatnia kolumna podaje
odległość na płaszczyźnie zespolonej po dopasowaniu mnożników jeden
do jednego z zachowaniem krotności.

| Przypadek | Orbity | LLGS w solverze | LLGS po odczycie | Bilans mocy w solverze | Błąd mnożnika |
| --- | ---: | ---: | ---: | ---: | ---: |
| CPP, minimum prądu | 18 | $4{,}48\cdot10^{-13}$ | $5{,}49\cdot10^{-13}$ | $1{,}13\cdot10^{-13}$ | $1{,}78\cdot10^{-9}$ |
| SOT | 1 | $3{,}93\cdot10^{-13}$ | $9{,}21\cdot10^{-13}$ | $1{,}87\cdot10^{-13}$ | $4{,}17\cdot10^{-10}$ |
| CPP, gradient anizotropii | 1 | $1{,}74\cdot10^{-13}$ | $3{,}78\cdot10^{-13}$ | $5{,}77\cdot10^{-14}$ | $4{,}50\cdot10^{-10}$ |
| CPP, pole poprzeczne | 1 | $6{,}67\cdot10^{-10}$ | $6{,}67\cdot10^{-10}$ | $5{,}96\cdot10^{-14}$ | $4{,}54\cdot10^{-10}$ |
| CPP, demagnetyzacja | 1 | $1{,}53\cdot10^{-12}$ | $1{,}75\cdot10^{-12}$ | $1{,}56\cdot10^{-14}$ | $4{,}70\cdot10^{-10}$ |

Polecenie `python3 examples/validation/check_fem_autonomous_2c_floquet.py WYNIK.zarr`
sprawdza zarówno orbitę, jak i widmo. Dla osiowego CPP, SOT i gradientu
anizotropii wyznacza stan oraz widmo w układzie obracającym się.
Dla pola poprzecznego i demagnetyzacji całkuje równania perturbacji
przez cały okres. W każdym przypadku utrzymuje stały prąd danego punktu.
Łącznie sprawdziliśmy 176 zespolonych mnożników. Odległość natywnego
mnożnika fazowego od jedności nie przekroczyła $4{,}99\cdot10^{-12}$
przy wymaganej tolerancji $10^{-6}$.

Przed porównaniem z niezależnym widmem sprawdzamy, czy każde
widmo dotyczy zamówionego etapu, siatki, liczby wykładników
i obcięcia harmonicznego. Pasmo Hilla musi obejmować harmoniczne
orbity, a liczba zapisanych faz musi odpowiadać żądaniu. W manifeście
autonomicznej orbity obie kwadratury RF są zerowe i nie ma zadanej
fazy pompy. Wspólna [kontrola Hilla](0844-fem-periodic-orbit-floquet-stability.md)
wyznacza liczbę faz operatora z liczby zapisanych próbek i z wyższego
obcięcia. Odrzuca ujemne błędy oraz niespójne liczniki wywołań pola.
Odległość mnożnika fazowego od jedności musi spełniać również
tolerancję podaną w żądaniu.

Znak w polu `leading_exponent_sign` opisuje największą część
rzeczywistą wśród zapisanych wykładników, łącznie z kierunkiem
przesunięcia czasu. Skrypt odtwarza rozdzielczość tego znaku z częstości
orbity oraz błędów rozwiązania. Na stabilnym cyklu wiodący wykładnik
może być oznaczony jako `near_neutral`, podczas gdy zaburzenia
poprzeczne zanikają. Do sprawdzenia wzrostu poprzecznego usuwamy
tylko jeden mnożnik fazowy. Zmiana samego znaku w zapisie przy
niezmienionych wykładnikach powoduje odrzucenie wyniku.

Publiczna funkcja `floquet_stability_crossings` zachowuje rozróżnienie
między akceptacją fazy a rozdzielczością poprzecznego wzrostu. Dla
zmierzonej odległości $d$ mnożnika fazowego od jedności granice tempa fazy
wynoszą $\omega\log(1-d)/(2\pi)$ i $\omega\log(1+d)/(2\pi)$.
Obliczamy je przez `log1p(-d)` i `log1p(d)`, a następnie rozszerzamy
przedział w obu kierunkach o rozdzielczość zapisaną w widmie.
Mod poniżej dolnej granicy pozostaje rozpoznawalny jako zanikający
także wewnątrz dysku akceptacji. Przy kilku nierozdzielonych fazach
odczyt nie przypisuje stabilności na podstawie dalszego tłumionego modu.
W zachowanej sesji CPU CPP sprawdzono siedem tolerancji od $10^{-8}$
do $10^{-2}$ zarówno dla całej gałęzi, jak i dla pary próbek 6 i 7.
W każdym z 14 odczytów uzyskano ten sam przedział 6–7.

Na gałęzi CPP po odjęciu jednego izolowanego kierunku fazy promień
poprzeczny rośnie od 0,985849720 do 1,020067120.
Między punktami 6 i 7 przechodzi z 0,998822402 do 1,000704097.
Niezależna mapa powrotu po pełnym obrocie w jednorodnej podprzestrzeni
daje w tych punktach odpowiednio 0,998822402 i 1,000704097.
W tych dwóch punktach $m_z$ leży po przeciwnych stronach wartości $1/12$.
Pozostałe cztery przykłady mają promienie poprzeczne poniżej jedności.

Przy prądzie pierwszej kotwicy, około $-10{,}22359\,\mathrm{GA/m^2}$,
pełne LLGS w jednorodnej podprzestrzeni dopuszcza dwa stożki.
Przy $m_z=1/4$ częstość wynosi 2,463241 GHz i mnożnik amplitudy
wynosi 0,985849721. Przy $m_z=-1/12$ otrzymujemy 1,994052 GHz
oraz 1,015210392. Oba rozwiązania potwierdza bezpośrednia metoda
strzałów dla trzech składowych magnetyzacji. Drugi stożek wypada
między próbkami 14 i 15 gałęzi FEM. Podane dla niego wartości pochodzą
z niezależnego obliczenia przy ustalonym prądzie.

### 8.9. Odrębne kontrole zaburzeń i liczby harmonicznych

Dla każdej z 22 zapisanych orbit wykonaliśmy obroty w obu kierunkach
wzdłuż każdej z dwudziestu niezależnych osi w przestrzeni stycznej. Dwa kroki obrotu,
$4\cdot10^{-4}$ i $2\cdot10^{-4}$ rad, oraz osobna trajektoria
bez zaburzenia dla każdego kroku dały łącznie 1804 trajektorie pełnego
LLGS na tej samej siatce. Różnice centralne po okresie ekstrapolowaliśmy
do zerowego kąta. Bez usuwania przesunięcia fazy maksymalna różnica
mnożników względem metody Hilla nie przekroczyła $6{,}42\cdot10^{-8}$.
W przekroju prostopadłym do prędkości orbity porównaliśmy po siedem
mnożników poprzecznych. Największa różnica nie przekroczyła
$1{,}01\cdot10^{-9}$. To rozróżnienie jest istotne blisko minimum,
gdzie faza i mod amplitudowy mają mnożniki bliskie jedności.

Sam bilans mocy nie wyznacza wymaganej liczby harmonicznych.
W przypadku z demagnetyzacją rzut niezależnej orbity na pięć
harmonicznych współrzędnych Lamberta dał względny defekt mocy
$5{,}54\cdot10^{-13}$ przy błędzie LLGS $1{,}60\cdot10^{-6}$.
Przy dziewięciu harmonicznych błąd LLGS spadł do około
$1{,}90\cdot10^{-12}$. Dla pola poprzecznego zwiększenie rzędu
z czterech do pięciu obniżyło błąd z $2{,}29\cdot10^{-8}$ do
$6{,}60\cdot10^{-10}$. Są to projekcje tego samego rozwiązania
odniesienia przy różnych obcięciach. Tabela w §8.8 podaje wyniki
po pełnej korekcie natywnej.

## 9. Ograniczenia i prace odroczone

(limitations)=

- Referencja NumPy/SciPy jest przeznaczona do małych układów. Przebiegi na niewielkich siatkach FEM nie potwierdzają skalowalności do rzeczywistego STNO.
- W referencji odpowiedzialność za statyczne, zachowawcze pole i konwencję momentu po przeliczeniu Gilberta pozostaje po stronie użytkownika.
- Użycie osiowego callbacku bez demagnetyzacji pozwala dokładnie sprawdzić znaki i skalowanie, ale nie odtwarza kontaktowej geometrii SHNO, lokalizacji momentu, krawędzi ani sprzężenia niejednorodnych modów.
- Certyfikat orbity i mocy opisuje rozwiązanie Tier 2C. Osobny etap Floqueta w Tier 3 określa wzrost małych zaburzeń przy stałym prądzie i $Q=0$. Klasyfikacja bifurkacji, analiza szumu oraz obszar przyciągania pozostają poza tym zakresem.
- Zakres etapu FEM CPU nie obejmuje okresowych warunków brzegowych, wielu źródeł momentów, samouzgodnionego transportu, mechaniki, sprzężenia magnetosprężystego, FDM ani wykonania na urządzeniu CUDA. Dla FEM GPU obowiązują osobne warunki dopuszczenia z noty 0853.

## 10. Bibliografia naukowa

(scientific-bibliography)=

1. J. C. Slonczewski, “Current-driven excitation of magnetic multilayers,” *Journal of Magnetism and Magnetic Materials* **159**, L1–L7 (1996), [doi:10.1016/0304-8853(96)00062-5](https://doi.org/10.1016/0304-8853(96)00062-5).
2. Z. Z. Sun, “Spin-current interaction with a monodomain magnetic body: A model study,” *Physical Review B* **62**, 570–578 (2000), [doi:10.1103/PhysRevB.62.570](https://doi.org/10.1103/PhysRevB.62.570).
3. A. Slavin and V. Tiberkevich, “Nonlinear auto-oscillator theory of microwave generation by spin-polarized current,” *IEEE Transactions on Magnetics* **45**, 1875–1918 (2009), [doi:10.1109/TMAG.2008.2009935](https://doi.org/10.1109/TMAG.2008.2009935).
4. T. L. Gilbert, “A phenomenological theory of damping in ferromagnetic materials,” *IEEE Transactions on Magnetics* **40**, 3443–3449 (2004), [doi:10.1109/TMAG.2004.836740](https://doi.org/10.1109/TMAG.2004.836740).

## 11. Indeks kodu i dowodów

(source-code-index)=

| Twierdzenie | Ścieżka + symbol | Odpowiedzialność | Tor | Dowód |
|---|---|---|---|---|
| Jawna trójskładowa prawa strona LLGS | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _gilbert_rhs | Zwraca jawne LLG, alpha i callback momentu bez projekcji radialnej. | Referencja Python CPU | oracle i certyfikat orbity |
| Dokładny chart $S^2$ i jego różniczka | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _chart_differential | Mapa Lamberta i analityczny jakobian. | Referencja Python CPU | test normy i residuum |
| Residuum HB przy stałym prądzie | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _harmonic_residual | Rzutuje jawne LLGS do rzeczywistej bazy Fouriera. | Referencja Python CPU | oracle i sweep |
| Niezależny błąd pełnego LLGS, styczność momentu i bilans mocy | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _certify_orbit | Sprawdza nieprojektowaną trójskładową prawą stronę, radialny udział callbacku momentu, fundamentalny okres i $P_G+P_J$. | Referencja Python CPU | negatywny radial-torque test, oracle i fold |
| Odrzucenie radialnego momentu | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_certificate_rejects_radial_component_at_tiny_spin_volume_weight | Odrzuca radialny składnik w spinie o małej wadze MsV. | NumPy/SciPy CPU | regresja negatywna P1.4 |
| Spójność materiału Ms | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_builtin_cpp_and_sot_reject_saturation_magnetization_mismatch | Odrzuca rozbieżne Ms helpera CPP/SOT i bilansu solvera. | NumPy/SciPy CPU | negatywny CPP/SOT |
| Żądana tolerancja bilansu mocy | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_power_tolerance_drives_the_cpp_corrector_to_requested_1e_10 | Sprawdza korektor przy żądanym względnym progu mocy $10^{-10}$. | NumPy/SciPy CPU | perturbowany seed CPP |
| Kotwica przy stałym podpisanym prądzie | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + solve_autonomous_current_orbit | Waliduje wejście, mapuje seed Fouriera i certyfikuje pojedynczy cykl. | Referencja Python CPU | oracle CPP |
| Dwa niezależne anchory i przejście przez fold w prądzie | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + continue_autonomous_current_branch | Rozwiązuje anchory przy stałym signed $J$, wyrównuje fazy, rozwiązuje PALC dla $(\mathbf U,\omega,J)$. | Referencja Python CPU | monotonic sweep i fold |
| Konwersja Gilberta CPP i SOT | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_signed_torques_match_implicit_gilbert_solve | Porównuje oba momenty z rozwiązaniem układu liniowego dla każdego spinu. | NumPy/SciPy CPU | oba znaki prądu i lokalne parametry |
| CPP Slonczewski v2 torque | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + class SlonczewskiCPP | Odtwarza lokalne coefficienty damping-like i field-like z kernelu FEM CPU v2. | Callback / FEM algebra | porównanie wzorca analitycznego |
| Zgodność z istniejącą konwencją CPP v2 | backends/fem/cpu/mfem/interactions/stt_slonczewski.cpp + add_slonczewski_stt_rhs_aos | Native signed-current CPP coefficienty; nie stanowi dowodu runtime solvera. | FEM CPU kernel | source-visible |
| Referencyjne oracle i kontynuacja | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_cpp_stno_oracle_has_expected_signed_current_frequency_and_power | Testuje podpisany prąd, częstość i bilans mocy. | NumPy/SciPy CPU | test source |
| Centralne sondy Jacobiana i bezpieczny line search | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _safeguarded_newton | Odrzuca kroki poza otwartym chartem i zmniejsza krok aż residuum spadnie. | Referencja Python CPU | test kroku poza chartem |
| Dokładne sondowanie chartu na granicy | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _central_difference_jacobian | Zmniejsza krok sondy albo przechodzi na różnicę jednostronną blisko granicy wykresu. | Referencja Python CPU | fixture P1 z ziarnem $0.98\omega$ |
| Dwie niezależne kotwice i przejście przez fold w prądzie | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_two_independently_solved_anchors_continue_the_current_branch | Sprawdza orientację PALC po dwóch niezależnych rozwiązaniach stałego prądu. | NumPy/SciPy CPU | test source |
| Analityczny fold prądu w PALC | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_palc_resolves_the_analytic_axisymmetric_current_fold | Sprawdza monotoniczność $m_z$, zgodność z $J(m_z)$ i zbieżność lokalizacji folda przy zmniejszeniu kroku. | NumPy/SciPy CPU | coarse/fine PALC regression |
| Damping kroku poza wykresem | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_safeguarded_newton_damps_a_full_step_outside_the_lambert_chart | Sprawdza, że pełny krok Newtona poza chartem jest odrzucony, a kontrolowany krok dochodzi do korzenia wewnątrz. | NumPy/SciPy CPU | test source |
| P1 exchange fixture i niezależna integracja | examples/validation/fem_autonomous_2c_p1_cpu_reference.py + check_fem_p1_autonomous_orbit | Sprawdza złożone pole wymiany P1, podpisany CPP i pełny okres niezależnie integrowany. | Referencja Python CPU z operatorem P1 | błąd domknięcia $1.45\times10^{-12}$ |
| native-publication | crates/fullmag-runner/src/autonomous_orbit.rs + run_autonomous_orbit | Utrwala plan, historię kotwic i PALC, moce oraz próbki fazowe w Zarr. | FEM CPU | kwalifikacja §8.6 |
| native-autonomous-ffi | crates/fullmag-runner/src/native_fem/autonomous_orbit.rs + trace_autonomous_orbit | Sprawdza kolejność i spójność certyfikatów, prąd, bilans mocy i stan gałęzi. | FEM CPU | kwalifikacja §8.6 |
| native-autonomous-abi | backends/fem/src/frequency_domain/autonomous_orbit_abi.cpp + fullmag_fem_backend_trace_autonomous_orbit_v1 | Wiąże aktywne stopnie swobody FEM z polem i momentem zależnym od prądu. | FEM CPU | kwalifikacja §8.6 |
| native-orbit-files | crates/fullmag-runner/src/orbit_branch.rs + checked_frames | Kontroluje geometrię tablic, spin jednostkowy w magnesie i zerowe próbki w powietrzu. | FEM CPU | kwalifikacja §8.6 |
| independent-llgs | examples/validation/check_fem_autonomous_2c.py + check_autonomous_2c | Niezależna kontrola LLGS, geometrii P1, mocy, położenia zagięcia i domknięcia w czasie. | FEM CPU | kwalifikacja §8.6 |
| native-cpp-fold | examples/validation/fem_autonomous_2c_cpp_fold.py + study | Prowadzi gałąź CPP przez minimum prądu. | FEM CPU | kwalifikacja §8.6 |
| native-graded-p1 | examples/validation/fem_autonomous_2c_cpp_gradient.py + study | Sprawdza przestrzenne zróżnicowanie stożka przy zmiennym współczynniku anizotropii. | FEM CPU | kwalifikacja §8.6 |
| native-sot-anchor | examples/validation/fem_autonomous_2c_sot.py + study | Sprawdza przesunięcie częstości przez składową polową SOT. | FEM CPU | kwalifikacja §8.6 |
| native-tilted-cpp | examples/validation/fem_autonomous_2c_cpp_tilted.py + study | Sprawdza niekołową orbitę CPP w stałym poprzecznym polu. | FEM CPU | kwalifikacja §8.6 |
| independent-shooting | examples/validation/check_fem_autonomous_2c.py + tilted_cone | Wyznacza niekołową orbitę i nieznany okres metodą strzałów. | FEM CPU | kwalifikacja §8.6 |
| independent-waveform-test | packages/fullmag-py/tests/test_fem_autonomous_2c_checker.py + test_tilted_bias_requires_a_noncircular_cpp_cycle_at_the_shooting_frequency | Odrzuca zastąpienie przebiegu stałym kątem precesji. | FEM CPU | kwalifikacja §8.6 |
| Kontrakt residualu 2B | backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp + evaluate_harmonic_balance | Zawiera wymuszony człon RF oraz pole konserwatywne, nie autonomiczny callback STT/SOT. | Native FEM CPU 2B | source-visible equation boundary |
| SOT | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + class SpinHallSOT | Oblicza oba składniki lokalnego SOT po konwersji Gilberta. | CPU | Źródło i próba makrospinowa |
| SOT | backends/fem/cpu/mfem/interactions/sot.cpp + add_sot_rhs_aos | Istniejąca konwencja natywnego momentu SOT v1. | CPU | Źródło i próba makrospinowa |
| SOT | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_shape_anisotropy_shno_matches_signed_spin_hall_current_and_cone | Niezależna kontrola podpisanego prądu, częstości i przebiegu stożka SHNO. | CPU | Źródło i próba makrospinowa |
| orbit-point-sample-digest | crates/fullmag-runner/src/orbit_branch.rs + phase_samples_sha256 | Wiąże punkt kontynuacji z próbkami namagnesowania za pomocą SHA-256. | FEM CPU | kwalifikacja §8.6 |
| native-stage | packages/fullmag-py/src/fullmag/world.py + add_nonlinear_auto_oscillator | Dodaje etap z jednym prądem lub gałęzią PALC. | FEM CPU | kwalifikacja §8.6 |
| native-auto-api | packages/fullmag-py/src/fullmag/model/study.py + class NonlinearAutoOscillator | Sprawdza parametry źródłowe i zapisuje etap do ProblemIR. | FEM CPU | kwalifikacja §8.6 |
| native-auto-ir | crates/fullmag-ir/src/study.rs + AutoOscillatorParametersIR | Waliduje znak prądu, niepodzielny zestaw drugiej kotwicy, tolerancje i parametry PALC. | FEM CPU | kwalifikacja §8.6 |
| native-core | backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp + solve_autonomous_orbit_at_current | Rozwiązuje nieliniową orbitę o nieznanej częstości z warunkiem fazowym. | FEM CPU | kwalifikacja §8.6 |
| native-hb-check | backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp + materialize_and_certify | Sprawdza ważony i lokalny błąd LLGS, styczność, okres podstawowy i pracę obu momentów. | FEM CPU | kwalifikacja §8.6 |
| native-palc | backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp + continue_autonomous_current_branch | Rozwiązuje dwie kotwice i kontynuuje orbitę z prądem jako niewiadomą. | FEM CPU | kwalifikacja §8.6 |
| native-core-test | backends/fem/tests/frequency_domain/autonomous_orbit_contract.cpp + test_cpp_fold_and_rotated_seed_orientation | Sprawdza położenie pierwszego korektora, punkt zwrotny, zmianę fazy oraz równoważny podział objętości w proporcji 1 do 3. | FEM CPU | kwalifikacja §8.6 |
| native-c-header | native/include/fullmag_fem_autonomous_orbit.h + fullmag_fem_backend_trace_autonomous_orbit_v1 | Opisuje rozmiary buforów, kolejność wywołań i dane certyfikowanej orbity. | FEM CPU | kwalifikacja §8.6 |
| native-core-abi-test | backends/fem/tests/frequency_domain/autonomous_orbit_abi_contract.cpp + main | Sprawdza publiczne ABI dla pełnego modelu na siatce FEM. | FEM CPU | kwalifikacja §8.6 |
| native-drive-tests | crates/fullmag-plan/src/tests.rs + auto_oscillator_plans_signed_cpp_and_sot_with_lumped_exchange | Weryfikuje zadaną gęstość prądu i skupioną masę P1. | FEM CPU | kwalifikacja §8.6 |
| native-weak-case | backends/fem/tests/frequency_domain/autonomous_orbit_contract.cpp + test_weak_resolvable_cpp_frequency_correction | Weryfikuje częstość orbity przy małym, rozróżnialnym wychyleniu. | FEM CPU | kwalifikacja §8.6 |
| native-tilt-reference | examples/validation/check_fem_autonomous_2c.py + shooting_reference | Rozwiązuje problem powrotu do przekroju fazowego w polu poprzecznym. | FEM CPU | kwalifikacja §8.6 |
| native-newton | backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp + run_snes_locked | Steruje Newtonem, rozwiązywaniem układu liniowego i sprawdza poprawność zakończenia PETSc. | FEM CPU | kwalifikacja §8.6 |
| native-threshold | backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp + evaluate_harmonic_balance | Oblicza błąd projekcji względem prędkości orbity, warunek fazy i odchylenie od hiperpłaszczyzny PALC. | FEM CPU | kwalifikacja §8.6 |
| native-dc-model | backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp + prepare_autonomous | Sprawdza podpisany prąd, maskę przestrzenną, tłumienie i brak napędu RF. | FEM CPU | kwalifikacja §8.6 |
| native-dc-torque | backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp + evaluate_current_torque_batch | Oblicza dla każdej fazy jawny moment CPP lub SOT przy prądzie bieżącej próby. | FEM CPU | kwalifikacja §8.6 |
| native-auto-plan | crates/fullmag-plan/src/lib.rs + validate_resolved_auto_oscillator_plan | Weryfikuje zrealizowane źródło momentu i dane na elementach magnetycznych i w powietrzu. | FEM CPU | kwalifikacja §8.6 |
| native-palc-metric | backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp + increment_product | Stosuje te same wagi do normalizacji stycznej, warunku PALC i kontroli orientacji przed zapisem. | FEM CPU | kwalifikacja §8.6 |
| native-fit-omega | backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp + fitted_seed_frequency_ratio | Dopasowuje częstość do ruchu początkowej orbity przed korektą kształtu. | FEM CPU | kwalifikacja §8.6 |
| native-phase-local | backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp + phase_local_column | Wykorzystuje odpowiedź pola i momentu w każdej fazie do złożenia kolumn harmonicznych. | FEM CPU | kwalifikacja §8.6 |
| native-local-check | backends/fem/tests/frequency_domain/autonomous_orbit_contract.cpp + test_phase_local_jacobian | Porównuje wszystkie fazy z pełnym różniczkowaniem i zlicza wywołania pola. | FEM CPU | kwalifikacja §8.6 |
| native-palc-frames | examples/validation/check_fem_autonomous_2c.py + check_palc_metric | Odtwarza długość i orientację kroków z zapisanych magnetyzacji i objętości. | FEM CPU | kwalifikacja §8.6 |
| native-off-grid-terms | backends/fem/tests/frequency_domain/autonomous_orbit_contract.cpp + test_local_off_grid_llgs_and_conservative_power | Rozdziela defekt lokalnego ruchu i niezbilansowaną pracę w zachowawczym polu. | FEM CPU | §2.2 i §2.5 |
| reference-off-grid-terms | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_off_grid_certificate_separates_local_motion_and_conservative_power | Odtwarza test składowych stycznych w referencji NumPy. | Python CPU | §2.2 i §2.5 |
| native-target-nodes | examples/validation/check_fem_autonomous_2c.py + check_torque_support | Porównuje stabilny identyfikator oraz maski z elementami magnetycznymi. | FEM CPU | §2.2 i §2.5 |
| native-cpp-demag | examples/validation/fem_autonomous_2c_cpp_demag.py + study | Rozwiązuje cykl CPP z polem demagnetyzacji w skończonym obszarze. | FEM CPU | kwalifikacja §8.7 |
| native-finite-operators | examples/validation/_fem_p1_p2_reference.py + assemble | Składa wymianę i pole magnetostatyczne z potencjału P2, kontroluje znak energii. | FEM CPU | kwalifikacja §8.7 |
| native-finite-collocation | examples/validation/_fem_autonomous_2c_demag.py + collocation | Wyznacza nieliniową orbitę w kartezjańskich współrzędnych poprzecznych. | FEM CPU | kwalifikacja §8.7 |
| native-finite-time | examples/validation/_fem_autonomous_2c_demag.py + direct | Całkuje stan i wszystkie styczne perturbacje na pełnym okresie. | FEM CPU | kwalifikacja §8.7 |
| native-finite-check | packages/fullmag-py/tests/test_fem_p1_p2_reference.py + test_cartesian_reference_matches_an_exact_attracting_cycle | Porównuje monodromię ze znanym cyklem przyciągającym. | FEM CPU | kwalifikacja §8.7 |
| torque-direction | backends/fem/cpu/frequency_domain/nonlinear/orbit_residual.hpp + relative_radial_torque | Wyznacza względną składową radialną po przeskalowaniu momentu prądowego. | FEM CPU | §2.2 i §2.5 |
| tiny-radial-test | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_stationary_spin_cannot_hide_a_tiny_radial_torque | Sprawdza odrzucenie małego momentu radialnego na nieruchomym spinie. | Python CPU | §2.2 i §2.5 |
| native-2c-floquet-check | examples/validation/check_fem_autonomous_2c_floquet.py + check_2c_floquet | Wiąże widma z zatwierdzonymi punktami LLGS, porównuje zespolone mnożniki i wykrywa zmianę znaku wzrostu poprzecznego. | FEM CPU | kwalifikacja §8.8 |
| native-2c-certificate | examples/validation/check_fem_autonomous_2c_floquet.py + check_2c_hill_certificate | Porównuje certyfikat Hilla z żądaniem i sprawdza znak wiodącego wykładnika przed porównaniem z niezależnym widmem. | FEM CPU | kwalifikacja §8.8 |
| native-2c-certificate-test | packages/fullmag-py/tests/test_fem_autonomous_2c_floquet_checker.py + test_rejects_inconsistent_2c_hill_certificate | Wykrywa zmianę znaku, rozdzielczości, residuów, siatki faz i parametrów żądania przy niezmienionym widmie. | FEM CPU | kwalifikacja §8.8 |
| native-2c-publication | backends/fem/src/frequency_domain/autonomous_branch.hpp + bool accept | Zapisuje na obu urządzeniach tylko odebrane punkty i przedziały wykryte wzdłuż łuku. | FEM | nota 0853 |
| native-2c-shift | backends/fem/shared/frequency_domain/nonlinear/orbit_phase_shift.hpp + find_orbit_phase_shift | Wyznacza wspólne przesunięcie fazowe dla kotwic. | FEM | nota 0853 |
| native-2c-gpu | backends/fem/gpu/cuda/frequency_domain/nonlinear/autonomous_orbit.cu + continue_autonomous_current_branch | Rozwiązuje obie kotwice i kontynuuje gałąź po podpisanym prądzie. | FEM | nota 0853 |
| native-2c-gpu-check | backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_autonomous_certificate.cuh + void autonomous_certificate | Liczy pełny defekt LLGS i moc na niezależnej siatce faz. | FEM | nota 0853 |
| native-2c-gpu-derivative | backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_autonomous_kernels.cuh + void autonomous_jacobian | Różniczkuje LLGS, geometrię sfery, częstość i podpisany prąd. | FEM | nota 0853 |
| native-2c-arclength | backends/fem/tests/frequency_domain/gpu_autonomous_orbit_contract.cpp + void verify_cpp_step | Porównuje równanie siecznej i narastający łuk ze ścisłym wzorem dla stożka. | FEM | nota 0853 |
| native-2c-fold | examples/validation/check_fem_autonomous_2c_fold.py + solve_fold | Oddziela minimum prądu z równań osobliwości od dwóch sąsiednich obserwacji na gałęzi. | FEM | nota 0853 |
| native-2c-phase-reader | packages/fullmag-py/src/fullmag/analysis/parametric_stability.py + _dc_sample | Rozpoznaje rozdzielony mod wzrostu albo zaniku w obecności neutralnej fazy. | FEM | nota 0853 |
| native-2c-phase-reader-test | packages/fullmag-py/tests/test_parametric_stability.py + test_dc_resolved_decay_survives_phase_tolerance_and_a_repeated_neutral_pair | Weryfikuje zachowanie przedziału przy zmianie tolerancji fazy oraz przy nierozdzielonej parze. | FEM | nota 0853 |
