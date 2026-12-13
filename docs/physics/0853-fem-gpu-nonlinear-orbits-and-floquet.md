# Dynamika magnetyzacji w FEM GPU FP64 — orbity okresowe i stabilność Floqueta

(gpu-orbit-problem-statement)=
## Przedmiot obliczenia

Szukamy **całej zamkniętej trajektorii** magnetyzacji na nieruchomej siatce P1.
Jej częstość wynika z dynamiki w 2A i 2C. W 2B zadaje ją pompa.
Dopiero po przyjęciu trajektorii można obliczyć liniowy wzrost zaburzeń.
Ta nota określa realizację numeryczną i dowody wykonania na CUDA.
Wspólne modele opisują [działanie w 2A](0842-conservative-nonlinear-spin-wave-eigenmodes.md),
[odpowiedź 2B](0843-driven-nonlinear-frequency-response-frc.md),
[LLGS w 2C](0849-autonomous-stno-shno-current-branch.md)
i [wariacje Tier 3](0844-fem-periodic-orbit-floquet-stability.md).
Status początkowy GPU to **NOT VERIFIED**. Zapis kontraktu, testy planera i deklaracja
urządzenia w skrypcie nie potwierdzają wykonania.

(gpu-orbit-governing-equations)=
## Od równania ruchu do układu Newtona

Dla fazy $\theta=\omega t$ piszemy pełne równanie w postaci jawnej.
Moment prądowy zawiera już przeliczenie Gilberta. Obie kwadratury pola RF
są w osiach laboratoryjnych. Zapis poniżej włącza fazę początkową pompy
do kwadratur przez obrót pary wektorów.

```{math}
:label: gpu-orbit-llgs
\begin{aligned}
 \mathbf H &= \mathbf H_0[\mathbf m]+\mathbf H_c\cos\theta+\mathbf H_s\sin\theta,\\
 \mathbf F &=-\frac{\gamma_0}{1+\alpha^2}\left[
 \mathbf m\times\mathbf H+\alpha\,\mathbf m\times(\mathbf m\times\mathbf H)
 \right]+\mathbf T(\mathbf m,J),\\
 \omega\partial_\theta\mathbf m&=\mathbf F,\quad
 \mathbf m(\theta+2\pi)=\mathbf m(\theta),\quad \|\mathbf m\|=1.
\end{aligned}
```

Rekonstrukcję Lamberta wykonujemy dla każdej pary fazy i aktywnego węzła.
Każdy z dwóch współczynników lokalnych jest niezależnym szeregiem Fouriera
w bazie rzeczywistej $1,\sqrt2\cos(h\theta),\sqrt2\sin(h\theta)$.
Dla $s>0$ macierz $D$ ma pełny rząd i przekształca przyrost współrzędnych
w styczne zaburzenie magnetyzacji.

```{math}
:label: gpu-orbit-chart
 s=\sqrt{1-\mathbf q^\mathsf T\mathbf q/4},\qquad
 \mathbf m=s E\mathbf q+(1-\mathbf q^\mathsf T\mathbf q/2)\mathbf m_0,\qquad
 D=sE-\left(\mathbf m_0+\frac{E\mathbf q}{4s}\right)\mathbf q^\mathsf T .
```

Niech $b_h$ oznacza jeden element bazy, a $\langle\cdot\rangle$ średnią
po fazach. W 2A stosujemy postać wariacyjną działania, w 2B wciągnięcie
residuum Gilberta, a w 2C cofnięcie jawnej prędkości LLGS do mapy.
Skale dodatnie normalizują wiersze Newtona. Poniżej pominięto wspólny
dodatni mnożnik wierszy stożka 2A. Prim oznacza pochodną po fazie.

```{math}
:label: gpu-orbit-hbm
\begin{aligned}
 \mathbf R_h &= \langle b_h\mathbf r\rangle=0,\qquad
 S=\begin{pmatrix}0&-1\\1&0\end{pmatrix},\\
 \mathbf r_{2A}&=(-\gamma_0D^\mathsf T\mathbf H+\omega S\mathbf q')/\omega_0+\nu\mathbf q',\\
 \mathbf r_{2B}&=D^\mathsf T(\mathbf m'-\alpha\mathbf m\times\mathbf m'
          +\gamma_0\mathbf m\times\mathbf H/\omega),\\
 \mathbf r_{2C}&=(\omega\mathbf q'-(D^\mathsf T D)^{-1}D^\mathsf T\mathbf F)/\omega_0.
\end{aligned}
```

W 2A wyznaczamy też częstość i pomocnicze rozwinięcie fazowe $\nu$.
Poniższe dwa wiersze ustalają początek czasu i działanie. Pierwszy wiersz
pozostaje w 2C, gdzie zamiast więzu działania mamy ustalony prąd kotwicy
albo równanie pseudołuku. W 2B fazę określa wyłącznie pompa.

```{math}
:label: gpu-orbit-constraints
 \sum_j w_j\langle(\mathbf q_j-\mathbf q_{*,j})^\mathsf T\mathbf q'_{*,j}\rangle=0,\qquad
 \frac12\sum_j a_j\langle q_{j1}q'_{j2}-q_{j2}q'_{j1}\rangle=\mathcal I,\qquad
 a_j=\frac{\mu_0 M_{s,j}V_j}{\gamma_0},\quad w_j=\frac{a_j}{\sum_i a_i}.
```

Gdy użytkownik nie podaje działania, wyznacza je rzut orbity startowej.
Dla dwóch przyjętych kotwic $\mathbf x_0,\mathbf x_1$ kontynuacja dodaje
hiperpłaszczyznę prostopadłą w metryce masowej do zorientowanej siecznej.
Po wyrównaniu faz w 2C składowe stanu obejmują współczynniki, częstość
i podpisany prąd podzielone przez stałe skale kotwic. W 2B stan obejmuje
współczynniki i częstość. Metryka przypisuje obu współrzędnym mapy wagę
$w_j$ w każdej harmonicznej, a skalarom bezwymiarowym wagę jeden.

```{math}
:label: gpu-orbit-palc
 \mathbf p=\frac{\mathbf x_1-\mathbf x_0}{\|\mathbf x_1-\mathbf x_0\|_W},
 \qquad\mathbf p^\mathsf T W(\mathbf x-\mathbf x_1)=\Delta l .
```

Weryfikacja obejmuje pełną prędkość w trzech osiach na gęstszej, przesuniętej
siatce. Sprawdzamy maksimum błędu lokalnego oraz błąd średniokwadratowy,
z mianownikami określonymi oddzielnie w notach 0842, 0843 i 0849.
W 2C dodatkowo mierzymy względną składową radialną momentu oraz bilans mocy.
Praca prądu ma znak ujemnego iloczynu pola z momentem, a strata Gilberta
jest nieujemna. Prawidłowa orbita równoważy obie średnie.

