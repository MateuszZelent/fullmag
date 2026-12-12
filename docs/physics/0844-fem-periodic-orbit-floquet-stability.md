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

Dla komórki wymuszonej każda harmoniczna czasowa $h$ używa tego samego $\mathbf Q$; nie występuje przesunięcie $\mathbf Q+h\mathbf k_0$. Wykładniki porównuje się w głównym pasie Floqueta, a repliki czasowe dopasowuje po przesunięciu indeksu harmonicznej przy niezmienionym $\mathbf Q$. Faza RF pozostaje ustalona, więc analiza wymuszonej 2B nie wymaga ani nie dopasowuje mnożnika Goldstone'a, także w sektorze $\mathbf Q=0$. Dla wymuszonego toru obsługiwane są tylko jawnie zaimplementowane operatory pola; przy skończonym $Q$ jawnie odrzucane są demagnetyzacja, okresowe DMI, IPMA, wymiana międzywarstwowa i exchange bias, dopóki każdy z tych wkładów nie otrzyma niezależnego operatora Blocha i walidacji. Te zasady różnią się od poprzedzającego toru TW-Bloch-S2 2A, gdzie $\kappa_h=Q+h k_0$ i surowy wykładnik jest zachowywany.

Przemnożenie amplitudy przez $\exp(\mathrm i\ell\theta)$ zachowuje pole fizyczne wraz z przekształceniem $(Q,\mu)\mapsto(Q-\ell k_0,\mu-\mathrm i\ell\omega_p)$ dla całkowitego $\ell$. Przy ustalonym $Q$ i $k_0\ne0$ przesunięcie harmonicznej oznacza inną przestrzenną wstęgę boczną. Certyfikacja porównuje widma przy tym samym $Q$ i dwóch obcięciach, zachowując położenie wstęgi w surowym wykładniku. Warunek Goldstone'a dotyczy autonomicznej orbity przy $Q=0$.

(symbols-and-si-units)=

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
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

(assumptions-and-validity)=

Wynik dotyczy małych zaburzeń zbieżnej orbity w jej własnym modelu przestrzennym. Dodatni $\operatorname{Re}\mu$ opisuje wzrost wykładniczy. Mnożnik na okręgu jednostkowym może wymagać analizy krotności i bloków Jordana. Klasyfikację blisko progu należy zestawić z błędem obcięcia i rozdzielczością zapisanej orbity.

(python-api)=

`study.stages.add_floquet_stability` wskazuje `orbit_stage_id` wcześniejszego etapu. `arc_step_selector` wybiera punkty FRC. `modulation_q_grid` zawiera wektory w $\mathrm{rad\,m^{-1}}$. Dla źródła TW-Bloch-S2 2A są to osiowe wektory modulacji; dla wymuszonej periodycznej orbity 2B są to signed kartezjańskie wektory w przestrzeni translacji aktywnej komórki P1. Każdy punkt 2B jest liczony na tej samej siatce i z tym samym certyfikatem period-pair co orbita źródłowa. `hill_harmonics`, `num_exponents` i `goldstone_multiplier_tol` są bezwymiarowe; tolerancja Goldstone'a dotyczy wyłącznie autonomicznej 2A.

| Parametr | Typ | Domyślnie | SI | Walidacja | Znaczenie | Realizacja | IR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| StudyStagesBuilder.add_floquet_stability.orbit_stage_id | str | required | $1$ | Niepusty identyfikator wcześniejszego etapu HBM, TW-Bloch-S2 2A albo wymuszonej periodycznej orbity HBM 2B. | Źródło okresowego stanu FEM. Dla 2B natywny runner ponownie wiąże pełne RF quadratures, fingerprint fizyki, dokładną MeshIR i `periodic_mesh_certificate_v6`. | FEM CPU P1 FP64 | study.orbit_stage_id |
| StudyStagesBuilder.add_floquet_stability.arc_step_selector | str \| Sequence[int] | last | $1$ | last, all albo rosnąca lista indeksów FRC. | Wybór punktów z kontynuacji PALC. | FEM CPU P1 FP64 | study.arc_step_selector |
| StudyStagesBuilder.add_floquet_stability.modulation_q_grid | Sequence[Sequence[float]] | [(0, 0, 0)] | $\mathrm{rad\,m^{-1}}$ | 2A TW: skończone osiowe Q w geometrii falowodu. Skończone HBM: pojedyncze Q=0. Wymuszona periodyczna 2B: skończone signed kartezjańskie Q w rozpiętości translacji aktywnego period-pair; każde Q używa pełnego nodalnego $C(Q)$ na tej samej komórce P1 co źródło. | Niezależny sektor zaburzenia; w 2B Q pozostaje stałe dla wszystkich harmonicznych czasowych. | FEM CPU P1 FP64 | study.modulation_q_grid |
| StudyStagesBuilder.add_floquet_stability.hill_harmonics | int \| None | None | $1$ | 1..31, co najmniej rząd źródła, ograniczenie pamięci FEM. | Obcięcie szeregu Floqueta. | FEM CPU P1 FP64 | study.hill_harmonics |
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

