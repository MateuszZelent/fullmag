# Wymuszona nieliniowa odpowiedź częstotliwościowa FRC — FEM CPU

- Status: kwalifikacja FEM CPU P1 FP64 na wzorcu makrospinowym z wymianą. Natywne CTest 4/4, pełny przebieg CLI i niezależna weryfikacja zapisanych orbit zakończone.
- Właściciel kontraktu: dynamika magnetyzacji, reżim Driven-FRC (Tier 2B)
- Podstawa: `docs/nonlinear-spinwave-eigensolver-2026-12-10/02-pelna-dokumentacja-fizyczna-i-wyprowadzenia-rownan.md`, §3.2–3.3.2; plan API: `docs/nonlinear-spinwave-eigensolver-2026-12-10/05-kompletny-plan-wdrozenia-api-ir-benchmarki-i-ryzyka.md`
- Powiązane: [0842 — zachowawcze nieliniowe mody własne](0842-conservative-nonlinear-spin-wave-eigenmodes.md), [konwencje LLG](llg_conventions.md), [jednostki](units.md)

(problem-statement)=
## 1. Domena fizyczna i cel

Reżim 2B wyznacza okresową odpowiedź magnetyzacji na jawnie zadane pole RF z dwiema laboratoryjnymi kwadraturami w obecności tłumienia Gilberta. Dla każdej zaakceptowanej wartości częstości napędu szukamy całego okresowego stanu na sferze jednostkowej, a następnie śledzimy jego gałąź po częstotliwości przez punkty zwrotne. Jest to nieliniowe zagadnienie brzegowe dla dokładnego LLG, a nie rozwinięcie małego kąta wokół równowagi ani liniowy solver frequency-domain. Skrypt demonstracyjny używa kołowego napędu.

Zakres obecnej realizacji jest ograniczony do pełnej geometrii 3D FEM P1, FP64, CPU i jawnych statycznych pól zachowawczych oraz jednego przestrzennie jednorodnego pola RF. FDM i GPU pozostają poza zakresem. Przykład [`fem_driven_frc_foldover.py`](../../examples/fem_driven_frc_foldover.py) używa małego sześcianu z siatką tetraedryczną, jednorodnego stanu początkowego i nie włącza demagnetyzacji; daje to niezależny wzorzec makrospinowy bez przybliżenia małego kąta.

(governing-equations)=
## 2. Równania rządzące i dyskretyzacja harmoniczna

### 2.1. Pełne LLG z wymuszeniem RF

W każdej magnetycznej pozycji $\mathbf r$ magnetyzacja zredukowana spełnia $|\mathbf m|=1$. Dla braku bezpośrednich momentów prądowych stosujemy jawną postać LLG z lokalnym tłumieniem Gilberta:

```{math}
:label: eq-driven-frc-llg
\partial_t\mathbf m = \mathbf F_{\rm LLG}(\mathbf m,t) :=
-\frac{\gamma_0}{1+\alpha(\mathbf r)^2}
\left[\mathbf m\times\mathbf H_{\rm eff}(\mathbf m,t)
+\alpha(\mathbf r)\,\mathbf m\times\bigl(\mathbf m\times\mathbf H_{\rm eff}(\mathbf m,t)\bigr)\right],
\qquad |\mathbf m(\mathbf r,t)|=1.
```

Pole efektywne rozdzielamy na część statyczną wynikającą z zadanych energii i kontrolowany napęd:

```{math}
:label: eq-driven-frc-rf
\mathbf H_{\rm eff}(\mathbf m,t) = \mathbf H_{\rm stat}[\mathbf m]
+ \mathbf h_{\rm c}\cos(\omega_{\rm rf}t+\phi_{\rm rf})
+ \mathbf h_{\rm s}\sin(\omega_{\rm rf}t+\phi_{\rm rf}),
\qquad \omega_{\rm rf}=2\pi f_{\rm rf}.
```

$\mathbf h_{\rm c}$ jest wymaganym kosinusowym wektorem pola, $\mathbf h_{\rm s}$ opcjonalnym wektorem sinusowym (domyślnie zero), a wspólna faza $\phi_{\rm rf}$ przesuwa obie składowe. Pole jest określone w laboratoryjnym układzie osi. Dla kołowego napędu w płaszczyźnie $xy$ ustawiamy $\mathbf h_{\rm c}=h_0\hat{\mathbf x}$ i $\mathbf h_{\rm s}=h_0\hat{\mathbf y}$; ich znak określa kierunek obrotu. Częstotliwość i faza RF kotwiczą fazę odpowiedzi fizycznie.

### 2.2. Orbita na sferze i residuum harmoniczne

