# Regionalne wymuszenie pola magnetycznego zależne od czasu

- Status: canonical physics and numerics contract; FDM CPU reference and FEM
  native field-drive paths exist; FDM GPU and FEM GPU remain qualification
  lanes for the comparison study below
- Owners: Fullmag core
- Last updated: 2026-10-08
- Decision: `docs/adr/0019-regional-field-drive-and-stage-time-semantics.md`
- Detailed implementation plan: `docs/audits/2026-07-15-fem-pbc-time-domain-field-drive-implementation-plan.md`
- Related physics: `docs/physics/0400-fdm-exchange-demag-zeeman.md`,
  `docs/physics/0410-fem-exchange-demag-zeeman-mfem-gpu.md`,
  `docs/physics/0900-native-fem-operator-contracts-and-validation.md`, and
  `docs/physics/0950-quasistatic-microwave-antenna-field-basis-and-k-selective-excitation.md`
- Hand-written masks (`B_ext.Add(mask, f(t))` of mumax3) are a separate source defined in
  `docs/physics/0922-masks-for-field-excitation.md`; they reuse the stage, energy and output
  semantics of this page

**Stan odbioru:** opis rozdziela kontrakt docelowy od dowodów wykonania.
Obecność kodu nie jest kwalifikacją czterech realizacji. Mapa źródeł i rozdział
publicznego API opisują bieżący kontrakt; pełny publiczny build i odbiór
numeryczny pozostają otwarte. Nie wolno traktować poniższych progów jako wyników testów.

(problem-statement)=
## 1. Scope and physical meaning

`RegionalFieldDrive` is a prescribed magnetic field whose spatial basis is
multiplied by a serializable function of time. It supports global excitation,
magnetic-object or magnetic-region excitation, and an optional geometry mask.
It is the canonical Fullmag equivalent of a MuMax-style field mask.

It is not a conductor, antenna field solve, Oersted field, electromagnetic
wave solve, or material region. `SolvedAntennaDrive` remains a separate source
family whose spatial basis is produced by the staged conductor workflow in
physics note 0950. A runtime must never substitute one source family for the
other.

The intended workflow is:

1. relax or minimize the magnetization with the static bias field;
2. transfer the final equilibrium snapshot to a time-evolution stage;
3. enable one or more regional drives in explicitly selected stages;
4. evaluate each waveform at every Runge--Kutta substage time;
5. publish the exact drive field used by the RHS, its energy, and the response;
6. analyse either the Gamma response of one periodic cell or `S(k,f)` of an
   open propagation supercell.

(governing-equations)=
## 2. Governing equations and SI units

For active drives `q=1,...,N_d`,

```{math}
:label: regional-drive-superposition
\mathbf B_{\mathrm{drive}}(\mathbf r,t)
=\sum_q B_q\hat{\mathbf e}_qS_q(\mathbf r)f_q(\tau_q),
\qquad
\mathbf H_{\mathrm{drive}}=\mathbf B_{\mathrm{drive}}/\mu_0.
```

`B_q >= 0` is authored in tesla, `e_q` is a normalized direction, `S_q` and
`f_q` are dimensionless, and `H_drive` is stored and consumed in ampere per
metre. A negative direction is represented by `e_q`, not a negative scalar
amplitude. Multiple drives superpose linearly and deterministically by stable
drive id.

The Gilbert equation is represented in the explicit form

```{math}
:label: regional-drive-llg
\frac{\partial\mathbf m}{\partial t}
=-\frac{\gamma_0}{1+\alpha^2}
\left[\mathbf m\times\mathbf H_{\mathrm{eff}}
+\alpha\mathbf m\times(\mathbf m\times\mathbf H_{\mathrm{eff}})\right],
```

where `|m|=1`, `gamma0=|gamma| mu0` has unit m/(A s), and

```{math}
:label: regional-drive-effective-field
\mathbf H_{\mathrm{eff}}=\mathbf H_{\mathrm{existing}}
+\mathbf H_{\mathrm{drive}}.
```

The drive energy and density are

```{math}
:label: regional-drive-zeeman-energy
E_{\mathrm{drive}}(t)=-\mu_0\int_{\Omega_m}M_s\mathbf m\cdot
\mathbf H_{\mathrm{drive}}\,dV,
\qquad
e_{\mathrm{drive}}=-\mu_0M_s\mathbf m\cdot\mathbf H_{\mathrm{drive}}.
```

There is no factor `1/2`: this is an imposed Zeeman field. Because the field is
time-dependent, total energy need not decrease during excitation.

(symbols-and-si-units)=
### 2.1. Symbole i jednostki SI

Poniższa tabela obejmuje także indeksy, dziedziny, miary i operatory.
Indeksy i wskaźniki są bezwymiarowe; norma i operator sumowania zachowują
jednostkę argumentu. Funkcje przestrzenne i czasowe opisują znormalizowany
kształt wymuszenia, nie prąd w amperach.

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\mathbf r$ | punkt obserwacji w przestrzeni | $\mathrm{m}$ |
| $t$ | czas fizyczny | $\mathrm{s}$ |
| $q$ | indeks aktywnego wymuszenia | $1$ |
| $N_d$ | liczba aktywnych wymuszeń | $1$ |
| $\sum_q$ | suma po aktywnych wymuszeniach | $1$ |
| $\mathbf B_{\mathrm{drive}}$ | indukcja zadanego wymuszenia | $\mathrm{T}$ |
| $\mathbf H_{\mathrm{drive}}$ | pole wymuszenia konsumowane przez LLG | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | przenikalność magnetyczna próżni | $\mathrm{H\,m^{-1}}$ |
| $B_q$ | nieujemna amplituda indukcji wymuszenia | $\mathrm{T}$ |
| $\hat{\mathbf e}_q$ | jednostkowy kierunek pola | $1$ |
| $S_q$ | profil przestrzenny amplitudy | $1$ |
| $f_q$ | przebieg czasowy wymuszenia | $1$ |
| $\tau_q$ | argument czasu przebiegu | $\mathrm{s}$ |
| $\mathbf m$ | znormalizowana magnetyzacja | $1$ |
| $\gamma_0$ | dodatnia stała żyromagnetyczna dla pola H | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\alpha$ | tłumienie Gilberta | $1$ |
| $\mathbf H_{\mathrm{eff}}$ | całkowite pole efektywne | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm{existing}}$ | pole pozostałych interakcji | $\mathrm{A\,m^{-1}}$ |
| $E_{\mathrm{drive}}$ | energia Zeemana od wymuszenia | $\mathrm{J}$ |
| $e_{\mathrm{drive}}$ | objętościowa gęstość energii | $\mathrm{J\,m^{-3}}$ |
| $\Omega_m$ | dziedzina magnetyczna | $\mathrm{m^3}$ |
| $M_s$ | magnetyzacja nasycenia | $\mathrm{A\,m^{-1}}$ |
| $dV$ | miara objętości | $\mathrm{m^3}$ |
| $\xi$ | współrzędna wzdłuż osi profilu sinc | $\mathrm{m}$ |
| $\operatorname{sinc}_\pi$ | sinc unormowany przez pi | $1$ |
| $S_{\mathrm{sinc}}$ | profil przestrzenny sinc | $1$ |
| $W$ | okno przestrzenne | $1$ |
| $W_{\mathrm{Hann}}$ | okno Hanna | $1$ |
| $\mathrm{period\_m}$ | skala argumentu sinc | $\mathrm{m}$ |
| $\mathrm{width\_m}$ | szerokość skończonego podparcia | $\mathrm{m}$ |
| $x$ | bezwymiarowy argument sinc | $1$ |
| $\pi$ | stała pi | $1$ |
| $\tau$ | argument czasu pojedynczego przebiegu | $\mathrm{s}$ |
| $t_{\mathrm{abs}}$ | czas absolutny symulacji | $\mathrm{s}$ |
| $t_{\mathrm{stage,start}}$ | początek czasu przebiegu dla etapu bez wznowienia | $\mathrm{s}$ |
| $t_{\mathrm{waveform,origin}}$ | absolutny początek przebiegu, zachowany przy wznowieniu | $\mathrm{s}$ |
| $S_G$ | przestrzenna obwiednia Gaussa z rzeczywistą nośną | $1$ |
| $r_x$ | współrzędna x punktu obserwacji | $\mathrm{m}$ |
| $r_y$ | współrzędna y punktu obserwacji | $\mathrm{m}$ |
| $x_c$ | środek obwiedni w osi x | $\mathrm{m}$ |
| $y_c$ | środek obwiedni w osi y | $\mathrm{m}$ |
| $x_o$ | niezależny początek nośnej w osi x | $\mathrm{m}$ |
| $\sigma_x$ | standardowa szerokość obwiedni w osi x | $\mathrm{m}$ |
| $\sigma_y$ | standardowa szerokość obwiedni w osi y | $\mathrm{m}$ |
| $\lambda$ | długość fali przestrzennej nośnej | $\mathrm{m}$ |
| $\varphi_s$ | faza przestrzenna w radianach | $1$ |
| $f$ | funkcja przebiegu czasowego | $1$ |
| $a$ | amplituda czasowego sinc; w analizie Gamma także indeks osi | $1$ |
| $f_c$ | częstotliwość odcięcia czasowego sinc | $\mathrm{Hz}$ |
| $t_0$ | środek czasowego sinc | $\mathrm{s}$ |
| $c$ | indeks komórki FDM; w analizie Gamma indeks osi | $1$ |
| $V_c$ | objętość komórki FDM i dziedzina jej całkowania | $\mathrm{m^3}$ |
| $\chi_{T_q}$ | wskaźnik dziedziny docelowej wymuszenia | $1$ |
| $w_{qc}$ | średnia profilu w komórce FDM | $1$ |
| $\mathbf H^0_{qc}$ | statyczna baza pola komórkowego | $\mathrm{A\,m^{-1}}$ |
| $i$ | indeks węzła FEM | $1$ |
| $\phi_i$ | funkcja kształtu P1 | $1$ |
| $M_i$ | wierszowa suma masy geometrycznej FEM | $\mathrm{m^3}$ |
| $w_{qi}$ | rzut profilu na węzeł FEM | $1$ |
| $\mathbf H^0_{qi}$ | statyczna baza pola węzłowego | $\mathrm{A\,m^{-1}}$ |
| $\mathbf R$ | wektor translacji okresowej | $\mathrm{m}$ |
| $\overline{\delta m}_a$ | ważona momentem zmiana magnetyzacji | $1$ |
| $m_a$ | składowa magnetyzacji w osi a | $1$ |
| $m_{0,a}$ | składowa magnetyzacji odniesienia | $1$ |
| $S_\Gamma$ | suma poprzecznych mocy binów odpowiedzi Gamma w bieżącym artefakcie | $1$ |
| $P_b$ | moc binu pierwszej składowej poprzecznej | $1$ |
| $P_c$ | moc binu drugiej składowej poprzecznej | $1$ |
| $b$ | indeks pierwszej osi poprzecznej | $1$ |
| $\nu$ | częstotliwość osi analizy Gamma | $\mathrm{Hz}$ |

