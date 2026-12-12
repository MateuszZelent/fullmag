# Stabilność okresowych orbit LLG — FEM CPU

(problem-statement)=

Etap stabilności odczytuje zbieżną orbitę z wcześniejszego etapu zachowawczego 2A lub wymuszonego 2B. Widmo opisuje wzrost małych zaburzeń pełnej orbity. Dodatni inkrement wykładnika Floqueta sygnalizuje niestabilność liniową.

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

Dla komórki wymuszonej każda harmoniczna czasowa $h$ używa tego samego $\mathbf Q$; nie występuje przesunięcie $\mathbf Q+h\mathbf k_0$. Wykładniki porównuje się w głównym pasie Floqueta, a repliki czasowe dopasowuje po przesunięciu indeksu harmonicznej przy niezmienionym $\mathbf Q$. Faza RF pozostaje ustalona, więc analiza wymuszonej 2B nie wymaga ani nie dopasowuje mnożnika Goldstone'a, także w sektorze $\mathbf Q=0$. Dla wymuszonego toru obsługiwane są tylko jawnie zaimplementowane operatory pola; Dla otwartego airboxu Dirichleta z jednolitym Ms ta gałąź dołącza przestrzenny przyrost demagnetyzacji. Okresowe DMI pozostaje niedopuszczone. Te zasady różnią się od poprzedzającego toru TW-Bloch-S2 2A, gdzie $\kappa_h=Q+h k_0$ i surowy wykładnik jest zachowywany.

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

Realizacja składa gęsty dopełniacz Schura dla najwyżej 1024 wolnych
klas potencjału i sprawdza residuum Poissona dla każdej kolumny
źródła. Stosuje się ten sam dopełniacz we wszystkich fazach danego
wywołania. Zakres wymaga magnetyzacji P1, potencjału z klasami periodycznymi
źródła, stałego $M_s$, jawnego airboxu Dirichleta i otwartej granicy.
Klasy krawędzi P2 przejmują translacje z redukcji statycznej.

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
| $\rho$ | Mnożnik Floqueta. | $1$ |
| $\omega_p$ | Częstość podstawowa. | $\mathrm{s^{-1}}$ |
| $h$ | Indeks harmonicznej wyjściowej. | $1$ |
| $h'$ | Indeks harmonicznej wejściowej. | $1$ |
| $K_F$ | Rząd obcięcia Hilla. | $1$ |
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
| $\xi$ | Okresowa amplituda kartezjańskiego zaburzenia. | $1$ |
| $\widehat{\xi}_h$ | Harmoniczna amplitudy kartezjańskiej. | $1$ |
| $\kappa_h$ | Osiowa liczba falowa $h$-tej wstęgi. | $\mathrm{rad\,m^{-1}}$ |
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

(assumptions-and-validity)=

Wynik dotyczy małych zaburzeń zbieżnej orbity w jej własnym modelu przestrzennym. Dodatni $\operatorname{Re}\mu$ opisuje wzrost wykładniczy. Mnożnik na okręgu jednostkowym może wymagać analizy krotności i bloków Jordana. Klasyfikację blisko progu należy zestawić z błędem obcięcia i rozdzielczością zapisanej orbity.

(python-api)=

`study.stages.add_floquet_stability` wskazuje `orbit_stage_id` wcześniejszego etapu. `arc_step_selector` wybiera punkty FRC. `modulation_q_grid` zawiera wektory w $\mathrm{rad\,m^{-1}}$. Dla źródła TW-Bloch-S2 2A są to osiowe wektory modulacji; dla wymuszonej periodycznej orbity 2B są to signed kartezjańskie wektory w przestrzeni translacji aktywnej komórki P1. Każdy punkt 2B jest liczony na tej samej siatce i z tym samym certyfikatem period-pair co orbita źródłowa. `hill_harmonics`, `num_exponents` i `goldstone_multiplier_tol` są bezwymiarowe; tolerancja Goldstone'a dotyczy wyłącznie autonomicznej 2A.

