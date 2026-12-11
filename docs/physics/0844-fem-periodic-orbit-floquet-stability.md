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
| $Q$ | Osiowa liczba falowa modulacji. | $\mathrm{rad\,m^{-1}}$ |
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

`study.stages.add_floquet_stability` wskazuje `orbit_stage_id` wcześniejszego etapu. `arc_step_selector` wybiera punkty FRC. `modulation_q_grid` zawiera wektory w $\mathrm{rad\,m^{-1}}$. `hill_harmonics`, `num_exponents` i `goldstone_multiplier_tol` są bezwymiarowe.

| Parametr | Typ | Domyślnie | SI | Walidacja | Znaczenie | Realizacja | IR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| StudyStagesBuilder.add_floquet_stability.orbit_stage_id | str | required | $1$ | Niepusty identyfikator wcześniejszego etapu HBM lub TW-Bloch-S2 2A. | Źródło okresowego stanu FEM. | FEM CPU P1 FP64 | study.orbit_stage_id |
| StudyStagesBuilder.add_floquet_stability.arc_step_selector | str \| Sequence[int] | last | $1$ | last, all albo rosnąca lista indeksów FRC. | Wybór punktów z kontynuacji PALC. | FEM CPU P1 FP64 | study.arc_step_selector |
| StudyStagesBuilder.add_floquet_stability.modulation_q_grid | Sequence[Sequence[float]] | [(0, 0, 0)] | $\mathrm{rad\,m^{-1}}$ | Osiowe skończone wektory w geometrii TW. Skończona domena HBM przyjmuje jedną próbkę Q=0. | Sektor zaburzenia. | FEM CPU P1 FP64 | study.modulation_q_grid |
| StudyStagesBuilder.add_floquet_stability.hill_harmonics | int | 5 | $1$ | 1..31, co najmniej rząd źródła, ograniczenie pamięci FEM. | Obcięcie szeregu Floqueta. | FEM CPU P1 FP64 | study.hill_harmonics |
| StudyStagesBuilder.add_floquet_stability.num_exponents | int | 12 | $1$ | 1..256 i najwyżej rozmiar przestrzeni stycznej. | Liczba wiodących wykładników. | FEM CPU P1 FP64 | study.num_exponents |
| StudyStagesBuilder.add_floquet_stability.goldstone_multiplier_tol | float | 1e-06 | $1$ | (0, 1e-2]. | Tolerancja neutralnej modulacji autonomicznej. | FEM CPU P1 FP64 | study.goldstone_multiplier_tol |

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

`StudyIR::FloquetStability` przechowuje wybór orbity i parametry spektralne. Plan wskazuje wykonanie na natywnym FEM CPU P1 FP64. Zapis wyniku przypina plan i punkt źródłowy.

(round-trip-and-failure-semantics)=

Źródło musi być ukończonym etapem z tego samego przebiegu, mieć zgodny plan i siatkę oraz reprezentować pełny okres bez powtórzonej próbki końcowej. Wymuszony przebieg zachowuje częstość i obie laboratoryjne kwadratury z wybranego punktu.

Żądanie urządzenia i metody (requested intent) pozostaje w metadanych. Zrealizowany tor (resolved execution) podaje backend, urządzenie i precyzję. Błędy walidacji (validation errors) wskazują wejście i przyczynę przerwania. Niedopuszczone kombinacje (unsupported combinations) są jawnie odrzucane.

(discrete-realization)=

Operator wariacyjny korzysta z tych samych aktywnych węzłów i jednostek co solver orbity. Pochodna ramy stycznej jest liczona spektralnie na siatce fazowej operatora. Koneksja jest częścią antysymetryczną $W^\top\dot W$. W skończonej domenie HBM reprezentacje mają środek masy współczynników Fouriera w przedziale od $-1/2$ do $1/2$ indeksu harmonicznej. Certyfikat porównuje wynik przy dwóch obcięciach i sprawdza obie repliki HBM przesunięte o jedną harmoniczną tej samej linii własnej. W falowodzie TW dobór i porównanie wektorów własnych są przeprowadzane przy ustalonym $Q$ z zachowaniem przestrzennych wstęg. Wynik obejmuje $\mu$, $\rho$ i rozdzielczość oceny znaku wzrostu. Obejmuje ona szerokość grupy bliskich wykładników przy obcięciu listy oraz oszacowanie błędu spektralnego.