(problem-ir)=

`StudyIR::FloquetStability` przechowuje wybór orbity i parametry spektralne. Plan wskazuje wykonanie na natywnym FEM CPU P1 FP64. Dla 2B plan przechowuje Q jako signed wektor kartezjański; źródłowy fingerprint i dokładny `MeshIR` wraz z `periodic_mesh_certificate_v6` muszą być zgodne z planem Floqueta. Orbitę wymuszoną przechowuje się jako pełne próbki [faza][węzeł][xyz], równe na klasach period-pair przy Q=0. Zapis wyniku przypina plan i punkt źródłowy.

(round-trip-and-failure-semantics)=

Źródło musi być ukończonym etapem z tego samego przebiegu, mieć zgodny plan i siatkę oraz reprezentować pełny okres bez powtórzonej próbki końcowej. Wymuszony przebieg zachowuje częstość i obie laboratoryjne kwadratury z wybranego punktu.

Rząd Hilla musi pokrywać rząd zapisanej orbity. Liczba próbek `output_phase_count` musi mieścić się w zakresie od $2K+1$ do 128. Gdy w skrypcie pominięto `hill_harmonics`, domyślne pięć harmonicznych zwiększa się do rzędu źródła lub zmniejsza do pasma rozróżnialnego na krótszej siatce. Przykładowo domyślna orbita 2A daje osiem harmonicznych, a orbita o jednej harmonicznej zapisana na trzech fazach daje jedną. Po ustaleniu rzędu zapisujemy konkretną liczbę w ProblemIR. Operator kontrolny wymaga nieparzystej siatki o co najmniej $4(K+1)+1$ punktach. Dla $K=31$ albo dla 128 faz wejściowych powstaje wewnętrzna siatka 129 punktów.

Żądanie urządzenia i metody (requested intent) pozostaje w metadanych. Zrealizowany tor (resolved execution) podaje backend, urządzenie i precyzję. Błędy walidacji (validation errors) wskazują wejście i przyczynę przerwania. Niedopuszczone kombinacje (unsupported combinations) są jawnie odrzucane.

(discrete-realization)=

Operator wariacyjny korzysta z tych samych aktywnych węzłów i jednostek co solver orbity. Pochodna ramy stycznej jest liczona spektralnie na siatce fazowej operatora. Koneksja jest częścią antysymetryczną $W^\top\dot W$. W skończonej domenie HBM reprezentacje mają środek masy współczynników Fouriera w przedziale od $-1/2$ do $1/2$ indeksu harmonicznej. Certyfikat porównuje wynik przy dwóch obcięciach i sprawdza obie repliki HBM przesunięte o jedną harmoniczną tej samej linii własnej. W falowodzie TW dobór i porównanie wektorów własnych są przeprowadzane przy ustalonym $Q$ z zachowaniem przestrzennych wstęg. Wynik obejmuje $\mu$, $\rho$ i rozdzielczość oceny znaku wzrostu. Obejmuje ona szerokość grupy bliskich wykładników przy obcięciu listy oraz oszacowanie błędu spektralnego. Dla 2B operator pola używa pełnego, laboratoryjnego prawa Gilberta i obu zapisanych quadratures RF. Przy niezerowym Q native tworzy dyskretne $C(Q)^\mathsf H K C(Q)$ oraz $C(Q)^\mathsf H M C(Q)$ z rzeczywistych P1 form źródłowego FEM; `use_consistent_mass=true` wybiera spójną masę $M_s$, a `false` lub brak ustawienia wybiera zważoną masę skupioną.