| Parametr | Typ | Domyślnie | SI | Walidacja | Znaczenie | Realizacja | IR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| StudyStagesBuilder.add_floquet_stability.orbit_stage_id | str | required | $1$ | Niepusty identyfikator wcześniejszego etapu HBM, TW-Bloch-S2 2A albo wymuszonej periodycznej orbity HBM 2B. | Źródło okresowego stanu FEM. Dla 2B natywny runner ponownie wiąże pełne RF quadratures, fingerprint fizyki, dokładną MeshIR i `periodic_mesh_certificate_v6`. | FEM CPU P1 FP64 | study.orbit_stage_id |
| StudyStagesBuilder.add_floquet_stability.arc_step_selector | str \| Sequence[int] | last | $1$ | last, all albo rosnąca lista indeksów FRC. | Wybór punktów z kontynuacji PALC. | FEM CPU P1 FP64 | study.arc_step_selector |
| StudyStagesBuilder.add_floquet_stability.modulation_q_grid | Sequence[Sequence[float]] | [(0, 0, 0)] | $\mathrm{rad\,m^{-1}}$ | 2A TW: skończone osiowe Q w geometrii falowodu. Skończone HBM: pojedyncze Q=0. Wymuszona periodyczna 2B: skończone signed kartezjańskie Q w rozpiętości translacji aktywnego period-pair; każde Q używa pełnego nodalnego $C(Q)$ na tej samej komórce P1 co źródło. | Niezależny sektor zaburzenia; w 2B Q pozostaje stałe dla wszystkich harmonicznych czasowych. | FEM CPU P1 FP64 | study.modulation_q_grid |
| StudyStagesBuilder.add_floquet_stability.hill_harmonics | int | 5 | $1$ | 1..31, co najmniej rząd źródła, ograniczenie pamięci FEM. | Obcięcie szeregu Floqueta. | FEM CPU P1 FP64 | study.hill_harmonics |
| StudyStagesBuilder.add_floquet_stability.num_exponents | int | 12 | $1$ | 1..256 i najwyżej rozmiar przestrzeni stycznej. | Liczba wiodących wykładników. | FEM CPU P1 FP64 | study.num_exponents |
| StudyStagesBuilder.add_floquet_stability.goldstone_multiplier_tol | float | 1e-06 | $1$ | (0, 1e-2]. | Tolerancja neutralnego mnożnika wyłącznie dla autonomicznej 2A przy Q=0. Wymuszona 2B nigdy nie żąda mnożnika Goldstone'a, także w Γ. | FEM CPU P1 FP64 | study.goldstone_multiplier_tol |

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
samego sektora i punktu. Certyfikat Goldstone'a może dotyczyć tylko
autonomicznego źródła przy $Q=0$; dla `driven_frc` i
`periodic_driven_frc_2b` obecność certyfikatu przerywa analizę, również
przy $Q=0$. `goldstone_policy` jest sprawdzane, jeśli pole występuje;
jego brak pozostaje zgodny z zapisanymi artefaktami TW-Bloch-S2.

W każdym podpisanym sektorze $\mathbf Q$ analizator porównuje wiodący
wzrost z rozdzielczością znaku podaną przez solver. Zwraca oba końce
każdego przedziału o przeciwnych rozstrzygniętych znakach, wraz z
indeksami i certyfikatami oryginalnych punktów. Nierozstrzygnięte punkty
mogą znaleźć się wewnątrz przedziału. Kolejność kontynuacji stosuje indeks
przyjętego punktu. Na zagięciu częstość może maleć. Przedziały opisują
przejścia w opublikowanych widmach, a dokładny próg wymaga gęstszych
punktów źródłowych. Rozpoznanie procesu Suhla wymaga dodatkowo
identyfikacji rezonansowej pary i jej sprzężenia. Przy certyfikowanej
neutralnej modzie Goldstone'a nierozstrzygnięty znak pozostaje
nierozstrzygnięty. Narzędzia analizy czytają wyniki po zakończeniu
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