```{math}
:label: gpu-orbit-power
 P_J=-\gamma_0\sum_j a_j\langle\mathbf H_j\cdot\mathbf T_j\rangle,\qquad
 P_\alpha=\gamma_0^2\sum_j a_j\frac{\alpha_j}{1+\alpha_j^2}
 \langle\|\mathbf m_j\times\mathbf H_j\|^2\rangle,\qquad P_J=P_\alpha .
```

Przy odczycie widma 2C rozróżniamy tolerancję przyjęcia mnożnika
fazowego i rozdzielczość jego tempa wzrostu. Dla zmierzonej odległości
$\delta=|\rho_{\rm faza}-1|$ nierówność trójkąta daje
$1-\delta\le|\rho_{\rm faza}|\le1+\delta$. Po przeliczeniu na
$\mathrm{s^{-1}}$ poszerzamy oba krańce o zapisaną rozdzielczość
$\epsilon_g$. Mod o tempie mniejszym od
$(\omega/2\pi)\log(1-\delta)-\epsilon_g$ albo większym od
$(\omega/2\pi)\log(1+\delta)+\epsilon_g$ jest rozdzielony od fazy,
także gdy mieści się w zadanym dysku tolerancji wokół jedności.
Przy kilku nierozróżnialnych kierunkach neutralnych silnie tłumiony
mod nie może posłużyć do potwierdzenia stabilności poprzecznej.

### Perturbacja w jednym sektorze przestrzennym

Przy ustalonym prądzie i fazie RF pochodna obejmuje zmianę obu czynników
iloczynu wektorowego oraz sprawności kątowej CPP. Dla każdej kolumny
stycznej pola wyznaczamy z przyrostu magnetyzacji, bez odejmowania dużego
stałego pola. Dla komórki 2B operator wykorzystuje tę samą fazę Blocha dla
wszystkich harmonicznych czasowych. Orbita bazowa korzysta z sektora zerowego.

```{math}
:label: gpu-orbit-bloch
\begin{aligned}
 C_{i,r(i)}&=\exp[-\mathrm i\mathbf Q\cdot(\mathbf r_i-\mathbf r_{r(i)})],\\
 M_Q&=C^\dagger M C,\quad K_Q=C^\dagger K C,\quad
 \delta\mathbf H_{\rm ex}=-2 M_Q^{-1}K_Q\,\delta\mathbf m/\mu_0,\\
 P_Q&=C_\phi^\dagger P C_\phi,\quad B_Q=C_\phi^\dagger B C,\\
 \delta\mathbf H_{\rm d}&=-W_m^{-1}B_Q^\dagger P_Q^{-1}B_Q\,\delta\mathbf m .
\end{aligned}
```

Dla magnetyzacji rozszerzenie działa osobno na każdą składową.
Masa wymiany ma wariant zgodny z planem. W redukcji potencjału zewnętrzne
klasy Dirichleta są usunięte, a klasy krawędzi P2 zachowują translacje.
Wariant skończony pomija więzy okresowe. Dla każdej prawej strony wymagane
jest sprawdzenie rozwiązania Poissona.

```{math}
:label: gpu-orbit-hill
\begin{aligned}
 \mathbf g&=\mathbf m\times\mathbf H,\quad
 \delta\mathbf g=\delta\mathbf m\times\mathbf H+\mathbf m\times\delta\mathbf H,\\
 \delta\mathbf F&=-\frac{\gamma_0}{1+\alpha^2}
 [\delta\mathbf g+\alpha(\delta\mathbf m\times\mathbf g+
 \mathbf m\times\delta\mathbf g)]+\delta\mathbf T,\\
 A&=U^\mathsf T D_{\mathbf m}\mathbf F\,U-\omega U^\mathsf T U',\\
 \sum_{k=-K_f}^{K_f} A_{h-k}\mathbf v_k-\mathrm i h\omega\mathbf v_h
 &=\mu\mathbf v_h,\qquad \rho=\exp(2\pi\mu/\omega).
\end{aligned}
```

Weryfikujemy obcięcia $K_f$ i $K_f+1$, błąd pary własnej w oryginalnym
operatorze i obie sąsiednie repliki czasowe. Kierunki tego samego wykładnika
po wyrównaniu przesunięć muszą być liniowo niezależne. Porównujemy całe
podprzestrzenie, gdy kierunki nie są jednoznaczne. Próg grupowania zespolonych
wykładników wynosi $10^{-8}\omega$. Kryterium rozstrzygania znaku wzrostu
pozostaje osobne. Odległość wykładników dzielimy przez $\omega$ również dla
bardzo powolnej precesji. W 2A i 2C weryfikujemy dodatkowo rzeczywistą styczną
fazową $U^\mathsf T\mathbf m'$ w pierwotnym układzie. Nierozdzielona faza
i amplituda wykluczają certyfikację kierunku poprzecznego. Nie wolno usuwać
drugiej niezależnej fazy. W 2B test Goldstone’a nie ma zastosowania.

Na stożku Larmora w okresowej bazie dwa kierunki kołowe w paśmie
zerowym mogą mieć wykładniki $+\mathrm i\omega$ i $-\mathrm i\omega$.
Rzeczywista styczna fazowa z wykładnikiem zerowym zawiera wówczas ich
kombinację w pasmach $+1$ i $-1$. Surowe wektory w rozszerzonej przestrzeni
mają rząd trzy. Po sprowadzeniu do wspólnej repliki pozostają dwa kierunki.
Przesunięcie stycznej do wykładnika $+\mathrm i\omega$ przenosi jej
składowe do pasm 0 i $-2$. Filtr po środku ciężkości harmonicznych jest
odpowiedni przy wyborze reprezentanta, lecz może usunąć potrzebny kierunek
z przestrzeni replik. W tej próbie projekcja na samą składową w paśmie
zerowym pozostawia błąd względny $1/\sqrt{2}$. Podczas testu rzędu
rozszerzamy przesunięte współczynniki zerami i dwukrotnie stosujemy
zmodyfikowaną ortogonalizację Grama i Schmidta.

