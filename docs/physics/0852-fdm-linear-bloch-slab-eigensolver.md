# FDM CPU: zachowawczy liniowy solver Blocha dla filmu 1 × 1 × Nz

(problem-statement)=
## Domena fizyczna: magnetyzm warstwowy

Ta nota opisuje niezależny, gęsty kernel CPU dla małych filmów FDM, jednorodnych w płaszczyźnie i otwartych w osi z. Każda komórka z jest aktywną warstwą z podaną, skończoną magnetyzacją równowagową długości jeden. Solver oblicza dodatnią część zachowawczego widma liniowego przy podpisanym wektorze falowym w płaszczyźnie.

Jest to wewnętrzna nota realizacji Rust. Nie definiuje osobnego konstruktora Python ani nie zmienia StudyIR. Publiczny etap i jego lowering opisuje oddzielna [nota podstaw operatorów Blocha FDM](0846-fdm-bloch-spectral-foundation.md). Kod źródłowy tej noty dokumentuje metodę numeryczną; kwalifikacja zarządzanego runtime pozostaje osobną bramką.

## Solver FDM, backend CPU

### Liniowy pencil styczny dla skończonej równowagi

Wejściowa równowaga jest używana w postaci podanej: solver jej nie relaksuje ani nie normalizuje. Pole statyczne i dynamiczne wykorzystują te same operatory warstwowe wymiany i demagnetyzacji; pole statyczne obliczane jest w punkcie Γ.

(governing-equations)=
### Równania

Dla warstwy i, magnetyzacji nasycenia Ms_i i jednostkowej równowagi m0_i pole statyczne w kartezjańskich składowych wynosi

```{math}
:label: fdm-bloch-eigen-static-field
\mathbf H_{0,i}=\mathbf H_{\mathrm{bias}}+\mathbf H_{\mathrm{ex},\Gamma,i}[\mathbf m_0]+\mathbf H_{\mathrm d,\Gamma,i}[M_s\mathbf m_0].
```

Stan wejściowy jest stacjonarny z zadaną tolerancją pola, gdy

```{math}
:label: fdm-bloch-eigen-equilibrium
r_{\mathrm{eq}}:=\max_i\Vert \mathbf m_{0,i}\times\mathbf H_{0,i}\Vert_2\le\varepsilon_{\mathrm{eq}}.
```

Rzeczywista baza styczna E_i=[e_i1,e_i2] jest deterministyczna: pierwsza oś to projekcja najmniej równoległej osi kartezjańskiej na płaszczyznę styczną, a e_i2=m0_i×e_i1. Stąd E_i^T E_i=I_2, E_i^T m0_i=0, a operator m0_i× ma w tej bazie macierz J_2.

Dla zespolonej amplitudy stycznej q dokładny jakobian pola przy żądanym podpisanym k oraz krzywizna sfery tworzą liniową sztywność pola:

```{math}
:label: fdm-bloch-eigen-field-jvp
\Delta\mathbf H_{\mathbf k}[\delta\mathbf m]
=\mathbf H_{\mathrm{ex},\mathbf k}[\delta\mathbf m]
+\mathbf H_{\mathrm d,\mathbf k}[M_s\delta\mathbf m],
\qquad
(\mathsf H_{\mathrm{lin}}(\mathbf k)\mathbf q)_{i,a}
=H_{\parallel,i}q_{i,a}
-\mathbf e_{i,a}^{\mathsf T}\Delta\mathbf H_{\mathbf k}[\mathsf E\mathbf q]_i,
\qquad
H_{\parallel,i}=\mathbf m_{0,i}\cdot\mathbf H_{0,i}.
```

Pierwszy składnik to krzywizna ograniczenia magnetyzacji: m0·H0 δm. Pominięcie go zmienia hesjan, nawet gdy jakobian pola jest dokładny.

Dla warstwy i używamy dodatniej wagi metrycznej W_i=Ms_i h_i, powtórzonej dla obu współrzędnych stycznych. Wspólny czynnik pola komórki xy mnożyłby wszystkie wagi jednakowo i znosi się. Przekształcenie pola do reprezentacji euklidesowej wynosi