`StudyIR::FloquetStability` przechowuje wybór orbity i parametry spektralne. Plan wskazuje wykonanie na natywnym FEM CPU P1 FP64. Dla 2B plan przechowuje Q jako signed wektor kartezjański; źródłowy fingerprint i dokładny `MeshIR` wraz z `periodic_mesh_certificate_v6` muszą być zgodne z planem Floqueta. Orbitę wymuszoną przechowuje się jako pełne próbki [faza][węzeł][xyz], równe na klasach period-pair przy Q=0. Zapis wyniku przypina plan i punkt źródłowy.

(round-trip-and-failure-semantics)=

Źródło musi być ukończonym etapem z tego samego przebiegu, mieć zgodny plan i siatkę oraz reprezentować pełny okres bez powtórzonej próbki końcowej. Wymuszony przebieg zachowuje częstość i obie laboratoryjne kwadratury z wybranego punktu.

Żądanie urządzenia i metody (requested intent) pozostaje w metadanych. Zrealizowany tor (resolved execution) podaje backend, urządzenie i precyzję. Błędy walidacji (validation errors) wskazują wejście i przyczynę przerwania. Niedopuszczone kombinacje (unsupported combinations) są jawnie odrzucane.

(discrete-realization)=

Operator wariacyjny korzysta z tych samych aktywnych węzłów i jednostek co solver orbity. Pochodna ramy stycznej jest liczona spektralnie na siatce fazowej operatora. Koneksja jest częścią antysymetryczną $W^\top\dot W$. W skończonej domenie HBM reprezentacje mają środek masy współczynników Fouriera w przedziale od $-1/2$ do $1/2$ indeksu harmonicznej. Certyfikat porównuje wynik przy dwóch obcięciach i sprawdza obie repliki HBM przesunięte o jedną harmoniczną tej samej linii własnej. W falowodzie TW dobór i porównanie wektorów własnych są przeprowadzane przy ustalonym $Q$ z zachowaniem przestrzennych wstęg. Wynik obejmuje $\mu$, $\rho$ i rozdzielczość oceny znaku wzrostu. Obejmuje ona szerokość grupy bliskich wykładników przy obcięciu listy oraz oszacowanie błędu spektralnego. Dla 2B operator pola używa pełnego, laboratoryjnego prawa Gilberta i obu zapisanych quadratures RF. Przy niezerowym Q native tworzy dyskretne $C(Q)^\mathsf H K C(Q)$ oraz $C(Q)^\mathsf H M C(Q)$ z rzeczywistych P1 form źródłowego FEM; `use_consistent_mass=true` wybiera spójną masę $M_s$, a `false` lub brak ustawienia wybiera zważoną masę skupioną.

Dla niestacjonarnej orbity autonomicznej wektor przesunięcia fazy w reperze stycznym to $\mathbf v_{\rm phase}=W^\mathsf T\dot{\mathbf m}_\star$. Różniczkując go w poruszającym się reperze dostajemy

```{math}
:label: floquet-phase-vector-transport
\dot{\mathbf v}_{\rm phase}=
\left(W^\mathsf T DF[\mathbf m_\star]W-W^\mathsf T\dot W\right)
\mathbf v_{\rm phase}.
```

Test kontraktowy `larmor_phase_vector_requires_connection_subtraction` niezależnie składa pochodną pola, koneksję i wektor fazowy z próbek stożka Larmora; sprawdza równanie dla 60° i 53° oraz odrzuca przeciwny znak członu koneksji. Ten sam test C++ sprawdza mnożnik autonomicznej orbity przez solver przy 53°, 60° i 0,37 rad. Wektor nie jest odczytywany z publicznego interfejsu solvera, więc ten zakres kwalifikuje równanie i natywne mnożniki na analitycznej orbicie Larmora; nie stanowi dowodu runtime dla pełnej orbity FEM. Znak w produkcyjnej formule pozostaje $-W^\mathsf T\dot W$.

(implementation-mapping)=

