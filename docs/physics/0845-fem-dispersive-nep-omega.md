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

Statyczne pole demagnetyzujące i jego podłużna poprawka stycznego hesjanu
są obliczane dla dostarczonej równowagi w sektorze $\mathbf k=\mathbf 0$.

```{math}
:label: dispersive-demag-equilibrium
\mathbf H_{\mathrm{demag},0}
=\mathcal H_{\mathrm{demag}}(\mathbf m_0;\mathbf k=\mathbf 0,\Gamma_{\mathrm{out}}).
```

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

Dla dynamicznego potencjału obwiedni $\delta\phi_{\mathbf k}$ blok Poissona i jego sprzężenie do magnetyzowania są

```{math}
:label: dispersive-demag-schur
\begin{aligned}
P_{\phi}(\mathbf k)\,\delta\phi_{\mathbf k} + A_{\phi q}(\mathbf k)\,\psi &= 0,\\
Z_m(\omega,\mathbf k) &= A_{qq}(\mathbf k) + \mathrm i\omega(G_{qq}+D_{qq})
  - A_{q\phi}(\mathbf k) P_{\phi}(\mathbf k)^{-1} A_{\phi q}(\mathbf k),\\
A_{q\phi}(\mathbf k) &= -\mu_0 A_{\phi q}(\mathbf k)^H.
\end{aligned}
```

W zapisie słabym $P_{\phi,ij}(\mathbf k)=\int_{\Omega}
(\mathcal D_{\mathbf k}\varphi_i)^*\cdot\mathcal D_{\mathbf k}\varphi_j\,dV$,
a $A_{\phi q,i,(j,b)}(\mathbf k)=-\int_{\Omega_{\mathrm{FM}}}
(\mathcal D_{\mathbf k}\varphi_i)^*\cdot(M_s N_j\mathbf e_{b,j})\,dV$.
Testem jest sprzężony zespolenie wiersz; faza nie jest nakładana po montażu.
Dla jawnego warunku Dirichleta $\delta\phi_{\mathbf k}=0$ na
$\Gamma_{\mathrm{out}}$ macierz $P_{\phi}(\mathbf k)$ jest hermitowska dodatnio
określona. Zatem
$-A_{q\phi}P_{\phi}^{-1}A_{\phi q}=
\mu_0 A_{\phi q}^{H}P_{\phi}^{-1}A_{\phi q}\succeq0$ jest wzajemną,
samoadiungowaną projekcją dynamicznego pola demagnetyzującego.

Dla rzeczywistych materiałów przeciwne sektory spełniają
$P_{\phi}(-\mathbf k)=P_{\phi}(\mathbf k)^*$ oraz
$A_{\phi q}(-\mathbf k)=A_{\phi q}(\mathbf k)^*$.
Wkład Schura jest hermitowski w każdym sektorze. Jest to relacja operatorów,
a nie założenie o identycznym przypisaniu identyfikatorów gałęzi.

```{math}
:label: dispersive-demag-reciprocity
P_{\phi}(-\mathbf k)=P_{\phi}(\mathbf k)^*,\qquad
A_{\phi q}(-\mathbf k)=A_{\phi q}(\mathbf k)^*.
```

Jeżeli $B$ jest numerycznym przybliżeniem $Z_u^{-1}$ i $\|I-Z_uB\|_F<1$,
szereg Neumanna ogranicza normę odwrotności przez
$\|B\|_F/(1-\|I-Z_uB\|_F)$. Użycie odwrotności tego ograniczenia daje
dolną granicę $\sigma_{\min}(Z_u)$. Test dzieli ją przez $\|Z_u\|_F$
i uwzględnia błąd zaokrąglenia FP64 przy odrzucaniu punktów blisko bieguna.