Niech $\tau=\omega_{\rm rf}t\pmod{2\pi}$. Solver zapisuje rzeczywiste współrzędne styczne w bazie Fouriera o rzędzie $K$, rekonstruuje $\mathbf m(\tau)$ przez sferyczną mapę Lamberta opisaną w [0842](0842-conservative-nonlinear-spin-wave-eigenmodes.md#nonlinear-lambert-map) i wymaga $\|\mathbf q_j(\tau)\|<2$ dla każdego węzła magnetycznego $j$ i fazy. Pełne pole i pełny człon tłumiący są ewaluowane po rekonstrukcji; solver nie linearyzuje $\mathbf F_{\rm LLG}$.

Dla współczynników Fouriera złożonych w $\mathbf U\in\mathbb R^{N_{\rm HB}}$, gdzie $N_{\rm HB}=(2K+1)2N$ i $N$ jest liczbą aktywnych węzłów P1, residuum punktowe jest równoważnie zapisane w postaci pochodnej jawnej albo równania Gilberta:

```{math}
:label: eq-driven-frc-pointwise-residual
\mathbf r_j(\tau;\mathbf U,\omega_{\rm rf}) =
\omega_{\rm rf}\,\partial_\tau\mathbf m_j(\tau;\mathbf U)
-\mathbf F_{\rm LLG}\!\left(\mathbf m_j(\tau;\mathbf U),\,t=\tau/\omega_{\rm rf}\right).
```

```{math}
:label: eq-driven-frc-gilbert-residual
\mathbf R_{G,j}(\tau) =
\omega_{\rm rf}\,\partial_\tau\mathbf m_j
-\alpha_j\omega_{\rm rf}\,\mathbf m_j\times\partial_\tau\mathbf m_j
+\gamma_0\,\mathbf m_j\times\mathbf H_{{\rm eff},j}(\tau).
```

Oba zapisy równoważnie wyrażają pełne, nieliniowe LLG. Współczynniki $\mathbf q_j$ są rozwijane w bazie rzeczywistej $1,\sqrt2\cos(h\tau),\sqrt2\sin(h\tau)$ dla $h=1,\ldots,K$. Mapa sferyczna daje styczny jakobian $\mathbf J_j(\tau)=\partial\mathbf m_j/\partial\mathbf q_j\in\mathbb R^{3\times2}$. Residuum Gilberta jest wciągane tym jakobianem do współrzędnych mapy, dzielone przez $\omega_{\rm rf}$ i rzutowane harmonicznie przez AFT/DFT:

```{math}
:label: eq-driven-frc-hb-residual
\mathbf R_{{\rm HB},j,n} =
\frac{1}{M_t}\sum_{\ell=0}^{M_t-1}
b_n(\tau_\ell)\,
\frac{\mathbf J_j(\tau_\ell)^{\mathsf T}\mathbf R_{G,j}(\tau_\ell)}{\omega_{\rm rf}},
\qquad \tau_\ell=\frac{2\pi\ell}{M_t},
\qquad \mathbf R_{\rm HB}=\mathbf0.
```

$\mathbf E_j$ jest ortonormalną bazą styczną w punkcie odniesienia $\mathbf m_{{\rm ref},j}$ używaną przez mapę; $\mathbf J_j(\tau)$ jest jej pochodną po dwóch współrzędnych mapy na bieżącej orbicie. Residuum punktowe $\mathbf r_j$ i $\mathbf R_{G,j}$ mają jednostkę $\mathrm{s^{-1}}$, a znormalizowane residuum projekcji $\mathbf R_{{\rm HB},j,n}$ jest bezwymiarowe. Dla $N$ aktywnych węzłów $N_{\rm HB}=(2K+1)\,2N$; każdy węzeł i każdy tryb Fouriera ma dwie współrzędne mapy. Spinowe wagi nie wchodzą do definicji residuum HBM; są używane wyłącznie w metryce pseudołuku poniżej.

Dla obcięcia $K$ przyjmujemy co najmniej $M_t\ge4K+1$ faz projekcji. Warunek usuwa aliasing do zachowanego pasma dla wielomianowych nieliniowości do stopnia trzeciego w LLG. Dokładna rekonstrukcja sferyczna i inne nieliniowości analityczne nie są wielomianami skończonego stopnia, dlatego większe $M_t$ i osobna kontrola zbieżności względem $K$ pozostają konieczne.

Punkt FRC jest akceptowany dopiero po niezależnej kontroli pełnego wektorowego residuum Gilberta na gęstej siatce faz przesuniętej o $0.37$ komórki względem siatki projekcji. Certyfikacja nie może ponownie użyć jedynie $\mathbf R_{\rm HB}$ ani ostatniej harmonicznej. Dla każdej fazy walidacyjnej i węzła $j$ skala pełnego residuum jest porównywana z charakterystycznymi szybkościami precesji i ruchu:

```{math}
:label: eq-driven-frc-independent-certificate
\eta_{\rm LLG} =
\max_{j,\tau\in\mathcal T_{\rm val}}
\frac{\|\mathbf R_{G,j}(\tau)\|_2}
{\max\!\left(
\omega_{\rm rf},\,
\gamma_0\max_{j,\tau\in\mathcal T_{\rm val}}\|\mathbf H_{{\rm eff},j}(\tau)\|_2
\right)}.
```

$\eta_{\rm LLG}$ jest bezwymiarowa. Implementowany mianownik $\max(\omega_{\rm rf},\gamma_0\max_{j,\tau}\|\mathbf H_{{\rm eff},j}(\tau)\|_2)$ daje skończoną skalę również przy zerowym RF podczas startowej rampy. llg_residual_rtol jest osobnym progiem tej certyfikacji i nie zastępuje continuation.newton_rtol, które ogranicza residuum projekcji HBM oraz residuum płaszczyzny PALC.

### 2.3. Wymuszona orbita 2B w periodycznej komórce

Jeżeli siatka P1 zawiera jawne pary węzłów period-pair o translacjach $\mathbf R_a$, źródłowa orbita 2B jest rozwiązywana na jednej komórce w sektorze $\Gamma$:

```{math}
:label: eq-driven-frc-periodic-gamma
\mathbf m(\mathbf r+\mathbf R_a,\tau)=\mathbf m(\mathbf r,\tau),\qquad
\mathbf m_{\rm full}(\tau)=C(\mathbf 0)\,\mathbf m_{\rm cell}(\tau),\qquad
C(\mathbf 0)_{i,r(i)}=1.
```

Macierz $C(\mathbf 0)$ rozszerza niezależne nodalne stopnie swobody komórki do pełnego uporządkowania węzłów siatki, w tym do duplikatów na szwie. Każda harmoniczna HBM ma dwie współrzędne styczne na węzeł klasy periodycznej; pole źródłowe i residuum Gilberta są nadal obliczane dla pełnego, tłumionego LLG z ustaloną fazą laboratoryjnego RF. Metryka PALC używa zsumowanej wagi spinowego działania klasy, aby duplikaty szwu nie tworzyły niezależnych zmiennych ani nie zmieniały wyniku zależnie od numeracji węzłów. Zapis orbity odtwarza równe wartości na obu stronach każdego szwu.

Pary węzłów, ich translacje, klasy równoważności, komórka P1, materiały oraz RF należą do fingerprintu źródła. Nie dodaje się warunku fazowego: zewnętrzne RF nadal kotwiczy fazę odpowiedzi także dla okresowej komórki. Ta realizacja dotyczy FEM CPU P1 FP64; wymuszony tor GPU oraz FDM nie korzystają z tej numeryki.

Wymuszenie łamie ciągłą symetrię przesunięcia czasu, więc faza orbity jest już wyznaczona przez $\phi_{\rm rf}$: **nie dodajemy warunku fazowego**. Tłumienie i praca RF usuwają całkę energii, więc **nie dodajemy sztucznego tłumienia ani niezależnego więzu amplitudy**. W tej publicznej wersji pole RF jest stałe podczas kontynuacji, a parametrem łuku jest częstotliwość $\omega_{\rm rf}$.


Nodalne wagi spinowego działania $s_j>0$ (jednostka $\mathrm{J\,s}$) są normalizowane jako $w_j=s_j/\sum_\ell s_\ell$. Przy użytej bazie Fouriera $\sqrt2$-normalizowanej metryka współczynników stycznych ma postać

```{math}
:label: eq-driven-frc-pa-metric
\|\delta\mathbf U\|_{\rm PA}^2 =
\sum_{j=1}^{N}w_j\left[
\|\delta\mathbf q_{0,j}\|_2^2+
\sum_{h=1}^{K}\left(
\|\delta\mathbf q_{h,c,j}\|_2^2+
\|\delta\mathbf q_{h,s,j}\|_2^2
\right)\right]
+\left(\frac{\delta\omega}{\omega_{\rm ref}}\right)^2,
\qquad
\omega_{\rm ref}=\max(\omega_0,\omega_1).
```

$w_j$ są dodatnimi nodalnymi wagami FEM wyliczonymi z gęstości spinowego momentu pędu $\mu_0M_s/\gamma_0$ i objętości przypisanej węzłowi. Obie współrzędne styczne są zawarte w każdym $\|\delta\mathbf q\|_2$. $\omega_0,\omega_1$ to częstości dwóch certyfikowanych anchorów gałęzi. Metryka jest bezwymiarowa i służy wyłącznie do orientacji/normalizacji łuku PALC; nie jest fizycznym warunkiem amplitudy.

```{math}
:label: eq-driven-frc-palc
\mathcal F_{\rm 2B}(\mathbf U,\widehat\omega) =
\begin{bmatrix}
\mathbf R_{\rm HB}(\mathbf U,\widehat\omega)\\
\dot{\mathbf U}_0^{\mathsf T}\mathcal M_{\rm PA}(\mathbf U-\mathbf U_0)
+\dot{\widehat\omega}_0(\widehat\omega-\widehat\omega_0)-\Delta s
\end{bmatrix}=\mathbf0,
\qquad \widehat\omega=\omega_{\rm rf}/\omega_{\rm ref}.
```

$\mathcal M_{\rm PA}$ jest metryką powyżej, a $\Delta s$ jest bezwymiarowym krokiem pseudołuku. Rozszerzony układ ma $N_{\rm HB}+1$ równań i niewiadomych. Korektor PALC może przejść przez prosty punkt fold, w którym zwykły sweep częstotliwościowy ma osobliwy jakobian stanu. Kolejność gałęzi zachowuje kolejność kontynuacji; nie sortujemy punktów po częstotliwości. Trójpunktowy bracket lokalnego maksimum lub minimum częstości jest próbkowaną oceną położenia foldoveru, a nie certyfikowanym przedziałem matematycznym ani testem stabilności Floqueta.

Korektor PETSc SNESNEWTONLS wyznacza krok Newtona z residuum pełnej orbity. Jakobian składa centralnymi różnicami i rozwiązuje przez PETSc LU do 128 niewiadomych w domenie skończonej oraz do 256 w komórce periodycznej. Wyższy limit dla komórki periodycznej obejmuje przypadki, w których GMRES bez warunkowania wstępnego na początku rampy RF nie uzyskał kroku Newtona. Większe układy używają macierzowo-wolnego GMRES z wewnętrzną tolerancją względną $10^{-3}$. Niezależne kryteria akceptacji sprawdzają residuum HBM, płaszczyznę PALC i pełne wektorowe residuum LLG.

Gałąź zaczyna się od statycznego stanu przekazanego przez poprzedni etap. Przy pierwszej częstości solver buduje pełnonapędzony anchor, rampując amplitudę RF od zera do jedności; następnie rozwiązuje drugi pełnonapędzony anchor przy drugiej częstości i kontynuuje gałąź PALC. Rampa służy wyłącznie do uzyskania stanu startowego i nie wprowadza dodatkowego parametru gałęzi.

Zapisane wskaźniki pierwszej harmonicznej są wyliczane z równomiernej siatki faz wyjściowych, oddzielnej od siatek projekcji i certyfikacji:

```{math}
:label: eq-driven-frc-published-observables
\begin{aligned}
\mathbf C_{1,j}&=\frac{2}{M_o}\sum_{\ell=0}^{M_o-1}
  \mathbf m_j(\tau_\ell^{(o)})\cos\tau_\ell^{(o)},&
\mathbf S_{1,j}&=\frac{2}{M_o}\sum_{\ell=0}^{M_o-1}
  \mathbf m_j(\tau_\ell^{(o)})\sin\tau_\ell^{(o)},\\
\overline{\mathbf C}_1&=\frac1N\sum_{j=1}^N\mathbf C_{1,j},&
\overline{\mathbf S}_1&=\frac1N\sum_{j=1}^N\mathbf S_{1,j},\\
A_{1,\rm rms}&=\left[\frac1{2N}\sum_{j=1}^N
  \left(\|\mathbf C_{1,j}\|_2^2+\|\mathbf S_{1,j}\|_2^2\right)\right]^{1/2},\\
\mathbf h_{\rm c}^{\rm lab}&=\mathbf h_{\rm c}\cos\phi_{\rm rf}
  +\mathbf h_{\rm s}\sin\phi_{\rm rf},&
\mathbf h_{\rm s}^{\rm lab}&=\mathbf h_{\rm s}\cos\phi_{\rm rf}
  -\mathbf h_{\rm c}\sin\phi_{\rm rf},\\
I_{\rm RF}&=\mathbf h_{\rm c}^{\rm lab}\cdot\overline{\mathbf C}_1
  +\mathbf h_{\rm s}^{\rm lab}\cdot\overline{\mathbf S}_1,&
Q_{\rm RF}&=\mathbf h_{\rm c}^{\rm lab}\cdot\overline{\mathbf S}_1
  -\mathbf h_{\rm s}^{\rm lab}\cdot\overline{\mathbf C}_1,\\
\delta_{\rm lag}&=\operatorname{atan2}(Q_{\rm RF},I_{\rm RF}),&
\tau_\ell^{(o)}&=\frac{2\pi\ell}{M_o}.
\end{aligned}
```

Wielkość $A_{1,\rm rms}$ jest nieważonym po węzłach RMS amplitudy pierwszej harmonicznej. Faza opóźnienia jest obliczana z uśrednionych współczynników Fouriera rzutowanych na laboratoryjne kwadratury RF po uwzględnieniu wspólnej fazy. Nie opisuje stabilności orbit.

(symbols-and-si-units)=
## 3. Symbole i jednostki SI

| Dokładny token LaTeX | Znaczenie | Jednostka SI |
|---|---|---|
| $\Omega_{\rm FM}$ | Domena ferromagnetyczna | $\mathrm{m^3}$ |
| $\mathbf r$ | Położenie przestrzenne | $\mathrm m$ |
| $t$ | Czas laboratoryjny | $\mathrm s$ |
| $\tau$ | Faza orbitalna $\omega_{\rm rf}t$ | $\mathrm{rad}$ |
| $\mathbf m$ | Zredukowana magnetyzacja, $|\mathbf m|=1$ | $1$ |
| $\partial_t\mathbf m$ | Pochodna magnetyzacji po czasie | $\mathrm{s^{-1}}$ |
| $\partial_\tau\mathbf m$ | Pochodna po fazie orbitalnej | $1$ |
| $\mathbf F_{\rm LLG}$ | Jawna prawa strona LLG | $\mathrm{s^{-1}}$ |
| $\mathbf r_j$ | Punktowe residuum równania jawnego węzła $j$ | $\mathrm{s^{-1}}$ |
| $\mathbf R_{G,j}$ | Residuum równania Gilberta węzła $j$ | $\mathrm{s^{-1}}$ |
| $\alpha(\mathbf r),\alpha_j$ | Bezwymiarowe lokalne tłumienie Gilberta | $1$ |
| $\gamma_0$ | Dodatni współczynnik żyromagnetyczny dla pola $H$ | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $M_s$ | Magnetyzacja nasycenia | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\rm eff}$ | Całkowite pole efektywne | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\rm stat}$ | Statyczna składowa pola efektywnego | $\mathrm{A\,m^{-1}}$ |
| $\mathbf h_{\rm c}$ | Wymagany kosinusowy wektor pola RF | $\mathrm{A\,m^{-1}}$ |
| $\mathbf h_{\rm s}$ | Sinusowy wektor pola RF, domyślnie zero | $\mathrm{A\,m^{-1}}$ |
| $h_0$ | Amplituda składowych kołowego napędu | $\mathrm{A\,m^{-1}}$ |
| $\phi_{\rm rf}$ | Faza laboratoryjnego pola RF | $\mathrm{rad}$ |
| $f_{\rm rf}$ | Częstotliwość RF w API | $\mathrm{Hz}$ |
| $\omega_{\rm rf}$ | Częstotliwość kątowa RF, $2\pi f_{\rm rf}$ | $\mathrm{rad\,s^{-1}}$ |
| $\omega_{\rm ref}$ | Większa z częstości dwóch anchorów PALC | $\mathrm{rad\,s^{-1}}$ |
| $\widehat\omega$ | Bezwymiarowa częstość normalizowana | $1$ |
| $K$ | Najwyższa zachowana harmoniczna | $1$ |
| $M_t$ | Liczba równomiernych próbek faz projekcji | $1$ |
| $N$ | Liczba aktywnych węzłów magnetycznych P1 | $1$ |
| $N_{\rm HB}$ | Liczba rzeczywistych współczynników harmonicznych | $1$ |
| $\mathbf q$ | Dwie styczne współrzędne lokalnej mapy sferycznej | $1$ |
| $\mathbf q_j$ | Wektor dwóch współrzędnych mapy węzła $j$ | $1$ |
| $\mathbf q_{0,j}$ | Współczynnik stały współrzędnych węzła $j$ | $1$ |
| $\mathbf q_{h,c,j}$ | Współczynnik kosinusowy harmonicznej $h$ | $1$ |
| $\mathbf q_{h,s,j}$ | Współczynnik sinusowy harmonicznej $h$ | $1$ |
| $\mathbf U$ | Wektor współczynników Fouriera pola $\mathbf q$ | $1$ |
| $\delta\mathbf U$ | Przyrost współczynników Fouriera w metryce PALC | $1$ |
| $\delta\mathbf q_{0,j},\delta\mathbf q_{h,c,j},\delta\mathbf q_{h,s,j}$ | Przyrosty współczynników mapy w metryce PALC | $1$ |
| $\mathbf m_{\rm ref}$ | Kierunek odniesienia sferycznej mapy | $1$ |
| $\mathbf E_j$ | Ortonormalna baza styczna węzła $j$ | $1$ |
| $b_n$ | Funkcja bazowa harmonicznej fazowej | $1$ |
| $\mathbf R_{{\rm HB},j,n}$ | Bezwymiarowe residuum harmoniczne węzła $j$ i trybu $n$ | $1$ |
| $\mathbf J_j$ | Jakobian mapy sferycznej $\partial\mathbf m_j/\partial\mathbf q_j$ | $1$ |
| $s_j$ | Nodalna waga spinowego działania | $\mathrm{J\,s}$ |
| $w_j$ | Znormalizowana waga spinowa $s_j/\sum_\ell s_\ell$ | $1$ |
| $\mathcal M_{\rm PA}$ | Bezwymiarowa metryka pseudołuku | $1$ |
| $\mathcal F_{\rm 2B}$ | Rozszerzony układ residuum HBM i hiperpłaszczyzny PALC | $1$ |
| $\mathbf U_0,\widehat\omega_0$ | Współczynniki i znormalizowana częstotliwość poprzedniego anchoru PALC | $1$ |
| $\Delta s$ | Krok bezwymiarowego pseudołuku | $1$ |
| $\eta_{\rm LLG}$ | Względne residuum pełnego LLG na niezależnej siatce | $1$ |
| $\mathcal T_{\rm val}$ | Gęsta, przesunięta siatka faz niezależnej certyfikacji | $\mathrm{rad}$ |
| $\eta_{\rm proj}$ | Maksymalna bezwzględna składowa bezwymiarowego residuum projekcji | $1$ |
| $H_{\rm ref}$ | Referencyjne pole makrospinowego wzorca do normalizacji częstości | $\mathrm{A\,m^{-1}}$ |
| $A_{1,\rm rms}$ | RMS amplitudy pierwszej harmonicznej odpowiedzi | $1$ |
| $\delta_{\rm lag}$ | Różnica fazowa pierwszej harmonicznej odpowiedzi i RF | $\mathrm{rad}$ |
| $M_o$ | Liczba próbek fazy zapisanych dla orbity | $1$ |
| $\tau_\ell^{(o)}$ | Faza orbitalna próbki wyjściowej $\ell$ | $\mathrm{rad}$ |
| $\mathbf C_{1,j}$ | Kosinusowy wektor współczynnika pierwszej harmonicznej na węźle $j$ | $1$ |
| $\mathbf S_{1,j}$ | Sinusowy wektor współczynnika pierwszej harmonicznej na węźle $j$ | $1$ |
| $\overline{\mathbf C}_1$ | Nieważona średnia $\mathbf C_{1,j}$ po aktywnych węzłach magnetycznych | $1$ |
| $\overline{\mathbf S}_1$ | Nieważona średnia $\mathbf S_{1,j}$ po aktywnych węzłach magnetycznych | $1$ |
| $\mathbf h_{\rm c}^{\rm lab}$ | Kosinusowa kwadratura RF po uwzględnieniu wspólnej fazy | $\mathrm{A\,m^{-1}}$ |
| $\mathbf h_{\rm s}^{\rm lab}$ | Sinusowa kwadratura RF po uwzględnieniu wspólnej fazy | $\mathrm{A\,m^{-1}}$ |
| $I_{\rm RF}$ | Rzut pierwszej harmonicznej na składową w fazie RF | $\mathrm{A\,m^{-1}}$ |
| $Q_{\rm RF}$ | Rzut pierwszej harmonicznej na kwadraturę RF | $\mathrm{A\,m^{-1}}$ |
| $h$ | Rząd dodatniej harmonicznej Fouriera | $1$ |
| $\omega_0,\omega_1$ | Częstości kątowe dwóch certyfikowanych anchorów PALC | $\mathrm{rad\,s^{-1}}$ |
| $\delta\omega$ | Przyrost częstotliwości kątowej w metryce pseudołuku | $\mathrm{rad\,s^{-1}}$ |
| $\dot{\mathbf U}_0,\dot{\widehat\omega}_0$ | Znormalizowana styczna gałęzi w anchorze PALC | $1$ |
| $j$ | Indeks aktywnego węzła magnetycznego | $1$ |
| $n$ | Indeks trybu Fouriera od $0$ do $2K$ | $1$ |
| $\ell$ | Indeks próbki fazowej | $1$ |
| $u$ | Osiowa składowa magnetyzacji makrospinu w układzie obracającym | $1$ |
| $w$ | Częstość znormalizowana $\omega_{\rm rf}/(\gamma_0H_{\rm ref})$ | $1$ |
| $H_{\rm bias}$ | Osiowe pole biasu wzorca makrospinowego | $\mathrm{A\,m^{-1}}$ |
| $H_k$ | Pole anizotropii jednoosiowej wzorca makrospinowego | $\mathrm{A\,m^{-1}}$ |
| $H_z(u)$ | Osiowa składowa pola w układzie obracającym wzorca | $\mathrm{A\,m^{-1}}$ |
| $K_1$ | Gęstość energii anizotropii jednoosiowej | $\mathrm{J\,m^{-3}}$ |
| $\mathbf n_*$ | Stały kierunek magnetyzacji w układzie obracającym | $1$ |
| $R_z$ | Macierz obrotu wokół osi $z$ | $1$ |
| $n_{*,x},n_{*,y},n_{*,z}$ | Składowe $\mathbf n_*$ w rozwiązaniu dokładnego makrospinu | $1$ |
| $G$ | Skalarne równanie dokładnego obracającego się makrospinu | $1$ |
| $\mathbf R_a$ | Rzeczywista translacja pary period-pair komórki źródłowej. | $\mathrm m$ |
| $C(\mathbf 0)$ | Operator rozszerzenia klas P1 periodycznej komórki Gamma do pełnego uporządkowania węzłów. | $1$ |
| $r(i)$ | Indeks reprezentanta węzła $i$ w klasie periodycznej. | $1$ |


