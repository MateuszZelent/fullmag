# Autonomiczne orbity STNO/SHNO przy sterowaniu gęstością prądu — referencyjny solver CPU

- Status: wewnętrzny wzorzec numeryczny CPU; brak kwalifikacji produkcyjnego backendu.
- Właściciel kontraktu: dynamika magnetyzacji, autonomiczny reżim cyklu granicznego Tier 2C.
- Podstawa planu: docs/nonlinear-spinwave-eigensolver-2026-12-10/02-pelna-dokumentacja-fizyczna-i-wyprowadzenia-rownan.md, §3.5; architektura: docs/nonlinear-spinwave-eigensolver-2026-12-10/00-README-architektura-i-mapa-dokumentacji.md.
- Powiązane: [0842 — zachowawcze nieliniowe mody własne](0842-conservative-nonlinear-spin-wave-eigenmodes.md), [0843 — wymuszona odpowiedź FRC](0843-driven-nonlinear-frequency-response-frc.md), [konwencje LLG](llg_conventions.md), [jednostki](units.md).

(problem-statement)=
## 1. Domena fizyczna i cel

Reżim 2C szuka autonomicznej, okresowej orbity magnetyzacji podtrzymywanej przez stały prąd spinowo spolaryzowany i równoważonej tłumieniem Gilberta. Dla każdej kotwicy zadana jest podpisana gęstość prądu stałego $J_{\rm dc}$; kształt orbity, jej amplituda i częstość kątowa $\omega$ są niewiadomymi. Faza czasowa jest symetrią rozwiązania, dlatego układ zawiera jeden warunek fazowy. Nie ma pola RF, więzu działania ani zadanego więzu amplitudy.

