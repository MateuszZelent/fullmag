# Dyspersyjne zagadnienie własne częstotliwości — FEM CPU

(problem-statement)=

Szukamy zespolonych częstotliwości własnych magnetyzowania wokół równowagi statycznej sprzężonej z pasywną domeną sprężystą. Sprzężenie zwrotne wyeliminowanych drgań tworzy wymierną zależność operatora magnetycznego od częstotliwości. Mody magnetyczne i mechaniczne hybrydyzują w pobliżu rezonansów.

(governing-equations)=

Przy konwencji $\exp(+\mathrm i\omega t)$ sprzężone równania FEM mają postać

```{math}
:label: dispersive-coupled
\begin{aligned}
Z_m(\omega)\psi+K_{qu}u&=0,\qquad
Z_m(\omega)=A_{qq}+\mathrm i\omega(G_{qq}+D_{qq}),\\
K_{uq}\psi+Z_u(\omega)u&=0,\qquad
Z_u(\omega)=K_{uu}+\mathrm i\omega D_{uu}-\omega^2 M_{uu}.
\end{aligned}
```

Dla dynamicznego demagu w obsługiwanym airboksie $Z_m$ obejmuje także
eliminację bloku Poissona na danej zespolonej amplitudzie własnej.
Gdy plan zawiera sprzężenia prędkościowe Barnetta, bloki $K_{qu}$ oraz
$K_{uq}$ zawierają ich wkład proporcjonalny do $\mathrm i\omega$.

Jeżeli $Z_u(\omega)$ jest odwracalne, eliminacja $u$ daje

```{math}
:label: dispersive-schur
T(\omega)\psi=0,\qquad
T(\omega)=Z_m(\omega)-K_{qu}Z_u(\omega)^{-1}K_{uq}.
```

Dla komórki periodycznej wektor $\mathbf k$ jest rzeczywisty i leży w podprzestrzeni osi periodycznych. Obwiednie magnetyczna i sprężysta spełniają periodyczne więzy węzłowe, a pole fizyczne otrzymujemy po pomnożeniu przez $\exp(-\mathrm i\mathbf k\cdot\mathbf r)$. W słabych formach obu przestrzeni używamy operatora

```{math}
:label: dispersive-bloch-gradient
\mathcal D_{\mathbf k}\varphi=\nabla\varphi-\mathrm i\mathbf k\,\varphi.
```

Zespolone sprzężenie funkcji testowych obowiązuje również w blokach mieszanych. Wszystkie bloki układu i operator Schura odnoszą się do tego samego $\mathbf k$. Statyczny stan $(\mathbf m_0,\mathbf u_0)$ jest stanem komórki w sektorze $\mathbf k=0$, a jego przemieszczenie jest przypięte do certyfikatu równowagi. Wybranie $\mathbf k$ dotyczy wyłącznie małych zaburzeń. Rzeczywista reprezentacja blokowa zachowuje zespolony ołówek. Wektory z EPS są rzutowane na fizyczny sektor zespolony przed oceną dodatniej częstości i certyfikacją Schura.

Część urojona $\operatorname{Im}\omega>0$ oznacza zanik amplitudy. Rozwiązanie przy biegunie $Z_u^{-1}$ lub z zerowym śladem magnetycznym wymaga osobnego traktowania. Operator $T$ oraz zrekonstruowane sprzężone równania muszą przejść niezależne kontrole rezyduum. Rezyduum akustyczne normujemy przez sumę iloczynów norm bloków $K_{uu}$, $\omega D_{uu}$, $\omega^2 M_{uu}$ z normą $u$ oraz bloków sprzężenia z normą $\psi$. Taka skala obowiązuje również wtedy, gdy symetria modu sprawia, że $K_{uq}\psi$ znika.