(assumptions-and-validity)=
## 4. Założenia i granice ważności

- $M_s(\mathbf r)>0$ jest skończone w aktywnym obszarze, $\alpha(\mathbf r)\ge0$ jest skończone i ma wartość dodatnią co najmniej w jednym magnetycznym węźle. Zmienne RF i parametry materiału są skończone.
- Napęd RF jest przestrzennie jednorodny w tej wersji API. Część statyczna może zawierać tylko energie obsługiwane przez plan FEM. Jawnie certyfikowane pary period-pair P1 są dozwolone dla źródłowej orbity Γ opisanej w §2.3; pozostałe więzy periodyczne oraz frozen spins są niedozwolone. Dodatkowe czasowe pola, anteny, STT/SOT i prądy także są niedozwolone.
- Mapa Lamberta ogranicza pojedynczą kartę współrzędnych warunkiem $\|\mathbf q_j(\tau)\|<2$. Przekroczenie granicy mapy oznacza odrzucenie punktu, nie cichą normalizację ani zmianę fazy.
- Bilans pracy RF i strat Gilberta jest konieczny dla orbity okresowej, ale nie gwarantuje jej jednoznaczności: dla tej samej częstotliwości i pola RF mogą istnieć różne odpowiedzi okresowe o różnych amplitudach. Śledzona gałąź zależy od seedów, punktów startowych i kroku PALC; `fundamental_rms` nie klasyfikuje stabilności.
- Trzy punkty wokół zawracania częstości są numerycznym bracketem folda. Dokładna lokalizacja bifurkacji wymaga osobnego augmentowanego solve; stabilność okresowej orbity wymaga analizy Floqueta, której ten etap nie wykonuje.