Bieżący `build_gamma_response_with_detrend` używa normalizacji
`one_sided_abs_fft_squared_over_N_sum_window_squared`: pola nazwane `*_psd`
zawierają moc binu bezwymiarowej odpowiedzi, nie gęstość per Hz. Docelowa
gęstość widmowa wymaga osobnej, jawnej normalizacji częstotliwościowej;
nie wolno zmieniać jednostek przez samo przemianowanie osi.
W równaniu Gamma argument $\nu$ oznacza częstotliwość, nie bezwymiarową
funkcję czasową $f$.

Historyczne identyfikatory ilości:

| Quantity | Meaning | SI unit |
|---|---|---|
| `m` | reduced magnetization | 1 |
| `M_s` | saturation magnetization | A/m |
| `B_drive` | display view `mu0 H_drive` | T |
| `H_drive` | regional drive used by LLG | A/m |
| `E_drive` | regional-drive energy | J |
| `eden_drive` | regional-drive energy density | J/m3 |
| `B_q` | authored peak flux-density amplitude | T |
| `t`, `tau`, `t0` | time | s |
| `frequency_hz`, `cutoff_hz` | frequency | Hz |

`H_ant` remains the instantaneous field of `SolvedAntennaDrive`. It is not an
alias for newly authored regional drives. A deserialized legacy
`prescribed_zeeman_mask` records migration provenance while exporting the new
`H_drive` contract.

## 3. Target and spatial profile

The target defines which magnetic domain may receive the field:

- `global`: all active magnetic elements or cells;
- `object(object_id)`: one magnetic object;
- `region(object_id, region_id)`: one region of one magnetic object.

On a single FDM grid, the object target is the intersection of the active mask
with the certified owner of the magnetic state (`magnetic_object_id`). A matching
owner receives the drive in every active cell, including cells outside named
subregions. The legend may be empty. A missing owner or a different object,
including a transport-only object, makes the target invalid. Only an explicit
region target selects a region marker. This rule precedes spatial weighting and
does not change the conversion from $B$ in T to $H$ in A/m.

The spatial profile modulates amplitude within the target:

- `uniform`;
- `sinc(axis, period_m, center_m, width_m, window)`;
- `gaussian_plane_wave`, obecny w Python/IR i ścieżkach materializacji;
- `geometry_mask(object_id, envelope)`, where the mask object may be
  nonmagnetic and the envelope is uniform or sinc.

For `u=axis/|axis|` and `xi=u dot r-center_m`,

```{math}
:label: regional-drive-spatial-sinc
S_{\mathrm{sinc}}(\mathbf r)=\operatorname{sinc}_\pi
(\xi/\mathrm{period\_m})W(\xi),
\quad
\operatorname{sinc}_\pi(x)=\frac{\sin(\pi x)}{\pi x},
```

with the continuous value one at zero. `period_m` is positive and `axis` is
nonzero. Without `width_m`, `W=1`. With finite width, support is zero for
`|xi|>width_m/2`; `window=none` is one inside support and

```{math}
:label: regional-drive-spatial-hann
W_{\mathrm{Hann}}(\xi)=\sin^2\left[\pi\left(
\frac{\xi}{\mathrm{width\_m}}+\frac12\right)\right].
```

Dla `GaussianPlaneWaveFieldProfile` kod `spatial_point_value` realizuje
profil rzeczywisty, niezależny od z:

```{math}
:label: regional-drive-spatial-gaussian
S_G(\mathbf r)=\exp\left[-\frac12\left(
\frac{(r_x-x_c)^2}{\sigma_x^2}+\frac{(r_y-y_c)^2}{\sigma_y^2}
\right)\right]\cos\left[\frac{2\pi(r_x-x_o)}{\lambda}+\varphi_s\right].
```

$\sigma_x,\sigma_y,\lambda>0$. Parametry `center_x_m`, `center_y_m`
oznaczają $x_c,y_c$; `carrier_origin_x_m` oznacza $x_o$ i nie przesuwa
obwiedni. `sigma_x_m`, `sigma_y_m`, `wavelength_m`, `carrier_phase_rad`
odpowiadają pozostałym symbolom. To zadane pole, nie rozwiązanie prądu
w przewodniku i nie samodzielny dowód wzbudzenia propagującej fali spinowej.

Maska używa wskaźnika geometrii mnożącego envelope. Native FEM obsługuje
`Box`, `Cylinder`, `Translate`, `Difference`, `Union`, `Intersection`.
FDM używa kanonicznego `GeometryPredicate` i obsługuje także `Sphere`;
nie jest to deklaracja wsparcia Sphere w FEM. Geometria bez wspieranego
deterministycznego predykatu musi zostać jawnie odrzucona.

## 4. Stage clock, activation, and waveforms

Each stage has a stable, unique `stage_id`. A drive uses either
`all_time_evolution` or an explicit set of stage ids. The former includes run
stages and excludes relax/minimize stages. A constant drive may be explicitly
enabled during energy minimization; a dynamic drive is invalid there because
a minimizer has no physical clock.

The time argument is

```{math}
:label: regional-drive-stage-clock
\tau_q=\begin{cases}
t_{\mathrm{abs}}-t_{\mathrm{waveform,origin}},&\texttt{stage_local},\\
t_{\mathrm{abs}},&\texttt{absolute}.
\end{cases}
```

`stage_local` is the default. `TimeStageContextIR::waveform_origin_time_s`
zwraca zapisany origin, a dla starszych planów bez niego początek segmentu
$t_{\mathrm{stage,start}}$. Przy wznowieniu te dwie wartości mogą się różnić;
ponowne zerowanie fazy byłoby zmianą fizycznego wymuszenia.