Część urojona $\operatorname{Im}\omega>0$ oznacza zanik amplitudy. Rozwiązanie przy biegunie $Z_u^{-1}$ lub z zerowym śladem magnetycznym wymaga osobnego traktowania. Operator $T$ oraz zrekonstruowane sprzężone równania muszą przejść niezależne kontrole rezyduum. Rezyduum akustyczne normujemy przez sumę iloczynów norm bloków $K_{uu}$, $\omega D_{uu}$, $\omega^2 M_{uu}$ z normą $u$ oraz bloków sprzężenia z normą $\psi$. Taka skala obowiązuje również wtedy, gdy symetria modu sprawia, że $K_{uq}\psi$ znika.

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
| $P_{\phi}(\mathbf k)$ | Hermitowska sztywność Poissona dla obwiedni Blocha. | $\mathrm m$ |
| $\delta\phi_{\mathbf k}$ | Dynamiczna perturbacja potencjału magnetostatycznego. | $\mathrm A$ |
| $A_{\phi q}(\mathbf k)$ | Sprzężenie źródła potencjału z perturbacją magnetyzowania. | $\mathrm{A\,m}$ |
| $A_{q\phi}(\mathbf k)$ | Sprzężenie potencjału z równaniem magnetycznym równe $-\mu_0 A_{\phi q}^H$. | $\mathrm{J\,A^{-1}}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni. | $\mathrm{N\,A^{-2}}$ |
| $\Gamma_{\mathrm{out}}$ | Oznaczona nieperiodyczna zewnętrzna granica obszaru Poissona. | $\mathrm{m^2}$ |
| $M_s$ | Magnetyzacja nasycenia. | $\mathrm{A\,m^{-1}}$ |
| $N_j$ | Skalarna funkcja bazowa dla stopnia swobody magnetycznego. | $1$ |
| $\mathbf e_{b,j}$ | Wektor bazy stycznej $b$ w węźle $j$. | $1$ |
| $\Omega$ | Dziedzina Poissona obejmująca próbkę i airbox. | $\mathrm{m^3}$ |
| $\Omega_{\mathrm{FM}}$ | Ferromagnetyczna część dziedziny Poissona. | $\mathrm{m^3}$ |
| $\varphi_i$ | Skalarna funkcja bazowa obwiedni potencjału. | $1$ |
| $\mathbf H_{\mathrm{demag},0}$ | Statyczne pole demagnetyzujące obliczone dla dostarczonej równowagi w sektorze Gamma. | $\mathrm{A\,m^{-1}}$ |
| $\mathcal H_{\mathrm{demag}}$ | Operator obliczający statyczne pole demagnetyzujące z konfiguracji magnetyzowania. | $\mathrm{A\,m^{-1}}$ |
| $dV$ | Miara objętościowa w słabym zapisie trójwymiarowym. | $\mathrm{m^3}$ |
| $t$ | Czas fizyczny w konwencji fazorowej. | $\mathrm s$ |
| $k_x$ | Składowa wektora Blocha wzdłuż osi x w teście płyty. | $\mathrm{m^{-1}}$ |
| $\rho$ | Gęstość masowa płyty. | $\mathrm{kg\,m^{-3}}$ |
| $C_{11}$ | Podłużna stała sprężystości w osi x. | $\mathrm{Pa}$ |
| $B_1$ | Stała sprzężenia heksagonalnego w przykładzie płyty. | $\mathrm{Pa}$ |
| $\eta$ | Współczynnik tłumienia proporcjonalnego do masy. | $\mathrm{s^{-1}}$ |
| $\langle u_x\rangle$ | Średnia objętościowa podłużnej obwiedni przemieszczenia. | $\mathrm m$ |
| $\langle\psi_1\rangle$ | Średnia pierwszej współrzędnej stycznej zaburzenia magnetycznego w płycie. | $1$ |

(assumptions-and-validity)=

Domena sprężysta jest dyskretyzowana na tej samej siatce FEM. Model może mieć skończoną geometrię w trzech osiach lub skończoną grubość i periodyczność na wybranych osiach kartezjańskich. Obowiązują warunki mechaniczne zapisane w studium, sprzężenie magnetosprężyste i statyczny stan równowagi. Małe amplitudy magnetyczne i sprężyste definiują ważność modelu. Okresowy NEP v1 wymaga jawnego Dirichleta na oznaczonej `Gamma_out`; ta granica nie może zawierać szwów okresowych. Ten sam wybór realizacji stosuje się do statycznego pola równowagi w Γ i dynamicznego pola przy zadanym $\mathbf k$.

(python-api)=