(python-api)=
## 5. Python API i wykonywalny przykład

Metoda publiczna jest `study.stages.add_nonlinear_frequency_response`. Parametr `method` jawnie wybiera jedyną obsługiwaną metodę `hbm_s2`; konstruktor ustala `regime=driven_frc`. `study.stages.add_relax` przed etapem FRC dostarcza magnetyzację startową przez zwykły handoff stanów między etapami. Pełny przykład skryptowy jest utrzymywany także w [`examples/fem_driven_frc_foldover.py`](../../examples/fem_driven_frc_foldover.py).

```python
# %% Jawny FEM CPU FP64 i stałe dokładnego wzorca makrospinowego
import math
import fullmag as fm

mu0 = 4.0e-7 * math.pi
gamma0_m_per_a_s = 2.211e5
h_ref = 1.0e5
omega_ref = gamma0_m_per_a_s * h_ref
h_bias = 6.0e4
h_k = 4.0e4
drive = 9.0e2

study = fm.study("fem_driven_frc_exact_rotating_macrospin")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(
    mode="manual",
    size=(20e-9, 20e-9, 20e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=20e-9)

# %% Jednorodny stan, jednoosiowa energia i brak demagnetyzacji
body = study.geometry(
    fm.Box(size=(8e-9, 8e-9, 8e-9), name="macrospin_cube"),
    name="macrospin_cube",
)
body.Ms = 8.0e5
body.Aex = 1.3e-11
body.Ku1 = mu0 * body.Ms * h_k / 2.0
body.anisU = (0.0, 0.0, 1.0)
body.alpha = 0.018
body.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
body.mesh(maximum_element_size=8e-9, order=1)
study.disable_demag()
study.exchange()
study.b_ext(0.0, 0.0, mu0 * h_bias)
study.build_domain_mesh()

# %% Statyczny seed i kołowy laboratoryjny napęd
study.stages.add_relax(
    stage_id="static_seed",
    algorithm="projected_gradient_bb",
    max_steps=1000,
    tolT=1e-8,
)
study.stages.add_nonlinear_frequency_response(
    stage_id="frc_foldover",
    frequency_start_hz=1.05 * omega_ref / (2.0 * math.pi),
    frequency_stop_hz=0.90 * omega_ref / (2.0 * math.pi),
    excitation_field_a_per_m=(drive, 0.0, 0.0),
    excitation_quadrature_field_a_per_m=(0.0, drive, 0.0),
    excitation_phase_rad=0.0,
    continuation=fm.PalcContinuationPolicy(
        initial_arc_step=0.003,
        min_arc_step=1.0e-5,
        max_arc_step=0.003,
        max_steps=650,
        newton_rtol=1.0e-10,
        max_newton_iterations=20,
    ),
    harmonics=1,
    phase_samples=9,
    validation_samples=19,
    output_phase_count=24,
    llg_residual_rtol=1.0e-8,
)
```