W sekwencji zaakceptowanych etapów Run początek kolejnego Run jest sumą
początku pierwszego Run i czasów trwania poprzednich Run. Relaksacja oraz
inspekcje nie przesuwają tego zegara fizycznego. Wspólny kompilator etapów
przypisuje `stage_start_time_s` przed utrwaleniem katalogu; odczyt zimnego
katalogu sprawdza tę samą ciągłość. Zachowany jawny
`stage_waveform_origin_time_s` pozostaje niezmieniony. Początkowy czas musi
być skończony i nieujemny, a dodawanie dodatnich czasów trwania nie może
przepełniać zegara ani gubić całego przyrostu. Kwalifikacja dwóch Run z
sinusoidą `absolute` wymaga osobnego porównania z całką pola; test stałego
pola sam nie sprawdza fazy wymuszenia.
Artefakt początkowej magnetyzacji Run (`m_initial.json`) zapisuje fizyczny
początek etapu, a nie lokalne zero integratora. Gdy nie zaakceptowano żadnego
kroku, zapis końcowy również zachowuje ten początek; nie deklaruje postępu.
The closed waveform catalogue is:

| Kind | Definition |
|---|---|
| `constant` | `f(tau)=1` |
| `sinusoidal` | `sin(2 pi frequency_hz tau + phase_rad)+offset` |
| `pulse` | one for `t_on <= tau < t_off`, zero otherwise |
| `piecewise_linear` | linear interpolation, endpoint hold outside range |
| `sinc_pulse` | `a sinc_pi(2 cutoff_hz (tau-t0))` |

For sinc,

```{math}
:label: regional-drive-time-sinc
f(\tau)=a\frac{\sin(2\pi f_c(\tau-t_0))}
{2\pi f_c(\tau-t_0)},
```

evaluated with a stable series near zero. `f_c>0`, `t0>=0`, PWL times are
strictly increasing, and all values are finite. Docelowa kontrola ma ostrzegać
przy ogonie sinc na początku etapu większym niż `1e-4 |a|`; obecny
`validate_time_dependence` sprawdza domeny parametrów, nie tę estymatę ogona.
Raw Python or JavaScript callbacks
are forbidden because they cannot round-trip, reproduce, or execute on GPU.

(discrete-realization)=
## 5. FDM discretization

For active finite-volume cell `c`,

```{math}
:label: regional-drive-fdm-projection
w_{qc}=V_c^{-1}\int_{V_c}\chi_{T_q}(\mathbf r)S_q(\mathbf r)dV,
\qquad
\mathbf H^0_{qc}=\frac{B_q}{\mu_0}\hat{\mathbf e}_q w_{qc}.
```

Global uniform gives exactly one on active cells. Region markers give zero or
one. Klasyfikator FDM dowodzi inside/outside dla Box i propaguje wynik przez
Translate/CSG. Cylinder zawsze otrzymuje Boundary, tak samo fallback dla
innych predykatów: kwadratura adaptacyjna nie jest ograniczona wyłącznie do
rzeczywistych komórek brzegowych. Dowód inside/outside oszczędza integrację
tylko tam, gdzie faktycznie został wykonany. Smooth analytic sinc
profiles (sinc and Gaussian) use a fixed order-4 tensor Gauss rule, because discontinuity-driven
subdivision is neither necessary nor a valid smooth-profile performance
strategy. Bieżący `adaptive_cell_average` porównuje bezwymiarowe średnie
kwadratur absolutnym progiem `1e-6`, nie względnym błędem. Maximum
depth 10. Failure to converge is an error, not a centroid fallback. The
immutable cell basis can be multiplied by the waveform without spatial
reintegration at every RHS evaluation. Docelowy cache musi być niezależny
od waveform; obecny `resolve_fdm_regional_field_drives` hashuje jednak
`(drive, field_xyz)`, w tym waveform. Sam podpis nie dowodzi niezależnego reuse.

FDM CPU double is the reference implementation. FDM GPU may execute this
contract only through its own double-precision field, RHS, energy, and
trajectory parity gates; capability cannot be inherited from CPU. A study that
compares lanes must publish the requested and resolved lane separately and
must leave a lane pending when its runtime or mesh qualification has not
passed.

## 6. FEM P1 lumped-L2 projection

For P1 basis functions `phi_i`, the production FEM backend constructs

```{math}
:label: regional-drive-fem-projection
M_i=\int_{\Omega_m}\phi_i\,dV,
\qquad
w_{qi}=M_i^{-1}\int_{\Omega_m}\phi_i\chi_{T_q}S_q\,dV,
\qquad
\mathbf H^0_{qi}=\frac{B_q}{\mu_0}\hat{\mathbf e}_q w_{qi}.
```

Geometric lumped mass defines this projection. Material-weighted energy and
response moments need their own consistent Ms weighting (see 14.3); their
equivalence must be verified, not inferred from the existence of nodal fields.
Global uniform must produce
`w_i=1` on every active magnetic degree of freedom to solver tolerance. Version
1 rejects `fe_order != 1`; broadcasting nodal values to higher-order degrees
of freedom is forbidden.

The source-visible mixed `prism6`/`pyramid5`/`tet4` P1 time-domain path used by the
shared-domain comparison accepts the global uniform spatial profile exactly:
after MFEM publishes the magnetic nodal mass row sums, every active node gets
the prescribed field value and every air-only node gets zero. This lane does
not reinterpret a mixed cell as four tetrahedral vertices. Non-uniform
regional profiles remain on the tetrahedral projection path until an
element-family-specific MFEM projection is qualified; an unsupported mixed
profile must fail explicitly before time integration.

Production quadrature and basis construction belong to `backends/fem`. The
Rust planner resolves stable target markers, the closed geometry/profile
descriptor, stage activation, capability, and periodic topology, but does not
implement production FEM integration. A Rust projector may exist only as an
independent test oracle.

For tetrahedra, native FEM first applies the same conservative geometry-tree
classifier. Proven outside cells contribute zero and proven inside cells are
integrated directly. Smooth sinc profiles use a fixed order-4 Duffy/Gauss rule.
Only cut geometry-mask tetrahedra use:

1. AABB rejection and certified exact inclusion for supported convex cases;
2. fixed tetrahedral quadrature rules of order two and four for all four
   `phi_i chi S` integrals;
3. deterministic eight-way midpoint subdivision when the difference exceeds
   `1e-6` times sub-tetra volume;
4. maximum depth 10, after which materialization fails with element id and
   maximum depth; zapis estymaty błędu jest wymaganiem docelowej diagnostyki,
   nie polem bieżącego komunikatu;
5. division by `M_i`; inactive zero-mass nodes receive zero.

The subdivision diagonal and reduction order are deterministic and included in
the required basis signature. Pełny manifest tej sygnatury nie jest obecnie
publikowany przez `regional_field_drive.v1` (zob. rozdział 9).
Qualification requires Box/Cylinder volume error below
0.5% on the qualification mesh and at least linear convergence under `h/2`.

The immutable basis is rebuilt only when mesh topology/coordinates, magnetic
ownership, target/profile/amplitude/direction, or periodic classes change.
Docelowo zmiana wyłącznie waveform nie powinna jej przebudowywać.
Wymagane provenance obejmuje basis algorithm version, signature, extrema,
norms, weighted integral i materialization counters; nie są to obecnie
pola `RegionalFieldDriveManifest`.

## 7. Periodic boundary conditions

For static `k=0` PBC,

```{math}
:label: regional-drive-pbc
\mathbf m(\mathbf r+\mathbf R,t)=\mathbf m(\mathbf r,t),\qquad
\mathbf H_{\mathrm{drive}}(\mathbf r+\mathbf R,t)=
\mathbf H_{\mathrm{drive}}(\mathbf r,t).
```

Wymagany docelowy warunek: after projection, every periodic node class must contain equal basis values
within `atol + rtol max(|H_i|,|H_j|)`, with double defaults
`rtol=1e-12` and `atol=1e-9 A/m`. Mismatch fails materialization with pair,
axis, and maximum mismatch. Values must never be averaged to hide an invalid
profile. A local mask in a periodic unit cell represents its periodic repeat.