`study.stages.add_dispersive_nep` przyjmuje `frequency_min_hz`, `frequency_max_hz`, `equilibrium_source`, `provider="finite_elastic_slab"` i `engine="slepc_real_eps_rational"`. Warunki mechaniczne, parametry tłumienia oraz materiały są częścią modelu FEM. W modelu okresowym należy zadeklarować siatkę PBC i mechaniczny `Periodic(pair_id)` dla tych samych szwów. Etap przyjmuje pojedynczy wektor. W komórce okresowej użyj `equilibrium_source="provided"` i pliku przemieszczeń z przypiętą sumą SHA-256. Ten sam stan równowagi można podać w etapach dla kolejnych wektorów.

Granice okna muszą pozostać skończone i ściśle uporządkowane w $\mathrm{rad\,s^{-1}}$. Dwie sąsiednie liczby FP64 w $\mathrm{Hz}$ mogą po pomnożeniu przez $2\pi$ dać tę samą liczbę. Solver sprawdza to przed montażem macierzy. Częstotliwość środkową oblicza przez dodanie połowy szerokości okna do dolnej granicy.

| Parametr | Typ | Domyślnie | SI | Walidacja | Znaczenie | Realizacja | IR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| StudyStagesBuilder.add_dispersive_nep.equilibrium_source | str | relax | $1$ | relax albo provided z certyfikatem u0. | Źródło równowagi. | FEM CPU P1 FP64 | study.equilibrium_source |
| StudyStagesBuilder.add_dispersive_nep.frequency_min_hz | float | required | $\mathrm{Hz}$ | Skończone 0 < min < max. | Dolna granica okna. | FEM CPU P1 FP64 | study.frequency_min_hz |
| StudyStagesBuilder.add_dispersive_nep.frequency_max_hz | float | required | $\mathrm{Hz}$ | Skończone min < max również w rad/s. | Górna granica okna. | FEM CPU P1 FP64 | study.frequency_max_hz |
| StudyStagesBuilder.add_dispersive_nep.k_vector | Sequence[float] | (0, 0, 0) | $\mathrm{rad\,m^{-1}}$ | Skończony wektor. Niezerowe składowe wymagają rozpoznanej osi okresowej komórki. | Sektor przestrzenny. | FEM CPU P1 FP64 | study.k_vector |
| StudyStagesBuilder.add_dispersive_nep.provider | str | finite_elastic_slab | $1$ | finite_elastic_slab. | Model dyspersyjny. | FEM CPU P1 FP64 | study.provider |
| StudyStagesBuilder.add_dispersive_nep.engine | str | auto | $1$ | auto albo slepc_real_eps_rational. | Wybór algorytmu. | FEM CPU P1 FP64 | study.engine |
| StudyStagesBuilder.add_dispersive_nep.max_candidates | int | 24 | $1$ | 1..256. | Limit kandydatów spektralnych. | FEM CPU P1 FP64 | study.max_candidates |
| StudyStagesBuilder.add_dispersive_nep.backward_error_tol | float | 1e-08 | $1$ | (0, 1e-3]. | Maksymalny błąd wsteczny oryginalnego Schura i bloku akustycznego; przy demagnetyzacji także oryginalnego równania Poissona P1. | FEM CPU P1 FP64 | study.backward_error_tol |
| StudyStagesBuilder.add_dispersive_nep.min_magnetic_participation | float | 1e-08 | $1$ | (0, 1]. | Próg diagonalnej miary uczestnictwa sektorowego $E_m/(E_m+E_{mech})$; nie uwzględnia członów mieszających. | FEM CPU P1 FP64 | study.min_magnetic_participation |
| StudyStagesBuilder.add_dispersive_nep.equilibrium_mechanics | EquilibriumMechanicalState \| None | None | $1$ | Certyfikat u0 z SHA-256 dla provided. | Przypięty stan przemieszczeń. | FEM CPU P1 FP64 | equilibrium_mechanical_state |

Dla komórki okresowej z demagnetyzacją `auto` rozwiązuje się do Poissona
Dirichleta na jawnej `Gamma_out`; jawne Robin jest odrzucane dla tej ścieżki
NEP. Izolowana ścieżka Γ zachowuje wcześniejszy wybór warunku airbox.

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