(gpu-orbit-symbols-and-si-units)=
## Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $\mathbf m$ | Zredukowana magnetyzacja | $1$ |
| $t$ | Czas | $\mathrm{s}$ |
| $\theta$ | Faza | $\mathrm{rad}$ |
| $\omega$ | Częstość kątowa orbity | $\mathrm{rad\,s^{-1}}$ |
| $\omega_0$ | Stała skala częstości | $\mathrm{rad\,s^{-1}}$ |
| $\gamma_0$ | Dodatnia stała żyromagnetyczna dla pola H | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\alpha$ | Tłumienie Gilberta | $1$ |
| $\mathbf H$ | Pole całkowite | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_0$ | Pole statyczne wraz z oddziaływaniami wewnętrznymi | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_c$ | Kwadratura kosinusowa | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_s$ | Kwadratura sinusowa | $\mathrm{A\,m^{-1}}$ |
| $\mathbf T$ | Moment prądowy w jawnej postaci LLGS | $\mathrm{s^{-1}}$ |
| $J$ | Podpisana gęstość prądu | $\mathrm{A\,m^{-2}}$ |
| $\mathbf F$ | Pełna prędkość z równania ruchu | $\mathrm{s^{-1}}$ |
| $\mathbf q$ | Współrzędne w mapie Lamberta | $1$ |
| $s$ | Czynnik poprzeczny mapy | $1$ |
| $E$ | Para ortonormalnych wektorów stycznych do bieguna | $1$ |
| $\mathbf m_0$ | Ustalony biegun mapy | $1$ |
| $D$ | Jakobian mapy | $1$ |
| $b_h$ | Rzeczywista funkcja bazowa | $1$ |
| $h$ | Indeks harmonicznej lub funkcji bazowej | $1$ |
| $\mathbf r$ | Bezwymiarowe residuum punktowe właściwego reżimu | $1$ |
| $\mathbf R_h$ | Współczynnik rzutu residuum | $1$ |
| $S$ | Obrót w płaszczyźnie o kąt prosty | $1$ |
| $\nu$ | Dodatkowa niewiadoma fazowa 2A | $1$ |
| $j$ | Indeks aktywnego spinu | $1$ |
| $i$ | Indeks węzła albo spinu w sumie | $1$ |
| $w_j$ | Znormalizowana waga spinu | $1$ |
| $a_j$ | Waga działania spinu | $\mathrm{J\,s}$ |
| $\mathbf q_{*,j}$ | Współrzędne fazowej orbity odniesienia | $1$ |
| $\mathcal I$ | Docelowe działanie | $\mathrm{J\,s}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $M_{s,j}$ | Magnetyzacja nasycenia | $\mathrm{A\,m^{-1}}$ |
| $V_j$ | Objętość węzłowa | $\mathrm{m^3}$ |
| $\mathbf p$ | Zorientowana sieczna | $1$ |
| $W$ | Metryka kontynuacji | $1$ |
| $\mathbf x$ | Stan korektora po skalowaniu | $1$ |
| $\mathbf x_0$ | Poprzednia kotwica | $1$ |
| $\mathbf x_1$ | Bieżąca kotwica | $1$ |
| $\Delta l$ | Krok pseudołuku | $1$ |
| $P_J$ | Średnia moc dostarczona przez prąd | $\mathrm{W}$ |
| $P_\alpha$ | Średnia moc tracona przez tłumienie | $\mathrm{W}$ |
| $\mathbf Q$ | Wektor Blocha perturbacji | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf r_i$ | Położenie węzła | $\mathrm{m}$ |
| $r(i)$ | Reprezentant klasy węzła | $1$ |
| $C$ | Rozwinięcie magnetyzacji z klas periodycznych | $1$ |
| $C_\phi$ | Rozwinięcie potencjału z klas swobodnych | $1$ |
| $M$ | Masa magnetyczna ważona magnetyzacją nasycenia | $\mathrm{A\,m^2}$ |
| $K$ | Sztywność z materiałowym współczynnikiem wymiany | $\mathrm{J}$ |
| $P$ | Sztywność skalarnego potencjału | $\mathrm{m}$ |
| $B$ | Operator obciążenia równania Poissona | $\mathrm{A\,m}$ |
| $W_m$ | Skupiona masa magnetyczna klas | $\mathrm{A\,m^2}$ |
| $\delta\mathbf H_{\rm ex}$ | Przyrost pola wymiany | $\mathrm{A\,m^{-1}}$ |
| $\delta\mathbf H_{\rm d}$ | Przyrost pola demagnetyzacyjnego | $\mathrm{A\,m^{-1}}$ |
| $\mathbf g$ | Iloczyn wektorowy magnetyzacji i pola | $\mathrm{A\,m^{-1}}$ |
| $U$ | Okresowy reper styczny | $1$ |
| $A$ | Generator w ruchomej bazie | $\mathrm{s^{-1}}$ |
| $k$ | Indeks harmonicznej w splotach | $1$ |
| $K_f$ | Obcięcie harmoniczne Hilla | $1$ |
| $\mathbf v_h$ | Harmoniczna stycznego wektora Floqueta | $1$ |
| $\mu$ | Wykładnik Floqueta | $\mathrm{s^{-1}}$ |
| $\rho$ | Mnożnik Floqueta | $1$ |
| $\mathrm i$ | Jednostka urojona | $1$ |
| $\langle\cdot\rangle$ | Średnia po fazie, zachowuje jednostkę argumentu | $1$ |
| $\delta$ | Wariacja przy ustalonym prądzie i fazie, zachowuje jednostkę argumentu | $1$ |
| $\dagger$ | Sprzężenie hermitowskie, zachowuje jednostkę argumentu | $1$ |

Indeks dolny na polu lub materiale oznacza wartość w węźle. Indeks $Q$ oznacza działanie w sektorze Blocha, z zachowaniem jednostek macierzy pierwotnej. Transpozycja i zmiana indeksu harmonicznego nie zmieniają jednostek.

(gpu-orbit-assumptions-and-validity)=
## Założenia i zakres

| Realizacja | Zadanie i dowód |
| --- | --- |
| FEM CPU | Wzorzec MFEM i PETSc/SLEPc z własnymi bramkami walidacji. Pozostaje domyślną realizacją dla urządzenia `auto`. |
| FEM GPU | Pojedyncze urządzenie, FP64, `strict`, jawne HBM-S2 P1 dla 2A, 2B i 2C oraz odpowiadający im operator Hilla. Każda konfiguracja wymaga osobnego dowodu wykonania. |
| FDM CPU | Poza kontraktem. Nie ma siatki MFEM, mas i odwzorowania klas P1. |
| FDM GPU | Poza kontraktem. Operatory przestrzenne CUDA FDM mają inny nośnik i dyskretyzację. |

Wymagamy dodatnich mas aktywnych węzłów i spójnych danych na szwach.
2A oznacza skończoną domenę, brak tłumienia i momentu prądowego.
W 2B tłumienie jest nieujemne i dodatnie w przynajmniej jednym węźle.
Dopuszczamy jednorodny RF i skończony układ lub komórkę z pełną orbitą
w $\Gamma$. W 2C wymagamy skończonego układu z jednym źródłem stałym
CPP v2 albo SOT v1 i sektora $\mathbf Q=0$. Wariant periodyczny 2B
z demagnetyzacją wymaga jednorodnego materiału magnetycznego, powietrza
i zewnętrznego jednorodnego warunku Dirichleta. Nie istnieje w tym zakresie
dopuszczenie GPU dla TW-Bloch-S2, dyspersyjnego NEP ani skojarzonej mechaniki.

(gpu-orbit-python-api)=
## Python i znaczenie parametrów

Skrypt 2A pokazuje pełny przepływ dla pola 18 mT. Częstość Larmora służy
do zbudowania niedokładnego przybliżenia i porównania po rozwiązaniu.
Korektor nie otrzymuje wzoru analitycznego. Kolejność komórek odpowiada
`tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py`.
Zapis próbek i widma należy do zadeklarowanych etapów.