**Bieżąca różnica implementacji FEM CPU:**
`project_regional_field_drive_bases` dla zwykłej projekcji porównuje
maksymalną różnicę składowych z `1e-12 * max(1, abs(amplitude_h))`,
a dla wejścia preprojected porównuje każdą składową z
`1e-12 * max(1, abs(lhs), abs(rhs))`. Nie jest to powyższy warunek
`atol + rtol * max(...)`. Nie zmieniono progów w ramach uzupełniania
dokumentacji; zgodność tolerancji wymaga osobnej regresji i decyzji kontraktowej.

A homogeneous drive on one periodic cell excites only Gamma-compatible
response. Direct specification of nonzero Bloch phase belongs to a
Bloch/Floquet solver, not this `k=0` time-domain contract.

## 8. Time integration, events, and output cadence

Every explicit RK substage evaluates

```text
t_eval = t_n + c[s] * dt
tau_q = stage_local ? t_eval - waveform_origin : t_eval
lambda_q = waveform_q(tau_q)
H_drive = sum_q lambda_q * H0_q
H_eff = existing_effective_field(m_stage, t_eval) + H_drive
k_s = LLG(m_stage, H_eff)
```

Freezing the drive at `t_n` for a whole accepted step is invalid. This applies
to Heun, RK4, RK23, and RK45 on every executable lane.

Observation uses the same clock as the right-hand side. In the Rust reference
FEM, `FemLlgProblem::observe(state)` evaluates the drive, and with it `H_ext`,
`H_eff`, `E_ext`, `E_total` and the torque metrics, at `state.time_seconds`;
`E_ext` includes every enabled dynamic drive. Before 2026-11-02 it evaluated
the drive at $t=0$ and left dynamic drives out of `E_ext`. Analytic check
`observe_evaluates_time_dependent_external_field_at_state_time`: a sinusoidal
drive observed at a quarter period reports its peak amplitude and a negative
`E_ext` for $\mathbf m$ parallel to it, and zero at $t=0$.

The event scheduler works in absolute time and includes pulse edges, all PWL
knots, stage activation boundaries, and output times. A step is capped at the
next event. Pulse semantics are half-open; internal substages of a step ending
at an event use the left limit, and the next step starts with the right-limit
value. FSAL and cached RHS state are invalidated on an event or drive revision.

FFT products require exact uniform snapshots `t_start+n*dt_out`; the stepper
must land on those times rather than Fourier transforming irregular samples.
Docelowy odbiór obejmuje kontrolę Nyquista, rekomendację dziesięciu próbek
na okres przy cutoff sinc oraz zapis accepted/rejected steps, min/max dt,
event caps, field revision i norm drift. Nie są to pola samego walidatora
przebiegu. Obecne auto-sampling sinc stosuje guard 1.3, czyli częstość
próbkowania 2.6 razy cutoff; nie spełnia to samo przez się rekomendacji 10.
The double-precision norm-drift gate after
normalization is `1e-10` with no NaN or Inf.

(problem-ir)=
## 9. Canonical authoring and runtime contract

Python and UI author the same typed collection `field_drives`. A canonical
drive contains stable id, nonnegative `amplitude_B_T`, normalized direction,
target, spatial profile, waveform, time origin, and activation. New export
never emits `AntennaFieldSource(model="prescribed_zeeman_mask")`; import
migrates it deterministically and records
`migrated_from="prescribed_zeeman_mask"`.

ProblemIR uses tagged unions with unknown fields denied. Validation rejects
dangling object/region/stage ids, duplicate ids, zero direction, invalid sinc
or PWL data, unsupported geometry, dynamic minimizer activation, unsupported
backend/order/precision, and PBC-incompatible profiles.

(round-trip-and-failure-semantics)=
### 9.1. Intencja, wykonanie i odmowy

**Requested intent** i **resolved execution** są odrębne. **Validation errors**
oznaczają jawne odmowy danych lub referencji; **unsupported combinations**
nie mogą powodować ukrytej zmiany backendu, modelu pola ani projekcji.

Requested and resolved execution are both preserved. A forced unsupported lane
fails before the solver starts. There is no semantic fallback from a regional
drive to solved antenna, from FEM GPU to CPU, or from exact projection to a
centroid mask.

Native FEM receives the resolved semantic descriptor and performs production
projection. It owns reusable `H0_q`, a reusable instantaneous `H_drive`,
waveform descriptors, stage start time, revision, and materialization
diagnostics in the Zeeman interaction subsystem. The same instantaneous buffer
and revision feed `H_eff`, `E_drive`, and `H_drive` readback. No new physics is
added to `mfem_bridge.cpp` or as loose cross-cutting `Context` state.

Docelowy odbiór wymaga provenance obejmującego normalized drive JSON,
target/profile/basis signatures, PBC certificate, waveform/time origin,
stage activation/events, backend/precision/ABI, basis norms oraz quantity
revision map. Heavy fields use the binary data plane.

**Rzeczywisty manifest `regional_field_drive.v1`:**
`RegionalFieldDriveManifest` i `regional_field_drive_artifact` zapisują
`active_stage_id`, początki i koniec czasu, SHA256 JSON wymuszeń, liczbę i
deklaracje wymuszeń, harmonogram zdarzeń, `execution_engine`, `precision`
oraz `requested_outputs`. Nie zapisują obecnie sygnatury przestrzennej bazy,
jej norm, certyfikatu PBC, ABI ani mapy rewizji ilości. Pola
`fsal_invalidation_count` i `fsal_invalidation_times_s` są wyliczane przez
`resolved_stage_drive_discontinuities_with_origin`; opisują wymagany
harmonogram unieważnień, **nie zaobserwowane wywołania solvera**.
Nie wolno używać ich jako dowodu wykonania invalidation przy każdym zdarzeniu.

Przy wznowieniu segmentu artefakt zapisuje osobno absolutny początek segmentu
`stage_start_time_s` i początek przebiegu `waveform_origin_time_s`; czasy
zdarzeń i unieważnień FSAL są liczone względem drugiej wartości dla przebiegów
lokalnych etapu. Stare przebiegi zachowują `waveform_origin_time_s =
stage_start_time_s`.

(python-api)=
## 9.2. Publiczny Python i kompletny kontrakt parametrów wymuszenia

Tabele obejmują publiczny model `RegionalFieldDrive` i bezpośrednie fabryki
jego celów, profili, aktywacji oraz przebiegów. Kierunek/axis są normalizowane
w Python; serde/IR nie może zakładać, że zewnętrzny JSON przeszedł tę walidację.
Nieujemna `amplitude_B_T` nie ogranicza znaku przebiegu, profilu ani kierunku.