Jeżeli $B$ jest numerycznym przybliżeniem $Z_u^{-1}$ i $\|I-Z_uB\|_F<1$,
szereg Neumanna ogranicza normę odwrotności przez
$\|B\|_F/(1-\|I-Z_uB\|_F)$. Użycie odwrotności tego ograniczenia daje
dolną granicę $\sigma_{\min}(Z_u)$. Test dzieli ją przez $\|Z_u\|_F$
i uwzględnia błąd zaokrąglenia FP64 przy odrzucaniu punktów blisko bieguna.

(symbols-and-si-units)=

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $Z_m$ | Impedancja magnetyczna. | $\mathrm{J}$ |
| $Z_u$ | Impedancja mechaniczna. | $\mathrm{N\,m^{-1}}$ |
| $\omega$ | Zespolona częstość. | $\mathrm{s^{-1}}$ |
| $\mathbf k$ | Wektor falowy Blocha. | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf r$ | Położenie w komórce. | $\mathrm m$ |
| $\varphi$ | Skalarna funkcja bazowa obwiedni. | $1$ |
| $\mathcal D_{\mathbf k}\varphi$ | Gradient funkcji bazowej z fazą Blocha. | $\mathrm{m^{-1}}$ |
| $\mathbf m_0$ | Magnetyzowanie jednostkowe w równowadze. | $1$ |
| $\mathbf u_0$ | Przemieszczenie statyczne w komórce. | $\mathrm m$ |
| $\psi$ | Magnetyzowanie styczne. | $1$ |
| $u$ | Przemieszczenie. | $\mathrm{m}$ |
| $T$ | Magnetyczny operator NEP po eliminacji. | $\mathrm{J}$ |
| $A_{qq}$ | Hesjan magnetyczny. | $\mathrm{J}$ |
| $G_{qq}$ | Blok giroskopowy. | $\mathrm{J\,s}$ |
| $D_{qq}$ | Blok Gilberta. | $\mathrm{J\,s}$ |
| $K_{qu}$ | Sprzężenie do sektora magnetycznego. | $\mathrm{J\,m^{-1}}$ |
| $K_{uq}$ | Sprzężenie do sektora mechanicznego. | $\mathrm{J\,m^{-1}}$ |
| $K_{uu}$ | Sztywność sprężysta. | $\mathrm{N\,m^{-1}}$ |
| $D_{uu}$ | Tłumienie mechaniczne. | $\mathrm{N\,s\,m^{-1}}$ |
| $M_{uu}$ | Masa FEM. | $\mathrm{kg}$ |

(assumptions-and-validity)=

Domena sprężysta jest dyskretyzowana na tej samej siatce FEM. Model może mieć skończoną geometrię w trzech osiach lub skończoną grubość i periodyczność na wybranych osiach kartezjańskich. Obowiązują warunki mechaniczne zapisane w studium, sprzężenie magnetosprężyste i statyczny stan równowagi. Małe amplitudy magnetyczne i sprężyste definiują ważność modelu.

(python-api)=

`study.stages.add_dispersive_nep` przyjmuje `frequency_min_hz`, `frequency_max_hz`, `equilibrium_source`, `provider="finite_elastic_slab"` i `engine="slepc_real_eps_rational"`. Warunki mechaniczne, parametry tłumienia oraz materiały są częścią modelu FEM. W modelu okresowym należy zadeklarować siatkę PBC i mechaniczny `Periodic(pair_id)` dla tych samych szwów. Etap przyjmuje pojedynczy wektor. W komórce okresowej użyj `equilibrium_source="provided"` i pliku przemieszczeń z przypiętą sumą SHA-256. Ten sam stan równowagi można podać w etapach dla kolejnych wektorów.