W komórce z wymianą i polami lokalnymi solver przygotowuje raz dla danego $\mathbf Q$ odwzorowanie $-(2/\mu_0)M_{\mathbf Q}^{-1}K_{\mathbf Q}$, wyrażone w $\mathrm{A\,m^{-1}}$. Dla masy spójnej rozwiązuje układy z kolejnymi kolumnami macierzy sztywności za pomocą rozkładu Cholesky’ego. Dla masy skupionej dzieli każdy wiersz przez masę odpowiedniej klasy okresowej. To samo odwzorowanie działa na trzy składowe zaburzenia we wszystkich fazach orbity.

Pochodną lokalnego pola anizotropii jednoosiowej i kubicznej solver oblicza analitycznie w każdym reprezentancie. Rzeczywista macierz pochodnych mnoży zespolone zaburzenie. Węzły połączone warunkiem okresowym muszą mieć zgodne osie łatwe, z dokładnością do znaku. Stałe pole zewnętrzne i zadane pole RF mają zerową pochodną po namagnesowaniu, lecz wchodzą do wariacji momentu siły przez zmianę kierunku namagnesowania. Przy $\mathbf Q=0$ solver różniczkuje pełne pole komórki, jeżeli aktywny jest któryś z dodatkowych operatorów wymienionych powyżej. Normalizuje osobno część rzeczywistą i urojoną kierunku, stosuje bezwymiarowy krok $10^{-5}$ i przywraca skalę zaburzenia.

Przy porównaniu obcięć $K$ i $K+1$ solver śledzi podprzestrzeń bliskich wykładników. Zmiana bazy w obrębie wielokrotnej wartości własnej zachowuje tę podprzestrzeń. Utrata jej wymiaru lub zmiana podprzestrzeni podlega kontroli zbieżności.

Przed interpolacją solver odejmuje pierwszą próbkę każdej składowej. Dzięki temu stałe namagnesowanie ma dokładnie zerową pochodną fazową. Rozwiązanie stacjonarne może opisywać wymuszenie podłużne w 2B. Autonomiczna orbita 2A musi mieć niezerową styczną fazową. Sam mnożnik równy jedności w punkcie równowagi nie dowodzi istnienia takiej orbity.

W autonomicznym HBM pole zależy od fazy przez namagnesowanie. Reguła łańcuchowa daje $D_{\mathbf m}\mathbf H_{\rm eff}\,\partial_\theta\mathbf m_\star=\partial_\theta\mathbf H_{\rm eff}$. Solver różniczkuje próbki pola na nieparzystej siatce faz i porównuje otrzymaną wariację momentu Gilberta z wynikiem różnic centralnych o kroku `field_difference_step`. Jeżeli rozbieżność mieści się w oszacowaniu błędu różnicowania i w tolerancji Hilla, używa pochodnej spektralnej wzdłuż stycznej do orbity. Zachowuje pozostałe kierunki prostopadłe do tej stycznej. Przy zerowej szybkości fazowej lub niespójnych oszacowaniach zachowuje pełny wynik różnic centralnych. Ta operacja nie dotyczy wymuszonej orbity 2B ani przestrzennych wstęg TW.

Dla autonomicznych orbit HBM i TW przy $Q=0$ kierunek zmiany fazy może należeć do bloku Jordana. Błędy zaokrągleń potrafią wtedy rozszczepić neutralną wartość własną i zmienić kolejność modów. Solver rzutuje pochodną orbity na okresowy reper i sprawdza energię zachowaną w paśmie według tożsamości Parsevala. Jeżeli względny ubytek energii i względne residuum kierunku dla zerowego wykładnika nie przekraczają 64-krotności epsilonu maszynowego FP64, solver wydziela ten kierunek odbiciem Householdera. Zachowuje obliczony element diagonalny i zeruje tylko część pierwszej kolumny poniżej przekątnej. Po odwróceniu transformacji sprawdza wektory własne na pierwotnej macierzy Hilla.

W HBM oraz dla ustalonego $Q$ w TW oba obcięcia korzystają z tej samej siatki faz i tego samego operatora pola. Macierz dla $K$ jest środkowym blokiem głównym macierzy dla $K+1$. W TW po jednym próbkowaniu pola orbity wystarcza $2K+3$ wywołań operatora pola na każdą współrzędną styczną. Oba zagadnienia własne są rozwiązywane niezależnie.