| Python | Typ | Domyślnie | SI | Walidacja / odmowy | Znaczenie | Wsparcie | ProblemIR |
|---|---|---|---|---|---|---|---|
| fm.RegionalFieldDrive.id | str | required | $1$ | niepusty; unikalny w kolekcji | niezmienna tożsamość | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].id |
| fm.RegionalFieldDrive.name | str | required | $1$ | niepusty; StudyFieldDriveRegistry odmawia duplikatu nazwy | nazwa prezentacyjna | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].name |
| fm.RegionalFieldDrive.target | FieldTarget | required | $1$ | typowany; istniejący obiekt/region sprawdza IR/planner | dziedzina odbioru | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].target |
| fm.RegionalFieldDrive.amplitude_B_T | float | required | $\mathrm{T}$ | skończony i >=0 | amplituda indukcji | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].amplitude_B_T |
| fm.RegionalFieldDrive.direction | Sequence[float] | required | $1$ | trzy skończone składowe; wektor niezerowy, normalizowany | kierunek pola | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].direction |
| fm.RegionalFieldDrive.spatial_profile | FieldSpatialProfile | required | $1$ | Uniform/Sinc/GaussianPlaneWave/GeometryMask; pozostałe typy odrzucone | baza przestrzenna | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile |
| fm.RegionalFieldDrive.waveform | TimeDependence | required | $1$ | obiekt z to_ir; pełny zamknięty katalog i liczby sprawdza IR | przebieg czasowy | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].waveform |
| fm.RegionalFieldDrive.time_origin | str | stage_local | $1$ | stage_local lub absolute, lowercase | semantyka zegara | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].time_origin |
| fm.RegionalFieldDrive.activation | DriveActivation or None | None -> all_time_evolution | $1$ | typowana aktywacja; referencje stage_id sprawdza IR | wybór etapów | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].activation |
| fm.RegionalFieldDrive.enabled | bool | True | $1$ | Python normalizuje przez bool; IR używa boolean | włączenie źródła | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].enabled |
| fm.RegionalFieldDrive.migration | dict[str,str] or None | None | $1$ | tylko migrated_from=prescribed_zeeman_mask; pozostałe odrzucone | provenance migracji | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].migration |
| fm.FieldTarget.global_domain() | bez parametrów | global | $1$ | bez object_id i region_id | cała domena magnetyczna | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].target.kind |
| fm.FieldTarget.object(object_id) | str | required | $1$ | niepusty object_id; bez region_id | jeden obiekt magnetyczny | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].target.object_id |
| fm.FieldTarget.region(object_id, region_id) | str, str | required | $1$ | obie tożsamości niepuste i rozwiązywalne | region obiektu | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].target.object_id/region_id |
| fm.UniformFieldProfile() | bez parametrów | uniform | $1$ | brak dodatkowych pól | stała baza przestrzenna | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.kind |
| fm.SincFieldProfile.axis | Sequence[float] | required | $1$ | trzy skończone składowe; niezerowy, normalizowany | oś profilu | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.axis |
| fm.SincFieldProfile.period_m | float | required | $\mathrm{m}$ | skończony >0 | skala sinc | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.period_m |
| fm.SincFieldProfile.center_m | float | 0.0 | $\mathrm{m}$ | skończony | przesunięcie wzdłuż osi | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.center_m |
| fm.SincFieldProfile.width_m | float or None | None | $\mathrm{m}$ | None lub skończony >0 | skończone podparcie | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.width_m |
| fm.SincFieldProfile.window | str | none | $1$ | none lub hann; lowercase | okno przestrzenne | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.window |
| fm.GaussianPlaneWaveFieldProfile.center_x_m | float | required | $\mathrm{m}$ | skończony | pozycja obwiedni | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.center_x_m |
| fm.GaussianPlaneWaveFieldProfile.center_y_m | float | required | $\mathrm{m}$ | skończony | pozycja obwiedni | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.center_y_m |
| fm.GaussianPlaneWaveFieldProfile.carrier_origin_x_m | float | required | $\mathrm{m}$ | skończony | niezależny początek nośnej | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.carrier_origin_x_m |
| fm.GaussianPlaneWaveFieldProfile.sigma_x_m | float | required | $\mathrm{m}$ | skończony >0 | skala przestrzenna | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.sigma_x_m |
| fm.GaussianPlaneWaveFieldProfile.sigma_y_m | float | required | $\mathrm{m}$ | skończony >0 | skala przestrzenna | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.sigma_y_m |
| fm.GaussianPlaneWaveFieldProfile.wavelength_m | float | required | $\mathrm{m}$ | skończony >0 | skala przestrzenna | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.wavelength_m |
| fm.GaussianPlaneWaveFieldProfile.carrier_phase_rad | float | 0.0 | $1$ | skończony | faza przestrzenna | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.carrier_phase_rad |
| fm.GeometryMaskFieldProfile.object_id | str | required | $1$ | niepusty; istniejąca geometria o wspieranym predykacie | obiekt maski, może być niemagnetyczny | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.object_id |
| fm.GeometryMaskFieldProfile.envelope | UniformFieldProfile or SincFieldProfile | UniformFieldProfile() | $1$ | Gaussian jako envelope jest odrzucany | obwiednia wewnątrz maski | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].spatial_profile.envelope |
| fm.DriveActivation.all_time_evolution() | bez parametrów | all_time_evolution | $1$ | bez listy stage_ids | tylko etapy ewolucji czasu | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].activation.kind |
| fm.DriveActivation.stage_ids(stage_ids) | Sequence[str] | required | $1$ | niepusta lista niepustych unikalnych ID; referencje sprawdza IR | jawny wybór etapów | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].activation.stage_ids |
| fm.Constant() | bez parametrów | constant | $1$ | brak dodatkowych pól | przebieg jeden | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].waveform.kind |
| fm.Sinusoidal.frequency_hz | float | required | $\mathrm{Hz}$ | skończony >0 | częstotliwość | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].waveform.frequency_hz |
| fm.Sinusoidal.phase_rad | float | 0.0 | $1$ | skończony | faza w radianach | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].waveform.phase_rad |
| fm.Sinusoidal.offset | float | 0.0 | $1$ | skończony | offset względem amplitudy | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].waveform.offset |
| fm.Pulse.t_on | float | required | $\mathrm{s}$ | skończony | początek impulsu, włącznie | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].waveform.t_on |
| fm.Pulse.t_off | float | required | $\mathrm{s}$ | skończony > t_on | koniec impulsu, wyłącznie | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].waveform.t_off |
| fm.PiecewiseLinear.points | Sequence[Sequence[float]] | required | $\mathrm{s}\times 1$ | >=2 pary skończonych liczb; czasy ściśle rosną | czas i bezwymiarowa wartość; endpoint hold | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].waveform.points |
| fm.SincPulse.cutoff_hz | float | required | $\mathrm{Hz}$ | skończony >0 | odcięcie idealnego sinc | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].waveform.cutoff_hz |
| fm.SincPulse.t0 | float | 0.0 | $\mathrm{s}$ | skończony >=0 | środek przebiegu | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].waveform.t0 |
| fm.SincPulse.amplitude | float | 1.0 | $1$ | skończony; może być ujemny | bezwymiarowa amplituda czasowa | Authoring wspólny; wykonanie według macierzy FDM/FEM CPU/GPU, bez dziedziczenia kwalifikacji | field_drives[].waveform.amplitude |

Ustawienia geometrii/materiału i integratora w poniższym przykładzie nie są
parametrami źródła: Box.size w metrach, Ms w A/m, Aex w J/m, alpha bezwymiarowe,
dt/until w sekundach, g bezwymiarowe. Są jawne, aby przykład nie zależał od
ukrytego stanu. Wzorzec etapowy:
`examples/fem_regional_field_drive_manufactured.py`; nie uruchamiamy
LLG podczas kontroli samego authoringu.

```python
# %% Study and magnetic body
import fullmag as fm

study = fm.study("regional_drive_contract")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
magnet = study.geometry(fm.Box(size=(4e-9, 4e-9, 4e-9)), name="macrospin")
magnet.Ms = 800e3
magnet.Aex = 13e-12
magnet.alpha = 0.01
magnet.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
study.b_ext(0.0, 0.0, 20e-3)
study.disable_exchange()
study.demag(enabled=False)
study.solver(integrator="rk4", dt=1e-14, g=2.0)

# %% Prescribed drive, not a conductor solve
drive = fm.RegionalFieldDrive(
    id="contract-drive",
    name="Contract sinusoid",
    target=fm.FieldTarget.global_domain(),
    amplitude_B_T=1e-3,
    direction=(0.0, 2.0, 0.0),
    spatial_profile=fm.UniformFieldProfile(),
    waveform=fm.Sinusoidal(frequency_hz=5e9),
    activation=fm.DriveActivation.stage_ids(["run"]),
)
study.field_drives.add(drive)

# %% Stage and outputs; definition does not execute LLG
study.tableautosave(1e-14, quantities=["time", "mx", "my", "mz", "E_drive"])
study.stages.add_run(stage_id="run", until=2e-12)
wire = drive.to_ir()
assert wire["direction"] == [0.0, 1.0, 0.0]
assert wire["waveform"]["frequency_hz"] == 5e9
```

Obiektowe `to_ir()` zwraca poniższy fragment kanonicznego
`ProblemIR.field_drives[]`; nie jest to kompletny snapshot problemu.
Backend/mode są intencją study, nie ukrytym polem regionalnego źródła.

```json
{
  "id": "contract-drive",
  "name": "Contract sinusoid",
  "kind": "regional",
  "enabled": true,
  "target": {"kind": "global"},
  "amplitude_B_T": 0.001,
  "direction": [0.0, 1.0, 0.0],
  "spatial_profile": {"kind": "uniform"},
  "waveform": {"kind": "sinusoidal", "frequency_hz": 5000000000.0, "phase_rad": 0.0, "offset": 0.0},
  "time_origin": "stage_local",
  "activation": {"kind": "stage_ids", "stage_ids": ["run"]}
}
```

Eksport `_render_regional_field_drive_expr` zachowuje typowane warianty;
migrację historycznego prescribed mask wykonuje
`_migrate_legacy_prescribed_field_sources`. Dowód lowering nie jest dowodem
zrealizowania etapu solvera ani zachowania niezapisanych draftów UI.