| Parametr | Typ | Domyślnie | SI | Walidacja | Znaczenie | Realizacja | IR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| StudyStagesBuilder.add_dispersive_nep.equilibrium_source | str | relax | $1$ | relax albo provided z certyfikatem u0. | Źródło równowagi. | FEM CPU P1 FP64 | study.equilibrium_source |
| StudyStagesBuilder.add_dispersive_nep.frequency_min_hz | float | required | $\mathrm{Hz}$ | Skończone 0 < min < max. | Dolna granica okna. | FEM CPU P1 FP64 | study.frequency_min_hz |
| StudyStagesBuilder.add_dispersive_nep.frequency_max_hz | float | required | $\mathrm{Hz}$ | Skończone min < max i reprezentowalne 2π max. | Górna granica okna. | FEM CPU P1 FP64 | study.frequency_max_hz |
| StudyStagesBuilder.add_dispersive_nep.k_vector | Sequence[float] | (0, 0, 0) | $\mathrm{rad\,m^{-1}}$ | Skończony wektor. Niezerowe składowe wymagają rozpoznanej osi okresowej komórki. | Sektor przestrzenny. | FEM CPU P1 FP64 | study.k_vector |
| StudyStagesBuilder.add_dispersive_nep.provider | str | finite_elastic_slab | $1$ | finite_elastic_slab. | Model dyspersyjny. | FEM CPU P1 FP64 | study.provider |
| StudyStagesBuilder.add_dispersive_nep.engine | str | auto | $1$ | auto albo slepc_real_eps_rational. | Wybór algorytmu. | FEM CPU P1 FP64 | study.engine |
| StudyStagesBuilder.add_dispersive_nep.max_candidates | int | 24 | $1$ | 1..256. | Limit kandydatów spektralnych. | FEM CPU P1 FP64 | study.max_candidates |
| StudyStagesBuilder.add_dispersive_nep.backward_error_tol | float | 1e-08 | $1$ | (0, 1e-3]. | Błąd wsteczny Schura i bloku sprężystego. | FEM CPU P1 FP64 | study.backward_error_tol |
| StudyStagesBuilder.add_dispersive_nep.min_magnetic_participation | float | 1e-08 | $1$ | (0, 1]. | Minimalny udział energii magnetycznej. | FEM CPU P1 FP64 | study.min_magnetic_participation |
| StudyStagesBuilder.add_dispersive_nep.equilibrium_mechanics | EquilibriumMechanicalState \| None | None | $1$ | Certyfikat u0 z SHA-256 dla provided. | Przypięty stan przemieszczeń. | FEM CPU P1 FP64 | equilibrium_mechanical_state |

Przykład skończonej geometrii [fem_dispersive_nep_slab.py](../../examples/fem_dispersive_nep_slab.py).
W periodycznej geometrii użyj `study.pbc(x=True)` oraz `mechanical_bc.periodic(pair_id="x_faces")` przy szwie zgodnym z tą osią. Pakiet pól zawiera zespolone obwiednie w klasach periodycznych z odtworzeniem kolejności węzłów, wektor `k_vector_rad_per_m` i konwencję fazy.