```{math}
:label: fdm-bloch-eigen-weighted-stiffness
W_i=M_{s,i}h_i,\qquad
K(\mathbf k)=W^{1/2}\mathsf H_{\mathrm{lin}}(\mathbf k)W^{-1/2}.
```

Implementacja mierzy maksymalny elementowy defekt hermitowskości przed symetryzacją na poziomie błędu zaokrągleń. Akceptowany próg to

```{math}
:label: fdm-bloch-eigen-hermitian-check
\Vert K-K^{\mathsf H}\Vert_{\max}\le
1024\,\epsilon_{\mathrm{mach}}\,(2N)\,\Vert K\Vert_{\max}.
```

Akceptowana jest wyłącznie dodatnio określona sztywność. Dla rozkładu Cholesky K=L L^H solver podaje dodatnie ograniczenie koercywności

```{math}
:label: fdm-bloch-eigen-coercivity
\lambda_{\min}(K)\ge \frac{1}{\Vert L^{-1}\Vert_{\mathrm F}^{\,2}}-\Vert K-LL^{\mathsf H}\Vert_{\mathrm F},
```

obliczone z normy Frobeniusa z marginesem zaokrągleń zależnym od
wymiaru. Przed wyznaczeniem ograniczenia solver wymaga skończonych
dodatnich rzeczywistych pivotów czynnika $L$ (część urojona w granicy
zaokrąglenia). Zespolony pierwiastek z ujemnego pivota może zwrócić
wynik mimo ujemnej krzywizny. Błąd rekonstrukcji ogranicza tu
wpływ obliczonej faktoryzacji na najmniejszą wartość własną.
Niedodatni lub nieskończony wynik prowadzi do odrzucenia stanu.
Ten warunek kwalifikuje lokalne minimum energii do redukcji
hermitowskiej. Ujemna sztywność sama w sobie nie rozstrzyga
stabilności dynamicznej zachowawczego LLG.

Macierz J jest blokowo diagonalną rotacją styczną, z jednym blokiem J_2 na warstwę. Dla dodatniego gamma0 w m/(A s) i pól w A/m hermitowski operator częstości dla konwencji exp(+i omega t) wynosi

```{math}
:label: fdm-bloch-eigen-frequency-operator
S(\mathbf k)=-\mathrm i\gamma_0 L^{\mathsf H}J L,\qquad
S(\mathbf k)\mathbf y_\nu=\omega_\nu\mathbf y_\nu,\qquad
\omega_\nu>0.
```

Wektory własne są przekształcane z powrotem przez x=L^{-H} y, q=W^{-1/2}x oraz delta_m=E q. Kernel zwraca jedną zespoloną amplitudę kartezjańską magnetyzacji na każdą komórkę z. Residuum liczone jest zarówno dla przekształconego problemu hermitowskiego, jak i dla pierwotnego pencil ewolucji:

```{math}
:label: fdm-bloch-eigen-residuals
r_{\nu,\mathrm{freq}}=
\frac{\Vert S\mathbf y_\nu-\omega_\nu\mathbf y_\nu\Vert_2}{\Vert \mathbf y_\nu\Vert_2},
\qquad
r_{\nu,\mathrm{pencil}}=
\Vert\gamma_0 J K\mathbf x_\nu-\mathrm i\omega_\nu\mathbf x_\nu\Vert_2.
```

Dla dokładnie hermitowskiego S wielkość r_freq jest a posteriori ograniczeniem błędu częstości własnej. Residuum oryginalnego ołówka jest liczone dla $\Vert\mathbf x_\nu\Vert_2=1$ w ważonych współrzędnych dyskretnych. Solver i niezależny checker wymagają $0\le r_{\nu,\mathrm{freq}}, r_{\nu,\mathrm{pencil}}\le 10^{-9}\omega_\nu$. Checker sprawdza także zgodność `frequency_hz` z $\omega_\nu/(2\pi)$.

Dla niezależnego testu jednowarstwowego przy równowadze $\mathbf m_0=\hat{\mathbf x}$ i polu przyłożonym wzdłuż x własny tensor demagnetyzacji i symbol wymiany dają zamknięty wzór dipolo-wymienny:

```{math}
:label: fdm-bloch-eigen-kittel
k=\Vert \mathbf k\Vert_2,\qquad P(kh)=\frac{1-\mathrm e^{-kh}}{kh},\qquad
H_{\mathrm{ex}}(\mathbf k)=\frac{2A_{\mathrm{ex}}}{\mu_0M_s}
\sum_{\alpha\in\{x,y\}}\frac{4\sin^2(k_\alpha\Delta x_\alpha/2)}{\Delta x_\alpha^2},
\qquad
\omega(\mathbf k)=\gamma_0\sqrt{
\left[H_{\mathrm{bias}}+H_{\mathrm{ex}}(\mathbf k)+M_s[1-P(kh)]\frac{k_y^2}{k^2}\right]
\left[H_{\mathrm{bias}}+H_{\mathrm{ex}}(\mathbf k)+M_sP(kh)\right]}.
```
Dla $k=0$ przyjmujemy granice $P(0)=1$ oraz $(1-P)k_y^2/k^2=0$. Wzór nie zależy od znaku żadnej składowej wektora falowego: częstość zależy od kwadratów $k_x$ i $k_y$, zgodnie z odwracalnym operatorem wymiany oraz demagnetyzacji bez DMI.


(symbols-and-si-units)=
## Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $i$ | Indeks komórki z | $1$ |
| $a$ | Indeks współrzędnej stycznej | $1$ |
| $\nu$ | Indeks modu | $1$ |
| $N$ | Liczba aktywnych komórek $z$ | $1$ |
| $\mathbf k$ | Podpisany wektor falowy w płaszczyźnie | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf H_{0,i}$ | Statyczne pole efektywne warstwy $i$ | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm{bias}}$ | Jednorodne pole przyłożone | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm{ex},\Gamma,i}$ | Statyczne pole wymiany w punkcie Γ | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm d,\Gamma,i}$ | Statyczne pole demagnetyzujące w punkcie Γ | $\mathrm{A\,m^{-1}}$ |
| $\mathbf m_0$ | Pole jednostkowych magnetyzacji równowagowych | $1$ |
| $\mathbf m_{0,i}$ | Jednostkowa magnetyzacja równowagowa warstwy $i$ | $1$ |
| $\hat{\mathbf x}$ | Jednostkowy wektor wzdłuż osi x | $1$ |
| $M_s$ | Pole magnetyzacji nasycenia | $\mathrm{A\,m^{-1}}$ |
| $M_{s,i}$ | Magnetyzacja nasycenia warstwy $i$ | $\mathrm{A\,m^{-1}}$ |
| $r_{\mathrm{eq}}$ | Maksymalne styczne residuum równowagi | $\mathrm{A\,m^{-1}}$ |
| $\varepsilon_{\mathrm{eq}}$ | Dopuszczalne residuum równowagi | $\mathrm{A\,m^{-1}}$ |
| $\Vert \cdot \Vert_2$ | Norma euklidesowa wektora lub operatora | $\mathrm{unit}(x)$ |
| $\delta\mathbf m$ | Zespolona perturbacja magnetyzacji | $1$ |
| $\Delta\mathbf H_{\mathbf k}$ | Zmiana pola efektywnego liniowa względem perturbacji | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm{ex},\mathbf k}$ | Jakobian pola wymiany Blocha | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm d,\mathbf k}$ | Jakobian pola demagnetyzującego Blocha | $\mathrm{A\,m^{-1}}$ |
| $\mathbf e_{i,a}$ | Wektor bazy stycznej $a$ w warstwie $i$ | $1$ |
| $\mathsf E$ | Blokowo diagonalna baza styczna | $1$ |
| $I_2$ | Macierz jednostkowa w bazie stycznej | $1$ |
| $J_2$ | Styczna macierz operatora $\mathbf m_0\times$ | $1$ |
| $J$ | Blokowa macierz rotacji stycznej | $1$ |
| $\mathbf q$ | Zespolone współrzędne styczne perturbacji | $1$ |
| $H_{\parallel,i}$ | Składowa pola równowagi równoległa do $m_0$ | $\mathrm{A\,m^{-1}}$ |
| $\mathsf H_{\mathrm{lin}}$ | Styczna sztywność pola przed zmianą metryki | $\mathrm{A\,m^{-1}}$ |
| $h_i$ | Grubość komórki $z$ warstwy $i$ | $\mathrm m$ |
| $W_i$ | Waga metryki warstwy $M_{s,i}h_i$ | $\mathrm A$ |
| $W$ | Diagonalna metryka z wagami $W_i$ | $\mathrm A$ |
| $K$ | Euklidesowa hermitowska sztywność pola | $\mathrm{A\,m^{-1}}$ |
| $\Vert K\Vert_{\max}$ | Maksymalna bezwzględna wartość wpisu $K$ | $\mathrm{A\,m^{-1}}$ |
| $\epsilon_{\mathrm{mach}}$ | Jednostkowe zaokrąglenie FP64 | $1$ |
| $\Vert \cdot \Vert_{\max}$ | Maksymalna norma elementowa macierzy | $\mathrm{unit}(x)$ |
| $L$ | Dolny czynnik Cholesky macierzy $K$ | $\mathrm{A^{1/2}\,m^{-1/2}}$ |
| $\Vert \cdot \Vert_{\mathrm F}$ | Norma Frobeniusa macierzy | $\mathrm{unit}(x)$ |
| $\lambda_{\min}(K)$ | Najmniejsza wartość własna sztywności | $\mathrm{A\,m^{-1}}$ |
| $\gamma_0$ | Dodatni współczynnik żyromagnetyczny | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\mathrm i$ | Jednostka urojona, $\mathrm i^2=-1$ | $1$ |
| $S$ | Hermitowski operator częstości | $\mathrm{s^{-1}}$ |
| $\omega_\nu$ | Dodatnia częstość kątowa modu $\nu$ | $\mathrm{rad\,s^{-1}}$ |
| $\mathbf y_\nu$ | Wektor własny hermitowskiego operatora częstości | $1$ |
| $\mathbf x_\nu$ | Wektor własny we współrzędnych ważonych | $1$ |
| $r_{\nu,\mathrm{freq}}$ | Residuum operatora hermitowskiego i ograniczenie błędu | $\mathrm{rad\,s^{-1}}$ |
| $r_{\nu,\mathrm{pencil}}$ | Residuum pierwotnego stycznego pencil ewolucji | $\mathrm{s^{-1}}$ |
| $P(kh)$ | Średni czynnik demagnetyzacji normalnej filmu | $1$ |
| $k$ | Norma in-plane wektora falowego | $\mathrm{rad\,m^{-1}}$ |
| $k_x$ | Składowa wektora falowego w osi x | $\mathrm{rad\,m^{-1}}$ |
| $k_y$ | Składowa wektora falowego w osi y | $\mathrm{rad\,m^{-1}}$ |
| $h$ | Grubość jednowarstwowego filmu | $\mathrm m$ |
| $A_{\mathrm{ex}}$ | Sztywność wymiany filmu | $\mathrm{J\,m^{-1}}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $\Delta x_\alpha$ | Krok komórki w osi in-plane $\alpha$ | $\mathrm m$ |
| $\alpha$ | Indeks osi in-plane $x$ lub $y$ | $1$ |
| $H_{\mathrm{bias}}$ | Składowa jednorodnego pola wzdłuż równowagi filmu | $\mathrm{A\,m^{-1}}$ |
| $H_{\mathrm{ex}}(\mathbf k)$ | Pole wymiany dla jednowarstwowego modu Kittela | $\mathrm{A\,m^{-1}}$ |
| $\omega(\mathbf k)$ | Analityczna częstość jednowarstwowego modu Kittela | $\mathrm{rad\,s^{-1}}$ |
(assumptions-and-validity)=
## Założenia i ważność