Przed publikacją widma warstwa Rust sprawdza zamówioną liczbę wykładników, rzędy, siatkę operatora i każdy związek $\rho=\exp(2\pi\mu/\omega_p)$. Macierz kontrolna ma $2(2K+3)$ wierszy na niezależny węzeł magnetyczny. W okresowej komórce o 30 węzłach magnetycznych i 25 niezależnych klasach przy $K=3$ jej wymiar wynosi 450. Rust oraz skrypt kontrolny niezależnie wyznaczają liczbę klas z par na szwie i maski magnetycznej. Każdy niezwiązany węzeł magnetyczny tworzy oddzielną klasę. W HBM obowiązuje $-\omega_p/2\leq\operatorname{Im}\mu<\omega_p/2$, ponieważ przesunięcie o całkowitą wielokrotność $\mathrm i\omega_p$ zachowuje mnożnik. W TW wykładniki pozostają w pierwotnych wstęgach. Odczyt starszych wyników TW uwzględnia też rzeczywistą liczbę próbek pola przy osobnym składaniu obu macierzy w ABI v1.

(implementation-mapping)=

Natywny wariant `fullmag_fem_backend_solve_periodic_floquet_hill_v1` przyjmuje istniejący `fullmag_fem_floquet_hill_request_v1` oraz signed `q_xyz_rad_per_m[3]`; layout request/certificate v1 pozostaje niezmieniony. Bit certyfikatu `PERIODIC_CELL_BLOCH` (bit 7) potwierdza tor. Certificate `active_node_count` zachowuje liczbę pełnych aktywnych węzłów maski, a `goldstone_multiplier_distance=-1` sygnalizuje brak kontroli Goldstone'a. Natywny wariant w `backends/fem/cpu/frequency_domain/nonlinear` wykorzystuje operator pola i maskę magnetyczną źródłowej orbity. Runner wiąże go z certyfikatem orbity i zgłasza przerwanie przez ten sam sygnał co pozostałe etapy FEM. Artefakt Floqueta publikuje `output_dir/floquet_stability/manifest.json` i `spectra.jsonl` ze źródłem `nonlinear_frc.zarr`.

(validation)=

Test `fem_periodic_orbit_field_contract` porównuje pochodną z niezależnym różniczkowaniem pól węzłowych dla osi zmiennych w przestrzeni. Sprawdza liniowość zespoloną przy skalach od $10^{-15}$ do $10^4$, zgodność osi na granicy komórki oraz odrzucenie powierzchniowego operatora IPMA przy $\mathbf Q\ne0$. Test `fem_floquet_hill_contract` obejmuje obrót bazy zdegenerowanego dubletu, zmianę wymiaru podprzestrzeni, wymuszenie podłużne, odrzucenie stacjonarnej 2A i analityczne widmo równikowej precesji wymiennej. Dodatkowy test przykłada pole zależne jawnie od fazy, które znika na orbicie i zmienia pochodną poza nią. Ten przypadek musi utracić certyfikat neutralności.

Kontrole obejmują autonomiczną precesję w polu jednorodnym oraz stabilne i niestabilne rozwiązania na zagiętej krzywej RF. Dla [periodycznej komórki 2B](../../examples/validation/fem_forced_2b_periodic_q.py) o okresie 40 nm badamy cztery punkty PALC (32, 140, 320, 460). W każdym z nich źródłem jest ta sama orbita przy $\Gamma$. Dla zaburzeń uwzględniamy sektor $\Gamma$ oraz oba znaki $Q$ dla długości fali 480 nm i 160 nm. Odpowiada to pierwszej i trzeciej harmonicznej przestrzennej pierścienia złożonego z 12 komórek. Znak w warunku na granicy komórki jest zgodny z fazą $\exp(-\mathrm i\mathbf Q\cdot\mathbf R_a)$.

[Skrypt kontrolny](../../examples/validation/check_fem_forced_2b_oracle.py) odtwarza z zapisanego planu pełne widmo uogólnionego problemu wymiany P1. Jednorodne kołowe wymuszenie i anizotropia osiowa pozwalają rozdzielić równanie wariacyjne w bazie przestrzennych modów wymiany. W układzie obracającym się każdy z 25 modów daje dwa mnożniki pełnego LLG. Skrypt porównuje wszystkie sześć opublikowanych mnożników z 50 wartościami odniesienia, przyporządkowując każdą wartość co najwyżej raz. Sprawdza też, czy moduły odpowiadają sześciu największym wartościom, przy tolerancji względnej $10^{-7}$. Degeneracja zachowuje swoją krotność. Podstawienie słabszej pary lub kopii innej pary musi zostać wykryte.