(implementation-mapping)=

Natywny wariant w `backends/fem/cpu/frequency_domain/nonlinear` wykorzystuje operator pola i maskę magnetyczną źródłowej orbity. Runner wiąże go z certyfikatem orbity i zgłasza przerwanie przez ten sam sygnał co pozostałe etapy FEM.

(validation)=

Kontrole obejmują autonomiczną precesję w polu jednorodnym oraz stabilne i niestabilne rozwiązania na zagiętej krzywej RF. Niezależne złożenie operatora wymiany P1 i generatora wariacyjnego w układzie obracającym się pozwala porównać czołowe mnożniki wymuszonej precesji.

Porównanie z analitycznym widmem skończonego stożka wymiany w falowodzie obejmuje sektory Γ oraz dodatni i ujemny Q. Skrypt [fem_floquet_waveguide_bloch_exchange.py](../../examples/validation/fem_floquet_waveguide_bloch_exchange.py) zapisuje widma do samodzielnej kontroli.

(limitations)=

FEM CPU obsługuje skończone domeny HBM przy $Q=0$ dla 2A i 2B. Osiowe sektory Blocha należą do konserwatywnego falowodu TW-Bloch-S2 2A z niezerową liczbą falową nośnej. Przestrzeń modulacji falowodu jest jednowymiarowa. Przy zerowej liczbie falowej nośnej przesunięcie harmonicznej dawałoby replikę czasową w tym samym sektorze. Baza materiałowa i magnetostatyka dziedziczą ograniczenia jego operatora pola. Skończone obcięcie widma ogranicza wnioski do certyfikowanych wykładników. Gęsty solver dopuszcza do 512 zespolonych stopni swobody w obcięciu kontrolnym, do 128 próbek fazowych operatora i do 4096 próbek pola. FEM GPU, FDM CPU i FDM GPU wymagają własnego operatora wariacyjnego, solvera oraz kwalifikacji.

(scientific-bibliography)=

- [Körber i in., Finite-element dynamic-matrix approach for spin-wave dispersions in magnonic waveguides](https://arxiv.org/abs/2104.06943).
- [Deconinck i Kutz, Computing spectra of linear operators using the Floquet–Fourier–Hill method](https://doi.org/10.1016/j.jcp.2006.03.020).

(source-code-index)=

| Plik | Symbol | Odpowiedzialność |
| --- | --- | --- |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `solve_floquet_hill` | Składa i certyfikuje operator wariacyjny i widmo Hilla. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.hpp` | `FemOrbitField` | Ewaluuje aktualne pole efektywne modelu źródłowego FEM. |
| `crates/fullmag-runner/src/floquet_orbit_source.rs` | `StoredOrbitSource` | Weryfikuje tożsamość modelu i wczytuje zbieżne punkty orbity. |
| `packages/fullmag-py/src/fullmag/world.py` | `add_floquet_stability` | Autoryzuje wybór orbity i parametrów widma. |
| `crates/fullmag-ir/src/spectral_stability.rs` | `FloquetStabilityParametersIR` | Waliduje kanoniczne żądanie. |
| `examples/fem_floquet_frc_stability.py` | `study` | Definiuje trzy punkty kwalifikacyjne na gałęziach FRC. |
| `backends/fem/cpu/frequency_domain/nonlinear/waveguide_orbit_field.hpp` | `evaluate_bloch_linearized_batch` | Używa operatorów pola przekroju dla wstęg fali biegnącej. |
| `examples/validation/fem_floquet_waveguide_bloch_exchange.py` | `study` | Porównuje wstęgi fali biegnącej z widmem analitycznym. |