Natywny wariant `fullmag_fem_backend_solve_periodic_floquet_hill_v1` przyjmuje istniejący `fullmag_fem_floquet_hill_request_v1` oraz signed `q_xyz_rad_per_m[3]`; layout request/certificate v1 pozostaje niezmieniony. Bit `PERIODIC_CELL_BLOCH` (bit 7) potwierdza tor. Bit `PERIODIC_BLOCH_DEMAG` (bit 8) potwierdza sprawdzony operator demagnetyzacji dla signed niezerowego Q. Certificate `active_node_count` zachowuje liczbę pełnych aktywnych węzłów maski, a `goldstone_multiplier_distance=-1` sygnalizuje brak kontroli Goldstone'a. Natywny wariant w `backends/fem/cpu/frequency_domain/nonlinear` wykorzystuje operator pola i maskę magnetyczną źródłowej orbity. Runner wiąże go z certyfikatem orbity i zgłasza przerwanie przez ten sam sygnał co pozostałe etapy FEM. Artefakt Floqueta publikuje `output_dir/floquet_stability/manifest.json` i `spectra.jsonl` ze źródłem `nonlinear_frc.zarr`.

(validation)=

Kontrole obejmują autonomiczną precesję w polu jednorodnym oraz stabilne i niestabilne rozwiązania na zagiętej krzywej RF. Niezależne złożenie operatora wymiany P1 i generatora wariacyjnego w układzie obracającym się pozwala porównać czołowe mnożniki wymuszonej precesji. Walidacja wymuszonej komórki 2B sprawdza sektor Γ oraz signed $Q=\pm\pi/(2L)$ na tej samej periodycznej siatce i porównuje widma z niezależnym pełnym RHS/rotating-frame oracle; checker: [check_fem_forced_2b_oracle.py](../../examples/validation/check_fem_forced_2b_oracle.py), przypadek: [fem_forced_2b_periodic_q.py](../../examples/validation/fem_forced_2b_periodic_q.py).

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

W zarządzanym wykonaniu FEM CPU obcięcia $K=3$ i $K+1$ porównano dla
trzech punktów gałęzi i trzech sektorów. Układ kontrolny miał 450 zespolonych
niewiadomych. Maksymalny błąd wsteczny Hilla wyniósł $3{,}97\times10^{-15}$.
Porównanie mnożników z niezależnym generatorem pełnego LLG w układzie
obracającym się dało względny błąd do $5{,}49\times10^{-11}$.
Promienie spektralne w sektorze $\Gamma$ wyniosły 0,90037, 1,08088 i 0,88967
odpowiednio na pierwszej, środkowej i końcowej gałęzi.

Porównanie z analitycznym widmem skończonego stożka wymiany w falowodzie obejmuje sektory Γ oraz dodatni i ujemny Q. Skrypt [fem_floquet_waveguide_bloch_exchange.py](../../examples/validation/fem_floquet_waveguide_bloch_exchange.py) zapisuje widma do samodzielnej kontroli.


Próg pary porównano z niezależnymi wartościami własnymi macierzy $2\times2$ dla obu rzędów, nierównych tłumień i różnych odstrojeń. Weryfikacja obejmuje okno wzrostu przy zmiennym odstrojeniu oraz styczność jego granicy. Na zapisanym wyniku okresowej 2B analiza przedziałów wskazała w sektorze Γ przejścia między punktami 32–320 i 320–460. W sektorach $Q=\pm\pi/(2L)$ wszystkie trzy próbki pozostały po tej samej stronie granicy.

Scenariusz [fem_forced_2b_bloch_demag.py](../../examples/validation/fem_forced_2b_bloch_demag.py)
buduje okresową komórkę P1 z otwartym airboxem Dirichleta. Dla
kontynuacji PALC początek gałęzi ustawiono na 13,9 GHz, a Floquet wybiera
jawnie `[0]`; checker wymaga tego punktu i porównuje jego częstość
kątową z $2\pi\cdot13{,}9\,\mathrm{GHz}$ z tolerancją względną
$10^{-12}$. Nie zakłada, że PALC zakończył na dokładnej częstości
końcowej.