`StudyIR::DispersiveNep` zapisuje źródło równowagi, okno częstotliwości, wymagania wobec rezyduum oraz metodę i fizyczne źródło dyspersji. Plan przypina tor FEM CPU P1 FP64. Żądany warunek magnetostatyczny zachowuje `auto` lub `poisson_dirichlet`; realizacja okresowego NEP zapisuje wybór Dirichleta oddzielnie dla Γ i signed nonzero $\mathbf k$.

(round-trip-and-failure-semantics)=

Jawna równowaga wymaga pliku przemieszczeń przypiętego przez SHA-256, deklarowanego rezyduum sprężystego oraz mierzonego testu magnetycznego momentu statycznego. Pochodzenie rezyduum sprężystego jest jawne w widmie. W skończonej geometrii źródło z relaksacji wymaga ukończonego etapu w tym samym przebiegu, rezyduum sprężystego zmierzonego przez solver i zapisu końcowego pola `u` w formacie migawki JSON. Wywołanie `study.save("u", every=...)` udostępnia tę migawkę w domyślnym profilu. Nieobsługiwane modele materiałowe, warunki przestrzenne lub metody zatrzymują planowanie albo obliczenie z określoną przyczyną.

`resolved_plan_sha256` identyfikuje kanoniczne bajty UTF-8 planu z uporządkowanymi kluczami. Zapis `resolved_fem_nep_plan.json` używa tych samych bajtów. Przy wczytywaniu starszych wyników v1 skrypt pomija białe znaki składni JSON, zachowując znaki w napisach i dokładną reprezentację każdej liczby.

Żądanie urządzenia i metody (requested intent) pozostaje w metadanych. Zrealizowany tor (resolved execution) podaje backend, urządzenie i precyzję. Błędy walidacji (validation errors) wskazują wejście i przyczynę przerwania. Niedopuszczone kombinacje (unsupported combinations) są jawnie odrzucane.

(discrete-realization)=

Pola statyczne i dynamiczne mają tę samą fizyczną `Gamma_out`, lecz odrębne przestrzenie potencjału. Istniejący `context_initialize_poisson` używa statycznej przestrzeni H1 P2 dla siatek bez piramid i redukcji tie; przy piramidach lub tie pozostaje przy P1. Dynamiczne $P_{\phi}(\mathbf k)$ NEP jest montowane w P1. Nie utożsamiamy więc macierzy ani projekcji statycznej i dynamicznej, a solver statyczny nie jest zmieniany. Statyczne $H_{\mathrm{demag},0}$ i podłużna poprawka hesjanu $A_{qq}$ są obliczane dla dostarczonej równowagi w sektorze $\mathbf k=\mathbf 0$. Dynamiczne zespolone bloki $P_{\phi}(\mathbf k)$, $A_{\phi q}(\mathbf k)$ i $A_{q\phi}(\mathbf k)$ używają tego samego operatora $\mathcal D_{\mathbf k}$ i quotientu węzłowego co magnetyzowanie i przemieszczenie. Jawny Dirichlet usuwa stopnie swobody tylko na oznaczonych zewnętrznych fasetach; atrybuty szwów są z nich wykluczone. Reprezentacja z pomocniczymi amplitudami potencjału i sprężystymi rozwiązuje rozszerzenie wymierne przy użyciu rzeczywistego SLEPc EPS w układzie real-split. Certyfikacja odtwarza oryginalny zespolony Schur i niezależnie sprawdza nieprzeskalowane równanie potencjału $P_{\phi}\delta\phi+A_{\phi q}\psi=0$.

(implementation-mapping)=

Macierze pochodzą z `assemble_coupled_magnon_polaron_3d`. Niezależne rozwiązanie akustyczne i obliczenie rezyduum po eliminacji należą do obliczenia dyspersyjnego.

(validation)=

Sprawdzamy częstości układu o znanych biegunach, wymuszając odrzucenie osobliwego bloku akustycznego i modów bez amplitudy magnetycznej. Dyskretyzacja FEM ma odtworzyć hybrydyzację i znak tłumienia. Test produkcyjny wiąże wynik z rzeczywistym planem, parametrami materiałów i przyjętą równowagą.