- Geometria to jedna siatka jednorodna w x/y o kształcie 1 × 1 × Nz, odwzorowana na rozłączne, otwarte warstwy z. Wszystkie komórki są aktywne. Gęsty kernel przyjmuje najwyżej MAX_BLOCH_SLAB_EIGEN_LAYERS = 128 warstw.
- Wektor falowy w płaszczyźnie jest skończony i podpisany. Wspólny operator demagnetyzacji używa ciągłego k; wymiana używa dokładnego, jednowarstwowego symbolu różnicowego FDM. Wywołujący ogranicza k do pierwszej strefy Brillouina.
- Model obejmuje jednorodne kartezjańskie pole przyłożone, wymianę objętościową i opcjonalną demagnetyzację. Nie obejmuje anizotropii, DMI, tłumienia, momentu spinowego, sprzężenia mechanicznego ani skończonego rozmiaru lateralnego.
- Każdy wektor równowagi musi być skończony i mieć długość jeden z tolerancją 1e-10. Wywołujący podaje tolerancję równowagi w A/m; kernel odrzuca większe max_i |m0_i × H0_i|.
- Redukcja do dodatnich częstości wymaga ściśle dodatniej sztywności stycznej. Stan siodłowy, marginalny mod lub błąd Cholesky są odrzucane; gałąź niestabilna ani zerowa nie jest emitowana.
- Jest to gęsty kernel referencyjny CPU. Obecność źródeł i testy algebraiczne nie kwalifikują zarządzanego runtime ani realizacji GPU.