```python
"""Strict double-precision FEM GPU Larmor orbit and Floquet stability example."""

import math

import fullmag as fm

# %% Small FEM P1 model with an exact conservative Larmor orbit.
study = fm.study("fem_floquet_larmor_stability_gpu")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(
    mode="manual",
    size=(20e-9, 20e-9, 20e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=20e-9)
body = study.geometry(fm.Box(8e-9, 8e-9, 8e-9), name="macrospin_cube")
body.Ms = 8.0e5
body.Aex = 1.3e-11
body.alpha = 0.0
body.m = fm.texture.uniform(0.0, 0.0, 1.0)
body.mesh(maximum_element_size=8e-9, order=1)
study.disable_demag()
study.exchange()
bias_t = 0.018
study.b_ext(0.0, 0.0, bias_t)
study.build_domain_mesh()

# %% Solve the full periodic orbit, then certify its neutral multiplier.
omega = fm.LLG().gamma * bias_t / (4.0e-7 * math.pi)
study.stages.add_nonlinear_dispersion(
    stage_id="larmor_orbit",
    seed_angle_rad=0.65,
    frequency_seed_rad_s=0.98 * omega,
    harmonics=1,
    output_phase_count=24,
)
study.stages.add_floquet_stability(
    stage_id="larmor_stability",
    orbit_stage_id="larmor_orbit",
    hill_harmonics=3,
    num_exponents=2,
)
```

Przedrostki 2A, 2B, 2C i 3 w tabeli odpowiadają metodom `study.stages.add_nonlinear_dispersion`,
`add_nonlinear_frequency_response`, `add_nonlinear_auto_oscillator` i `add_floquet_stability`.
Pola materiałowe i SI zachowują semantykę not 0842, 0843, 0849 i 0844.
Rozszerzenie wyboru urządzenia nie dodaje drugiego konstruktora ani metody użytkownika.