```python
"""Passive damped YIG/GGG modes of a finite coupled FEM slab."""

import math

import fullmag as fm

# %% Create the finite, conforming film and substrate.
study = fm.study("dispersive_nep_yig_ggg")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(hmax=28.0e-9, order=1)
study.disable_demag()
study.exchange()

width = 45.0e-9
substrate_thickness = 160.0e-9
film_thickness = 16.0e-9
margin = 12.0e-9
study.universe(
    mode="manual",
    size=(width + 2 * margin, width + 2 * margin, substrate_thickness + film_thickness + 2 * margin),
    center=(0.0, 0.0, 0.5 * (film_thickness - substrate_thickness)),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=40.0e-9)
ggg = study.solid(
    fm.Box(width, width, substrate_thickness).translate((0, 0, -0.5 * substrate_thickness)),
    name="ggg",
    object_id="ggg-slab",
)
yig = study.geometry(
    fm.Box(width, width, film_thickness).translate((0, 0, 0.5 * film_thickness)),
    name="yig",
    object_id="yig-film",
)
damping = fm.MassProportionalDamping(eta_m_per_s=2.0e7)
ggg.elasticity = fm.Elasticity(
    symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9, rho=7080.0, damping=damping,
)
ggg.mechanical_bc.clamped(faces=("z-",))
yig.Ms = 140.0e3
yig.Aex = 3.7e-12
yig.alpha = 0.001
yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
yig.elasticity = fm.Elasticity(
    symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0, damping=damping,
)
yig.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic", B1=0.348e6, B2=0.696e6, include_rotation=False, anisotropy_reference="clamped",
)
bias_t = (4.0e-7 * math.pi) * (2.0 * math.pi * 5.0e9 / 2.211e5)
study.b_ext(0.0, 0.0, bias_t)
study.build_domain_mesh()

# %% Solve for static magnetization and displacement, then the complex spectrum.
study.save("u", every=1.0e-9)
study.stages.add_relax(
    stage_id="mechanical_equilibrium",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    mechanical_solver="direct",
    max_steps=2000,
    tolT=1.0e-8,
)
study.stages.add_dispersive_nep(
    stage_id="slab_spectrum",
    equilibrium_source="relax",
    engine="slepc_real_eps_rational",
    provider="finite_elastic_slab",
    frequency_min_hz=3.0e9,
    frequency_max_hz=7.0e9,
    max_candidates=24,
)
```

(problem-ir)=

`StudyIR::DispersiveNep` zapisuje źródło równowagi, okno częstotliwości, wymagania wobec rezyduum oraz metodę i fizyczne źródło dyspersji. Plan przypina tor FEM CPU P1 FP64.

(round-trip-and-failure-semantics)=

Jawna równowaga wymaga pliku przemieszczeń przypiętego przez SHA-256, deklarowanego rezyduum sprężystego oraz mierzonego testu magnetycznego momentu statycznego. Pochodzenie rezyduum sprężystego jest jawne w widmie. W skończonej geometrii źródło z relaksacji wymaga ukończonego etapu w tym samym przebiegu, rezyduum sprężystego zmierzonego przez solver i zapisu końcowego pola `u` w formacie migawki JSON. Wywołanie `study.save("u", every=...)` udostępnia tę migawkę w domyślnym profilu. Nieobsługiwane modele materiałowe, warunki przestrzenne lub metody zatrzymują planowanie albo obliczenie z określoną przyczyną.

Żądanie urządzenia i metody (requested intent) pozostaje w metadanych. Zrealizowany tor (resolved execution) podaje backend, urządzenie i precyzję. Błędy walidacji (validation errors) wskazują wejście i przyczynę przerwania. Niedopuszczone kombinacje (unsupported combinations) są jawnie odrzucane.

(discrete-realization)=

Pola magnetyczne i mechaniczne dzielą istniejące bloki FEM magnonu-polaronu. Reprezentacja z pomocniczymi amplitudami sprężystymi rozwiązuje dokładne rozszerzenie wymierne przy użyciu rzeczywistego SLEPc EPS i zespolonych par własnych. Oryginalny zespolony operator po eliminacji służy do certyfikacji każdej zachowanej pary własnej.

(implementation-mapping)=

Macierze pochodzą z `assemble_coupled_magnon_polaron_3d`. Niezależne rozwiązanie akustyczne i obliczenie rezyduum po eliminacji należą do obliczenia dyspersyjnego.

(validation)=

Sprawdzamy częstości układu o znanych biegunach, wymuszając odrzucenie osobliwego bloku akustycznego i modów bez amplitudy magnetycznej. Dyskretyzacja FEM ma odtworzyć hybrydyzację i znak tłumienia. Test produkcyjny wiąże wynik z rzeczywistym planem, parametrami materiałów i przyjętą równowagą.