Nowy moduł <code>packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py</code> dostarcza gęsty, niezależny wzorzec NumPy/SciPy dla małych układów. Przyjmuje callback pola statycznego i callback bezpośredniego momentu, mapuje orbitę dokładnie na $(S^2)^N$, rozwiązuje harmonic balance, a następnie certyfikuje pełną jawną LLGS poza węzłami projekcji i bilans mocy. Dwa kotwiczące cykle obliczane są osobnymi rozwiązaniami przy dwóch wartościach $J_{\rm dc}$; ich fazy są wyrównywane przed kontynuacją pseudołukową (PALC). Ten wzorzec nie jest jeszcze solverem FEM/FDM ani publicznym etapem symulacji.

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
D&=\frac{J_{\rm dc}\hbar\gamma_0}{e\mu_0 M_s t_{\rm F}}
  \frac{g+\alpha\epsilon'}{1+\alpha^2},
\qquad
F=\frac{J_{\rm dc}\hbar\gamma_0}{e\mu_0 M_s t_{\rm F}}
  \frac{\epsilon'-\alpha g}{1+\alpha^2},\\
g&=\frac{P\lambda^2}{(\lambda^2+1)+(\lambda^2-1)\mathbf m\cdot\mathbf p}.
\end{aligned}
```

$J_{\rm dc}$ jest podpisany zgodnie z konwencją osi stosowaną przez wywołującego; callback nie bierze wartości bezwzględnej i nie odwraca jej po cichu. Helper <code>SlonczewskiCPP</code> realizuje tę postać v2 z jednolitym albo lokalnym $M_s$, parametrami $t_{\rm F},\mathbf p,P,\lambda,\epsilon'$ oraz profilem <code>drive_weights</code>, który mnoży $J_{\rm dc}$ element po elemencie bez renormalizacji. Wagi są bezwymiarowe, należą do $[0,1]$ i co najmniej jedna jest aktywna. Dla SHNO callback <code>SpinHallSOT</code> stosuje jawny moment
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

Każdy wynik jest ponownie sprawdzany na niezależnej, przesuniętej siatce faz walidacyjnych. Weryfikowane jest pełne, trójskładowe równanie LLGS, a nie wyłącznie projekcja zachowanych harmonicznych:
$\eta_{\rm LLGS}=\|\omega\partial_\tau\mathbf m-\mathbf F_{\rm LLGS}\|_w/
\max(\|\omega\partial_\tau\mathbf m\|_w,\|\mathbf F_{\rm LLGS}\|_w)$.
Rozbieżność wskazuje na niewystarczającą liczbę harmonicznych, rozdzielczość fazy, problem z callbackiem albo brak zbieżnej orbity.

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
| $\eta_{\rm LLGS}$ | Względny pełny residuum LLGS poza siatką projekcji | $1$ |
| $V_i$ | Objętość magnetyczna przypisana spinowi $i$ | $\mathrm{m^3}$ |
| $M_{s,i}$ | Magnetyzacja nasycenia spinu $i$ | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $P_G$ | Ujemna średnia moc pracy tłumienia | $\mathrm W$ |
| $P_J$ | Podpisana średnia moc pracy bezpośredniego momentu | $\mathrm W$ |
| $\epsilon_P$ | Względna niezgodność średniego bilansu mocy | $1$ |
| $\hbar$ | Zredukowana stała Plancka | $\mathrm{J\,s}$ |
| $e$ | Dodatnia wartość ładunku elementarnego | $\mathrm C$ |
| $P$ | Efektywność polaryzacji CPP | $1$ |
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

(assumptions-and-validity)=
## 4. Założenia i granice ważności

- $\alpha_i>0$ dla każdego aktywnego spinu, a $J_{\rm dc}\ne0$ dla każdej kotwicy. Pole jest statyczne; w tym reżimie nie ma RF ani czasowej fazy napędu.
- Efektywne pole zakłada się statyczne, deterministyczne i pochodzące z energii swobodnej, aby interpretacja $P_G+P_J=0$ była bilansem energii cyklu. Oba callbacki dostają fazę i mogą zależeć od niej; solver nie sprawdza niezależności od fazy, determinizmu ani pochodzenia energetycznego pola. Jawna praca pola zależnego od fazy nie jest osobnym składnikiem raportowanego bilansu.
- Mapa Lamberta pokrywa całą sferę poza antypodem wybranego $\mathbf m_{\rm ref}$. Próba osiągnięcia $\|\mathbf q\|\ge2$ przerywa korektor z błędem mapy; należy wtedy zmienić biegun i ponownie rozwiązać, nie zaciskać promienia.
- Python/SciPy używa gęstego korektora Newtona z centralnym różnicowaniem, sondami adaptowanymi do granicy wykresu i backtrackingiem odrzucającym kroki poza mapą Lamberta; przeznaczenie ogranicza się do testów makrospinowych i małych układów. Nie ma twierdzenia o skalowalności do rzeczywistego STNO 3D.
- Pełny LLGS i bilans mocy nie klasyfikują stabilności cyklu. Bez obliczenia mnożników Floqueta wynik nie jest dowodem stabilnego generatora.
- Zbieżność trzeba sprawdzić względem $K$, $M_t$ i osobnej siatki walidacyjnej. Warunek gcd odrzuca niefundamentalny okres reprezentowany przez podharmoniczne współczynniki, ale nie dowodzi kompletności wszystkich gałęzi.

(python-api)=
## 5. Referencyjne API Python i wykonywalny wzorzec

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
| <code>SlonczewskiCPP.polarization_efficiency</code> | float | required | $1$ | Dodatnia, skończona wartość. | Efektywność $P$ w kątkowej funkcji Slonczewskiego. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SlonczewskiCPP.lambda_</code> | float | required | $1$ | Dodatnia, skończona wartość. | Parametr asymetrii $\lambda$. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SlonczewskiCPP.epsilon_prime</code> | float | 0.0 | $1$ | Skończona wartość. | Składnik field-like $\epsilon'$. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
| <code>SlonczewskiCPP.degree</code> | float | 1.0 | $1$ | Dodatnia, skończona wartość. | Mnożnik stopnia sprawności Slonczewskiego. | NumPy/SciPy reference CPU only; production FEM/FDM/GPU unsupported. | None: offline analysis API, no simulation IR. |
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

Poniższy skrypt sam tworzy skośny seed stożkowy i sprawdza autonomiczną kotwicę przy analitycznym prądzie progowym. Jest to przykład testowy solvera offline, a nie skrypt publicznego Fullmag study-stage API; obecny planner nie udostępnia reżimu 2C.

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
### 5.1. ProblemIR, walidacja i provenance

Funkcje tego modułu nie obniżają obiektu symulacji: są offline analizą NumPy/SciPy przyjmującą gotowe tablice, callbacki i parametry kotwic. Nie istnieje kanoniczne ProblemIR, eksport skryptu ani planner/resolved-execution record dla tego API. Nie należy przedstawiać tych argumentów jako publicznych pól ProblemIR ani tworzyć pozornego JSON-u IR. W tej funkcji nie ma pól requested intent ani resolved execution. Integracja z pełnym API będzie wymagała odrębnego projektu IR, normalizacji podpisanego prądu, reguł zgodności backendów, runtime stage i provenance.

(round-trip-and-failure-semantics)=
### 5.2. Round-trip i błędy

Tablice i skalarne wejścia są walidowane przed korektorem. Validation errors obejmują niepoprawny kształt, niejednostkową magnetyzację, $\alpha\le0$, $J=0$, nieprawidłowy seed, osobliwy biegun wykresu, brak zbieżności HB, zbyt duży pełny residuum albo brak bilansu mocy i kończą się wyjątkiem. Unsupported combinations to każde żądanie produkcyjnego FDM/FEM CPU/GPU, ponieważ ten moduł nie jest stage'em ani backendem. Korektor nie zwraca niecertyfikowanego cyklu jako sukcesu. Round-trip skryptu nie ma zastosowania, dopóki funkcje pozostają prywatnym interfejsem referencyjnym.

## 6. Macierz realizacji i granica backendu

(discrete-realization)=

| Tor | Status | Granica dowodu |
|---|---|---|
| FEM CPU | Nieobsługiwany jako produkcyjny stage 2C | Pythonowy callback nie uruchamia FEM. Istniejące native FEM CPU momenty CPP/SOT są osobnymi kernelami; obecny solver 2B rozwiązuje inne równanie napędzane RF. |
| FEM GPU | Nieobsługiwany | Brak implementacji solvera 2C i dowodu runtime GPU. |
| FDM CPU | Nieobsługiwany | Brak solvera harmonic balance 2C w runtime FDM. |
| FDM GPU | Nieobsługiwany | Brak solvera 2C i kwalifikacji urządzeniowej. |

Wzorzec CPU używa gęstego, własnego korektora Newtona z centralnym jakobianem i line search, równomiernej siatki faz oraz dokładnego punktowego callbacku. Nie współdzieli natywnej macierzy PETSc 2B ani nie dowodzi równoważności FEM, FDM, GPU i CPU produkcyjnego.

## 7. Implementacja i mapa źródeł

(implementation-mapping)=

Definicje stabilnych symboli, równań, parametrów i źródeł znajdują się w sąsiednim pliku <code>0849-autonomous-stno-shno-current-branch.source-map.json</code>. Indeks mapuje jawne LLGS do <code>_gilbert_rhs</code>, geometrię sferyczną do <code>_chart_differential</code>, residual harmonic balance do <code>_harmonic_residual</code>, weryfikację mocy i pełnego wektora do <code>_certify_orbit</code>, a tor PALC do <code>continue_autonomous_current_branch</code>. Granice bazowego kontraktu CPP są wskazane przez rzeczywisty kernel <code>add_slonczewski_stt_rhs_aos</code>; testy modułu są niezależnymi testami referencyjnymi, a nie testami native runtime.

## 8. Walidacja i dowody

(validation)=

### 8.1. Analityczna kotwica makrospinowa

Dla $\mathbf H_{\rm eff}=(H_0+H_2m_z)\hat{\mathbf z}$, $\alpha=0.018$, CPP z $\mathbf p=-\hat{\mathbf z}$, $P=0.4$, $\lambda=2$, $\epsilon'=0$, $t_{\rm F}=2\,\mathrm{nm}$, $M_s=800\,\mathrm{kA\,m^{-1}}$ i $\theta=30^\circ$ prąd przeciwdziałający tłumieniu wynika bezpośrednio z zerowego średniego dryfu promieniowego. Spodziewana częstość jest $\omega=\gamma_0(H_0+H_2\cos\theta)$. Test sprawdza znak i wartość $J$, częstość, jednostkowość magnetyzacji, pełny residuum poza siatką projekcji i $P_G+P_J=0$.

### 8.2. Kontynuacja i fold prądu

Pierwszy przebieg kontynuuje kilka punktów w obszarze, w którym prąd i amplituda rosną monotonicznie. Drugi fixture ma osiowe zachowawcze pole $\mathbf H=(H_0+H_2m_z+H_4m_z^2)\hat{\mathbf z}$ z CPP i dwie osobne kotwice po przeciwnych stronach ekstremum relacji $J_{\rm dc}(\theta)$. Zmiana znaku lokalnego przyrostu podpisanego prądu przy zachowanej kolejności PALC demonstruje przejście przez fold bez narzucania amplitudy.

### 8.3. Przykład P1 z wymianą i niezależnym domknięciem

Wykonywalny przykład <code>examples/validation/fem_autonomous_2c_p1_cpu_reference.py</code> składa operator wymiany P1 na pięciu węzłach i dwóch tetraedrach, dodaje lekko niejednorodne pole osiowe, rozwiązuje 2C z callbackiem CPP, a potem niezależnie integruje jawny LLGS metodą DOP853 przez jeden okres. Dla aktualnego fixture wynik ma $\omega=2.09237449374958\times10^{10}\,\mathrm{rad\,s^{-1}}$, względne LLGS $6.12\times10^{-13}$, względny bilans mocy $6.23\times10^{-13}$, błąd domknięcia względem orbity $1.45\times10^{-12}$ oraz przestrzenne zróżnicowanie magnetyzacji $3.32\times10^{-4}$. To niezależny Pythonowy operator P1 CPU, a nie uruchomienie native FEM.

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

Wyniki testów NumPy/SciPy świadczą o referencyjnych przypadkach makrospinowych, przykładzie P1 i równaniach obsługiwanych przez callback. Nie testują publicznego skryptu Fullmag, planner/IR, zapisu Zarr, natywnego FEM, FDM, GPU ani stabilności Floqueta. Kwalifikacja tych ścieżek pozostaje otwarta.

## 9. Ograniczenia i prace odroczone

(limitations)=

- Solver jest gęstym wzorcem CPU dla małych $N_{\rm HB}$; nie ma JFNK, preconditionera FEM ani wysokowydajnego rozkładu pól.
- Odpowiedzialność za fizycznie spójny statyczny callback pola i poprawnie Gilbert-converted callback momentu pozostaje przy wywołującym.
- Użycie osiowego callbacku bez demagnetyzacji pozwala dokładnie sprawdzić znaki i skalowanie, ale nie odtwarza kontaktowej geometrii SHNO, lokalizacji momentu, krawędzi ani sprzężenia niejednorodnych modów.
- Wykonano certyfikat orbity i mocy, lecz brak mnożników Floqueta, klasyfikacji bifurkacji, analizy szumu i mapy obszaru przyciągania; nie deklaruje się stabilności.
- Brak mapowania na ProblemIR, DSL, CLI, runtime, provenance i cztery produkcyjne backendy. Ta strona jest dokumentacją kontraktu i dowodu CPU wzorca, nie deklaracją gotowości produktu.

## 10. Bibliografia naukowa

(scientific-bibliography)=

1. J. C. Slonczewski, “Current-driven excitation of magnetic multilayers,” *Journal of Magnetism and Magnetic Materials* **159**, L1–L7 (1996), [doi:10.1016/0304-8853(96)00062-5](https://doi.org/10.1016/0304-8853(96)00062-5).
2. Z. Z. Sun, “Spin-current interaction with a monodomain magnetic body: A model study,” *Physical Review B* **62**, 570–578 (2000), [doi:10.1103/PhysRevB.62.570](https://doi.org/10.1103/PhysRevB.62.570).
3. A. N. Slavin and V. S. Tiberkevich, “Nonlinear auto-oscillator theory of microwave generation by spin-polarized current,” *IEEE Transactions on Magnetics* **45**, 1875–1918 (2009), [doi:10.1109/TMAG.2008.2010737](https://doi.org/10.1109/TMAG.2008.2010737).
4. J. C. Gilbert, “A phenomenological theory of damping in ferromagnetic materials,” *IEEE Transactions on Magnetics* **40**, 3443–3449 (2004), [doi:10.1109/TMAG.2004.836740](https://doi.org/10.1109/TMAG.2004.836740).

## 11. Indeks kodu i dowodów

(source-code-index)=

| Twierdzenie | Ścieżka + symbol | Odpowiedzialność | Tor | Dowód |
|---|---|---|---|---|
| Jawna trójskładowa prawa strona LLGS | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _gilbert_rhs | Zwraca jawne LLG, alpha i callback momentu bez projekcji radialnej. | Referencja Python CPU | oracle i certyfikat orbity |
| Dokładny chart $S^2$ i jego różniczka | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _chart_differential | Mapa Lamberta i analityczny jakobian. | Referencja Python CPU | test normy i residuum |
| Residuum HB przy stałym prądzie | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _harmonic_residual | Rzutuje jawne LLGS do rzeczywistej bazy Fouriera. | Referencja Python CPU | oracle i sweep |
| Niezależny pełny residuum LLGS, styczność momentu i bilans mocy | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _certify_orbit | Sprawdza nieprojektowaną trójskładową prawą stronę, radialny udział callbacku momentu, fundamentalny okres i $P_G+P_J$. | Referencja Python CPU | negatywny radial-torque test, oracle i fold |
| Odrzucenie radialnego momentu | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_certificate_rejects_radial_component_at_tiny_spin_volume_weight | Odrzuca radialny składnik w spinie o małej wadze MsV. | NumPy/SciPy CPU | regresja negatywna P1.4 |
| Spójność materiału Ms | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_builtin_cpp_and_sot_reject_saturation_magnetization_mismatch | Odrzuca rozbieżne Ms helpera CPP/SOT i bilansu solvera. | NumPy/SciPy CPU | negatywny CPP/SOT |
| Żądana tolerancja bilansu mocy | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_power_tolerance_drives_the_cpp_corrector_to_requested_1e_10 | Sprawdza korektor przy żądanym względnym progu mocy $10^{-10}$. | NumPy/SciPy CPU | perturbowany seed CPP |
| Kotwica przy stałym podpisanym prądzie | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + solve_autonomous_current_orbit | Waliduje wejście, mapuje seed Fouriera i certyfikuje pojedynczy cykl. | Referencja Python CPU | oracle CPP |
| Dwa niezależne anchory i przejście przez fold w prądzie | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + continue_autonomous_current_branch | Rozwiązuje anchory przy stałym signed $J$, wyrównuje fazy, rozwiązuje PALC dla $(\mathbf U,\omega,J)$. | Referencja Python CPU | monotonic sweep i fold |
| CPP Slonczewski v2 torque | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + class SlonczewskiCPP | Odtwarza lokalne coefficienty damping-like i field-like z kernelu FEM CPU v2. | Callback / FEM algebra | porównanie wzorca analitycznego |
| Zgodność z istniejącą konwencją CPP v2 | backends/fem/cpu/mfem/interactions/stt_slonczewski.cpp + add_slonczewski_stt_rhs_aos | Native signed-current CPP coefficienty; nie stanowi dowodu runtime solvera. | FEM CPU kernel | source-visible |
| Referencyjne oracle i kontynuacja | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_cpp_stno_oracle_has_expected_signed_current_frequency_and_power | Testuje podpisany prąd, częstość i bilans mocy. | NumPy/SciPy CPU | test source |
| Centralne sondy Jacobiana i bezpieczny line search | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _safeguarded_newton | Odrzuca kroki poza otwartym chartem i zmniejsza krok aż residuum spadnie. | Referencja Python CPU | test kroku poza chartem |
| Dokładne sondowanie chartu na granicy | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + _central_difference_jacobian | Zmniejsza krok sondy albo przechodzi na różnicę jednostronną blisko granicy wykresu. | Referencja Python CPU | fixture P1 z ziarnem $0.98\omega$ |
| Dwie niezależne kotwice i przejście przez fold w prądzie | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_two_independently_solved_anchors_continue_the_current_branch | Sprawdza orientację PALC po dwóch niezależnych rozwiązaniach stałego prądu. | NumPy/SciPy CPU | test source |
| Analityczny fold prądu w PALC | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_palc_resolves_the_analytic_axisymmetric_current_fold | Sprawdza monotoniczność $m_z$, zgodność z $J(m_z)$ i zbieżność lokalizacji folda przy zmniejszeniu kroku. | NumPy/SciPy CPU | coarse/fine PALC regression |
| Damping kroku poza wykresem | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_safeguarded_newton_damps_a_full_step_outside_the_lambert_chart | Sprawdza, że pełny krok Newtona poza chartem jest odrzucony, a kontrolowany krok dochodzi do korzenia wewnątrz. | NumPy/SciPy CPU | test source |
| P1 exchange fixture i niezależna integracja | examples/validation/fem_autonomous_2c_p1_cpu_reference.py + check_fem_p1_autonomous_orbit | Sprawdza złożone pole wymiany P1, podpisany CPP i pełny okres niezależnie integrowany. | Referencja Python CPU z operatorem P1 | błąd domknięcia $1.45\times10^{-12}$ |
| Brak planner/runtime 2C dla napędów prądowych | crates/fullmag-plan/src/lib.rs + plan | Planer obecnej orbity odrzuca spin-torque modules oraz niezerowy current density. | Granica publicznego FEM planner | unsupported-combination rejection |
| Kontrakt residualu 2B | backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp + evaluate_harmonic_balance | Zawiera wymuszony człon RF oraz pole konserwatywne, nie autonomiczny callback STT/SOT. | Native FEM CPU 2B | source-visible equation boundary |
| SOT | packages/fullmag-py/src/fullmag/analysis/nonlinear_autonomous_oscillators.py + class SpinHallSOT | Oblicza oba składniki lokalnego SOT po konwersji Gilberta. | CPU | Źródło i próba makrospinowa |
| SOT | backends/fem/cpu/mfem/interactions/sot.cpp + add_sot_rhs_aos | Istniejąca konwencja natywnego momentu SOT v1. | CPU | Źródło i próba makrospinowa |
| SOT | packages/fullmag-py/tests/test_nonlinear_autonomous_oscillators.py + test_shape_anisotropy_shno_matches_signed_spin_hall_current_and_cone | Niezależna kontrola podpisanego prądu, częstości i przebiegu stożka SHNO. | CPU | Źródło i próba makrospinowa |