(python-api)=
## Publiczne API Python i wewnętrzne wejście Rust

Ten moduł nie definiuje konstruktora Python ani nowego pola ProblemIR. Kanoniczny przepływ użytkownika pozostaje etapowym study.stages.add_eigenmodes, opisanym osobno w nocie podstaw Blocha FDM. Nie ma bezpośredniego wywołania Python do solve_fdm_bloch_slab.

Wewnętrzne wejście crate to BlochSlabEigenRequest. Wszystkie pola są wymagane; brak wartości domyślnych:

| Pole wewnętrzne | Typ | Jednostka SI | Walidacja i znaczenie |
|---|---|---|---|
| layers | Vec<BlochSlabEigenLayer> | — | Niepusta lista, maksymalnie 128; aktywne komórki z. |
| center_z_m | f64 | $\mathrm m$ | Skończony środek warstwy w stosie uporządkowanym w osi z. Kolejne przedziały stykają się. |
| thickness_z_m | f64 | $\mathrm m$ | Skończona i dodatnia grubość komórki. |
| saturation_magnetization_a_per_m | f64 | $\mathrm{A\,m^{-1}}$ | Skończona i dodatnia wartość. |
| exchange_stiffness_j_per_m | f64 | $\mathrm{J\,m^{-1}}$ | Skończona, nieujemna wartość; zero wyłącza wymianę. |
| equilibrium_magnetization | [f64; 3] | $1$ | Skończona i jednostkowa w granicy 1e-10; używana bez korekty. |
| cell_size_xy_m | [f64; 2] | $\mathrm m$ | Skończone, dodatnie kroki w płaszczyźnie. |
| wavevector_rad_per_m | [f64; 2] | $\mathrm{rad\,m^{-1}}$ | Skończony, podpisany wektor Blocha. |
| bias_field_a_per_m | [f64; 3] | $\mathrm{A\,m^{-1}}$ | Skończone, jednorodne pole przyłożone. |
| gamma0_m_per_a_s | f64 | $\mathrm{m\,A^{-1}\,s^{-1}}$ | Skończona wartość dodatnia; bezpośrednio mnoży H w A/m. |
| equilibrium_tolerance_a_per_m | f64 | $\mathrm{A\,m^{-1}}$ | Skończona, nieujemna tolerancja maksymalnego momentu stycznego. |
| include_demag | bool | $1$ | Spójnie włącza lub pomija demag w Γ i przy zadanym k. |

Wynik zawiera podpisany wektor falowy, maksymalne residuum równowagi, defekt ważonej hermitowskości, ograniczenie koercywności oraz dodatnie mody. Każdy mod zawiera częstość kątową, zespoloną perturbację kartezjańską, residuum oryginalnego pencil i ograniczenie błędu częstości wyprowadzone z residuum. Jest to wynik solvera wewnętrznego, a nie publiczny kontrakt serializacji.

(problem-ir)=
## ProblemIR i provenance

Kernel przyjmuje rozwiązaną geometrię i materiał, a nie ProblemIR; nie dodaje semantyki normalizacji ani pól IR. Planner etapu odpowiada za żądane urządzenie, precyzję, źródło równowagi, wybór demagnetyzacji oraz próbki podpisanego k. Requested intent musi być odróżnialny od resolved execution. Jedyną realizacją tego modułu jest gęsty referencyjny FDM CPU FP64; planner powinien odrzucić nieobsługiwane kombinacje przed jego wywołaniem. Mapowanie publiczne opisuje [nota podstaw Blocha FDM](0846-fdm-bloch-spectral-foundation.md).