| Parametr | Typ | Domyślnie | Jednostka SI | Walidacja | Znaczenie | Obsługa | `ProblemIR` |
|---|---|---|---|---|---|---|---|
| `stage_id` | `str \| None` | automatyczny identyfikator etapu | $1$ | Jeśli podano: niepusty i unikalny w studium | Tożsamość etapu i jego artefaktów | FEM CPU | Metadane etapu |
| `method` | `Literal["hbm_s2"]` | `"hbm_s2"` | $1$ | Jedyna dozwolona wartość to `"hbm_s2"` | Harmonic-balance method w mapie sferycznej | FEM CPU | `study.method` |
| `frequency_start_hz`, `frequency_stop_hz` | `float` | wymagane | $\mathrm{Hz}$ | Skończone, dodatnie, różne; także $2\pi f$ musi być skończone; kolejność wyznacza kierunek gałęzi | Dwa stałoczęstotliwościowe anchory startowe i orientacja śledzenia częstotliwości | FEM CPU | `study.driven_response.{frequency_start_hz,frequency_stop_hz}` |
| `excitation_field_a_per_m` | `tuple[float,float,float]` | wymagane | $\mathrm{A\,m^{-1}}$ | Skończone składowe; razem z wektorem sinusowym pole nie może być zerowe | Kosinusowy wektor pola RF w osiach laboratoryjnych | FEM CPU | `study.driven_response.excitation_field_a_per_m` |
| `excitation_quadrature_field_a_per_m` | `tuple[float,float,float] \| None` | None (normalizowane do (0,0,0)) | $\mathrm{A\,m^{-1}}$ | Skończone składowe | Sinusowy wektor RF; razem z kosinusem definiuje polaryzację | FEM CPU | `study.driven_response.excitation_quadrature_field_a_per_m` |
| `excitation_phase_rad` | `float` | `0.0` | $\mathrm{rad}$ | Skończona wartość | Wspólne przesunięcie fazy obu kwadratur RF | FEM CPU | `study.driven_response.excitation_phase_rad` |
| `continuation` | `fm.PalcContinuationPolicy \| Mapping[str, object] \| None` | `None` (polityka domyślna) | pola zgodnie z wierszami niżej | `0 < min_arc_step <= initial_arc_step <= max_arc_step <= 2`; `max_steps` 1–10000; `newton_rtol` $(0,1)$; iteracje 1–200 | Predyktor-korektor PALC | FEM CPU | `study.driven_response.continuation` |
| `continuation.initial_arc_step`, `min_arc_step`, `max_arc_step` | `float` | `0.01`, `1e-5`, `0.05` | $1$ | Skończone; spełniają wspólny porządek i górny limit 2 | Początkowa, minimalna i maksymalna długość łuku | FEM CPU | `study.driven_response.continuation.*` |
| `continuation.max_steps` | `int` | `160` | $1$ | Liczba całkowita 1–10000 | Górna granica zaakceptowanych kroków kontynuacji | FEM CPU | `study.driven_response.continuation.max_steps` |
| `continuation.newton_rtol` | `float` | `1e-10` | $1$ | Skończone w $(0,1)$ | Względna tolerancja korektora Newtona | FEM CPU | `study.driven_response.continuation.newton_rtol` |
| `continuation.max_newton_iterations` | `int` | `20` | $1$ | Liczba całkowita 1–200 | Limit iteracji korektora | FEM CPU | `study.driven_response.continuation.max_newton_iterations` |
| `harmonics` | `int` | `5` | $1$ | Dodatnia liczba całkowita wspierana przez solver | Najwyższy rząd współczynników harmonicznych | FEM CPU | `study.harmonics` |
| `phase_samples` | `int \| None` | `None` (domyślnie $\max(8K+1,64)$) | $1$ | Jeśli jawne: co najmniej $4K+1$ | Siatka fazowa projekcji harmonicznej | FEM CPU | `study.phase_samples` |
| `validation_samples` | `int \| None` | `None` (domyślnie $2M_t+1$) | $1$ | Jeśli jawne: gęsta niezależna siatka, co najmniej $2M_t+1$ z przesunięciem fazy | Niezależny audyt pełnego LLG | FEM CPU | `study.validation_samples` |
| `output_phase_count` | `int` | `64` | $1$ | Co najmniej $2K+1$ | Liczba faz zapisywanych dla orbity każdego zaakceptowanego punktu | FEM CPU | `study.output_phase_count` |
| `llg_residual_rtol` | `float` | `1e-8` | $1$ | Skończone w $(0,1)$ | Próg certyfikacji względnego pełnego residuum LLG | FEM CPU | `study.llg_residual_rtol` |

Kanoniczny `study` payload FRC w `ProblemIR` ma postać poniżej; wartości liczbowe odpowiadają przykładowemu skryptowi, a kolejność częstotliwości zachowuje kierunek zejścia po gałęzi.