| Python | Typ | Domyślnie | SI | Walidacja | Znaczenie | Zakres | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `study.engine` | str | auto | $1$ | fem | Rodzina solvera | FEM P1 | `backend_policy.requested_backend` |
| `study.device` | str | auto | $1$ | gpu lub cpu albo auto | Intencja urządzenia | FEM P1 | `problem_meta.runtime_metadata.runtime_selection.device` |
| `study.device.precision` | str | double | $1$ | double | Precyzja wykonania | FEM P1 | `backend_policy.execution_precision` |
| `study.mode` | str | strict | $1$ | strict dla GPU | Polityka wykonania | FEM P1 | `problem_meta.runtime_metadata.runtime_selection.execution_mode` |
| `stage_id` | str lub None | None | $1$ | Unikalny identyfikator lub automatyczny | Nazwa etapu w grafie | FEM P1 | `stages[].stage_id` |
| `2A.seed_angle_rad` | float | wymagany | $\mathrm{rad}$ | W przedziale $(0,\pi)$ | Kąt startowego stożka | FEM P1 FP64 | `study.seed_angle_rad` |
| `2A.frequency_seed_rad_s` | float | wymagany | $\mathrm{rad\,s^{-1}}$ | Dodatnia, skończona | Częstość startowego stożka | FEM P1 FP64 | `study.frequency_seed_rad_s` |
| `2A.action_target_j_s` | float lub None | działanie stożka | $\mathrm{J\,s}$ | Dodatnie, skończone | Działanie docelowe orbity | FEM P1 FP64 | `study.action_target_j_s` |
| `2A.harmonics` | int | 8 | $1$ | Co najmniej jeden | Rząd obcięcia współrzędnych kanonicznych | FEM P1 FP64 | `study.harmonics` |
| `2A.phase_samples` | int lub None | max(8K+1, 64) | $1$ | Co najmniej $4K+1$ | Liczba faz projekcji | FEM P1 FP64 | `study.phase_samples` |
| `2A.validation_samples` | int lub None | 2M+1 | $1$ | Co najmniej $2M+1$ dla $M$ faz projekcji | Liczba faz niezależnej kontroli LLG | FEM P1 FP64 | `study.validation_samples` |
| `2A.output_phase_count` | int | 64 | $1$ | Co najmniej $2K+1$ | Liczba zapisywanych faz cyklu | FEM P1 FP64 | `study.output_phase_count` |
| `2A.llg_residual_rtol` | float | 1e-8 | $1$ | W przedziale $(0,1)$ | Próg względnego pełnego residuum | FEM P1 FP64 | `study.llg_residual_rtol` |
| `2A.waveguide` | WaveguideOrbit lub None | None | $\mathrm{m},\ \mathrm{rad\,m^{-1}},\ \mathrm{J\,s\,m^{-1}}$ | Przekrój P1 i prawoskrętny układ, wektor falowy równoległy do osi, magnetyzacja referencyjna zgodna z siatką | Orbita fali biegnącej przy ustalonym $k$ | FEM CPU | `study.waveguide` |
| `2B.method` | Literal["hbm_s2"] | "hbm_s2" | $1$ | Jedyna dozwolona wartość to `"hbm_s2"` | Metoda bilansu harmonicznych we współrzędnych sferycznych | FEM P1 FP64 | `study.method` |
| `2B.frequency_start_hz, frequency_stop_hz` | float | wymagane | $\mathrm{Hz}$ | Skończone, dodatnie, różne, także $2\pi f$ musi być skończone, kolejność wyznacza kierunek gałęzi | Zakres częstotliwości i kierunek śledzenia gałęzi | FEM P1 FP64 | `study.driven_response.{frequency_start_hz,frequency_stop_hz}` |
| `2B.excitation_field_a_per_m` | tuple[float,float,float] | wymagane | $\mathrm{A\,m^{-1}}$ | Skończone składowe, razem z wektorem sinusowym pole nie może być zerowe | Kosinusowy wektor pola RF w osiach laboratoryjnych | FEM P1 FP64 | `study.driven_response.excitation_field_a_per_m` |
| `2B.excitation_quadrature_field_a_per_m` | tuple[float,float,float] \| None | None (normalizowane do (0,0,0)) | $\mathrm{A\,m^{-1}}$ | Skończone składowe | Sinusowy wektor RF, razem z kosinusem definiuje polaryzację | FEM P1 FP64 | `study.driven_response.excitation_quadrature_field_a_per_m` |
| `2B.excitation_phase_rad` | float | 0.0 | $\mathrm{rad}$ | Skończona wartość | Wspólne przesunięcie fazy obu kwadratur RF | FEM P1 FP64 | `study.driven_response.excitation_phase_rad` |
| `2B.continuation` | fm.PalcContinuationPolicy \| Mapping[str, object] \| None | `None` (polityka domyślna) | $1$ | `0 < min_arc_step <= initial_arc_step <= max_arc_step <= 2`, `max_steps` 1–10000, `newton_rtol` $(0,1)$, iteracje 1–200 | Predyktor-korektor PALC | FEM P1 FP64 | `study.driven_response.continuation` |
| `2B.continuation.initial_arc_step, min_arc_step, max_arc_step` | float | `0.01`, `1e-5`, `0.05` | $1$ | Skończone, spełniają wspólny porządek i górny limit 2 | Początkowa, minimalna i maksymalna długość łuku | FEM P1 FP64 | `study.driven_response.continuation.*` |
| `2B.continuation.max_steps` | int | 160 | $1$ | Liczba całkowita 1–10000 | Górna granica zaakceptowanych kroków kontynuacji | FEM P1 FP64 | `study.driven_response.continuation.max_steps` |
| `2B.continuation.newton_rtol` | float | 1e-10 | $1$ | Skończone w $(0,1)$ | Względna tolerancja korektora Newtona | FEM P1 FP64 | `study.driven_response.continuation.newton_rtol` |
| `2B.continuation.max_newton_iterations` | int | 20 | $1$ | Liczba całkowita 1–200 | Limit iteracji korektora | FEM P1 FP64 | `study.driven_response.continuation.max_newton_iterations` |
| `2B.harmonics` | int | 5 | $1$ | Dodatnia liczba całkowita wspierana przez solver | Najwyższy rząd współczynników harmonicznych | FEM P1 FP64 | `study.harmonics` |
| `2B.phase_samples` | int \| None | `None` (domyślnie $\max(8K+1,64)$) | $1$ | Co najmniej $4K+1$ | Siatka fazowa projekcji harmonicznej | FEM P1 FP64 | `study.phase_samples` |
| `2B.validation_samples` | int \| None | `None` (domyślnie $2M_t+1$) | $1$ | Gęsta niezależna siatka, co najmniej $2M_t+1$ z przesunięciem fazy | Niezależny audyt pełnego LLG | FEM P1 FP64 | `study.validation_samples` |
| `2B.output_phase_count` | int | 64 | $1$ | Co najmniej $2K+1$ | Liczba faz zapisywanych dla orbity każdego zaakceptowanego punktu | FEM P1 FP64 | `study.output_phase_count` |
| `2B.llg_residual_rtol` | float | 1e-8 | $1$ | Skończone w $(0,1)$ | Próg certyfikacji względnego pełnego residuum LLG | FEM P1 FP64 | `study.llg_residual_rtol` |
| `2C.seed_angle_rad` | float | wymagany | $\mathrm{rad}$ | Kąt skończony w $(0,\pi)$. | Kąt stożka startowego pierwszej kotwicy. | FEM P1 FP64 | `study.seed_angle_rad` |
| `2C.frequency_seed_rad_s` | float | wymagany | $\mathrm{rad\,s^{-1}}$ | Wartość skończona i dodatnia. | Przybliżona częstość kątowa pierwszej kotwicy. Solver dobiera częstość orbity. | FEM P1 FP64 | `study.frequency_seed_rad_s` |
| `2C.current_density_a_per_m2` | float | wymagany | $\mathrm{A\,m^{-2}}$ | Skończona, niezerowa i zgodna z wybranym źródłem momentu. | Gęstość prądu stałego ze znakiem w pierwszej kotwicy. | FEM P1 FP64 | `study.auto_oscillator.current_density_a_per_m2` |
| `2C.power_balance_rtol` | float | 1e-6 | $1$ | Wartość skończona w $(0,1)$. | Górna granica względnego niezbilansowania mocy. | FEM P1 FP64 | `study.auto_oscillator.power_balance_rtol` |
| `2C.second_current_density_a_per_m2` | float lub None | None | $\mathrm{A\,m^{-2}}$ | Skończona, niezerowa, inna niż pierwsza, o tym samym znaku. | Gęstość prądu w drugiej, niezależnej kotwicy. | FEM P1 FP64 | `study.auto_oscillator.second_current_density_a_per_m2` |
| `2C.second_seed_angle_rad` | float lub None | None | $\mathrm{rad}$ | Kąt skończony w $(0,\pi)$. | Kąt startowy drugiej kotwicy. | FEM P1 FP64 | `study.auto_oscillator.second_seed_angle_rad` |
| `2C.second_frequency_seed_rad_s` | float lub None | None | $\mathrm{rad\,s^{-1}}$ | Wartość skończona i dodatnia. | Przybliżona częstość kątowa drugiej kotwicy. | FEM P1 FP64 | `study.auto_oscillator.second_frequency_seed_rad_s` |
| `2C.continuation` | PalcContinuationPolicy lub Mapping lub None | None | $1$ | Wymaga kompletu parametrów drugiej kotwicy i poprawnych granic kroków. | Korektor pseudołukowy i sterowanie krokiem. | FEM P1 FP64 | `study.auto_oscillator.continuation` |
| `2C.harmonics` | int | 8 | $1$ | Liczba całkowita $K\geq 1$. | Liczba zachowanych harmonicznych dodatnich współrzędnych na sferze. | FEM P1 FP64 | `study.harmonics` |
| `2C.phase_samples` | int lub None | None | $1$ | $M\geq 4K+1$. Domyślnie $\max(8K+1,64)$. | Liczba faz projekcji harmonicznej. | FEM P1 FP64 | `study.phase_samples` |
| `2C.validation_samples` | int lub None | None | $1$ | Co najmniej $2M+1$, domyślnie $2M+1$. | Liczba niezależnych próbek do sprawdzenia pełnego LLGS. | FEM P1 FP64 | `study.validation_samples` |
| `2C.output_phase_count` | int | 64 | $1$ | Co najmniej $2K+1$. | Liczba zapisanych równomiernych faz bez powtórzenia początku okresu. | FEM P1 FP64 | `study.output_phase_count` |
| `2C.llg_residual_rtol` | float | 1e-8 | $1$ | Wartość skończona w $(0,1)$. | Próg względnego residuum pełnego trójskładowego LLGS. | FEM P1 FP64 | `study.llg_residual_rtol` |
| `3.orbit_stage_id` | str | wymagany | $1$ | Niepusty identyfikator wcześniejszego etapu HBM 2A, 2B, 2C albo TW-Bloch-S2 2A. | Źródło okresowego stanu FEM. Dla 2B natywny runner ponownie wiąże obie kwadratury RF, skrót parametrów fizycznych, właściwą siatkę MeshIR i `periodic_mesh_certificate_v6`. | FEM P1 FP64 | `study.orbit_stage_id` |
| `3.arc_step_selector` | str \| Sequence[int] | last | $1$ | last, all albo rosnąca lista indeksów FRC lub gałęzi prądowej 2C. | Wybór punktów z kontynuacji PALC. | FEM P1 FP64 | `study.arc_step_selector` |
| `3.modulation_q_grid` | Sequence[Sequence[float]] | [(0, 0, 0)] | $\mathrm{rad\,m^{-1}}$ | Wektory muszą być skończone i różne. W falowodzie 2A TW każdy wektor jest osiowy. W skończonym HBM jedynym sektorem jest Q=0. W periodycznym 2B wektor leży w przestrzeni translacji komórki P1. | Sektor zaburzenia wykorzystuje pełną transformację węzłową $C(Q)$. W 2B Q pozostaje stałe dla wszystkich harmonicznych czasowych. | FEM P1 FP64 | `study.modulation_q_grid` |
| `3.hill_harmonics` | int \| None | None | $1$ | 1..31, co najmniej rząd źródła, ograniczenie pamięci FEM. | Obcięcie szeregu Floqueta. | FEM P1 FP64 | `study.hill_harmonics` |
| `3.num_exponents` | int | 12 | $1$ | 1..256 i najwyżej rozmiar przestrzeni stycznej. | Liczba wiodących wykładników. | FEM P1 FP64 | `study.num_exponents` |
| `3.goldstone_multiplier_tol` | float | 1e-06 | $1$ | (0, 1e-2]. | Tolerancja neutralnego mnożnika dla autonomicznych 2A i 2C przy Q=0. Wymuszona 2B nigdy nie żąda mnożnika Goldstone’a, także w Γ. | FEM P1 FP64 | `study.goldstone_multiplier_tol` |