| Punkt PALC | $\Gamma$ | Fala 480 nm | Fala 160 nm |
| ---: | ---: | ---: | ---: |
| 140 | 0,909863 | 1,185845 | 0,868277 |

Tabela podaje największy moduł mnożnika po jednym okresie według niezależnego wzorca P1. Spadek amplitudy małego zaburzenia jednorodnego w punkcie 140 współistnieje ze wzrostem zaburzenia o długości 480 nm o około 18,6% na okres. Dotyczy to jednorodnej komórki z wymianą i anizotropią, bez pola demagnetyzacyjnego. Ocena jednego sektora lub kilku dyskretnych sektorów pozostawia otwartą kwestię stabilności względem pozostałych długości fal.

Opcja `--original-grid` sprawdza wcześniejsze wyniki zawierające tylko punkty 32, 320 i 460 w sektorze $\Gamma$ i dla obu znaków $Q$ fali 160 nm.

W tym wcześniejszym wykonaniu FEM CPU obcięcia $K=3$ i $K+1$ porównano dla
trzech punktów gałęzi i trzech sektorów. Układ kontrolny miał 450 zespolonych
niewiadomych. Maksymalny błąd wsteczny Hilla wyniósł $3{,}97\times10^{-15}$.
Porównanie mnożników z niezależnym generatorem pełnego LLG w układzie
obracającym się dało względny błąd do $5{,}49\times10^{-11}$.
Promienie spektralne w sektorze $\Gamma$ wyniosły 0,90037, 1,08088 i 0,88967
odpowiednio na pierwszej, środkowej i końcowej gałęzi.

Porównanie z analitycznym widmem skończonego stożka wymiany w falowodzie obejmuje sektory Γ oraz dodatni i ujemny Q. Skrypt [fem_floquet_waveguide_bloch_exchange.py](../../examples/validation/fem_floquet_waveguide_bloch_exchange.py) zapisuje widma do samodzielnej kontroli.

(limitations)=

FEM CPU P1 FP64 obsługuje skończone domeny HBM przy $Q=0$ dla 2A i 2B oraz wymuszoną periodyczną orbitę 2B na tej samej P1-komórce źródła przy signed kartezjańskim Q w rozpiętości period-pair. Tor 2B dopuszcza przy $Q\ne0$ wymianę P1 i lokalne pola. Demagnetyzacja, DMI, IPMA, wymiana międzywarstwowa i exchange bias przy $Q\ne0$ są jawnie odrzucane, dopóki każdy z tych wkładów nie otrzyma bezpośrednio zweryfikowanego operatora Blocha. W szczególności nie pomija się macierzy IPMA na interfejsowych fasetach. Wymuszona 2B nie wymaga Goldstone'a dla żadnego Q. Osiowe sektory Blocha należą też do konserwatywnego falowodu TW-Bloch-S2 2A z niezerową liczbą falową nośnej. Przestrzeń modulacji falowodu jest jednowymiarowa. Przy zerowej liczbie falowej nośnej przesunięcie harmonicznej dawałoby replikę czasową w tym samym sektorze. Dla wymuszonej 2B indeks harmonicznej czasowej nie przesuwa przestrzennego Q. Baza materiałowa i magnetostatyka dziedziczą ograniczenia właściwego operatora pola. Skończone obcięcie widma ogranicza wnioski do certyfikowanych wykładników. Gęsty solver dopuszcza do 512 zespolonych stopni swobody w obcięciu kontrolnym, do 128 zapisanych faz orbity, do 129 próbek fazowych operatora i do 4096 próbek pola. FEM GPU, FDM CPU i FDM GPU wymagają własnego operatora wariacyjnego, solvera oraz kwalifikacji.

(scientific-bibliography)=