```json
{
  "kind": "nonlinear_dispersion",
  "method": "hbm_s2",
  "regime": "driven_frc",
  "driven_response": {
    "frequency_start_hz": 3694861581.3498964,
    "frequency_stop_hz": 3167024212.585625,
    "excitation_field_a_per_m": [900.0, 0.0, 0.0],
    "excitation_quadrature_field_a_per_m": [0.0, 900.0, 0.0],
    "excitation_phase_rad": 0.0,
    "continuation": {
      "initial_arc_step": 0.003,
      "min_arc_step": 0.00001,
      "max_arc_step": 0.003,
      "max_steps": 650,
      "newton_rtol": 1e-10,
      "max_newton_iterations": 20
    }
  },
  "harmonics": 1,
  "phase_samples": 9,
  "validation_samples": 19,
  "output_phase_count": 24,
  "llg_residual_rtol": 1e-8
}
```

Wymuszenie i kontynuacja są zagnieżdżone pod `driven_response`; wspólne parametry harmonicznych, siatek faz, liczby faz wyjściowych i tolerancji LLG pozostają na poziomie `study`. Pola specyficzne dla 2A (`seed_angle_rad`, `frequency_seed_rad_s`, `action_target_j_s`, `waveguide`) są pomijane. Zwykła walidacja DSL i testy round-trip sprawdzają to mapowanie oraz odrzucenie niewspieranego `method`.

(problem-ir)=
## 6. ProblemIR, walidacja i provenance

`DrivenResponseParametersIR` waliduje skończone i różne dodatnie częstotliwości, skończone kwadratury i fazę RF oraz dopuszczalny zakres polityki PALC. `NonlinearOrbitParametersIR` wymaga `method=hbm_s2` i obecności `driven_response` dokładnie dla `regime=driven_frc`; odrzuca parametry stożka, działania i geometrii fali biegnącej. Planer wymaga FEM CPU, FP64 i P1, co najmniej jednego dodatniego tłumienia Gilberta, poprawnej revisioned period-pair klasyfikacji przy aktywnej komórce periodycznej oraz braku nieobsługiwanych czasowych źródeł, prądów lub momentów. Brak GPU nie powoduje fallbacku do CPU.

Provenance zachowuje `requested_device`, `resolved_backend=fem`, `resolved_device=cpu`, `resolved_precision=double`, metodę, parametry napędu, częstotliwości, fazę, aktywny `stage_id`, próbkowanie faz i residua. `resolved_plan_sha256` jest SHA-256 kanonicznych bajtów planu zapisanego bez zmian w `resolved_fem_orbit_plan.json`. `resolved_physics_sha256` hashuje kanoniczny kontekst zawierający digest planu oraz kosinusową i sinusową kwadraturę RF po zastosowaniu wspólnej fazy; te same 32 bajty trafiają do natywnego fingerprintu fizyki.

Wynik gałęzi jest zapisywany w `nonlinear_frc.zarr`. `points.jsonl` zachowuje kolejność gałęzi, częstość, `cumulative_arclength`, `frequency_direction`, `point_kind`, zaakceptowany krok łuku, oba residua, `fundamental_rms`, średnie współczynniki kosinusowy i sinusowy pierwszej harmonicznej, `phase_lag_rad` i referencję do pola. `frc_manifest.json` zawiera stan runu, `point_count`, `fold_brackets`, maksymalne względne residuum Gilberta, `magnetic_node_count` oraz `nonmagnetic_node_magnetization` o wartości `zero`. Bracket folda zawiera `point_indices`, `arclength_bounds`, `frequency_envelope_hz` i trzy próbki `frequencies_hz`.

Każdy zaakceptowany punkt ma grupę `stages/stage_NNNN_orbit/fields/m` z magnetyzacją w porządku faza–węzeł–XYZ. Zapis obejmuje pełną siatkę FEM: niemagnetyczne węzły mają magnetyzację zero, a `magnetic_node_count` liczy wyłącznie węzły aktywne. `fundamental_rms` liczy RMS czasowy pierwszej harmonicznej na aktywnych węzłach z równą wagą, niezależnie od spinowo ważonej metryki PALC. Średnie współczynniki harmoniczne również używają rzeczywistej maski magnetycznej i równej wagi aktywnych węzłów.

(round-trip-and-failure-semantics)=
## 7. Round-trip, błędy i rozdzielenie intencji od wykonania

Eksport skryptu zachowuje publiczną kolejność `study.stages.add_relax(...)` → `study.stages.add_nonlinear_frequency_response(...)` oraz wszystkie kwadratury RF, fazę, okna częstotliwości, kroki PALC i ustawienia residuum. `requested` oznacza żądanie FEM/CPU lub jawne `auto`; `resolved` jest zawsze FEM CPU FP64. Żądanie GPU, FDM, nieobsługiwanego wejścia albo niewspieranego współczynnika/mesh kończy się walidacją przed solve. Requested intent zachowuje żądany device, również jawne auto; resolved execution zapisuje FEM CPU FP64. Validation errors są raportowane przed solve, a unsupported combinations są odrzucane bez fallbacku.

Brak zbieżności punktu nie jest sukcesem gałęzi. Solver adaptacyjnie zmniejsza krok pseudołuku tylko dla retryable failure i zachowuje ostatni certyfikowany punkt; dojście do `min_arc_step` lub `max_steps` bez jawnego zakończenia daje stan niekompletny. `Cancelled`, `Failed` i `Completed` są rozróżniane w manifeście, a niepotwierdzony punkt nie trafia do `points.jsonl` jako zaakceptowany. Bracket folda nie dowodzi stabilności ani dokładnej lokalizacji bifurkacji.

(discrete-realization)=
## 8. Realizacja czterech torów

| Solver | Urządzenie | Status | Granica realizacji |
|---|---|---|---|
| FEM | CPU | kwalifikacja wzorca w §10.3 | Nodalny FEM P1 FP64 na pełnej geometrii. Natywny korektor HBM-S2 i niezależna certyfikacja LLG. Wzorzec obejmuje wymianę i ma wyłączoną demagnetyzację. |
| FEM | GPU | nieobsługiwane w tym przyroście | Nie ma natywnego solvera Driven-FRC GPU; strict plan odrzuca żądanie urządzenia GPU. |
| FDM | CPU | nieobsługiwane w tym przyroście | Nie ma solvera Driven-FRC FDM; źródła Fouriera lub klasyczny solver odpowiedzi liniowej nie są zamiennikiem HBM. |
| FDM | GPU | nieobsługiwane w tym przyroście | Brak osobnej implementacji, planu i dowodu runtime GPU. |

W FEM CPU pole magnetyzacji jest nodalne P1; aktywne węzły magnetyczne tworzą niewiadome $\mathbf U$, a pole statyczne jest liczone dla zrekonstruowanej magnetyzacji każdej próbki fazowej. Współczynniki materiałowe i tłumienie pozostają lokalne w siatce. Faza RF jest wspólna dla całej dziedziny w obecnej wersji.

(implementation-mapping)=
## 9. Mapowanie do kodu