(gpu-orbit-problem-ir)=
## ProblemIR

Poniżej podano serializację obu pól `study` z `to_ir(include_geometry_assets=False)`
oraz wspólny fragment `problem_meta.runtime_metadata.runtime_selection`.
Identyfikatory etapów należą do otaczającego je grafu. `backend_policy.requested_backend`
zachowuje `fem`, `execution_precision` zachowuje `double`. Dla metody HBM
bez falowodu dopuszczalne jest pominięcie `orbit_method` w etapie analizy.

```json
[
  {
    "kind": "nonlinear_dispersion",
    "dynamics": {
      "kind": "llg",
      "gyromagnetic_ratio": 221100.0,
      "integrator": "auto",
      "fixed_timestep": null
    },
    "method": "hbm_s2",
    "regime": "conservative_nnm",
    "seed_angle_rad": 0.65,
    "frequency_seed_rad_s": 3103683728.333913,
    "harmonics": 1,
    "output_phase_count": 24,
    "llg_residual_rtol": 1e-08,
    "sampling": {
      "outputs": []
    }
  },
  {
    "kind": "floquet_stability",
    "dynamics": {
      "kind": "llg",
      "gyromagnetic_ratio": 221100.0,
      "integrator": "auto",
      "fixed_timestep": null
    },
    "orbit_stage_id": "larmor_orbit",
    "arc_step_selector": "last",
    "modulation_q_grid": [
      [
        0.0,
        0.0,
        0.0
      ]
    ],
    "hill_harmonics": 3,
    "num_exponents": 2,
    "goldstone_multiplier_tol": 1e-06,
    "sampling": {
      "outputs": []
    }
  },
  {
    "backend": "fem",
    "device": "gpu",
    "gpu_count": 1,
    "device_index": null,
    "cpu_threads": null,
    "execution_mode": "strict",
    "execution_precision": "double",
    "parallel_execution": {
      "mode": "serial",
      "max_cpu_percent": 90.0,
      "max_memory_percent": 80.0,
      "memory_reserve_bytes": 1073741824,
      "max_workers": null,
      "threads_per_worker": 1
    }
  }
]
```

(gpu-orbit-round-trip-and-failure-semantics)=
## Odtwarzanie i odmowy

**Requested intent** obejmuje metodę, parametry SI, kolejność i identyfikatory
etapów, indeksy łuku, wektory ze znakiem, urządzenie, precyzję i tryb.
Eksport do edytowalnego skryptu zachowuje te pola.
**Resolved execution** opisuje faktyczny silnik, identyfikator urządzenia i ABI,
zachowując powiązanie ze źródłową orbitą, jej planem i siatką.
**Validation errors** obejmują błędne liczby próbek, utratę normy, zmianę
materiału na szwie, niespójny prąd, nieskończone dane lub niezbieżny wynik.
**Unsupported combinations** obejmują wymuszone GPU bez obsługi danego etapu,
niewłaściwy operator pola i brak CUDA. Odmowa musi poprzedzić uruchomienie
nieobsługiwanego etapu. Wynik CPU nie jest dopuszczalny w jego miejsce.

(gpu-orbit-discrete-realization)=
## Realizacja dyskretna

Pełny układ HBM ma dwie niewiadome na aktywny spin i każdą rzeczywistą
funkcję Fouriera, powiększone o potrzebne skalarne więzy.
Kwadratura projekcji obejmuje co najmniej cztery próbki na najwyższą
harmoniczną i jedną dodatkową próbkę. Oddzielna siatka walidacji jest
ponad dwukrotnie gęstsza. Relacja ta nie gwarantuje braku aliasingu
dla nieliniowej mapy sferycznej. Zbieżność należy sprawdzać także przy
zwiększeniu liczby harmonicznych. Zbliżenie się do antypody wymaga
zmiany mapy albo odmowy.

Korektor gęsty jest przewidziany dla małych siatek walidacyjnych.
Dla wszystkich faz naraz obliczamy pole i kierunkową pochodną pola
dla wielu prawych stron. Zmienna lokalna węzła ma tylko dwie składowe
na fazę. Jej zmiana wpływa przez wymianę i potencjał również na inne węzły.
Rzut z powrotem do współczynników Fouriera uwzględnia zmianę mapy i jej
pochodnej. Korektor na urządzeniu używa faktoryzacji z wyborem elementu
głównego, kontroli skończoności i skracania kroku. Przekroczenie budżetu
pamięci nie upoważnia do ukrytego rozwiązania na hoście.

Dla większych problemów działanie jakobianu na pojedynczy kierunek
zastępuje przechowywanie wszystkich jego kolumn. Koszt pamięci wektorów
rośnie wtedy liniowo z liczbą współczynników przy stałym rozmiarze
podprzestrzeni. Przybliżeniem blokowym może być zamrożony operator
na każdą harmoniczną z osobnym małym dopełnieniem Schura dla więzów.
W pobliżu rezonansu lub punktu zwrotnego wymaga porównania prawdziwych
residuów i iteracji z korektorem bez przybliżenia. Samo działanie pola
na wielu kierunkach nie kwalifikuje solvera Kryłowa.

Próba CPU na zapisanym stożku 2A porównuje GMRES(32) dla tego samego
niejednorodnego wektora prawej strony (ziarno 785, pięć cykli, tolerancja
względna $10^{-9}$). Iloczyn jakobianu i wektora korzysta z rzadkiej
sztywności P1 oraz różniczkowania w fazie. W przybliżeniu blokowym
zastępujemy $D^\mathsf{T}D$ średnią po pełnym obrocie. Dwa więzy
i odpowiadające im kolumny zachowujemy dokładnie w pierwszej harmonicznej.
Wariant diagonalny pozostawia tylko przekątną przestrzennego operatora
wymiany. Wariant pełny zachowuje sprzężenia przestrzenne. Każdy blok
rozwiązujemy gęstą faktoryzacją LU. Sprawdzamy pochodną względem centralnej
różnicy pełnego residuum oraz liczymy normę rzeczywistego błędu równania
liniowego po odwróceniu preconditionera. Jednorodność precesji jest
założeniem tej próby. Wynik nie określa zbieżności dla orbit 2B lub 2C.