## 10. Gamma response qualification

The Gamma benchmark uses one 200 nm by 200 nm by 10 nm antidot cell with x/y
PBC and `periodic_airbox_k0` demag, a static x bias, and a small transverse
global drive, for example 1 mT in y with a 20 GHz sinc cutoff. The drive is
active only in the excitation stage. Runs at 0.5, 1, and 2 mT establish the
linear-response range.

With equilibrium `m0`, the moment-weighted response is

```{math}
:label: regional-drive-moment-response
\overline{\delta m}_a(t)=
\frac{\int M_s(m_a-m_{0,a})dV}{\int M_s dV}.
```

A Hann window is applied after explicit detrending choice. The artifact keeps
raw times, moments, windows, complex FFT, one-sided PSD, normalization, source
spectrum, units, and Nyquist frequency. Susceptibility is valid only where the
source spectrum exceeds `1e-6` of its maximum.

For equilibrium primarily along axis `a`, the Gamma spectral response is the
sum of both transverse powers,

```{math}
:label: regional-drive-gamma-psd
S_\Gamma(\nu)=P_b(\nu)+P_c(\nu),\qquad \{a,b,c\}=\{x,y,z\}.
```

The artifact therefore retains both transverse reference moments, both time
traces, both complex spectra, both component PSDs, and their combined
`S_Gamma`; a single selected component is insufficient as a Gamma response
definition.

**Ograniczenie aktualnego collectora:**
`append_requested_spin_wave_artifacts` obsługuje global/uniform i parę
`my`/`mz`, czyli osie poprzeczne względem x; nie wybiera dowolnych osi na
podstawie kierunku równowagi. Źródłowy ślad sumuje amplitudy bez składowej
`direction`. Poprawka zegara StageLocal używa teraz
`waveform_origin_time_s()` zamiast początku wznowionego segmentu; źródłowa
regresja arytmetyki obejmuje sinus, impuls, legacy i czas absolutny.
Wykonanie Rust/FFT po wznowieniu pozostaje nieweryfikowane. Ogólna podatność
wymaga dodatkowej naprawy kierunku źródła, nie tylko strukturalnego walidatora.

Qualification requires: zero-drive stability from `m0`; peak frequencies
stable below 0.5% for `dt/2`; mesh refinement below 2%; doubled small-signal
amplitude `2.0 +/- 5%` with peak shift below 0.5%; and FEM CPU/GPU double peak
parity below 0.5% with normalized PSD L2 below 5%.

## 11. Finite-k supercell qualification

Finite-k time-domain qualification uses an open propagation axis, optional
transverse PBC, a localized source, a central observation region, and damping
ramps at the open ends. It is a finite-domain propagation benchmark and not a
replacement for a Bloch eigensolver.

FEM nodal samples are not treated as a regular grid. A versioned sparse P1
sampling operator produces uniform `x_j` cross-sectional, `M_s`-weighted
averages. Plane/tetrahedron intersections use deterministic ownership and
triangulation. If a plane coincides with a shared tetrahedral face, the
smallest magnetic element index owns that face, implementing an exact half-open
cross-section convention without double area. Invalid slices without magnetic
mass remain masked. Spatial
sampling obeys `Delta x <= pi/k_max` with `k` stored in rad/m.

After subtracting `m0` and applying declared space/time windows, the dynamic
structure factor uses the convention `exp(+i(omega t-kx))`. Artifacts retain
complex response, PSD, axes, windows, normalizations, probe signature, invalid
mask, and source spectrum. Absorber qualification compares at least two ramps
and requires reflection amplitude at least 20 dB below the no-absorber case in
a declared time window.

**Ograniczenie aktualnego collectora:** `requested_finite_k_artifacts`
jest ścieżką FEM wymagającą co najmniej czterech zapisanych snapshotów
magnetyzacji i `H_drive` z identyczną osią czasu. Przed FFT nie odejmuje
jawnie stanu `m0`. Operator zwraca metadane nieważnych przekrojów, lecz
collector odmawia przy takich wierszach, zamiast wykonywać pełną analizę
z maską. Nie jest to jeszcze wykonanie całego powyższego kontraktu.

(assumptions-and-validity)=
(limitations)=
## 12. Assumptions, validity limits, and deferred work

- The field is prescribed and does not respond to magnetization.
- No conductor current, impedance, skin effect, radiation, circuit, or
  electromagnetic propagation is inferred.
- The first FEM realization is P1 and the first production GPU qualification
  is double precision.
- FEM GPU single, higher-order FEM, arbitrary expression callbacks, direct
  nonzero Bloch phase, and automatic nonlinear-response qualification are
  unsupported until their own contracts and gates pass. FDM GPU double is
  limited to the explicitly qualified regional-drive waveform set and remains
  unvalidated until the five-lane comparison evidence is complete.
- A sinc has infinite tails; the solver does not truncate it silently.

(validation)=
## 13. Validation and completeness gates

The feature is not complete until all of the following are evidenced:

1. Python/UI/SceneDocument/ProblemIR exact round-trip and legacy migration;
2. invalid-input, stage activation, capability, and no-fallback tests;
3. analytic waveform tables shared by Rust, C++, and CUDA;
4. FDM cell-average and FEM lumped-L2 projection refinement tests;
5. exact global uniform field and strict PBC class certificate;
6. RK substage-time order tests for every supported explicit integrator;
7. pulse/PWL event landing, FSAL invalidation, and exact output cadence;
8. one-source-of-truth field, energy, and readback revision tests;
9. managed container-backed native FEM CPU and GPU gates;
10. OpenAPI generation, resource lifecycle, binary data, and invalidation tests;
11. Explorer-to-Inspector, preview, quantity, and browser round-trip tests;
12. passing Gamma and finite-k publication-aligned benchmarks.

For the open, one-layer Py comparison workload, the minimum numerical evidence
is one common scalar table with `mx`, `my`, `mz`, `e_ex`, `e_demag`, `e_ext`,
`e_drive`, `e_ani`, `e_dmi`, and `e_total` for each of: Fullmag FDM CPU,
Fullmag FDM GPU, Fullmag FEM CPU, Fullmag FEM GPU, and the newest locally
verified MuMax3 executable. Every dynamic lane starts from the same declared
uniform `m0=(1,0,0)`; a separately measured relaxation result is not silently
transferred to only one lane. The workload must record no time-dependent full
magnetization snapshots. A chart may show a pending or not-applicable lane,
but it must not draw an absent result as zero.

Capability states remain `source_visible`, `executable`, or `validated` based
on these proofs. Source presence alone never promotes a lane.

(implementation-mapping)=
## 14. Realizacje i macierz dowodów

Fizyka jest wspólna. Poniższe statusy oznaczają odczytane źródła, nie pełny
odbiór numeryczny. Żaden wiersz nie dziedziczy kwalifikacji innego urządzenia.

| Solver | Device | Status | Faktyczna realizacja | Brakujący odbiór |
|---|---|---|---|---|
| FDM | CPU | source_visible | planner cell-average, Rust waveform i CPU RHS | refinement, event/RK, energia/readback i response benchmark |
| FDM | GPU | source_visible | planner na CPU, baza i mnożnik czasu w CUDA | double parity, każdy integrator, brak transferów per RHS |
| FEM | CPU | source_visible | MFEM P1/lumped projection, waveform C++, energia | spójne PBC tolerance, refinement, resume i native runtime |
| FEM | GPU | source_visible | projekcja na CPU, upload bazy i descriptorów, device materialization | device trajectory, energy/readback, runtime double parity |

### 14.1. FDM CPU

`resolve_fdm_regional_field_drives` wyznacza średnią komórkową przed RHS.
`RegionalFieldDriveTerm::multiplier_at` oblicza przebieg, a
`regional_field_drives_add_into_at_time` sumuje bazę do H_eff.
Nie całkuje profilu przestrzennego na każdym kroku. Obecny signature zawiera
waveform, dlatego niezależność cache od zmian przebiegu pozostaje wymaganiem.
RHS `llg_rhs_from_field_at` ma również wariant bez precesji; pokazane równanie
dotyczy włączonej precesji i samego momentu pola, bez dodatkowych direct torques.

### 14.2. FDM GPU