| Element kontraktu | Ścieżka + symbol | Odpowiedzialność |
|---|---|---|
| Publiczny konstruktor etapu | packages/fullmag-py/src/fullmag/world.py + add_nonlinear_frequency_response | Wybór metody hbm_s2, argumenty RF i parametry HBM |
| Domyślna polityka PALC | packages/fullmag-py/src/fullmag/model/study.py + PalcContinuationPolicy | Sześć parametrów kontynuacji i walidacja zakresów |
| Python → stage payload | packages/fullmag-py/src/fullmag/model/study.py + NonlinearFrequencyResponseStageSpec | Nested driven_response oraz pola wspólne etapu |
| Materializacja payloadu CLI | crates/fullmag-application/src/script_stage_materialization.rs + parse_nonlinear_orbit_payload | Walidacja pól Driven-FRC i odrzucenie pól 2A |
| Planner i żądany/rozwiązany tor | crates/fullmag-plan/src/lib.rs + plan | Fail-closed FEM CPU FP64 P1 bez cichego fallbacku |
| Residuum Gilberta i AFT | backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp + evaluate_harmonic_balance | Pełne LLG, jakobian mapy, dzielenie przez częstość i rzut harmoniczny |
| Niezależny certyfikat | backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp + certify_dense_full_gilbert | Gęsta siatka przesunięta o 0.37 komórki i skala max(omega, gamma0 * max_norm(H_eff)) |
| PALC i śledzenie gałęzi | backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.hpp + correct_driven_orbit_palc, continue_driven_orbit_branch | Spin-action weights wyłącznie w metryce łuku, rampowanie napędu i fold brackets |
| Sferyczny chart i baza Fouriera | backends/fem/cpu/frequency_domain/nonlinear/conservative_orbit.cpp + map_to_sphere, make_fourier_basis | Mapa Lamberta i wspólna baza Fourier 2A/2B |
| Natywna granica C ABI | backends/fem/src/frequency_domain/driven_orbit_abi.cpp + fullmag_fem_backend_trace_driven_orbit_v1 | Fingerprint 32 B, callback zaakceptowanego punktu i orbitę pełnej siatki |
| Runner i publikacja gałęzi | crates/fullmag-runner/src/driven_frc.rs + run_driven_frc, publish_point | Punkty, fold manifest, plan/physics fingerprints i Zarr |
| Obserwable odpowiedzi | crates/fullmag-runner/src/driven_frc.rs + fundamental | RMS po aktywnych węzłach i lag względem laboratoryjnego RF |
| Przykład FEM CPU | examples/fem_driven_frc_foldover.py + study | Sześcian P1/Tet, statyczny seed, jawnie wyłączony demag i kołowy RF |

(validation)=
## 10. Walidacja i dowody

### 10.1. Dokładny wzorzec kołowego makrospinu

Dla jednorodnego makrospinu z $H_{\rm bias}=60\,\mathrm{kA\,m^{-1}}$, osiowym polem anizotropii $H_k=40\,\mathrm{kA\,m^{-1}}$, $M_s=8\times10^5\,\mathrm{A\,m^{-1}}$, $\alpha=0.018$, kołowym napędem $h=900\,\mathrm{A\,m^{-1}}$ oraz $\gamma_0=2.211\times10^5\,\mathrm{m\,A^{-1}\,s^{-1}}$ definiujemy $H_{\rm ref}=10^5\,\mathrm{A\,m^{-1}}$ i $w=\omega_{\rm rf}/(\gamma_0H_{\rm ref})$. Dla jednoosiowej energii $K_1=\mu_0M_sH_k/2$ pole w układzie obracającym ma postać $H_z(u)=H_{\rm bias}+H_ku$. Zredukowana składowa osiowa stałego wektora $\mathbf n_*$ jest $u=n_{*,z}$ i spełnia dokładne równanie Gilberta:

```{math}
:label: eq-driven-frc-macrospin-oracle
G(u,w)=(1-u^2)\left[(0.6+0.4u-w)^2+\alpha^2w^2u^2\right]-0.009^2u^2=0.
```

Z niego wynikają

```{math}
:label: eq-driven-frc-macrospin-state
n_{*,x}=\frac{(1-u^2)(0.6+0.4u-w)}{0.009u},
\qquad
n_{*,y}=-\frac{\alpha w(1-u^2)}{0.009},
\qquad
n_{*,z}=u,
\qquad
\mathbf m(t)=R_z(\omega_{\rm rf}t)\mathbf n_*.
```

Jest to dokładne rozwiązanie laboratoryjne $\mathbf m(t)$ pełnego, tłumionego LLG z więzem $|\mathbf m|=1$, bez linearyzacji małego kąta. Jednorodność stanu czyni pole wymiany zerowym, a brak demagnetyzacji usuwa pole kształtu z oracle. Współistnienie wielu rozwiązań tego samego równania przy danej częstości i napędzie pokazuje, że bilans mocy nie wyznacza globalnie jednej amplitudy. Kontynuacja wybiera gałąź przez jej stan i kierunek przejścia.

| Fold analityczny | $w$ | $\omega$ ($\mathrm{rad\,s^{-1}}$) | $f$ ($\mathrm{Hz}$) | $u=n_{*,z}$ | $\sqrt{1-u^2}$ |
|---|---:|---:|---:|---:|---:|
| Minimum częstotliwości | $0.9376059245790054$ | $2.072109093319602\times10^{10}$ | $3.299356294450491\times10^9$ | $0.8479420250$ | $0.530089$ |
| Maksimum częstotliwości | $0.9581605463841563$ | $2.1175348075089855\times10^{10}$ | $3.371686277714328\times10^9$ | $0.9543639578$ | $0.298646$ |

Przykład przechodzi od $w=1.05$ do $w=0.90$ i używa $K=1$, co jest wystarczające dla dokładnej orbity jednostajnie obracającego się makrospinu. Projekcja z $M_t=9$ spełnia $M_t\ge4K+1$; niezależna certyfikacja używa 19 faz, przesuniętych o $0.37$ komórki.

### 10.2. Bramki

| Bramka | Oczekiwany dowód | Stan |
|---|---|---|
| Parser przykładu | Pełny plik `examples/fem_driven_frc_foldover.py` parsuje jako Python i ma `# %%` w kolejności wykonania | Przykład z trzema komórkami wykonany przez pakiet zarządzanej grupy Docker |
| ProblemIR | Publiczny konstruktor mapuje pola RF do nested `driven_response`, wspólne parametry pozostają w `study`, pola 2A są pomijane | 130 testów Pythona, 101 podtestów i 3 testy Rust. Parser, planer i wykonanie potwierdzone także w przebiegu CLI |
| Oracle makrospinowy | Analityczne równanie, stan obracający i foldy są podane w §10.1 | CTest 4/4. Dwa testy 2B sprawdzają oba zagięcia. Test ABI używa pola FEM z wymianą na tetraedrze. Niezależne porównanie końcowego Zarr w §10.3 |
| Foldover | PALC śledzi gałąź i zachowuje trójpunktowe bracket-y w `frc_manifest.json` | CLI zapisał 492 certyfikowane orbity i dwa trójpunktowe przedziały zagięć. Niezależny audyt w §10.3 |
| Cztery tory | Planner fail-closed dla FEM GPU i FDM CPU/GPU; FEM CPU jest jawnym resolved targetem | Planner widoczny w źródłach; pozostałe lane'y niekwalifikowane |

### 10.3. Wyniki

Przykład przeszedł przez publiczny Python DSL, materializację CLI i solver FEM CPU P1 w podwójnej precyzji. Siatka miała 28 węzłów, w tym 14 magnetycznych, oraz 96 tetraedrów, w tym 24 magnetyczne. Wymiana była aktywna, demagnetyzacja wyłączona, a tłumienie Gilberta wynosiło $0{,}018$. PALC zapisał 492 zaakceptowane punkty po 24 fazy w każdym i przekroczył zadany próg $0{,}90\,\gamma_0 H_{\rm ref}/(2\pi)$. Ostatnia częstotliwość wyniosła $3{,}164854086$ GHz.

| Zagięcie w kolejności PALC | Punkt zwrotny FEM [GHz] | Dokładny wzorzec [GHz] | Błąd względny |
|---|---:|---:|---:|
| Minimum częstotliwości | 3,299357474 | 3,299356294 | $3{,}58\times10^{-7}$ |
| Maksimum częstotliwości | 3,371684213 | 3,371686278 | $6{,}12\times10^{-7}$ |