Wariant `fem_floquet_larmor_full_gpu.py` zachowuje tę samą
geometrię, równania i siatkę. Przy 14 aktywnych węzłach żąda wszystkich
28 mnożników dla obcięć 9 i 10. Ich rozmiary zespolone wynoszą 532 i 588.
Na każdej z 41 faz GPU oblicza jedno pole i 28 analitycznych pochodnych
kierunkowych. CPU dla tej samej liczby kierunków wymagałby 56 próbek
różnicy centralnej i jednej próbki bazowej na fazę. Limit 512 współrzędnych
zespolonych pozostaje po stronie CPU. Dla GPU obowiązują rozmiar tablic,
zakres indeksowania i preflight pamięci urządzenia oraz hosta.

W obracającym się układzie odniesienia pole statyczne kompensuje pochodną
obrotu. Każda wartość własna uogólnionego problemu sztywności wymiany
i diagonalnej masy P1 daje dwie przeciwne polaryzacje. Mnożniki są
eksponentami zespolonymi z fazą równą częstości wymiany pomnożonej przez
okres, z obydwoma znakami. Dopasowanie minimalizuje największą odległość
przy pojedynczym użyciu każdej linii odniesienia. Dla dwóch żądanych modów
sprawdzamy dwie różne pozycje w całym widmie, a dla 28 porównujemy cały
multizbiór. Próba wymaga `--full-spectrum` w `check_fem_2a_larmor.py`
oraz wskazania `--reference-run` na zachowany przypadek CPU.

(gpu-orbit-implementation-mapping)=
## Granice wykonania i pomiary

Host odpowiada za plan, maski i odwzorowanie węzłów, odczyt danych MFEM,
kontrolę kroku, przerwanie i publikację. Macierze, pola, residua, działanie
jakobianu i operator Hilla pozostają na GPU podczas iteracji. Małe redukcje
decydują o zbieżności. Dane wynikowe opuszczają urządzenie w celu
certyfikacji i publikacji. Czas całkowity, przygotowanie, składanie, iteracje
i rozwiązywanie układów mają jednostkę sekundy. Czas rozwiązań może zawierać
się w czasie iteracji. Zliczamy bajty jawnych transferów w każdym kierunku
i szczyt buforów roboczych. Ten ostatni nie obejmuje wewnętrznych alokacji
bibliotek ani stałego stanu CUDA. Dlatego osobno mierzymy szczyt VRAM.
Konieczne są zgodne źródła, biblioteka, urządzenie, licznik zakończonych
kerneli i zerowa liczba przejść na CPU.

Korektor rozwiązujemy w FP64 funkcjami `cusolverDnDgetrf` i `cusolverDnDgetrs`.
Dwóm kierunkom w każdym węźle odpowiadają dwie kolumny pochodnej na każdej
fazie. Mnożenie przez wartości funkcji bazy i ich pochodnych daje pozostałe
kolumny w dziedzinie Fouriera. Przyjęcie kroku wymaga spadku normy maksimum
residuum lub osiągnięcia zadanej tolerancji. W 2A składowe gradientu działania
obliczamy w bazie ortonormalnej za pomocą tożsamości Parsevala. Działanie
sprawdzamy niezależnie w dziedzinie czasu z przesunięciem o 0,37 kroku walidacji.