- [Körber i in., Finite-element dynamic-matrix approach for spin-wave dispersions in magnonic waveguides](https://arxiv.org/abs/2104.06943).
- [Deconinck i Kutz, Computing spectra of linear operators using the Floquet–Fourier–Hill method](https://doi.org/10.1016/j.jcp.2006.03.020).
- [J. Solomon, Numerical Algorithms, rozdział o wektorach własnych](https://people.csail.mit.edu/jsolomon/share/book/numerical_book.pdf#page=139).

(source-code-index)=

| Plik | Symbol | Odpowiedzialność |
| --- | --- | --- |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `solve_floquet_hill` | Składa i certyfikuje operator wariacyjny i widmo Hilla; rozdziela raw Q+h k0 dla 2A TW od principal-strip i temporalnych replik przy tym samym Q dla 2B. |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `phase_reflector` | Wydziela potwierdzony kierunek fazowy 2A przy Q=0 i zachowuje kontrolę residuum względem oryginalnego operatora. |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `refine_autonomous_phase_jvp` | Porównuje pochodną pola wzdłuż autonomicznej orbity HBM z niezależną różnicą centralną. |
| `crates/fullmag-runner/src/native_fem/floquet_hill.rs` | `decode_floquet_spectrum` | Sprawdza rozmiar widma, siatkę, pracę operatora, residua oraz zgodność wykładników i mnożników. |
| `examples/validation/_fem_spectral_certificates.py` | `check_hill_certificates` | Sprawdza spójność zapisanego widma i znaku wzrostu bez użycia biblioteki solvera. |
| `examples/validation/check_fem_forced_2b_oracle.py` | `p1_bloch_exchange_eigenvalues` | Odtwarza wszystkie pasma wymiany P1 dla zadanego sektora Blocha. |
| `examples/validation/check_fem_forced_2b_oracle.py` | `check_leading_multipliers` | Sprawdza kolejność według modułu i krotność wszystkich publikowanych mnożników. |
| `examples/validation/fem_forced_2b_periodic_q.py` | `Q_LONG_RAD_PER_M` | Dodaje zaburzenia o długości 480 nm oraz punkt 140 stabilny w sektorze jednorodnym. |
| `backends/fem/src/frequency_domain/floquet_hill_abi.cpp` | `fullmag_fem_backend_solve_periodic_floquet_hill_v1` | Wiąże wymuszoną orbitę 2B i signed Q z tym samym native FEM handle oraz publikuje certyfikat period-cell Blocha. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `prepare_periodic_cell_bloch` | Waliduje signed Q względem translacji period-pair i składa dyskretne nodalne P1 C(Q)^H K C(Q) oraz wybraną masę. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `evaluate_periodic_cell_bloch` | Dołącza Blochową wymianę i wariację lokalnego pola do zespolonego zaburzenia każdej fazy. |
| `backends/fem/cpu/mfem/interactions/local_anisotropy_jacobian.hpp` | `add_uniaxial_anisotropy_jacobian`, `add_cubic_anisotropy_jacobian` | Obliczają pochodne pól węzłowych używane przez relaksację i operator Floqueta. |
| `backends/fem/tests/frequency_domain/periodic_orbit_field_contract.cpp` | `main` | Sprawdza skalowanie zespolonej pochodnej względem niezależnej próby różnicowej i spójność osi anizotropii. |
| `backends/fem/src/frequency_domain/driven_orbit_abi.cpp` | `fullmag_fem_backend_trace_driven_orbit_v1` | Rozwija zredukowane klasy periodyczne do pełnej, Γ-seam-equal orbity źródłowej. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.hpp` | `FemOrbitField` | Ewaluuje aktualne pole efektywne modelu źródłowego FEM. |
| `crates/fullmag-runner/src/floquet_orbit_source.rs` | `StoredOrbitSource` | Weryfikuje tożsamość modelu i wczytuje zbieżne punkty orbity. |
| `packages/fullmag-py/src/fullmag/world.py` | `add_floquet_stability` | Autoryzuje wybór orbity i parametrów widma. |
| `crates/fullmag-application/src/script_stage_materialization.rs` | `validate_floquet_orbit_sources` | Sprawdza kolejność etapów, zgodność pasma z orbitą i kierunek modulacji. |
| `crates/fullmag-ir/src/spectral_stability.rs` | `FloquetStabilityParametersIR` | Waliduje kanoniczne żądanie. |
| `examples/fem_floquet_frc_stability.py` | `study` | Definiuje trzy punkty kwalifikacyjne na gałęziach FRC. |
| `backends/fem/cpu/frequency_domain/nonlinear/waveguide_orbit_field.hpp` | `evaluate_bloch_linearized_batch` | Używa operatorów pola przekroju dla wstęg fali biegnącej. |
| `examples/validation/fem_floquet_waveguide_bloch_exchange.py` | `study` | Porównuje wstęgi fali biegnącej z widmem analitycznym. |