Maksimum natywnego residuum Gilberta wyniosło $3{,}53\times10^{-14}$ przy progu $10^{-8}$. Niezależny test odczytał wszystkie klatki z Zarr, wyznaczył pochodną fazową przez FFT i odtworzył jawną prawą stronę pełnego LLG dla pola wzorca. Największy błąd względny w normie $L^2$, skalowany większą z norm prędkości i prawej strony, wyniósł $2{,}17\times10^{-13}$. Maksymalne odchylenie $|\|\mathbf m\|_2-1|$ wyniosło $1{,}11\times10^{-16}$. Audyt potwierdził też maskę magnetyczną, amplitudy RMS i SHA-256 rozwiązanego planu.

W komórce periodycznej w osi $x$ redukcja 30 aktywnych węzłów do 25 klas dała
150 niewiadomych HBM przy $K=1$. Zarządzany FEM CPU FP64 zapisał 492 punkty
gałęzi. PALC przeszedł minimum 3,299357 GHz i maksimum 3,371684 GHz.
Maksymalne względne residuum pełnego LLG wyniosło $3{,}81\times10^{-14}$.
[Przykład 2B i dalsza analiza stabilności](../../examples/validation/fem_forced_2b_periodic_q.py).

(limitations)=
## 11. Ograniczenia i prace odroczone

- Brak wielopasmowego lub lokalnego RF; publiczne kwadratury są przestrzennie jednorodne.
- Brak automatycznej klasyfikacji stabilności odpowiedzi okresowej; potrzebny jest odrębny solve Floqueta.
- Brak kontynuacji po amplitudzie pola RF w obecnej publicznej sygnaturze; częstotliwość jest parametrem gałęzi.
- Siatka harmoniczna nie gwarantuje jakości przez sam warunek $M_t\ge4K+1$. Należy zmieniać $K$, próbki projekcji i gęstą siatkę walidacji osobno.
- Oddzielna kwalifikacja periodycznej orbity źródłowej z §2.3 używa przypadku z [noty Bloch–Floqueta](0844-fem-periodic-orbit-floquet-stability.md).
- Wynik FEM CPU nie kwalifikuje żadnego toru GPU ani FDM. Brak dowodu z managed runtime oznacza `NOT VERIFIED`.

(scientific-bibliography)=
## 12. Bibliografia naukowa

- K. I. Dickson, C. T. Kelley, I. C. F. Ipsen, I. G. Kevrekidis, *Condition Estimates for Pseudo-Arclength Continuation* (2006), [arXiv:math/0603716](https://arxiv.org/abs/math/0603716). Analiza uwarunkowania układu PALC w punktach regularnych i prostych foldów.
- Y. Li i in., *Nutation spectroscopy of a nanomagnet driven into deeply nonlinear ferromagnetic resonance*, *Physical Review X* **9**, 041036 (2019), [arXiv:1903.05411](https://arxiv.org/abs/1903.05411), [doi:10.1103/PhysRevX.9.041036](https://doi.org/10.1103/PhysRevX.9.041036). Doświadczenie i model nieliniowego, polowo wymuszonego rezonansu nanomagnesu; nie jest walidacją implementacji Fullmaga.
- `docs/nonlinear-spinwave-eigensolver-2026-12-10/02-pelna-dokumentacja-fizyczna-i-wyprowadzenia-rownan.md`, §1.1, §3.2–3.3.2: kontrakt SI LLG, harmonic balance, de-aliasing i rozdzielenie reżimu Driven-FRC.

(source-code-index)=
## 13. Indeks kodu i dowodów

| Twierdzenie | Ścieżka + symbol | Odpowiedzialność | Tor | Dowód |
|---|---|---|---|---|
| Public Python entry point | packages/fullmag-py/src/fullmag/world.py + add_nonlinear_frequency_response | Public method and defaults for the driven frequency-response stage. | API | source-visible |
| Continuation policy defaults | packages/fullmag-py/src/fullmag/model/study.py + class PalcContinuationPolicy | Continuation defaults and validation ranges. | API | source-visible |
| Script export round-trip coverage | packages/fullmag-py/tests/test_nonlinear_dispersion_stage.py + test_forced_frequency_response_round_trips_through_both_script_exports | Public script export round-trip coverage. | API | test source present |
| Sine-only RF validation | packages/fullmag-py/tests/test_nonlinear_dispersion_stage.py + test_forced_frequency_response_accepts_sine_only_excitation | Quadrature validation permits a sine-only nonzero RF field. | API | test source present |
| Driven response IR fields | crates/fullmag-ir/src/study.rs + DrivenResponseParametersIR | Nested drive fields and continuation policy in ProblemIR. | IR | source-visible |
| Shared nonlinear orbit IR variant | crates/fullmag-ir/src/study.rs + NonlinearOrbitParametersIR | Method, regime, and shared harmonic-orbit controls. | IR | source-visible |
| CLI stage materialization | crates/fullmag-application/src/script_stage_materialization.rs + parse_nonlinear_orbit_payload | Materializes the authorized driven_response stage payload and rejects incompatible fields. | CLI | source-visible |
| Resolved execution planning | crates/fullmag-plan/src/lib.rs + plan | Resolves supported FEM CPU execution and rejects unsupported combinations. | Planner | source-visible |
| Harmonic-balance residual | backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp + evaluate_harmonic_balance | Projects the full Gilbert residual through the spherical chart in the real Fourier basis. | FEM CPU | managed native contract tests passed |
| Independent full LLG certificate | backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp + certify_dense_full_gilbert | Independently certifies the full vector LLG residual on a shifted phase grid. | FEM CPU | CTest i niezależny audyt publikacji w §10.3 |
| Pseudo-arclength corrector | backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.hpp + correct_driven_orbit_palc | Corrects the branch with the spin-action-weighted arclength metric. | FEM CPU | managed native contract tests passed |
| Branch startup and continuation | backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.hpp + continue_driven_orbit_branch | Ramps RF to construct anchors and follows the oriented branch through folds. | FEM CPU | managed native contract tests passed |
| Unit-sphere chart | backends/fem/cpu/frequency_domain/nonlinear/conservative_orbit.cpp + map_to_sphere | Maps two tangent coordinates to the unit sphere. | FEM CPU | source-visible |
| Branch execution and publication | crates/fullmag-runner/src/driven_frc.rs + run_driven_frc | Runs the branch and writes point, manifest, and Zarr publication. | FEM CPU | kwalifikacja CLI i publikacji Zarr w §10.3 |
| Native FEM binding | crates/fullmag-runner/src/native_fem/driven_frc.rs + trace_driven_frc | Passes FEM orbit inputs and RF quadratures to the native ABI. | FEM CPU | source-visible |
| First-harmonic observables | crates/fullmag-runner/src/driven_frc.rs + fundamental | Computes equal-active-node first-harmonic RMS and lab-frame RF phase lag. | FEM CPU | source-visible |
| Native C ABI entry point | backends/fem/src/frequency_domain/driven_orbit_abi.cpp + fullmag_fem_backend_trace_driven_orbit_v1 | Native ABI entry point for the branch callback and physics fingerprint. | FEM CPU | managed ABI contract passed |
| Periodic source-cell reduction | backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp + prepare_driven | Reduces revisioned period-pair classes at Gamma and accumulates their spin-action weights. | FEM CPU | managed FEM CPU periodic exchange benchmark verified |
| Exact macrospin fold contract | backends/fem/tests/frequency_domain/driven_orbit_contract.cpp + branch_crosses_both_exact_frequency_folds | Checks the exact rotating macrospin branch and both frequency folds. | FEM CPU | managed CTest passed |
| FEM field callback ABI contract | backends/fem/tests/frequency_domain/driven_orbit_abi_contract.cpp + main | Checks the C ABI using the FEM field callback on a tetrahedral mesh. | FEM CPU | managed CTest passed |