Dla niesymetrycznej macierzy Hilla wywołujemy `cusolverDnXgeev` w zespolonej
podwójnej precyzji. [Dokumentacja NVIDIA](https://docs.nvidia.com/cuda/cusolver/index.html#cusolverdnxgeev)
opisuje algorytm hybrydowy z przestrzenią roboczą na hoście i urządzeniu.
Ta część wykorzystuje CPU także przy poprawnej realizacji GPU. Przydział
pamięci oraz transfery wewnętrzne biblioteki nie wchodzą do licznika
jawnych kopii. W celu ich pomiaru opcjonalny ślad CUPTI w CLI zapisuje
aktywność całego etapu, w tym inicjalizację kontekstu. Weryfikacja obejmuje
skrót pliku, identyfikatory sesji i etapu oraz statystyki brakujących rekordów.
Ślad przycięty limitem rozmiaru lub czasu pozwala opisać wyłącznie próbkę.
Czasy bez profilera i z włączonym zbieraniem zdarzeń rozpatrujemy oddzielnie.

Ślad każdej próby powstaje w katalogu właściwego etapu. Porównujemy liczbę
wywołań kerneli przestrzeni `fullmag::fem::nonlinear::gpu` ze sprzętowym
licznikiem zapisanym w wyniku. Kopie obejmują cały etap oraz operacje bibliotek,
w tym zwracane wyniki. Szczyt nowych alokacji urządzenia wyznaczamy z ich
czasów utworzenia i zwolnienia, rozróżniając kontekst oraz adres. Wykluczamy
pamięć hosta i zarządzaną. Wynik nie obejmuje rezerwacji sprzed początku
śladu. Próbki zajętości zewnętrznej całej karty zawierają także pozostałe
procesy, a pomiędzy próbkami mogą wystąpić krótsze maksima.

Po uruchomieniu grupy DEV sesję profilowaną 2A można odtworzyć w jej
worktree. Zmienna `port` wskazuje port grupy, a `group` nową nazwę próby
w jej katalogu danych użytkownika. Polecenie kończy się błędem przy kolizji.
W próbie czasowej wybieramy inną nazwę i ostatni argument `false`.
Zmienna `result` oznacza ścieżkę do Zarr próby profilowanej obok zapisanego
skryptu i rekordu CLI.

```sh
just docker-dev-mpi-script 1 examples/fem_floquet_larmor_stability_gpu.py "$PWD" "$port" "$group" true
python3 -B examples/validation/check_fem_nonlinear_cuda_trace.py "$result"
OPENBLAS_NUM_THREADS=1 python3 -B examples/validation/analyze_fem_2a_preconditioner.py "$result"
```

(gpu-orbit-validation)=
## Próby rozstrzygające

1. Dla 2A porównać działanie i częstość, pełny defekt, kierunek fazy,
   mnożniki i ich krotności. Zmienić początek czasu, kąt, działanie,
   pole i stosunek częstości wymiany do precesji na czworościanie P1.
2. Dla 2B porównać rozwiązania przy obu kwadraturach i kierunek łuku.
   Przy 13,9 GHz i okresie 40 nm sprawdzić punkt zero w czterech sektorach
   z osobnym składaniem P2 i całkowaniem monodromii. Wymagać wszystkich
   24 dopasowań, odrzucić złą fazę, krotność i skalę pola 0, −1 lub 2.
   Przy zmianie jednostki czasu od 0,001 do $10^9$ na sekundę odrzucić
   jeden mod przeciwnej polaryzacji i sprawdzić odległość
   $2{,}99880048\cdot10^{-6}$ dla dwóch kierunków.
3. Dla 2C sprawdzić 22 przyjęte orbity CPP i SOT, styczność, składowe
   LLGS, domknięcie, moc i osobne widmo każdego punktu. Zmiana
   stabilności między próbkami 6 i 7 jest przedziałem na łuku.
   Położenie minimum z równania osobliwego jakobianu wymaga oddzielnego
   obliczenia. Sprawdzić również dwa niezależne oscylatory i zlanie kierunków.
4. Sprawdzić tożsamość każdego wykonawcy i odrzucenie artefaktu CPU
   przy żądanym GPU. Wyraźnie oddzielić kwalifikację wydania, wykonanie
   CLI, pomiar fizyczny i regresje źródeł.

(gpu-orbit-limitations)=
## Ograniczenia i kryteria odbioru

Wynik dotyczy tylko zbadanych siatek, obcięć i sektorów. Ograniczony wycinek
widma nie dowodzi stabilności wobec wszystkich zaburzeń. Wielokrotne
wartości własne mogą rozszczepiać się przy małym błędzie wstecznym.
Należy wtedy sprawdzić rząd, kierunek fazy i separację. Publikacja
wyniku wymaga kompletu certyfikatów orbity i każdej żądanej analizy.
Poza zakresem pozostają analiza wielokartowa, automatyczna klasyfikacja
bifurkacji i generalizacja na falowody.

(gpu-orbit-scientific-bibliography)=
## Literatura

- T. L. Gilbert, *A phenomenological theory of damping in ferromagnetic materials*,
  [IEEE Transactions on Magnetics 40, 3443–3449](https://doi.org/10.1109/TMAG.2004.836740).
- F. J. Muñoz-Almaraz i in., *Continuation of periodic orbits in conservative and Hamiltonian systems*,
  [Physica D 181, 1–38](https://doi.org/10.1016/S0167-2789(03)00097-6).
- J. C. Slonczewski, *Current-driven excitation of magnetic multilayers*,
  [Journal of Magnetism and Magnetic Materials 159, L1–L7](https://doi.org/10.1016/0304-8853(96)00062-5).
- T. Detroux i in., *The harmonic balance method for bifurcation analysis of large-scale nonlinear mechanical systems*,
  [Computer Methods in Applied Mechanics and Engineering 296, 18–38](https://doi.org/10.1016/j.cma.2015.07.017).

(source-code-index)=
## Indeks źródeł i dowodów

| Plik | Symbol | Zakres dowodu |
| --- | --- | --- |
| `packages/fullmag-py/src/fullmag/world.py` | `add_nonlinear_dispersion` | Python, etap 2A |
| `packages/fullmag-py/src/fullmag/world.py` | `add_nonlinear_frequency_response` | Python, etap 2B |
| `packages/fullmag-py/src/fullmag/world.py` | `add_nonlinear_auto_oscillator` | Python, etap 2C |
| `packages/fullmag-py/src/fullmag/world.py` | `add_floquet_stability` | Python, etap 3 |
| `examples/fem_floquet_larmor_stability_gpu.py` | `study` | Przykład 2A GPU i Tier 3 |
| `crates/fullmag-runner/src/solver_runtime/registry.rs` | `resolve_fem_nonlinear_orbit_runtime` | Wybór realizacji etapu |
| `crates/fullmag-ir/src/study.rs` | `NonlinearOrbitParametersIR` | Opis nieliniowej orbity |
| `backends/fem/cpu/frequency_domain/nonlinear/conservative_orbit.cpp` | `bool evaluate_residual` | Wzorzec działania i fazy 2A |
| `backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp` | `continue_driven_orbit_branch` | Wzorzec kontynuacji 2B |
| `backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp` | `bool materialize_and_certify` | Wzorzec LLGS i mocy 2C |
| `backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp` | `continue_autonomous_current_branch` | Wzorzec PALC po prądzie |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `bool prepare_periodic_bloch_demag` | Wzorzec redukcji P2 |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `solve_floquet_hill` | Wzorzec obcięć i widma |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_chart.cuh` | `void synthesize` | Ruch na sferze i pochodne mapy Lamberta |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_conservative.cuh` | `void conservative_residual` | Pełne równania zachowawcze i warunki fazy oraz działania |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_conservative.cuh` | `void conservative_certificate` | Działanie i niezależny defekt trójskładowy na przesuniętej siatce |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_newton.cuh` | `void project_jacobian` | Rzut kolumn jakobianu i faktoryzacja LU na CUDA |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/orbit_field.cu` | `evaluate_orbit_field_jvp_spin` | Pochodna pola po wszystkich aktywnych węzłach |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu` | `__global__ void build_hill_matrix_kernel` | Zespolony operator Hilla w ruchomej bazie |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/workspace.cuh` | `void mark_kernel` | Licznik sprzętowy i jawne transfery CUDA |
| `native/include/fullmag_fem_nonlinear_gpu.h` | `fullmag_fem_backend_solve_conservative_orbit_gpu_v1` | Wersjonowane potwierdzenie wykonania w FP64 |
| `crates/fullmag-runner/src/native_fem/nonlinear_gpu_execution.rs` | `execution_json` | Kontrola i serializacja potwierdzenia |
| `crates/fullmag-cli/src/stage_cuda_trace.rs` | `StageCudaTrace` | Opcjonalny zapis zdarzeń CUPTI dla etapu CLI |
| `backends/fem/tests/frequency_domain/gpu_harmonic_balance_contract.cpp` | `void solve` | Testy stożka, równika, zmiany działania i słabego pola |
| `backends/fem/tests/frequency_domain/gpu_hbm_linearization.cu` | `verify_gpu_hbm_linearization` | Różnica centralna i wszystkie wiersze pochodnej w 2A |
| `examples/validation/check_fem_2a_larmor.py` | `_physical_orbit_check` | Niezależna kontrola z próbek i mas elementów P1 |
| `scripts/docker_dev_mpi.py` | `_save_session_input` | Skrypt wejściowy i identyfikacja pojedynczej próby CLI |
| `backends/fem/gpu/cuda/runtime/cuda_activity_trace.cpp` | `const char *memory_space_field` | Rozróżnienie alokacji CUDA na urządzeniu, hoście i w pamięci zarządzanej |
| `examples/validation/check_fem_nonlinear_cuda_trace.py` | `check_stage` | Porównanie sprzętowego śladu kerneli i transferów z licznikami solwera |
| `examples/validation/analyze_fem_2a_preconditioner.py` | `class UniformTangent` | Niezależna pochodna kierunkowa i porównanie preconditionerów GMRES dla przyjętej orbity jednorodnej. |
| `packages/fullmag-py/tests/test_fem_2a_preconditioner.py` | `test_exact_matrix_free_tangent_and_frozen_metric` | Wpływ początku fazy i nierównych mas na kierunkową pochodną oraz residuum po rozwiązaniu. |
| `examples/validation/fem_floquet_larmor_full_gpu.py` | `study` | Pełne widmo 28 mnożników przy 14 aktywnych węzłach oraz próba obcięcia K=9 i K+1=10. |