W periodycznej płycie o skończonej grubości sprawdzamy rozszczepienie dwóch tłumionych modów z analitycznego równania magnetosprężystego w obu sektorach Blocha oraz rezonans przy Γ. Wszystkie próbki używają tego samego jawnego stanu równowagi. [fem_dispersive_nep_bloch_slab.py](../../examples/validation/fem_dispersive_nep_bloch_slab.py)

(limitations)=

Periodyczny tor FEM CPU P1 FP64 przyjmuje zgodne szwy magnetyczne i sprężyste oraz osie kartezjańskie. Klasy węzłów użyte w obu blokach muszą pokrywać się z klasami wyznaczonymi przez jawne pary siatki. Rozdzielony węzeł mechaniczny na szwie podlega odrzuceniu, gdy jednej parze siatki odpowiada kilka wierzchołków mechanicznych. Dla tej komórki wymagamy wyłączonej demagnetyzacji. Periodyczny stan sprężysty trzeba dostarczyć z zewnątrz, ponieważ relaksacja quasistatyczna FEM CPU nie obsługuje mechanicznych szwów periodycznych. Skończona geometria przy $\mathbf k=0$ zachowuje obsługiwany airbox Poissona. Sprawdzenie stanu statycznego w periodycznej geometrii obejmuje zgodność magnetyzacji i przemieszczenia na każdym szwie. Używa tolerancji $10^{-8}$ dla magnetyzowania jednostkowego i względnej tolerancji $10^{-8}$ względem największej składowej przemieszczenia. W tej samej klasie periodycznej składowe baz stycznych magnetyzowania muszą być zgodne z tolerancją bezwzględną $10^{-7}$.

Liczba znalezionych kandydatów jest ograniczona deklarowanym oknem i budżetem solvera. Strumieniowa certyfikacja bieguna dopuszcza do 4096 swobodnych stopni przemieszczenia. Warunki dla separacji biegunów i rezyduum Schura dotyczą publikowanych modów. Pasywny model obejmuje skończoną domenę sprężystą. Analityczna impedancja DtN ciągłego podłoża, prądy wirowe i porty radiacyjne wymagają odrębnych operatorów. FEM GPU, FDM CPU i FDM GPU wymagają odrębnych realizacji oraz kwalifikacji.

(scientific-bibliography)=

- [Güttel i Tisseur, The nonlinear eigenvalue problem](https://doi.org/10.1017/S0962492917000034).
- [SLEPc, EPS — Eigenvalue Problem Solver](https://slepc.upv.es/release/documentation/manual/eps.html).

(source-code-index)=

| Plik | Symbol | Odpowiedzialność |
| --- | --- | --- |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.hpp` | `assemble_coupled_magnon_polaron_3d` | Definiuje bloki magnetyczne i mechaniczne. |
| `backends/fem/cpu/frequency_domain/dispersive_nep/dispersive_nep.cpp` | `certify_original_schur_operator` | Rozwiązuje pomocniczą akustykę i mierzy rezyduum Schura. |
| `backends/fem/src/api.cpp` | `fullmag_fem_solve_dispersive_nep_v1` | Rozwiązuje wymierne rozszerzenie i stosuje bramki własne. |
| `packages/fullmag-py/src/fullmag/world.py` | `add_dispersive_nep` | Parametryzuje okno fizyczne, równowagę i solver. |
| `crates/fullmag-ir/src/spectral_stability.rs` | `DispersiveNepParametersIR` | Waliduje kanoniczne żądanie NEP. |
| `examples/fem_dispersive_nep_slab.py` | `study` | Definiuje tłumiony benchmark YIG/GGG. |
| `crates/fullmag-plan/src/dispersive_nep.rs` | `plan_fem_dispersive_nep` | Weryfikuje fazę i wspólne szwy komórki magnetosprężystej. |
| `examples/validation/fem_dispersive_nep_bloch_slab.py` | `study` | Sprawdza rozszczepienie magnetosprężyste przy obu znakach k. |