Absolutny fixture widma pochodzi z niezależnego audytowego złożenia
P1 magnetostatyki Dirichleta i całkowania monodromii dla tej samej
geometrii oraz fizyki. Checker wiąże go z rozmiarem komórki
$40\times8\times8\,\mathrm{nm^3}$, halo $8\,\mathrm{nm}$,
$h_{\max}=14\,\mathrm{nm}$, planem materiału i pola, obiema
kwadraturami RF, certyfikatem punktu zero oraz wszystkimi zapisanymi
próbkami fazowymi. Kontrakt siatki wymaga 66 węzłów, 220 tet4, 60
magnetycznych tet4 i 30 magnetycznych węzłów; nie przypina hasha zależnego
od wersji Gmsh.

| Sektor | Niezależny promień spektralny |
| --- | ---: |
| $Q=0$ | 0,917244672217 |
| $Q=100\,\mathrm{rad/m}$ | 0,917244672233 |
| $Q=+\pi/(2L)$ | 0,894639255042 |
| $Q=-\pi/(2L)$ | 0,894639255042 |

Checker wymaga błędu bezwzględnego nie większego niż $5\cdot10^{-4}$.
Jest to około $3\cdot10^9$ razy więcej niż zmierzona różnica
monodromia–Hill $1{,}68\cdot10^{-13}$, a zarazem około 19 razy mniej
niż zmiana promienia $0{,}009762$ przy skali operatora demagnetyzacji 2.
Testy regresji odrzucają skale 0, -1 i 2 na tym samym skonfigurowanym
modelu. Są to dowody numeryczne fixture i checkerów; natywny assembler
C++ i uruchomienie pełnej nowej gałęzi PALC wymagają zarządzanej
kwalifikacji **NOT VERIFIED**.

(limitations)=

FEM CPU P1 FP64 obsługuje skończone domeny HBM przy $Q=0$ dla 2A i 2B oraz wymuszoną periodyczną orbitę 2B na tej samej P1-komórce źródła przy signed kartezjańskim Q w rozpiętości period-pair. Tor 2B dopuszcza przy $Q\ne0$ wymianę P1, lokalne pola oraz ograniczony do airboxu Dirichleta operator demagnetyzacji. DMI, wymiana międzywarstwowa i exchange bias przy $Q\ne0$ są jawnie odrzucane. Wymuszona 2B nie wymaga Goldstone'a dla żadnego Q. Osiowe sektory Blocha należą też do konserwatywnego falowodu TW-Bloch-S2 2A z niezerową liczbą falową nośnej. Przestrzeń modulacji falowodu jest jednowymiarowa. Przy zerowej liczbie falowej nośnej przesunięcie harmonicznej dawałoby replikę czasową w tym samym sektorze. Dla wymuszonej 2B indeks harmonicznej czasowej nie przesuwa przestrzennego Q. Baza materiałowa i magnetostatyka dziedziczą ograniczenia właściwego operatora pola. Skończone obcięcie widma ogranicza wnioski do certyfikowanych wykładników. Gęsty solver dopuszcza do 512 zespolonych stopni swobody w obcięciu kontrolnym, do 128 próbek fazowych operatora i do 4096 próbek pola. FEM GPU, FDM CPU i FDM GPU wymagają własnego operatora wariacyjnego, solvera oraz kwalifikacji.

(scientific-bibliography)=