W periodycznej płycie o skończonej grubości sprawdzamy rozszczepienie dwóch tłumionych modów z analitycznego równania magnetosprężystego w obu sektorach Blocha oraz rezonans przy Γ. Wszystkie próbki używają tego samego jawnego stanu równowagi. Kontrakt natywny dodatkowo sprawdza zespolone bloki Poissona dla $+k$ i $-k$, wzajemność sprzężenia oraz residual oryginalnego równania potencjału i Schura w FP64. Kontrakt nie zastępuje walidacji częstotliwości ani zbieżności airbox. [fem_dispersive_nep_bloch_slab.py](../../examples/validation/fem_dispersive_nep_bloch_slab.py)

Dla dynamicznego demag okresowego test slabu używa tego samego przypiętego
$\mathbf u_0$ przy $\Gamma$, $+k$ i $-k$, jawnego Dirichleta na wygenerowanym
`Gamma_out` oraz wspólnego airboxa P1. Niezależny checker porównuje skończone
kapsle Dirichleta z kwadraturą Greena, Kittela w $\Gamma$, tłumione korzenie
hybrydowe i wzajemność widm tej płyty. Sprawdza również mierzalne
przesunięcie względem kontroli bez demagnetyzacji przy tym samym biasie.
[Przykład](../../examples/validation/fem_dispersive_nep_bloch_slab_dynamic_demag.py),
[niezależny checker](../../examples/validation/check_fem_periodic_demag_nep_oracle.py).

Dla symetrycznego filmu o grubości 16 nm obie wersje testu używają tylko heksagonalnego sprzężenia $B_1$. Przy $\mathbf m_0=(1,1,0)/\sqrt{2}$ pierwsza oś styczna wynosi $(-1,1,0)/\sqrt{2}$. Pochodna naprężenia wzdłuż osi x względem pierwszej współrzędnej stycznej jest równa $-B_1$. W teście z wektorem jednostkowym wzdłuż osi x pochodne obwiedni dające wkłady na przeciwległych ścianach okresowych znoszą się po całkowaniu. Pozostaje zależność

```{math}
:label: dispersive-slab-integral
\left[C_{11}k_x^2+\rho\left(-\omega^2+\mathrm i\eta\omega\right)\right]
\langle u_x\rangle=\mathrm i k_x B_1\langle\psi_1\rangle .
```

Każda średnia używa objętości czworościanów P1 z zapisanego planu. Obie strony mają jednostkę $\mathrm{N\,m^{-3}}$. Zmiana znaku tylko jednej obwiedni narusza ten związek przy niezerowym sprzężeniu, choć może zachować częstości własne. Test porównuje także obie obwiednie na każdym szwie. Czynnik fazy Blocha wchodzi już do pochodnej przestrzennej.

Dla modelu z demagnetyzacją tolerancja błędu częstości pojedynczego modu musi być mniejsza od jednej czwartej przewidywanego rozszczepienia. Odstęp gałęzi może różnić się o najwyżej 5% od odstępu pierwiastków niezależnego wielomianu czwartego stopnia. Te progi dotyczą przykładów płyty. W tym symetrycznym układzie kontrola porównuje obie gałęzie o dodatniej częstości i dodatnim zaniku dla przeciwnych znaków $k_x$.

W zarządzanym wykonaniu FEM CPU FP64 na siatce z 429 węzłami i 140 parami
periodycznymi kontrola przeszła przy $\Gamma$ i dla
$|k|=7{,}7570\times10^6\,\mathrm{rad/m}$. Częstotliwości hybrydowe w dodatnim
sektorze wyniosły 7,661736 i 7,695036 GHz. Względna różnica względem modelu
cienkiej warstwy nie przekroczyła $3{,}2\times10^{-5}$, a niedopasowanie
koniugacji sektorów było poniżej $10^{-7}$. Maksymalny błąd wsteczny Schura
wyniósł $7{,}31\times10^{-15}$. Są to wyniki dla tej siatki i zadanej
wysokości kapsli Dirichleta.

(limitations)=