(round-trip-and-failure-semantics)=
## Round-trip i semantyka błędów

Wynik wewnętrzny zachowuje wavevector_rad_per_m bez zmiany i zwraca mody w rosnącej dodatniej częstości kątowej. Nie dopasowuje tożsamości modów pomiędzy próbkami k; śledzenie gałęzi jest osobnym algorytmem.

Validation errors (błędy walidacji) odrzucają pustą albo za dużą listę warstw, złą geometrię lub materiał, nienormalizowaną równowagę, niedozwolone k albo pole przyłożone oraz niepoprawne wagi metryki. Kernel odrzuca też równowagę, której moment styczny przekracza tolerancję, sztywność bez certyfikowanej dodatniości, niehermitowskość powyżej progu zaokrągleń, brak zbieżności diagonalizacji hermitowskiej, niefinitywne wartości własne albo nierozstrzygnięty znak dodatniej częstości. Unsupported combinations obejmują GPU, FEM, anizotropię, tłumienie, DMI i siatki inne niż kształt warstwowy. Nie ma fallbacku. Wywołujący planner/runner mapuje te błędy na komunikat etapu.

(discrete-realization)=
## Realizacja dyskretna

Dla N komórek z macierze styczne mają wymiar 2N. Moduł składa kolumny jakobianu pola przez zastosowanie dokładnych operatorów wymiany i demagnetyzacji do kartezjańskich wektorów bazy stycznej. Pole H0 w Γ oblicza tymi samymi operatorami, dodaje m0·H0 na przekątnej stycznej i mnoży przez Ms_i jedynie dynamiczne wejście demagnetyzacji, ponieważ operator pola oczekuje magnetyzacji w A/m.

Przekształcona macierz K=W^(1/2) Hlin W^(-1/2) musi być hermitowska. Defekt jest mierzony i zwracany; dopiero po przejściu skalowanego progu FP64 są sprzężone wpisy górne i dolne uśredniane. Koercywność sprawdzamy po rozkładzie Cholesky. Od ograniczenia wynikającego z odwróconego czynnika odejmujemy normę błędu rekonstrukcji i margines zaokrąglenia.

Operator częstości diagonalizuje algorytm hermitowski nalgebra z redukcją trójprzekątniową i ograniczoną liczbą iteracji QR. Częstości są rzeczywiste, a residua sprawdzamy na oryginalnym operatorze zespolonym. Wektory dodatnich częstości są przenoszone rozwiązaniem trójkątnym przez L^H, następnie przez W^(-1/2) i bazę styczną. Residuum operatora hermitowskiego i oryginalnego pencil ewolucji liczone są osobno. Ograniczenie błędu częstości wynosi ||S y - omega y||_2 / ||y||_2 dla operatora dokładnie hermitowskiego.

Asemblacja i pełne widmo są gęste: pamięć O(N²), praca O(N³). Dla N=128 największa macierz styczna ma wymiar 256 × 256; większe układy wymagają solvera rzadkiego lub bezmacierzowego i są odrzucane.

(implementation-mapping)=
## Mapa implementacji

Ta strona dokumentuje wyłącznie realizację kernela. Adapter etapu jest oddzielną warstwą i podlega własnym bramkom planner, runner, artefaktów oraz zarządzanego runtime.