- [Suhl, The theory of ferromagnetic resonance at high signal powers](https://doi.org/10.1016/0022-3697(57)90010-0).
- [Körber i in., Finite-element dynamic-matrix approach for spin-wave dispersions in magnonic waveguides](https://arxiv.org/abs/2104.06943).
- [Deconinck i Kutz, Computing spectra of linear operators using the Floquet–Fourier–Hill method](https://doi.org/10.1016/j.jcp.2006.03.020).

(source-code-index)=

| Plik | Symbol | Odpowiedzialność |
| --- | --- | --- |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `solve_floquet_hill` | Składa i certyfikuje operator wariacyjny i widmo Hilla; rozdziela raw Q+h k0 dla 2A TW od principal-strip i temporalnych replik przy tym samym Q dla 2B. |
| `backends/fem/src/frequency_domain/floquet_hill_abi.cpp` | `fullmag_fem_backend_solve_periodic_floquet_hill_v1` | Wiąże wymuszoną orbitę 2B i signed Q z tym samym native FEM handle oraz publikuje certyfikat period-cell Blocha. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `prepare_periodic_cell_bloch` | Waliduje signed Q względem translacji period-pair i składa dyskretne nodalne P1 C(Q)^H K C(Q) oraz wybraną masę. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `evaluate_periodic_cell_bloch` | Dołącza Blochową wymianę i wariację lokalnego pola do zespolonego zaburzenia każdej fazy. |
| `backends/fem/src/frequency_domain/driven_orbit_abi.cpp` | `fullmag_fem_backend_trace_driven_orbit_v1` | Rozwija zredukowane klasy periodyczne do pełnej, Γ-seam-equal orbity źródłowej. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.hpp` | `FemOrbitField` | Ewaluuje aktualne pole efektywne modelu źródłowego FEM. |
| `crates/fullmag-runner/src/floquet_orbit_source.rs` | `StoredOrbitSource` | Weryfikuje tożsamość modelu i wczytuje zbieżne punkty orbity. |
| `packages/fullmag-py/src/fullmag/world.py` | `add_floquet_stability` | Autoryzuje wybór orbity i parametrów widma. |
| `crates/fullmag-ir/src/spectral_stability.rs` | `FloquetStabilityParametersIR` | Waliduje kanoniczne żądanie. |
| `examples/fem_floquet_frc_stability.py` | `study` | Definiuje trzy punkty kwalifikacyjne na gałęziach FRC. |
| `backends/fem/cpu/frequency_domain/nonlinear/waveguide_orbit_field.hpp` | `evaluate_bloch_linearized_batch` | Używa operatorów pola przekroju dla wstęg fali biegnącej. |
| `examples/validation/fem_floquet_waveguide_bloch_exchange.py` | `study` | Porównuje wstęgi fali biegnącej z widmem analitycznym. |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `lighthill_sideband_growth` | Oblicza wzrost wąskopasmowych modulacji zachowawczych. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_lighthill_growth_matches_envelope_eigenvalues` | Sprawdza oba znaki modulacji i niezależną macierz wstęg. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_lighthill_on_in_plane_film_uses_finite_amplitude_kerr_slope` | Sprawdza znak kryterium w dwóch kierunkach z krzywizny filmu oraz porównuje Kerra z pełnym LLG. |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `suhl_pair_threshold` | Oblicza próg z tłumienia, sprzężenia i odstrojenia pary. |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `floquet_stability_crossings` | Waliduje pochodzenie artefaktu, spójność wzrostu z wykładnikami i wyłączne użycie Goldstone'a dla autonomicznego źródła. |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_forced_source_rejects_a_gamma_goldstone_certificate` | Odrzuca certyfikat Goldstone'a dla wymuszonej orbity przy Γ i sprawdza zgodność wzrostu z emitowanym widmem. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `prepare_periodic_bloch_demag` | Redukuje źródło Poissona przez fazy węzłowe i certyfikuje odpowiedź dopełniacza. |
| `examples/validation/fem_forced_2b_bloch_demag.py` | `study` | Ustawia początek PALC na 13,9 GHz i wybiera punkt zero do fixture Floqueta. |
| `examples/validation/check_fem_forced_2b_bloch_demag.py` | `check_bloch_demag` | Sprawdza cztery sektory przeciwne, Γ, małe Q i absolutne promienie fixture powiązane z punktem zero źródła. |
| `packages/fullmag-py/tests/test_fem_forced_2b_bloch_demag_checker.py` | `test_checker_rejects_the_three_audited_demag_operator_scale_mutations` | Odrzuca niezależnie obliczone mutacje skali operatora 0, -1 i 2 oraz weryfikuje częstość punktu źródłowego. |
| `backends/fem/tests/frequency_domain/floquet_hill_contract.cpp` | `larmor_phase_vector_requires_connection_subtraction` | Sprawdza transport wektora fazowego z poprawnym i odwróconym znakiem koneksji oraz mnożniki przy dwóch kątach. |