Periodyczny tor FEM CPU P1 FP64 przyjmuje zgodne szwy magnetyczne i sprężyste oraz osie kartezjańskie. Klasy węzłów użyte w blokach magnetycznym, potencjałowym i mechanicznym muszą pokrywać się z klasami wyznaczonymi przez jawne pary siatki. Rozdzielony węzeł mechaniczny na szwie podlega odrzuceniu, gdy jednej parze siatki odpowiada kilka wierzchołków mechanicznych. Periodyczna demagnetyzacja NEP działa dla Γ i signed nonzero $\mathbf k$ z jawnym Dirichletem na oznaczonej `Gamma_out`, z wyłączeniem szwów. Robin jest odrzucany w tej ścieżce; izolowana ścieżka Γ zachowuje wcześniejsze obsługiwane warunki airbox. Periodyczny stan sprężysty trzeba dostarczyć z zewnątrz, ponieważ relaksacja quasistatyczna FEM CPU nie obsługuje mechanicznych szwów periodycznych. Sprawdzenie stanu statycznego w periodycznej geometrii obejmuje zgodność magnetyzacji i przemieszczenia na każdym szwie. Używa tolerancji $10^{-8}$ dla magnetyzowania jednostkowego i względnej tolerancji $10^{-8}$ względem największej składowej przemieszczenia. W tej samej klasie periodycznej składowe baz stycznych magnetyzowania muszą być zgodne z tolerancją bezwzględną $10^{-7}$.

Liczba znalezionych kandydatów jest ograniczona deklarowanym oknem i budżetem solvera. Strumieniowa certyfikacja bieguna dopuszcza do 4096 swobodnych stopni przemieszczenia. Publikowany mod musi spełniać warunki separacji biegunów oraz tolerancje błędów wstecznych Schura i bloku akustycznego; przy aktywnej demagnetyzacji sprawdzane jest również oryginalne równanie Poissona P1. Pasywny model obejmuje skończoną domenę sprężystą. Analityczna impedancja DtN ciągłego podłoża, prądy wirowe i porty radiacyjne wymagają odrębnych operatorów. FEM GPU, FDM CPU i FDM GPU wymagają odrębnych realizacji oraz kwalifikacji.

Przed publikacją każdego modu solver i warstwa zapisująca wynik stosują te same kryteria. Przy konwencji `exp(+i*omega*t)` ujemna część urojona częstości jest dopuszczalna do poziomu błędu numerycznego, równego iloczynowi $10^{-12}$ i większej z wartości $|\mathrm{Re}\,\omega|$ i $1\,\mathrm{rad}\,\mathrm{s}^{-1}$. Dolne oszacowanie względnej odległości od osobliwości bloku akustycznego musi wynosić co najmniej $10^{-10}$. Maksimum nieprzeskalowanych rezyduów blokowych `max_block_residual` nie może przekroczyć mniejszej z wartości `backward_error_tol` i $10^{-8}$. Zapisane normy są skończone i nieujemne. W wersji v1 wynik zawiera maksimum z uwzględnieniem bloku potencjału. Osobny błąd wsteczny odtworzonego równania Poissona jest sprawdzany w C++ i nie ma własnego pola w widmie.

(scientific-bibliography)=