| Twierdzenie | Ścieżka w repozytorium | Symbol | Odpowiedzialność i dowód |
|---|---|---|---|
| Pola w Γ i k, certyfikacja równowagi, styczny hesjan, ważona symetria, Cholesky, transformacja modów i residua | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | solve_fdm_bloch_slab | Wewnętrzny, gęsty referencyjny kernel FDM CPU. |
| Deterministyczna orientacja bazy stycznej | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | tangent_frame | Unika osobliwości mapy przy osiach kartezjańskich. |
| Dolne ograniczenie dodatniości sztywności | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | cholesky_inverse_frobenius_lower_bound | Oblicza 1 / ||L^-1||F² z marginesem zaokrągleń. |
| Dokładne warstwowe pole demagnetyzujące | crates/fullmag-fdm-demag/src/bloch_slab.rs | apply_demag_field | Wspólny operator źródłowy stosuje -N(k) M. |
| Fazowane pole wymiany jednowarstwowej | crates/fullmag-fdm-demag/src/bloch_slab.rs | apply_exchange_field | Wspólny operator stosuje symbol periodyczny i otwarte ściany z. |
| Podpisane porównanie analityczne | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | one_layer_film_matches_signed_k_kittel_formula_without_directional_shift | Wbudowany oracle dla podpisanego k i wzajemności częstości. |
| Rekonstrukcja wektora kartezjańskiego | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | modes_reconstruct_as_cartesian_tangent_perturbations | Sprawdza styczność i normę metryczną. |
| Odrzucenie niestabilnej równowagi | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | rejects_a_torque_free_but_negative_stiffness_state | Potwierdza odrzucenie ujemnej krzywizny przy zerowym momencie. |
| Odrzucenie stanu poza tolerancją równowagi | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | rejects_a_provided_state_outside_the_tangent_equilibrium_tolerance | Potwierdza bramkę stacjonarności. |

(validation)=
## Walidacja

Dodano pięć skupionych testów inline Rust: one_layer_film_matches_signed_k_kittel_formula_without_directional_shift porównuje wynik z zamkniętym wzorem filmu dla podpisanego skośnego k; heterogeneous_touching_layers_are_weighted_hermitian_and_stable sprawdza heterogeniczną metrykę dwóch warstw z otwartym z; modes_reconstruct_as_cartesian_tangent_perturbations sprawdza rekonstrukcję kartezjańską; rejects_a_torque_free_but_negative_stiffness_state sprawdza przypadek niestabilny; rejects_a_provided_state_outside_the_tangent_equilibrium_tolerance sprawdza warunek stacjonarności.

Poniższy skrypt Python jest przenośnym, skalarnym oracle niezależnym od nalgebra i Rustowych operatorów pola. Sprawdza analityczną częstość jednowarstwową i brak przesunięcia zależnego od znaku k. Nie dowodzi wykonania zarządzanego etapu Fullmaga.

Formatowanie Rust zakończyło się pomyślnie poleceniem rustfmt --edition 2021. Kompilacja Cargo i testy inline Rust nie były uruchamiane w tym worktree; powinny być dołączone i wykonane przez zarządzane CI. Runtime solvera pozostaje niezakwalifikowany do czasu zbudowania integracji etapu i sprawdzenia emitowanych artefaktów.

```python
# %% Niezależny oracle Kittela dla jednowarstwowego filmu dipolo-wymiennego
import math

MU0 = 4.0e-7 * math.pi
MS = 8.0e5
AEX = 1.3e-11
THICKNESS = 2.4e-9
DX, DY = 1.0e-9, 1.1e-9
BIAS = 2.0e4
GAMMA0 = 2.211e5


def expected_frequency(kx, ky):
    k = math.hypot(kx, ky)
    exchange = 2.0 * AEX / (MU0 * MS) * (
        4.0 * math.sin(0.5 * kx * DX) ** 2 / DX**2
        + 4.0 * math.sin(0.5 * ky * DY) ** 2 / DY**2
    )
    if k == 0.0:
        p = 1.0
        n_yy = 0.0
    else:
        kh = k * THICKNESS
        p = -math.expm1(-kh) / kh
        n_yy = (1.0 - p) * ky**2 / k**2
    h_1 = BIAS + exchange + MS * n_yy
    h_2 = BIAS + exchange + MS * p
    return GAMMA0 * math.sqrt(h_1 * h_2)


k = (1.7e8, -0.4e8)
omega = expected_frequency(*k)
assert math.isclose(omega, expected_frequency(-k[0], -k[1]), rel_tol=1.0e-14)
assert math.isclose(omega, expected_frequency(k[0], -k[1]), rel_tol=1.0e-14)
assert math.isfinite(omega) and omega > 0.0
```

(limitations)=
## Ograniczenia