`regional_field_drive_component` konsumuje przygotowane bazy i descriptor
czasu w CUDA. To realizacja wspólnego sumowania, nie ponowne rozwiązanie
przewodnika. Obecność funkcji device nie potwierdza publicznego support dla
każdego profilu, integratora ani precyzji. Wymagane są rzeczywiste przebiegi
device z porównaniem do CPU i pomiarem transferów, nie tylko kompilacja.

Natywna redukcja Zeemana obejmuje zadane pole i regionalny drive. Adapter
rozdziela tę sumę na `E_ext` i `E_drive`, zachowując `E_total`. Ponowne
materializowanie tego samego zaakceptowanego stanu nie może drugi raz
odejmować drive. Pojedynczy globalny alias obiektu `free` otrzymuje te same
składowe i momentowo ważone m co wynik globalny; innych scope nie zastępuje
się globalną energią. Publikowane czasy pól, tabel i accepted-state identity
są fizyczne, podczas gdy native integrator i jego harmonogram pozostają
lokalne względem początku Run. Digest zegara powstaje po tej normalizacji. Gęstości CUDA
stosują ten sam podział: `eden_ext` obejmuje bias i statyczny profil,
`eden_drive` regionalny drive, a `eden_total` oba wkłady dokładnie raz.
Każdy regionalny wkład wynosi $-\mu_0 M_{s,i}\,\mathbf m_i\cdot\mathbf H_{\mathrm{drive},i}$
i jest ważony udziałem objętości komórki. Ten sam kernel obsługuje fp64 i fp32;
fp32 z sub-cell boundary correction pozostaje jawnie niedostępne.
Test ABI sprawdza lokalne $M_s$, maskę, legalne udziały objętości i całkę
zgodną z energią skalarną; historyczny wkład Oersteda zachowuje swój kontrakt.

### 14.3. FEM CPU

`project_regional_field_drive_bases` buduje bazy w przestrzeni P1, następnie
`materialize_regional_field_drive` mnoży je przez przebieg. Energia
`regional_field_drive_energy` używa Ms-weighted mass bilinear przy polu
elementowym materiału; w pozostałym przypadku sumy lumped z lokalnym Ms.
Nie należy utożsamiać tych dwóch dyskretnych realizacji materiału.
Tolerancje PBC w rozdziale 7 są jawnie nieuzgodnione. To osobny wymagany
odbiór, nie pretekst do uśrednienia sprzecznych węzłów.

### 14.4. FEM GPU

`gpu_regional_field_drive_upload` przenosi wyprojektowane na CPU bazy
i typowane parametry przebiegów do device. Kernel materializacji sumuje
bazy w chwili ewaluacji i zapisuje H_drive/H_eff. Nie jest to projekcja
FEM na GPU ani precompute conductor na GPU. Trzeba niezależnie potwierdzić
czas podetapów RK, energię i revision/readback po resume oraz parity double.

### 14.5. Zakres automatycznych kontroli

Przykład z rozdziału 9.2 wykonano na Python bez LLG; wynik `drive.to_ir()`
jest dokładnie równy pokazanemu JSON. Źródłowa regresja origin Gamma ma
wcześniejszy PASS 4/4; nie wykonuje Rust ani FFT. Mapa obok noty sprawdza
strukturę i jednoznaczność deklaracji, nie zgodność matematyczną ani numerics.
Wymagane kwalifikacje pozostają listą odbioru w rozdziale 13. Docelowa suma
dwóch osi poprzecznych dotyczy dowolnej równowagi, ale obecny collector realizuje
tylko my/mz; źródło podatności nadal wymaga naprawy kierunku.

(scientific-bibliography)=
## 15. Bibliografia naukowa

Równania Zeemana i dynamiki należą do standardowego modelu mikromagnetycznego.
Źródła poniżej uzasadniają model, nie kwalifikują kodu Fullmag. Definicje
Gaussa/sinc są jawnymi zadanymi funkcjami; nie aproksymują tutaj rozwiązania
Maxwella ani sprzężenia zwrotnego przewodnika.