- [Güttel i Tisseur, The nonlinear eigenvalue problem](https://doi.org/10.1017/S0962492917000034).
- [SLEPc, EPS — Eigenvalue Problem Solver](https://slepc.upv.es/release/documentation/manual/eps.html).
- [Körber et al., Finite-element dynamic-matrix approach for propagating spin waves](https://doi.org/10.1063/5.0107457). Kontekst dla zależności dipolarnego operatora od $\mathbf k$; nie jest źródłem realizacji obcięcia airbox Dirichletem używanej tutaj.

(source-code-index)=

| Plik | Symbol | Odpowiedzialność |
| --- | --- | --- |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.hpp` | `assemble_coupled_magnon_polaron_3d` | Definiuje bloki magnetyczne, mechaniczne i parametry Blocha. |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` | `assemble_coupled_magnon_polaron_3d` | Montuje nieprzeskalowane bloki dynamicznego Poissona na wspólnej przestrzeni P1. |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` | `unscale_and_certify_mode` | Sprawdza residual potencjału i descriptorowego ołówka w oryginalnych jednostkach. |
| `backends/fem/cpu/frequency_domain/dispersive_nep/frequency_window.hpp` | `from_hz` | Sprawdza kolejność i skończoność granic po konwersji z Hz na rad/s i wyznacza środek okna bez przepełniania sumy. |
| `backends/fem/cpu/frequency_domain/dispersive_nep/dispersive_nep.cpp` | `certify_original_schur_operator` | Rozwiązuje pomocnicze zagadnienia akustyczne i magnetostatyczne oraz mierzy residuum operatora Schura. |
| `backends/fem/cpu/frequency_domain/dispersive_nep/dispersive_nep.cpp` | `run_poisson_factor_reuse_probe` | Sprawdza trzy rozwiązania z jedną faktoryzacją operatora Poissona. |
| `backends/fem/tests/frequency_domain/dispersive_nep_contract.cpp` | `main` | Weryfikuje konwersję okna częstotliwości i ponowne użycie faktoryzacji w NEP. |
| `backends/fem/cpu/mfem/interactions/demag.cpp` | `compute_fresh_demag_field_for_magnetization` | Oblicza pole równowagi w sektorze Gamma z bieżącą realizacją statycznego airbox Poissona. |
| `backends/fem/cpu/mfem/interactions/demag_poisson_lifecycle.cpp` | `context_initialize_poisson` | Wybiera statyczną przestrzeń potencjału P2 albo P1 zależnie od geometrii i redukcji tie. |
| `backends/fem/src/api.cpp` | `fullmag_fem_solve_dispersive_nep_v1` | Rozwiązuje wymierne rozszerzenie i stosuje bramki własne. |
| `packages/fullmag-py/src/fullmag/world.py` | `add_dispersive_nep` | Parametryzuje okno fizyczne, równowagę i solver. |
| `crates/fullmag-ir/src/spectral_stability.rs` | `DispersiveNepParametersIR` | Waliduje kanoniczne żądanie NEP. |
| `examples/fem_dispersive_nep_slab.py` | `study` | Definiuje tłumiony benchmark YIG/GGG. |
| `crates/fullmag-plan/src/dispersive_nep.rs` | `plan_fem_dispersive_nep` | Weryfikuje fazę i wspólne szwy komórki magnetosprężystej. |
| `examples/validation/fem_dispersive_nep_bloch_slab.py` | `study` | Sprawdza rozszczepienie magnetosprężyste przy obu znakach k. |
| `examples/validation/fem_dispersive_nep_bloch_slab_dynamic_demag.py` | `study` | Dostarcza wspólną równowagę i próbki Γ, +k, −k z dynamicznym demagiem. |
| `crates/fullmag-runner/src/dispersive_nep.rs` | `nep_mode_certificate_is_valid` | Sprawdza pasywność, separację bieguna, uczestnictwo magnetyczne i normy błędów przed publikacją modu. |
| `examples/validation/_fem_spectral_certificates.py` | `check_nep_certificates` | Sprawdza spójność zapisanej częstości, tłumienia, flag i błędów każdego modu. |
| `examples/validation/check_fem_periodic_demag_nep_oracle.py` | `main` | Niezależnie sprawdza kapsle Dirichleta, dyspersję dipolową i wzajemność widm symetrycznej płyty. |
| `crates/fullmag-runner/src/dispersive_nep.rs` | `nep_mode_fields_are_valid` | Kontroluje obie zespolone obwiednie oraz ciągłość na okresowych parach węzłów przed zapisem. |
| `examples/validation/_fem_spectral_certificates.py` | `read_nep_plan` | Weryfikuje skrót kanonicznego planu również dla wcześniejszych plików z wcięciami. |
| `examples/validation/_fem_spectral_certificates.py` | `check_slab_fields` | Sprawdza szwy, układ współrzędnych i całkę z podłużnego równania sprężystości dla każdego modu. |
| `examples/validation/check_fem_periodic_demag_nep_oracle.py` | `check_hybrid_gap` | Sprawdza rozłączność gałęzi i wielkość rozszczepienia względem niezależnego wielomianu. |