Kernel celowo ma wąski zakres. Obsługuje tylko gęsty, zachowawczy FDM CPU z jawną, stacjonarną jednostkową równowagą, jednorodnym polem przyłożonym, wymianą objętościową i opcjonalną dokładną demagnetyzacją warstwową. Zwraca dodatnie mody dla każdej podpisanej próbki k, ale nie śledzi tożsamości modów wzdłuż drogi, nie eksportuje wektorów kartezjańskich na granicy publicznego etapu, nie wyznacza przedziałowej normalizacji działania Kreina, nie obsługuje tłumienia ani anizotropii materiałowej i nie kwalifikuje GPU. Wynik nie dowodzi parytetu FEM/FDM ani kwalifikacji wydania.

(scientific-bibliography)=
## Bibliografia naukowa

- B. A. Kalinikos i A. N. Slavin, „Theory of dipole-exchange spin wave spectrum for ferromagnetic films with mixed exchange boundary conditions”, *Journal of Physics C: Solid State Physics* 19 (1986), 7013–7033, [doi:10.1088/0022-3719/19/35/014](https://doi.org/10.1088/0022-3719/19/35/014).
- Fullmag, [podstawa operatorów Blocha FDM](0846-fdm-bloch-spectral-foundation.md) (dyskretny tensor i realizacja wymiany).
- Fullmag, [zachowawcze nieliniowe mody spinowe](0842-conservative-nonlinear-spin-wave-eigenmodes.md) (zachowawcza dynamika styczna i konwencja fazy).

(source-code-index)=
## Mapa kodu źródłowego

| Równanie lub twierdzenie | Ścieżka | Symbol | Odpowiedzialność | Tor | Test lub dowód | Status |
|---|---|---|---|---|---|---|
| Linearyzacja pola w Γ i k, Cholesky, widmo, transformacje i residua | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | solve_fdm_bloch_slab | Gęsty zachowawczy styczny solver własny | FDM CPU FP64 | Testy Kittela, rekonstrukcji, stabilności i równowagi | Źródło i rustfmt sprawdzone; kompilacja/runtime nieweryfikowane |
| Orientacja bazy stycznej | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | tangent_frame | Deterministyczne lokalne współrzędne z E2=m0×E1 | FDM CPU FP64 | Test rekonstrukcji kartezjańskiej | Źródło sprawdzone |
| Dolne ograniczenie koercywności | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | cholesky_inverse_frobenius_lower_bound | Dodatnia granica z normy odwrotności Cholesky | FDM CPU FP64 | Test odrzucenia ujemnej krzywizny | Źródło sprawdzone |
| Dokładny jakobian demagnetyzacji | crates/fullmag-fdm-demag/src/bloch_slab.rs | apply_demag_field | Zespolone pole warstwowe przy ciągłym k | FDM CPU FP64 | Istniejące testy operatora; test solvera dodany | Istniejące API źródłowe; bez wniosku runtime |
| Dokładny jakobian wymiany | crates/fullmag-fdm-demag/src/bloch_slab.rs | apply_exchange_field | Jedna komórka periodyczna i otwarte z | FDM CPU FP64 | Istniejące testy operatora; test solvera dodany | Istniejące API źródłowe; bez wniosku runtime |
| Zamknięta jednowarstwowa dyspersja dipolo-wymienna | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | one_layer_film_matches_signed_k_kittel_formula_without_directional_shift | Analityczny oracle dla k i -k | FDM CPU FP64 | Test inline Kittela | Źródło dodane; test niewykonany |
| Heterogeniczna para warstw stykających się | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | heterogeneous_touching_layers_are_weighted_hermitian_and_stable | Weryfikuje ważoną hermitowskość oraz dodatnie widmo | FDM CPU FP64 | Test inline dwóch warstw | Źródło dodane; test niewykonany |
| Rekonstrukcja kartezjańska | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | modes_reconstruct_as_cartesian_tangent_perturbations | Odwrotna transformacja do wektorów stycznych | FDM CPU FP64 | Test inline rekonstrukcji | Źródło dodane; test niewykonany |
| Odrzucenie krzywizny ujemnej | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | rejects_a_torque_free_but_negative_stiffness_state | Brak gałęzi niestabilnej w wyniku | FDM CPU FP64 | Test inline stabilności | Źródło dodane; test niewykonany |
| Odrzucenie stanu niestacjonarnego | crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs | rejects_a_provided_state_outside_the_tangent_equilibrium_tolerance | Jawna bramka równowagi | FDM CPU FP64 | Test inline momentu stycznego | Źródło dodane; test niewykonany |