- W. F. Brown Jr., *Micromagnetics*, Wiley (1963): energia i wariacyjny model;
  [dane bibliograficzne NIST](https://math.nist.gov/oommf/doc/userguide21a2/userguide/bibliography.html).
- T. L. Gilbert, *A Lagrangian formulation of the gyromagnetic equation of the
  magnetization field*, Phys. Rev. 100, 1243 (1955): tłumienie Gilberta;
  [dane bibliograficzne NIST](https://math.nist.gov/oommf/doc/userguide21a2/userguide/bibliography.html).
- L. Landau i E. Lifshitz, *On the theory of the dispersion of magnetic
  permeability in ferromagnetic bodies*, Physik. Z. Sowjetunion 8, 153–169 (1935);
  [wydanie zebrane](https://doi.org/10.1016/B978-0-08-036364-6.50008-9).
- J. R. Dormand i P. J. Prince, *A family of embedded Runge-Kutta formulae*,
  J. Comput. Appl. Math. 6, 19–26 (1980);
  [DOI](https://doi.org/10.1016/0771-050X(80)90013-3). Odbiór FSAL/eventów
  wymaga własnych testów Fullmag; cytowanie metody ich nie zastępuje.

(source-code-index)=
## 16. Indeks źródeł i dowodów

Linki wskazują niezmienny commit a9e094f5ab67d54167cbd464c58c4f7eb3250b06,
w którym poniższe deklaracje istnieją. Stable path + symbol jest kluczem mapy;
linia nie jest tożsamością. Kolumna dowodów jawnie rozróżnia source i runtime.
Regresje authoringu: `RegionalFieldDriveTests`; zegar: osobny skrypt source.
Żaden test Rust/native nie był kompilowany w tym etapie.

| Równanie/kontrakt | Ścieżka | Symbol | Realizacja | Dowód / ograniczenie | Link immutable |
|---|---|---|---|---|---|
| Authoring i to_ir regionalnego źródła | `packages/fullmag-py/src/fullmag/model/antenna.py` | `class RegionalFieldDrive` | wspólna | Python przykład wykonany; solver nie | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/packages/fullmag-py/src/fullmag/model/antenna.py) |
| Typowane cele global/object/region | `packages/fullmag-py/src/fullmag/model/antenna.py` | `class FieldTarget` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/packages/fullmag-py/src/fullmag/model/antenna.py) |
| Walidacja i lowering parametrów Gaussa | `packages/fullmag-py/src/fullmag/model/antenna.py` | `class GaussianPlaneWaveFieldProfile` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/packages/fullmag-py/src/fullmag/model/antenna.py) |
| Normalizacja osi i parametry sinc | `packages/fullmag-py/src/fullmag/model/antenna.py` | `class SincFieldProfile` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/packages/fullmag-py/src/fullmag/model/antenna.py) |
| Maska oraz uniform/sinc envelope | `packages/fullmag-py/src/fullmag/model/antenna.py` | `class GeometryMaskFieldProfile` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/packages/fullmag-py/src/fullmag/model/antenna.py) |
| Wybór etapów bez aktywacji Relax | `packages/fullmag-py/src/fullmag/model/antenna.py` | `class DriveActivation` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/packages/fullmag-py/src/fullmag/model/antenna.py) |
| Przebieg sinc i obiektowe lowering | `packages/fullmag-py/src/fullmag/model/energy.py` | `class SincPulse` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/packages/fullmag-py/src/fullmag/model/energy.py) |
| Rejestr nazw i tożsamości study | `packages/fullmag-py/src/fullmag/world.py` | `class StudyFieldDriveRegistry` | wspólna | przykład wykonany | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/packages/fullmag-py/src/fullmag/world.py) |
| Eksport typowanych wariantów | `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/antennas_fields.py` | `_render_regional_field_drive_expr` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/2b833fbe960431b266c999a7c2458287df30b684/packages/fullmag-py/src/fullmag/runtime/script_builder/domains/antennas_fields.py) |
| Migracja prescribed mask, nie conductor solve | `packages/fullmag-py/src/fullmag/model/problem.py` | `_migrate_legacy_prescribed_field_sources` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/packages/fullmag-py/src/fullmag/model/problem.py) |
| Kanoniczny regionalny descriptor | `crates/fullmag-ir/src/study.rs` | `RegionalFieldDriveIR` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-ir/src/study.rs) |
| Walidacja kolekcji, referencji i parametrów | `crates/fullmag-ir/src/validation.rs` | `validate_field_drives` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-ir/src/validation.rs) |
| Zamknięty katalog i domeny przebiegów | `crates/fullmag-ir/src/field_drive_validation.rs` | `validate_time_dependence` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-ir/src/field_drive_validation.rs) |
| Origin przebiegu i legacy fallback | `crates/fullmag-ir/src/plan.rs` | `TimeStageContextIR` | wspólna | source arithmetic; Rust niewykonany | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-ir/src/plan.rs) |
| Baza pola na aktywnych komórkach właściciela magnetyzacji lub regionu i podpis z przebiegiem | `crates/fullmag-plan/src/regional_field_drive.rs` | `resolve_fdm_regional_field_drives` | FDM CPU/GPU | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-plan/src/regional_field_drive.rs) |
| Sinc/maska/Gauss w punkcie kwadratury | `crates/fullmag-plan/src/regional_field_drive.rs` | `spatial_point_value` | FDM CPU/GPU | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-plan/src/regional_field_drive.rs) |
| Normalizowany sinc i przestrzenne okno | `crates/fullmag-plan/src/regional_field_drive.rs` | `sinc_value` | FDM CPU/GPU | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-plan/src/regional_field_drive.rs) |
| Skalar czasu mnożący statyczną bazę | `crates/fullmag-engine/src/fdm/shared/terms.rs` | `RegionalFieldDriveTerm` | FDM CPU | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-engine/src/fdm/shared/terms.rs) |
| Dodanie pola do H_eff tylko na aktywnych komórkach | `crates/fullmag-engine/src/fdm/cpu/fields/zeeman.rs` | `regional_field_drives_add_into_at_time` | FDM CPU | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-engine/src/fdm/cpu/fields/zeeman.rs) |
| Gilbert RHS z polem H i lokalnym alpha | `crates/fullmag-engine/src/fdm/cpu/fields.rs` | `llg_rhs_from_field_at` | FDM CPU | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-engine/src/fdm/cpu/fields.rs) |
| Device waveform i sumowanie składowej bazy | `backends/fdm/gpu/cuda/interactions/regional_field_drive.cuh` | `regional_field_drive_component` | FDM GPU | source_visible; parity niekwalifikowane | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/backends/fdm/gpu/cuda/interactions/regional_field_drive.cuh) |
| Lumped L2 projection i bieżące tolerancje PBC | `backends/fem/cpu/mfem/interactions/zeeman_regional_field.cpp` | `project_regional_field_drive_bases` | FEM CPU | source_visible; kontrakt tolerancji otwarty | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/backends/fem/cpu/mfem/interactions/zeeman_regional_field.cpp) |
| Skalowanie H0 przez waveform w czasie RHS | `backends/fem/cpu/mfem/interactions/zeeman_regional_field.cpp` | `materialize_regional_field_drive` | FEM CPU | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/backends/fem/cpu/mfem/interactions/zeeman_regional_field.cpp) |
| Zewnętrzna energia Zeemana bez czynnika 1/2 | `backends/fem/cpu/mfem/interactions/zeeman_regional_field.cpp` | `regional_field_drive_energy` | FEM CPU | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/backends/fem/cpu/mfem/interactions/zeeman_regional_field.cpp) |
| Gilbert RHS AoS bez kompozycji interakcji | `backends/fem/cpu/mfem/integrators/llg_rhs.cpp` | `llg_rhs_aos` | FEM CPU | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/backends/fem/cpu/mfem/integrators/llg_rhs.cpp) |
| Upload bazy CPU do device, nie GPU projection | `backends/fem/gpu/cuda/interactions/zeeman/regional_field_kernels.cu` | `gpu_regional_field_drive_upload` | FEM GPU | source_visible; parity niekwalifikowane | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/backends/fem/gpu/cuda/interactions/zeeman/regional_field_kernels.cu) |
| Harmonogram zdarzeń z waveform origin | `crates/fullmag-runner/src/time_events.rs` | `build_resolved_stage_event_schedule_with_origin` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-runner/src/time_events.rs) |
| Faktyczne pola provenance v1, nie pełny target manifest | `crates/fullmag-runner/src/regional_field_drive_artifacts.rs` | `RegionalFieldDriveManifest` | wspólna | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-runner/src/regional_field_drive_artifacts.rs) |
| Średnia ważona momentem | `crates/fullmag-runner/src/spin_wave_response.rs` | `moment_weighted_component` | analiza | source_visible | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-runner/src/spin_wave_response.rs) |
| Dwie składowe my/mz i ich suma bin powers | `crates/fullmag-runner/src/spin_wave_response.rs` | `build_gamma_transverse_response_with_detrend` | analiza | source_visible; osie ogólne nie | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-runner/src/spin_wave_response.rs) |
| Collector global/uniform i ograniczenie direction source | `crates/fullmag-runner/src/spin_wave_response.rs` | `append_requested_spin_wave_artifacts` | analiza | origin source regression 4/4; Rust/FFT nie | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-runner/src/spin_wave_response.rs) |
| Snapshoty FEM i odmowa nieważnych przekrojów | `crates/fullmag-runner/src/spin_wave_sampling.rs` | `requested_finite_k_artifacts` | analiza FEM | source_visible; pełne S(k,f) nie | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-runner/src/spin_wave_sampling.rs) |
| Regresje authoringu w repo, nie dowód solve | `packages/fullmag-py/tests/test_regional_field_drive.py` | `class RegionalFieldDriveTests` | wspólna | test source; nie uruchamiano w tym etapie | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/packages/fullmag-py/tests/test_regional_field_drive.py) |
| Wykonywalna arytmetyka origin collectora | `scripts/test_gamma_waveform_origin_source.py` | `class GammaWaveformOriginSourceTests` | analiza | wcześniejsze 4/4 PASS; source-only | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/scripts/test_gamma_waveform_origin_source.py) |
| Box/CSG classifier; Cylinder i fallback Boundary | `crates/fullmag-plan/src/regional_field_drive.rs` | `geometry_cell_relation` | FDM CPU/GPU | source_visible; runtime niekwalifikowane | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-plan/src/regional_field_drive.rs) |
| Gauss-Duffy smooth oraz adaptacja maski z max depth 10 | `backends/fem/cpu/mfem/interactions/zeeman_regional_field.cpp` | `integrate_profile_adaptive` | FEM CPU | source_visible; runtime niekwalifikowane | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/backends/fem/cpu/mfem/interactions/zeeman_regional_field.cpp) |
| Auto-sinc guard i rzeczywista częstość próbkowania | `crates/fullmag-plan/src/sampling.rs` | `resolve_auto_sampling_for_stage` | wspólna | source_visible; runtime niekwalifikowane | [źródło](https://github.com/MateuszZelent/fullmag/blob/a9e094f5ab67d54167cbd464c58c4f7eb3250b06/crates/fullmag-plan/src/sampling.rs) |
| Ciągłość zegara kolejnych Run | `crates/fullmag-application/src/script_pipeline_compilation.rs` | `advance_physical_clock` | wspólna | source_visible; kwalifikacja sinusoidy w toku |
| Wznowienie origin i odmowa resetu katalogu | `crates/fullmag-application/src/script_pipeline_acceptance.rs` | `physical_runs_keep_cumulative_clock_and_saved_waveform_origin` | wspólna | source_visible; CI w toku |
| Zegar początkowego i zerokrokowego końcowego artefaktu | `crates/fullmag-runner/src/artifacts.rs` | `resumed_run_artifacts_preserve_stage_start_without_accepted_steps` | FDM/FEM | source_visible; kwalifikacja w toku |
| Fizyczny zegar publikacji przed digestem | `crates/fullmag-runner/src/fdm/gpu/cuda/mod.rs` | `canonical_fdm_publication_clock` | FDM GPU | A10 CUDA/single zegar i energie PASS; regresje wymagają końcowego CI |
| Idempotentny rozdział energii regionalnej | `crates/fullmag-runner/src/fdm/gpu/cuda/execute.rs` | `split_native_regional_drive_energy` | FDM GPU | A9 RED zachowane; A10 energia/składowe PASS |

| Podział regionalnej gęstości energii | `backends/fdm/gpu/cuda/interactions/energy_density_fp64.cu` | `energy_density_kernel` | FDM GPU | RED A5 zachowane; GREEN A6/A7 fp64/fp32 i A10 public PASS |
