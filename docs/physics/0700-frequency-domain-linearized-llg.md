# Frequency-domain linearized LLG

Status: reference contract
Applies to: FEM eigen, dispersion, periodic and Floquet studies

The single canonical dynamic-pencil dictionary, typed frequency/shift units,
original-operator residual, reduced-order projection rules, and CPU/GPU lane
names are defined in
`0831-fem-dynamic-pencil-modal-response-and-krylov.md`. The equations below are
the physical specialization of that contract.

## Rząd pola magnetyzacji na geometrii Tet4

Zakres kwalifikacji obejmuje FEM CPU w podwójnej precyzji, relaksację PG-BB oraz wymuszoną odpowiedź w punkcie Γ. P1 pozostaje domyślną przestrzenią. Rząd magnetyzacji jest niezależny od rzędu interpolacji geometrii i potencjału. Wybór `study.fem_magnetization_order(2)` dotyczy całej domeny magnetycznej. Plan zawiera `fe_order=2`. Brak obsługi żądanej kombinacji wymaga jawnego błędu bez zmiany urządzenia lub rzędu. Geometria Gmsh pozostaje Tet4.

Współczynniki magnetyzacji zredukowanej $\mathbf c_i$ są bezwymiarowe. Pole $\mathbf m_h=\sum_i B_i\mathbf c_i$ na każdym magnetycznym czworościanie jest ciągłe w całej magnetycznej domenie. Dla P1 funkcje $B_i=\lambda_i$ to współrzędne barycentryczne. Dla P2 używamy dodatniej bazy Bernsteina MFEM, $B_i=\lambda_i^2$ oraz $B_{ij}=2\lambda_i\lambda_j$ dla $i<j$. Suma tych dziesięciu funkcji wynosi jeden. Współczynnik krawędziowy jest wspólny dla elementów przylegających do krawędzi. Wartość w połowie krawędzi wynosi $(\mathbf c_i+2\mathbf c_{ij}+\mathbf c_j)/4$. Próbkowanie, rysowanie oraz porównanie z danymi eksperymentalnymi wymagają ewaluacji tego wielomianu. Liniowy podgląd pokazuje wyłącznie ślad w wierzchołkach.

W dotychczasowym schemacie ze skupioną masą potrzebujemy dodatniej wagi $w_i=\int_{\Omega_m} B_i\,dV$ w m³. Na pojedynczym czworościanie z odwzorowaniem afinicznym daje to $V/4$ dla P1 i $V/10$ dla P2. Dla zakrzywionych elementów wagi obliczamy z całki z lokalnym wyznacznikiem jakobianu według [noty 0100](0100-mesh-and-region-discretization.md). W przypadku afinicznym suma wiersza zwykłej macierzy masy w wierzchołkowej funkcji Lagrange'a drugiego rzędu wynosi $-V/20$. Użycie jej jako dodatniej objętości zepsułoby równanie. Mimo tej samej przestrzeni wielomianów dyskretny warunek $|\mathbf c_i|=1$ w dodatniej bazie i skupiona masa nie są tożsame z więzami oraz macierzą masy w COMSOL. Nie zakładamy też pełnej normy interpolantu między stopniami swobody. Kontrolujemy zbieżność niezależnie.

Dla jednorodnego $M_s$ w $\mathrm{A\,m^{-1}}$, stałej wymiany $A$ w J/m, $\mathbf H_0$ w A/m i potencjału $u$ w A obowiązują

```{math}
:label: eq-0700-bernstein-magnetic-energy
 E = A\int_{\Omega_m}|\nabla\mathbf m_h|^2\,dV
 -\mu_0 M_s\int_{\Omega_m}\mathbf H_0\cdot\mathbf m_h\,dV
 +\tfrac12\mu_0\,a(u,u),\qquad
 a(u,v)=M_s\int_{\Omega_m}\mathbf m_h\cdot\nabla v\,dV .
```

Forma $a$ zawiera całkę $\nabla u\cdot\nabla v$ po całej domenie i istniejący człon brzegowy wybranego problemu Poissona. Sprzężenie zwrotne jest ujemnym transponowanym operatorem słabej dywergencji, podzielonym przez wagi magnetyczne. Dla $K_{ij}=\int_{\Omega_m}\nabla B_i\cdot\nabla B_j\,dV$ mamy
$\mathbf H_i=-(\mu_0 M_s w_i)^{-1}\partial E/\partial\mathbf c_i$
oraz $\mathbf H_{\rm ex,i}=-2A\sum_j K_{ij}\mathbf c_j/(\mu_0M_sw_i)$. Warunek wymiany jest naturalny. Kwadratura musi całkować iloczyn funkcji P2 z gradientem potencjału P2, a przy składaniu pełnej masy także wielomiany stopnia czwartego. Stałe pole ma zerowy wkład wymiany.

Relaksacja minimalizuje $E$ na iloczynie sfer z warunkiem stacjonarności $\max_i|\mathbf c_i\times\mathbf H_i|$ w A/m. Odpowiedź wymuszona wykorzystuje tę samą przestrzeń i pochodną pola. Dla $\exp(+i\omega t)$ i $\gamma_0>0$ w m/(A s) wymagamy dla każdego aktywnego współczynnika

```{math}
:label: eq-0700-bernstein-forced-torque
 i\omega(\mathbf q_i-\alpha\,\mathbf c_i\times\mathbf q_i)
 =-\gamma_0\left[\mathbf q_i\times\mathbf H_i+
 \mathbf c_i\times(D\mathbf H[\mathbf q]_i+\mathbf h_i)\right],
 \qquad \mathbf q_i\cdot\mathbf c_i=0.
```

Pole wymuszające $\mathbf h$ ma jednostkę A/m, $\omega$ to częstość kołowa w rad/s, $\alpha$ to nieujemne tłumienie Gilberta. Faza względna to $\arg(z_j\overline{z_1})$ dla zespolonych wartości $q_z$ z tej samej sondy geometrycznej na kolejnych końcach. Sumy całkowe wymagają wag, a strefy przecinające elementy wymagają kwadratury lub jawnego opisu aproksymacji.

Przed zakwalifikowaniem tego wariantu obowiązują [testy przestrzeni, operatorów i odpowiedzi wymuszonej](../superpowers/specs/2026-12-21-fem-magnetization-order-design.md). [Dokumentacja elementów MFEM](https://docs.mfem.org/html/classmfem_1_1H1Pos__TetrahedronElement.html) rozróżnia bazę dodatnią i węzłową. Dla próby odtworzenia [modelu Ni](https://zenodo.org/records/18552513) raportujemy również różnice względem geometrii kwadratowej, warunku zewnętrznego oraz sposobu relaksacji.

### Odczyt przy znanym polu wymuszającym

Przed normalizacją rozróżniamy pole i moment wymuszający. Redukcja na każdym natywnym torze FEM (CPU i GPU, brzegi otwarte i periodyczne, z DMI i bez) używa fizycznego pola zespolonego, łącznie z maską i fazą. Dla każdej aktywnej funkcji bazowej stosuje tę samą wagę, co równanie ze skupioną masą. Dla niezerowego wymuszenia

```{math}
:label: eq-0700-applied-field-projection
\begin{aligned}
S &= \sum_i w_i M_{s,i}\,\mathbf q_i\cdot\overline{\mathbf h_i},
& D &= \sum_i w_i\,\mathbf h_i\cdot\overline{\mathbf h_i},\\
\chi_{\parallel h} &= S/D,
& \overline p_{\rm abs} &= -\frac{\mu_0\omega\,\operatorname{Im} S}{2\sum_i w_i}.
\end{aligned}
```

Pole równoległe do lokalnego kierunku równowagi znika z licznika przez styczność odpowiedzi. Pozostaje w mianowniku. W bazie stycznej zorientowanej zgodnie z magnetyzacją z prawej strony równania bez czynnika objętościowego odzyskujemy składowe pola $(-b_{i2},b_{i1})/\gamma_0$. Odwzorowanie zachowuje obie kwadratury i znak. Dla zmiany globalnej fazy sumy $S$ i $D$ pozostają stałe. Raportowana podatność jest jednym rzutem. Wyznaczenie całego tensora wymaga niezależnych wymuszeń. Skończoną moc fizyczną raportujemy wyłącznie dla dodatniej objętości i przy zweryfikowanej normalizacji.

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\Omega_m$, $V$, $w_i$ | Domena magnetyczna, objętość elementu i waga magnetyczna współczynnika | $\mathrm{m^3}$ dla objętości i wagi |
| $i,j$, $\lambda_i$, $B_i$, $B_{ij}$ | Indeksy lokalne, współrzędna barycentryczna i skalarne funkcje kształtu | $1$ |
| $\mathbf c_i$, $\mathbf m_h$, $\mathbf q_i$ | Współczynnik równowagi, interpolant i zespolone zaburzenie | $1$ |
| $E$, $A$, $K_{ij}$ | Energia, stała wymiany i macierz sztywności bez stałej wymiany | $\mathrm{J}$, $\mathrm{J\,m^{-1}}$, $\mathrm{m}$ |
| $u,v$, $a(u,v)$ | Potencjał, funkcja testowa i forma biliniowa z warunkiem zewnętrznym | $\mathrm{A}$, $\mathrm{A^2\,m}$ dla formy |
| $M_s$, $M_{s,i}$, $\mathbf H_0$, $\mathbf H_i$, $\mathbf H_{\rm ex,i}$, $\mathbf h_i$ | Magnetyzacja nasycenia oraz pola przyłożone, efektywne, wymiany i RF | $\mathrm{A\,m^{-1}}$ |
| $D\mathbf H[\mathbf q]_i$ | Zmiana pola w kierunku zaburzenia | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$, $\gamma_0$, $b_{i1},b_{i2}$ | Przenikalność próżni, dodatni współczynnik precesji dla pola H i wymuszenie styczne po podzieleniu przez masę | $\mathrm{H\,m^{-1}}$, $\mathrm{m\,A^{-1}\,s^{-1}}$, $\mathrm{s^{-1}}$ |
| $S,D$, $\chi_{\parallel h}$, $\overline p_{\rm abs}$ | Całki odpowiedzi i wzbudzenia, podatność oraz średnia moc pochłonięta na jednostkę objętości | $\mathrm{A^2\,m}$ dla obu całek, $1$, $\mathrm{W\,m^{-3}}$ |
| $z_j$, $\arg(z_j\overline{z_1})$ | Zespolona składowa sygnału sondy i jej faza względem pierwszej sondy | $1$, $\mathrm{rad}$ |

## Convention

Fullmag uses SI units. Effective fields are stored in `A/m`. The LLG
precession coefficient used in frequency-domain operators is:

```text
gamma0 = mu0 * |gamma|
```

when `gamma` is stored in `rad/(s T)`.

The phasor convention is:

```text
m(r,t) = m0(r) + Re[delta_m(r) exp(+i omega t)]
H_eff[m] = H0 + Re[delta_H[delta_m] exp(+i omega t)]
```

with:

```text
|m0| = 1
m0 dot delta_m = 0
```

## Product Split

Frequency-domain authoring uses one linearized tangent-operator contract, but
it produces two separate study products:

- `modal_eigen` with UI label `Eigenmodes`,
- `driven_response` with UI label `Frequency Response`.

They are not interchangeable and neither product inherits execution status from
the other.

The modal product solves the generalized eigenproblem

```text
A q = lambda B q
```

with `lambda = i omega`.

The driven product solves the forced harmonic system

```text
(i omega B - A) q = b
```

at user-requested frequencies.

Both products use:

- `gamma0 = mu0 * |gamma|`,
- tangent variables `q`, not unconstrained three-component unknowns,
- manifest `analysis_family = "magnetic_frequency_domain"`,
- explicit `study_product = "modal_eigen"` or `study_product = "driven_response"`.

### Modal weights, linewidths and driven response

The eigensolve view displays $\eta_\nu$ from the source artifact and marks missing
weights as unavailable. Calibrated coupling or absorption requires the applied
RF polarization, a magnetic-domain measure that excludes airbox nodes, a
detection functional, and response normalization.

A solver-reported FWHM is retained as reported. When it is absent, the UI maps
a complex eigenfrequency to $2|\operatorname{Im} f_\nu|$, an effective
modal damping value to $2\alpha_{\mathrm{eff},\nu}\operatorname{Re}f_\nu$,
or a Gilbert-model estimate to $2\alpha E_\nu\operatorname{Re}f_\nu$.
Zero Gilbert damping gives zero estimated linewidth. The last estimate uses
material damping $\alpha$ and the computed modal ellipticity factor $E_\nu$.
The FWHM label identifies the method or solver report used for each value. A
run that ignores damping and reports no complex eigenfrequency has no derived
linewidth.

When every mode has a reported $\eta_\nu$ and every contributing mode has a
positive linewidth, the Control Room may display the unitless shape defined by
Eq. {eq}`eq-0700-qualitative-modal-envelope`.

Here $\mathcal{M}_+$ is the set of modes with positive reported weight and
$\mathcal{F}$ is the plotted frequency grid. The curve is normalized to its own
sampled maximum. To calculate susceptibility or absorbed power, use
`driven_response` with an explicit drive, detection functional and normalization.

## COMSOL parity requirements

`docs/comsol/Manual_for_Micromagnetics_Module.pdf` is not a Fullmag semantic
source, but it is a useful parity reference for user-facing frequency-domain
behavior. Fullmag must preserve the following product-level distinctions:

- Time-domain dynamics and frequency-domain dynamics are separate study
  surfaces.
- Frequency-domain dynamics means linearized LLG around a static equilibrium
  `m0`.
- Modal `eigenmodes` and driven `frequency_response` are separate solvers.
  The modal path solves the eigensystem; the driven path solves a forced
  harmonic linear system at requested frequencies.
- The dynamic magnetization perturbation `delta_m` is a complex phasor. Field
  resources and inspectors must expose `real`, `imag`, `abs`, and `phase`
  views.
- Mode animation is phasor reconstruction, not time integration:

```text
m_anim(r,t) = m0(r) + scale * Re[delta_m(r) exp(i (omega t + phi0))]
```

- A dynamic drive `delta_h` is a phasor. Public UI/API surfaces must not require
  users to encode the sinusoidal `sin(omega t)` or `cos(omega t)` factor by
  hand.
- For textured states, the equilibrium used by the frequency-domain study must
  come from an explicit static or relaxation stage, and artifacts must preserve
  the equilibrium provenance and residual diagnostics.
- Floquet/Bloch periodic studies use the phase convention owned by
  `docs/physics/0710-periodic-and-floquet-boundary-conditions.md`, including
  the `exp_minus_i_k_dot_delta_r` sign convention.
- Nonzero-k Floquet dynamic demagnetization has a source-visible CPU
  shared-domain `floquet_airbox` assembly boundary, but remains unsupported as
  a qualified production result until the complete complex operator is
  executed and passes residual, managed-runtime, and convergence gates. The
  current unqualified snapshot must fail closed rather than substitute a K0 or
  isolated operator.
- A modal `KSamplingIR::Path` is orchestrated as repeated single-k modal solves
  plus branch tracking. Each sample must use the most specific legal modal
  entrypoint for that sample: gamma-equivalent free-boundary `Full2x2`
  `FrequencyWindow` samples may use the production CPU selected-spectrum /
  shift-invert path, while no-demag `Full2x2` nonzero-k Floquet samples may use
  the native production CPU selected-spectrum path when the runner can build an
  explicitly labelled Bloch/Floquet tangent payload from periodic pair
  metadata. Reference/MVP nonzero-k dispersion artifacts must stay explicitly
  labelled as such and must publish `production_cpu_rejection_reason =
  "production_cpu_modal_nonzero_k_floquet_operator_missing"` only when that
  labelled payload path is unavailable. Native diagnostics also publish
  `required_operator_payload_kind = "bloch_floquet_tangent_operator"` on
  rejection so the presence of Floquet pair metadata is not mistaken for the
  actual production operator payload. The native modal C ABI can now carry a Floquet k-vector,
  phase convention, explicit Floquet periodic-pair tail, and a direct dense
  modal payload explicitly labelled as
  `payload_kind = "bloch_floquet_tangent_operator"`. Native production CPU may
  pass such an explicitly labelled payload into the selected-spectrum adapter.
  The runner has the algebraic materializer for that payload: a complex
  Bloch/Floquet generalized operator
  `K q = lambda M q` can be embedded as a real gyrotropic pencil with
  `K_embedded = diag(K_R, K_R)` and
  `B_embedded = [[0, -M_R], [M_R, 0]]`, producing the native
  `lambda = i omega` form for the selected-spectrum adapter. Native positive
  branches in the embedded form `v = [x, i x]` are reduced back to the physical
  complex tangent vector by recovering `x` and mapping
  `q = x_re + i x_im`. The Rust native modal wrapper and FEM eigen runner build
  the periodic-pair payload for each `KSamplingIR::Single` Floquet request from
  `MeshIR.periodic_node_pairs` plus matching
  `MeshIR.periodic_boundary_pairs[*].translation`, using
  `phase_rad = -k dot translation` for the current
  `exp_minus_i_k_dot_delta_r` convention. The native GPU modal lane is
  validated only for the K0 no-demag macrospin/Kittel field sweep through
  `gpu_dense_k0_macrospin_modal_eigen` and cuSolverDN dense generalized solve;
  dynamic demag-k, nonzero-k Floquet GPU modal dispersion, and broader
  sparse/matrix-free Floquet validation remain gated.
- A gamma-only k-path is a production-adapter proof, not a spin-wave dispersion
  proof: it may verify that multi-k orchestration preserves production CPU
  selected-spectrum provenance and mode-field sample remapping, but it must not
  be described as nonzero-k Bloch/Floquet dispersion.

## Linearized equation

The frequency-domain perturbation satisfies:

```text
i omega delta_m =
-gamma0 * (m0 x delta_H[delta_m] + delta_m x H0)
  + i omega alpha * (m0 x delta_m)
  + tau_lin[delta_m]
```

Equivalently, after projection to the local tangent basis:

```text
L q = i omega B_alpha q
```

where `q` contains the two tangent components of `delta_m` at each magnetic
node or cell, `L` is the projected linearized effective-field/torque operator,
and `B_alpha` is the mass/gyrotropic operator including the chosen damping
convention. Older notes may use `A` or `M` for the same roles; new production
contracts must spell out the operator definitions before mapping eigenvalues
to frequency.

For the modal product, Fullmag's canonical production convention is:

```text
lambda q = B_alpha^{-1} L q
lambda = i omega
```

or the algebraically equivalent generalized pencil:

```text
L q = lambda B_alpha q
lambda = i omega
```

For an energy-Hessian gyrotropic implementation with physical `G`, this means
the generalized solver matrix on the right-hand side is `B = -G`, because the
canonical phasor equation is `K phi = -i omega G phi`. A solver that reports
`lambda = i omega` must therefore solve `K phi = lambda (-G) phi` or publish a
different, explicitly derived mapping.

If a gyrotropic energy Hessian form is used instead, it must include the
phasor factor explicitly. With the `exp(i omega t)` convention and a real
skew-symmetric gyrotropic form `G`, the pencil is:

```text
K phi = -i omega G phi
```

not `K phi = omega G phi`, unless `G` has already been transformed into a
complex or Hamiltonian operator that contains the factor `i`. Documentation and
artifacts for such a transformed operator must name the transform and the
eigenvalue-to-`omega_rad_s` mapping.

If `K` is the second variation of physical magnetic energy in joules and
`gamma0 = mu0 * |gamma|`, the gyrotropic bilinear form uses:

```text
G_t(p, q) = integral (mu0 * Ms / gamma0) * eta dot (m0 x xi) dV
```

where `xi = T p` and `eta = T q`. A form using `Ms / gamma0` is valid only if
`K` has been defined as an effective-field form rather than an energy Hessian
in joules.

The artifact contract stores:

```text
omega_rad_s
frequency_hz = Re(omega) / (2 pi)
```

`line_width_hz` is meaningful only when the damping policy includes damping.
With the canonical `exp(i omega t)` convention, a decaying damped mode has:

```text
omega_complex = omega_r + i Gamma
exp(i omega_complex t) = exp(i omega_r t - Gamma t)
Gamma > 0
damping_rate_hz = Gamma / (2 pi)
linewidth_fwhm_hz = Gamma / pi
```

Any path using `exp(-i omega t)` must state that convention in the manifest and
must invert the corresponding signs consistently for LLG, absorption, Floquet
metadata, and linewidth.

## Tangent basis

For every magnetic degree of freedom `i`, choose an orthonormal local frame:

```text
(u_i, v_i, m0_i)
```

and represent perturbations as:

```text
delta_m_i = q_{2i} * u_i + q_{2i+1} * v_i
```

Production frequency-domain paths must not solve unconstrained three-component
eigenvectors as the final physical operator. A full three-component
representation is allowed only for debug export, temporary materialization, or
visual reconstruction from the tangent solution.

For non-uniform equilibria, tangent-frame variation is part of the operator
contract. A production FEM operator may interpolate reconstructed vector
fields `delta_m = T q`, or it may assemble directly in tangent coordinates, but
the chosen implementation must match the full-vector weak form. Promotion
requires a derivative/projection test on a non-uniform `m0` texture such as a
domain wall, vortex, or skyrmion.

The Zeeman energy Hessian for a fixed external field is zero, but the
linearized dynamics still contains the restoring/precessional term from the
static effective field:

```text
-gamma0 * P_T(delta_m x H0)
```

or its equivalent in the selected `L`/`K` formulation. A frequency-domain
operator that includes only second energy derivatives and omits this term is
not a valid FMR operator.

### Driven FEM CPU rows and the absolute phase

For an orthonormal tangent frame T, write u = T q, J v = m0 x v and
sigma = +1 or -1 for exp(i sigma omega t). With prescribed harmonic field
h, the magnetic strong rows of the Gilbert equation without extra torques are

```text
i sigma omega (u - alpha J u)
    + gamma0 J [delta_H[u] - (m0 dot H_eff,0) u] = -gamma0 J h.
```

Project both sides with T^T. The weak rows multiply **both** sides by the
nodal volume. Dividing by that same volume leaves units of 1/s on each side.
Python FrequencyResponse converts excitation_field_t to field_au_per_m in
ProblemIR once by division by mu0. The runner supplies the projected right
hand side. The CPU adapter must pass L and B_alpha to the canonical pencil
with their original signs, including when both are applied together. Flipping
both without changing the drive reverses the complex response.

For magnetic P1 tetrahedra with lumped mass, scalar exchange and free surfaces,

```text
V_i = sum_{t containing i} volume(t)/4
K_A,ij = sum_t A_t volume(t) grad(N_i) dot grad(N_j)
delta_H_ex,i = -2 sum_j K_A,ij (T_j q_j) / (mu0 Ms_i V_i).
```

Here V_i is in m^3, K_A in J, A_t in J/m, and all H fields in A/m.
Air tetrahedra contribute no magnetic mass. For open boundaries, include the
static longitudinal projections of exchange and demagnetization exactly once
alongside Zeeman and any other active terms. Perturbations must remain linear
and must not pass through a unit-vector normalization. Dynamic demagnetization
acts on the reconstructed Cartesian perturbation with zero magnetization in air.

For uniform first-order uniaxial anisotropy Ku1 (J/m^3) with unit axis a,
the local transverse field and the longitudinal shift use the same coefficient
Hk_i = 2 Ku1 / (mu0 Ms_i) in A/m. Their combined contribution before precession is

```text
Hk_i [(a dot u_i) a - (a dot m0_i)^2 u_i].
```

The local anisotropy block applies both parts on every lane. The open CPU
ABI defines its static longitudinal row as
`m0 dot (H_ex0 + H_demag0 + H_ani0)`. Its adapter removes `m0 dot H_ani0`
before the common operator. Keeping both would subtract the anisotropy field
twice and move the resonance of an aligned macrospin from `gamma0 (H0 + Hk)`
to `gamma0 (H0 + 2 Hk)`.

The magnetic driven-response descriptor carries one Hk. For active Ku1, use
the common positive Ms of the magnetic nodes, including a uniform nodal
override of the material default. Exclude air from this uniformity check
using the same magnetic indices as the tangent operator. Reject varying
magnetic Ms with active Ku1 before dispatch, including when exchange is off.
Without Ku1 the exchange row scales retain their nodal Ms. Do not discard
elementwise Ms or active elementwise A when lowering an eigen proxy to a
magnetic response plan that cannot encode these coefficients. This restriction
does not apply to the independently assembled eigenproblem. The public
mixed P1 v3 scope already rejects FrequencyResponse as an unsupported study.
The coefficient check protects the separate internal conversion from the
modal representation and does not enable that study for mixed v3 meshes.

For m0 = +z, H0 along +z and an x-directed drive, put
d = gamma0 H0 + i sigma alpha omega and D = d^2 - omega^2.
The exported solution must have u_x = gamma0 h_x d / D,
u_y = -i sigma omega gamma0 h_x / D, u_z = 0. Check below and at resonance
with positive damping for both phasors through the production solver. Also
compare the full directional derivative against a central difference of the
projected torque on a nonuniform texture with unequal masses. A separate
reconstruction of the physical residual from exported XYZ is required for
woodpile qualification. A Krylov residual tests the supplied matrix only.
These requirements do not certify GPU, periodic, consistent-mass or modal
execution. Production validation remains **NOT VERIFIED**.

## Static equilibrium requirement

The input equilibrium should satisfy:

```text
m0 x H0 ~= 0
```

The diagnostics artifact must expose at least:

- maximum `|m0 x H0|`,
- maximum `||m0| - 1|`,
- residual norms for exported modes when available.

If the equilibrium is not sufficiently static for the selected study, the
planner or runner should emit a capability diagnostic or reject the study
instead of silently exporting misleading eigenfrequencies.

## Driven-response residual stop policy

Production driven-response solvers must report both tracked Krylov residuals
and recomputed true residuals when available. A tracked GMRES residual alone is
not enough to publish convergence.

When the study sets no response tolerance, every production lane certifies
`||f - A q|| / ||f|| <= 1e-6`. Near resonance the operator amplifies a residual
by up to about `1/alpha`, so the earlier default `1e-3` did not bound the
spectrum of a low-damping material. In a 1D exchange-line surrogate with
`alpha = 1e-3` and 53 frequencies, compared with exact LU, the largest relative
error of the absorbed power was `3e-1` for `1e-3` and `3e-4` for `1e-6`.
Dynamic demagnetization is itself an iterative Poisson solve inside every
Krylov step, and its error limits the residual that the outer iteration can
reach. Without an authored `study.fem_demag_solver(...)` policy the response
provider therefore uses an inner relative tolerance of `1e-10`. In the same
surrogate with a nonlocal term, an inner error of `1e-8` left 1 of 40 points
above `1e-6`, and `1e-10` left none down to `alpha = 2e-4`. These numbers
come from an independent surrogate, not from the production binary. An authored
response or demag tolerance is always used unchanged. The solver is the only
owner of both defaults. Recipes and examples forward an explicit
`FULLMAG_FMR_RESPONSE_RTOL` or `FULLMAG_FMR_DEMAG_RTOL` and set no value of
their own. Calling `study.fem_demag_solver()` without `rtol` authors `1e-8`,
so pass `rtol=1e-10` or leave the call out when the study has a driven
response. The solver diagnostics report the applied values as
`solver_relative_tolerance` and `demag_solver_relative_tolerance`.

The same default policy allows `2000` inner iterations per Poisson solve,
reported as `demag_solver_max_iterations`. `FULLMAG_FMR_DEMAG_MAX_ITERATIONS`
overrides it. The general limit of `500` is too low for `1e-10` on a fine
periodic airbox mesh, where a rejected warm start and its cold retry share one
limit. A solve that reaches the limit fails with an error and returns no
spectrum. Whether `2000` is enough for every production mesh is not yet
measured. An authored `study.fem_demag_solver(...)` policy keeps its own limit,
which is `500` unless `max_iterations` is set.

For long production GMRES runs, Fullmag applies the v5 stagnation guard:

```text
if relres_256 / relres_0 > 0.9 and relres_256 > 1e-2:
    status = solve_error
    stop_reason = stagnated
```

This guard is a runtime safety policy, not a physics tolerance. It prevents
large periodic-airbox or Schur-reduced workloads from consuming the full
8192-iteration budget after early residual evidence already shows no useful
contraction. A stagnated result is an invalid frequency-response solve and must
not be promoted to a solved production point.

### Odpowiedź wymuszona w wielomateriałowym FEM ze wspólnym powietrzem

Zakres uzupełnia noty o kwadratowym odwzorowaniu, przekazaniu PG-BB i operatorze RF. W tym teście przyjmujemy FEM CPU w podwójnej precyzji, mapę geometryczną stopnia dwa na siatce Tet4, magnetyzację Bernstein P1 albo P2 oraz potencjał skalarny P2 w całym obszarze z powietrzem. Materiał jest stały na komórce. Pole zewnętrzne jest stałe, a pole efektywne w równowadze może być niejednorodne. Wspólne współczynniki na styku zakładają ciągłość kierunku magnetyzacji. Obowiązują warunek swobodnej wymiany, skalarne dodatnie $M_{s,K}$, $A_K$, jedna stała $\gamma_0$ oraz wspólne tłumienie $\alpha>0$. Uruchomienie produkcyjne pozostaje zamknięte do zaliczenia testów natywnych.

#### Operator w przestrzeni stycznej

Punkt wyjścia stanowi stan $\mathbf m_0$ z relaksacji PG-BB. Powiązanie stanu obejmuje kolejność współczynników, mapę geometrii, własność komórek przez materiały, pole, rząd magnetyzacji i sposób domknięcia Poissona. Po wczytaniu współczynników ponownie obliczamy $\mathbf H_0$. Wymagamy niezależnie $T_\mathrm{upper}\le 0{,}003\,\mathrm{A/m}$ z poprzedniej noty, nawet gdy solver relaksacji zgłosił osiągnięcie innego warunku zakończenia. Próba nie zastępuje testu stabilności minimum.

Przy konwencji $\exp(+i\omega t)$, $\omega=2\pi f$, używamy bazy stycznej $U=\mathrm{diag}(U_i)$ o ortonormalnych kolumnach i dodatniej orientacji względem $\mathbf m_{0,i}$. Operator $J=U^\mathsf T(\mathbf m_0\times)U$ składa się z bloków obrotu o $90^\circ$. Dla stałych na komórce $M_s$ i $A$ macierze $W,S,Q,G$ są identyczne jak w relaksacji. Zapis wektorowy obejmuje trzy składowe magnetyczne na współczynnik aktywny.

```{math}
:label: mapped-dg0-rf-linear

\begin{aligned}
L &= -W^{-1}\left(\frac{2}{\mu_0}S+Q^\mathsf T G^{-1}Q\right),\\
\mathbf H_0 &= \mathbf H_\mathrm{ext} + L\mathbf m_0,\qquad
\lambda_i=\mathbf m_{0,i}\cdot\mathbf H_{0,i},\\
D &= \mathrm{diag}(\lambda_i I_2) - U^\mathsf T L U,\\
\bigl[i\omega(I-\alpha J)-\gamma_0 JD\bigr]\mathbf u
    &= -\gamma_0 J U^\mathsf T\mathbf h,\qquad
\delta\mathbf m=U\mathbf u.
\end{aligned}
```

$\gamma_0$ ma jednostkę $\mathrm{m/(A\,s)}$, $\mathbf h$ i $\lambda_i$ jednostkę $\mathrm{A/m}$, $\delta\mathbf m$ jest bezwymiarowe. Równanie działa na $\mathbf u$ w przestrzeni stycznej. Poissona rozwiązujemy dla części rzeczywistej i urojonej zaburzenia. Źródło i projektor muszą wykorzystywać te same $M_{s,K}$. Składnik Zeemana w $\lambda_i$ wprowadza natywny operator. Po stronie Rust doliczamy równoległą część wymiany i demagnetyzacji tylko raz. Przy $i\ne j$ i sumach wierszy $S$ równych zero zachodzi $\mathbf m_{0,i}\cdot\mathbf H_{\mathrm{ex},i}=\sum_{j\ne i}S_{ij}\|\mathbf m_{0,i}-\mathbf m_{0,j}\|^2/(\mu_0 W_i)$. Pozwala to uniknąć utraty cyfr przy prawie równoległych kierunkach.

#### Obserwable i bramki pomiarowe

W objętościowym przybliżeniu skupionym używamy oddzielnie $V_i=\int B_i\,\mathrm dV$ i $W_i=\int M_s B_i\,\mathrm dV$. Ich jednostki to $\mathrm{m^3}$ oraz $\mathrm{A\,m^2}$. Iloraz $W_i/V_i$ reprezentuje pole używane tylko w redukcji obserwabli. Wymiana i potencjał nadal korzystają z parametrów komórkowych.

```{math}
:label: mapped-dg0-rf-observables

\begin{aligned}
N &= \sum_i V_i\|\mathbf h_i\|^2,\qquad
R = \sum_i W_i \mathbf h_i^\ast\cdot\delta\mathbf m_i,\\
\chi_\mathrm{proj} &= R/N,\qquad
p_\mathrm{abs}=-\frac{\mu_0\omega}{2\sum_i V_i}\operatorname{Im}R.
\end{aligned}
```

$\chi_\mathrm{proj}$ jest bezwymiarowe, a $p_\mathrm{abs}$ ma jednostkę $\mathrm{W/m^3}$. Przy dodatnim tłumieniu oczekujemy dodatniej absorpcji dla wzbudzonego modu. W $N$ pozostaje również podłużna składowa pełnego pola pobudzającego. Zmiana wspólnej fazy wymuszenia obraca wszystkie składowe zespolone $\delta\mathbf m$ o tę samą fazę i pozostawia obie obserwable bez zmiany. Odpowiedź testujemy na przestrzennie zmiennym $\mathbf H_0$. Niejednorodny profil RF wymaga osobnego rzutowania na wszystkie współczynniki i jest odrzucany w tej kwalifikacji.

#### Ścieżka danych i walidacja

Python DSL → ProblemIR → wspólne selektory geometrii i materiałów → źródłowy plan PG-BB i docelowy plan RF → kontrola zgodności przekazania → natywne wiersze CPU v3, świeże rozwiązanie statyczne oraz operator styczny Poissona → zespolone składowe pola i projekcja SI. Testy obejmują dwa materiały współdzielące ścianę na zakrzywionej siatce z trzynastoma komórkami, niezależne gęste rozwiązanie operatora stycznego, błędny układ, niezgodne pochodzenie stanu, brak pełnego potencjału i próbę zmiany wymuszenia. Wyniku testu numerycznego w pamięci nie przenosimy na wykonanie natywne bez potwierdzenia.

Główne miejsca w kodzie to `crates/fullmag-ir/src/plan.rs`, `crates/fullmag-runner/src/lib.rs`, `crates/fullmag-runner/src/frequency_response.rs`, `crates/fullmag-runner/src/frequency_response/{open_p1,open_p2,p2_tests}.rs`, `crates/fullmag-runner/src/native_fem/frequency_domain.rs`, `backends/fem/src/api.cpp` i `backends/fem/src/frequency_domain/driven_response_solver.cpp`.


#### Stan stacjonarny jednego materiału w zakrzywionej domenie

Warunek {eq}`mapped-dg0-rf-transfer-bound` obowiązuje również dla stałych
$M_s$ i $A$. W tym przypadku $W_i=M_s V_i$. Stosujemy ten sam pomiar dla
wszystkich aktywnych współczynników P1 i P2, w tym dla krawędzi w materiale.
Powietrze uczestniczy w rozwiązaniu Poissona, a jego nieaktywne współczynniki
magnetyzacji mają zerowe miary. Współrzędne są w metrach, $V_i$ w metrach
sześciennych, $W_i$ w amperach razy metr kwadratowy, $A$ w J/m, $M_s$ oraz
pole w planie natywnym w A/m. Skrypt podaje indukcję zewnętrzną w teslach.

1. `study.fem_geometry_order` jest niezależne od `study.fem_magnetization_order`.
   Dla współrzędnych kwadratowych w ProblemIR i wymuszonej odpowiedzi z
   `equilibrium_source="relax"` wymagamy zgodności źródła PG-BB na CPU FP64
   z planem RF. Obejmuje ona współrzędne, kolejność i nośnik współczynników,
   pole statyczne, stałe materiału, realizację demagnetyzacji, otoczenie
   i warunek brzegowy wymiany. Ponowna relaksacja może użyć poprzedniego
   stanu jako punktu startu po zmianie pola. RF wymaga ponownego potwierdzenia.
   Zapis żądania jako `Provided` wewnątrz planu po związaniu stanu nie
   oznacza dopuszczenia dowolnego wektora z zewnątrz.
2. Po przekazaniu sprawdzamy tożsamość stanu i parametrów jeszcze raz.
   Zmiana częstotliwości, amplitudy lub fazy pobudzenia nie zmienia statyki.
   Brak dowodu jest powodem odmowy. P1 z bezpośrednim następnym etapem RF
   nie wymaga certyfikatu modalnego. Wymogi eigensolve pozostają odrębne.
3. Dwa wywołania interfejsu v1, `fullmag_fem_backend_copy_mapped_dg0_measures_v1`
   i `fullmag_fem_backend_mapped_dg0_stationarity_v1`, dotyczą zarówno
   jednego stałego materiału, jak i pełnych danych komórkowych DG0.
   Przed liniaryzacją wymagamy zachowania współczynników, zgodności
   każdej pary miar, nowego rozwiązania Poissona dla pola etapu RF,
   górnego ograniczenia błędu momentu i kontroli pola wymiany.
   Maksymalny moment powiększony o obie poprawki musi wynosić najwyżej
   0,003 A/m. Sam powód zakończenia relaksacji, w tym plateau energii,
   nie zastępuje tego sprawdzenia. Rozszerzenie kontroli nie otwiera
   wielomateriałowego RF w publicznym Solve.
4. Próby negatywne obejmują zmianę pola z osi x na 45°, zmianę z 40° na 45°,
   zmianę $M_s$ z 480 na 400 kA/m, zmianę $A$ z 13 na 8 pJ/m, zmianę
   warunku Poissona oraz jednorodny stan równoległy do pola bez relaksacji.
   Ostatnia próba wymaga również kontroli na uchwycie natywnym, nawet przy
   zgodnych metadanych. W sześciu małych przypadkach przyjmujemy
   `study.fem_demag_solver(rtol=1e-12)` i weryfikujemy zewnętrzną resztę
   RF do $10^{-9}$. Sprawdzamy każdy aktywny wiersz masy RF z niezależną
   całką funkcji kształtu z błędem względnym do $10^{-12}$. Dla najwyżej
   4096 aktywnych współczynników plik `magnetic_volumes.v1.json` zawiera
   numery współczynników, miary w SI i identyfikatory geometrii oraz bazy.
   Dla większych problemów porównanie miar wewnątrz solvera pozostaje
   obowiązkowe, a diagnostyka nie kopiuje całego wektora na dysk.

#### Kontrola zgodności wymiany po stronie RF

Po świeżym rozwiązaniu stacjonarnym zestawiamy natywne pole wymiany z wartością odtworzoną **ze złożonych wierszy RF** na każdym współczynniku, także na krawędziach P2 i na interfejsie. Na podstawie nierówności trójkąta stosujemy dodatkowy, zachowawczy warunek

```{math}
:label: mapped-dg0-rf-transfer-bound

\begin{aligned}
\mathbf H^{\mathrm{RF}}_{\mathrm{ex},i}
 &= \frac{2}{\mu_0 W_i}\sum_{j\ne i}S_{ij}\bigl(\mathbf m_{0,i}-\mathbf m_{0,j}\bigr),\\
\eta_\mathrm{ex}&=\max_i\|\mathbf m_{0,i}\|
    \|\mathbf H^{\mathrm{RF}}_{\mathrm{ex},i}-\mathbf H^{\mathrm{PG}}_{\mathrm{ex},i}\|,\\
T_\mathrm{upper}+\eta_\mathrm{ex}&\le 0{,}003\ \mathrm{A/m}.
\end{aligned}
```

To porównanie chroni również przed poprawnym sumarycznym momentem przy źle przypisanej lokalnej sztywności. Warunek może odrzucić problem o zbyt dużych błędach zaokrąglenia w operatorze wymiany. Żaden składnik oszacowania nie zwiększa dozwolonego progu. Pole stałe i źródło Poissona mają ten sam układ materiałów oraz tożsamość w obu etapach.


#### Mały model odniesienia i wynik niezależnego obliczenia

W czworościanie jednostkowym kolejno zastępujemy wierzchołki 0, 1, 2 i 3 barycentrum aktualnego wewnętrznego czworościanu. W każdym podziale zachowujemy trzy pozostałe komórki. Po czwartym podziale razem z ostatnią wewnętrzną komórką otrzymujemy 13 czworościanów. Współrzędne wierzchołków i środków krawędzi wyznaczamy z odwzorowania $F(x,y,z)=h(x(1+0{,}2y),y,z)$ dla $h=12\,\mathrm{nm}$. Materiał 5 zajmuje komórkę $(4,5,7,3)$ z $M_s=400\,\mathrm{kA/m}$ i $A=7\,\mathrm{pJ/m}$, materiał 3 komórkę $(4,5,6,7)$ z $M_s=800\,\mathrm{kA/m}$ i $A=22\,\mathrm{pJ/m}$. Pozostałe jedenaście komórek wypełnia powietrze. Numeracja zaczyna się od zera. Współczynnik Robina na zewnętrznych trójkątach wynosi $4/h$.

Przyjęte wartości to $\mu_0 H_\mathrm{ext}=0{,}7734693876390623\,\mathrm T$ w płaszczyźnie $xy$ pod kątem $45^\circ$, $\gamma_0=2{,}211\cdot10^5\,\mathrm{m/(A\,s)}$, $\alpha=0{,}008$, $f=14{,}26\,\mathrm{GHz}$ i $\mathbf h=(0{,}6,-0{,}05,1{,}3)e^{0{,}37i}\,\mathrm{A/m}$. Gęsty model odniesienia stosuje reguły Duffy’ego z czternastoma węzłami Gaussa na kierunek, niezależną iterację Newtona w płaszczyznach stycznych, bezpośredni układ potencjału z 30 niewiadomymi oraz zespolony układ Gilberta z 10 lub 28 niewiadomymi. Wartości referencyjne pochodzą z tego obliczenia w pamięci. Test natywny ma je dopiero odtworzyć.

| Wielkość | P1 | P2 |
|---|---:|---:|
| Liczba współczynników magnetycznych | 5 | 14 |
| Maksimum $\|\mathbf m_0\times\mathbf H_0\|$ w A/m | $2{,}29\cdot10^{-8}$ | $5{,}81\cdot10^{-8}$ |
| Zakres $\lambda_i$ w A/m | 502039–546500 | 483469–557800 |
| $\chi_\mathrm{proj}$ | $1{,}9819426996-0{,}0329750672i$ | $1{,}9819862798-0{,}0329779926i$ |
| $p_\mathrm{abs}$ w W/m³ | 3810,203018 | 3810,541047 |
| Względna norma reszty równania kartezjańskiego | $9{,}55\cdot10^{-14}$ | $2{,}59\cdot10^{-13}$ |

Sprawdzamy bezpośrednio równanie LLG w trzech składowych, po wycofaniu rzutu stycznego. Niezależną miarę mocy daje dyssypacja Gilberta.

```{math}
:label: mapped-dg0-rf-cartesian-residual

\begin{aligned}
r &= i\omega(\delta\mathbf m-\alpha\,\mathbf m_0\times\delta\mathbf m)
 +\gamma_0[\mathbf m_0\times(L\delta\mathbf m+\mathbf h)
                +\delta\mathbf m\times\mathbf H_0],\\
\epsilon_r&=\frac{\|r\|_2}{\gamma_0\|\mathbf m_0\times\mathbf h\|_2},\\
p_\mathrm G&=\frac{\mu_0\alpha\omega^2}
                   {2\gamma_0\sum_i V_i}\sum_i W_i\|\delta\mathbf m_i\|^2.
\end{aligned}
```

Dla obu rzędów zgodność $p_\mathrm G$ z $p_\mathrm{abs}$ jest lepsza niż $10^{-12}$ względnie. Zmiana fazy o $\pi/2$ obraca wektor odpowiedzi z błędem względnym poniżej $7\cdot10^{-16}$. Przy tym samym stanie równowagi zmniejszenie reguł do sześciu węzłów na kierunek w objętości i pięciu na powierzchni zmienia wektor o mniej niż $9\cdot10^{-12}$, moc o mniej niż $1{,}8\cdot10^{-11}$. Jest to sprawdzenie kwadratury dla tej geometrii. Nie określa zbieżności względem zagęszczania dowolnego modelu.

Próby czułości dotyczą samej redukcji obserwabli przy niezmienionym polu zespolonym. Przyjęcie $M_s=400\,\mathrm{kA/m}$ wszędzie zmienia podatność o około 33,5%. Przypisanie średniej arytmetycznej $600\,\mathrm{kA/m}$ wyłącznie na styku zmienia ją o około 0,185% dla P1 i 0,124% dla P2. Dane są właściwe dla małego testu, bez interpretacji jako wynik dla struktury woodpile.

#### Testy natywne wymagane przed dopuszczeniem

- `mapped_dg0_rejects_stale_map_unbound_state_and_unsupported_rf` odrzuca m.in. niepotwierdzone pochodzenie, zmianę mapy, brak powietrza lub Poissona, brak powiązania stanu, zmienioną kolejność współczynników, zmianę powierzchni, materiału lub pola, nieobsługiwane składniki i wykonanie na GPU.
- `mapped_dg0_response_matches_dense_gilbert_fields_and_absorption` przyjmuje niezależną referencję we współczynnikach P1/P2 i porównuje pełne pola dla dwóch faz. Wymaga reszty względnej co najwyżej $10^{-11}$, błędu względnego pola i podatności co najwyżej $2\cdot10^{-7}$, dodatniej mocy i jej błędu względnego co najwyżej $5\cdot10^{-6}$. Odrzuca też stan niestacjonarny o poprawnym układzie i normach.
- `mapped_dg0_pg_bb_transfers_accepted_nonuniform_state_to_native_response` zaburza równowagę obrotem o $10^{-4}\,\mathrm{rad}$. Test wymaga rzeczywistych zaakceptowanych kroków PG-BB z dowodami Armijo, przeniesienia ich wyniku, świeżego pomiaru stacjonarności przez dostawcę pola Poissona, obliczenia RF i publikacji wyniku przez istniejący mechanizm zapisu. Kryterium zatrzymania PG-BB w tym teście wynosi $10^{-3}\,\mathrm{A/m}$ przy budżecie 512 kroków. Przyjmując stan przekazany, nie przypisujemy mu certyfikatu okresowego etapu `RelaxedInitialState`.
- Testy wykorzystują istniejącą kompilację z funkcją `fem-gpu` udostępniającą natywny interfejs RF. Plan i wykonanie muszą jawnie wskazywać FEM CPU. Pozostają wymagane wcześniejsze testy kontraktu przestrzeni, operatorów i skalarnego RF. Podczas kwalifikacji należy zapisać ustawienia środowiska nadpisujące tolerancję Poissona.

Dodatkowe miejsca implementacji to `crates/fullmag-runner/src/artifacts.rs`, `crates/fullmag-runner/src/native_fem.rs`, `crates/fullmag-runner/src/frequency_response/accepted_input.rs` i `backends/fem/include/frequency_domain/driven_response_solver.hpp`. Skrót identyfikuje zgodność współczynników wejściowych i statycznych parametrów z zaakceptowanym układem. Źródło zatwierdzonego artefaktu sprawdza istniejąca obsługa etapu. Sam skrót nie dowodzi pochodzenia ani stacjonarności. Metadane `per_node_field` odnoszą się do reprezentacji $M_{s,i}=W_i/V_i$, a v3 wykorzystuje w liczniku bezpośrednio $W_i$. Kontrakt v2 zachowuje dotychczasową redukcję.

**Stan weryfikacji.** Wykonano niezależne obliczenie kontrolne i sprawdzenie spójności źródeł. Natywne testy PG-BB, operatora i publikacji są w stanie `NOT VERIFIED` do potwierdzenia w zarządzanym backendzie. Produkcyjne uruchomienie wielomateriałowego RF pozostaje zablokowane.


| Symbol | Znaczenie w tej części | Jednostka SI |
|---|---|---|
| $L,D,\lambda_i$ | Operator pola, krzywizna energii na stycznej i składowa podłużna | $\mathrm{A/m}$ |
| $\mathbf H_0,\mathbf h,\mathbf H_\mathrm{ext}$ | Pole równowagi, wymuszenie i pole przyłożone | $\mathrm{A/m}$ |
| $\mathbf m_0,\delta\mathbf m,\mathbf u,U,J,\alpha$ | Stan, odpowiedź, współrzędne styczne, ramki, obrót i tłumienie | $1$ |
| $\omega$ | Częstość kołowa | $\mathrm{rad/s}$ |
| $\gamma_0$ | Współczynnik precesji dla pola H | $\mathrm{m/(A\,s)}$ |
| $W,W_i$ | Diagonalne momenty sterowań | $\mathrm{A\,m^2}$ |
| $S$ | Macierz wymiany ważona stałą wymiany | $\mathrm{J}$ |
| $Q$ | Sprzężenie potencjału z magnetyzacją | $\mathrm{A\,m}$ |
| $G$ | Operator Poissona na obszarze z powietrzem | $\mathrm{m}$ |
| $V_i$ | Objętość przypisana współczynnikowi | $\mathrm{m^3}$ |
| $N,R$ | Norma wymuszenia do kwadratu i projekcja sygnału | $\mathrm{A^2\,m}$ |
| $\mu_0$ | Przenikalność próżni | $\mathrm{N/A^2}$ |
| $\chi_\mathrm{proj},\epsilon_r$ | Podatność rzutowana i względna norma reszty | $1$ |
| $p_\mathrm{abs},p_\mathrm G$ | Gęstości mocy absorpcji i strat Gilberta | $\mathrm{W/m^3}$ |
| $T_\mathrm{upper},\eta_\mathrm{ex},\mathbf H_\mathrm{ex}$ | Granica momentu, błąd przekazania i pole wymiany | $\mathrm{A/m}$ |
| $r$ | Kartezjańska reszta równania harmonicznego | $\mathrm{s^{-1}}$ |

### Transfer P2 Bernsteina i P1 dla stycznej odpowiedzi wymuszonej CPU

**Zakres i dane.** W Pythonie i w IR rząd magnetyzacji $p=2$ wybiera
współczynniki Bernsteina na wierzchołkach i krawędziach czworościanów.
Rząd geometrii jest niezależny. Oba poziomy transferu mają tę samą
geometrię, maskę magnetyczną, punkty równowagi na wierzchołkach i jedną
dodatnią $\gamma_0$ w $\mathrm{m\,A^{-1}s^{-1}}$. Poziom P1 jest
przestrzenią korekty w solverze liniowym. Nie zmienia rozwiązania
równowagi, materiału, siatki ani fizycznego operatora P2.
Pierwsza realizacja dotyczy otwartego, nieperiodycznego układu
magnetycznego w C++ CPU. Nie wprowadza parametru DSL, zmiany ProblemIR,
domyślnej aktywacji ani publicznej zmiany ABI. Widoczność w Pythonie
wymaga odrębnej kwalifikacji w całym torze wykonania.

**Podniesienie do P2.** Dla $a,b$ będących końcami aktywnej krawędzi
oznaczmy $B_a=\lambda_a^2$, $B_{ab}=2\lambda_a\lambda_b$.
Ponieważ $\lambda_a=B_a+\frac12\sum_{b\ne a}B_{ab}$ na każdym
czworościanie referencyjnym, macierz $S$ podnoszącą stopień wyznacza

```{math}
:label: eq-rf-bernstein-elevation

(Sq)_a=q_a,\qquad(Sq)_{ab}=\tfrac12(q_a+q_b).
```

Tożsamość zachodzi po złożeniu z tą samą odwrotną mapą elementu.
Używamy kolejności aktywnych współczynników MFEM po kompakcji,
z wierzchołkami na początku i z parami końców rzeczywistych
krawędzi według ich stopni swobody MFEM. Położenie środka cięciwy,
położenie punktu geometrii Q2 i graf niezerowych współczynników
wymiany nie wyznaczają tego indeksu. Krawędź aktywna wymaga dwóch
aktywnych końców. Krawędzie wyłącznie powietrzne nie należą do mapy.

Niech $E_i=[e_{1i},e_{2i}]$ będzie ortonormalną ramką z
$e_{1i}\times e_{2i}=m_{0i}$. Na poziomie P1 używamy ramek z odpowiednich
wierzchołków P2. Przenosimy bezwymiarowe przyrosty zespolone. Obie
części mają ten sam rzeczywisty operator. W układzie lokalnym

```{math}
:label: eq-rf-bernstein-tangent-prolongation

P_{ia}=S_{ia} E_i^\mathsf{T} E_a,\qquad
E_i(Pq)_i=(I-m_{0i}m_{0i}^\mathsf{T})\sum_a S_{ia}E_aq_a .
```

Najpierw interpolujemy w osiach kartezjańskich, potem rzutujemy na
płaszczyznę styczną przy danym współczynniku P2. Bez ponownej
normalizacji ani przeliczania ramek na podstawie średniej. Dla tekstury
niekolinearnej korekta jest styczna na współczynnikach. Nie oznacza
to punktowej styczności wielomianu wewnątrz elementu.

**Dwie miary.** Na obszarze magnetycznym $\Omega_m$ używamy tych samych
wierszy masy co podczas składania wymiany na rzeczywistym elemencie.
Dla $M_s$ w $\mathrm{A/m}$, jednorodnego lub stałego w komórce (DG0),

```{math}
:label: eq-rf-bernstein-coarse-moments

V_{2i}=\int_{\Omega_m} B_i\,dV,\qquad
W_{2i}=\int_{\Omega_m} M_s B_i\,dV,\qquad
V_1=S^\mathsf{T} V_2,\qquad W_1=S^\mathsf{T} W_2,\qquad
M_{s,\ell i}=\frac{W_{\ell i}}{V_{\ell i}}.
```

$V$ ma jednostkę $\mathrm{m^3}$, $W$ ma jednostkę $\mathrm{A\,m^2}$.
Dla Q2 całki z $B_i |\det DF|$ mają stopień co najwyżej pięć.
Bierzemy sumy wierszy masy MFEM z kwadratury
`curved_tet_mass_rule(2, false)` dla iloczynu dwóch baz i wyznacznika
(stopień do siedmiu), po kontroli dodatniości mapy. Przy DG0 mnożymy
przez $M_s$ przed zsumowaniem wkładów komórek. Równości dla P1 wynikają
z tożsamości baz i nie wymagają ponownego całkowania. To masy skupione.
Nie zakładamy równości $P^\ast D_2P=D_1$ dla
$D_\ell=\operatorname{diag}(W_{\ell i}I_2)$.

Test natywny porównuje składowe $T_1 R_{\mathrm{RF}}r$ i
$P^\ast T_2 r$ dla niekolinearnych ramek i niejednorodnych momentów.
Norma euklidesowa różnicy podzielona przez normę drugiego wektora
musi być mniejsza niż $10^{-12}$. Wymagana jest niezerowa norma odniesienia.
Kontrola poprawności rozwiązania nadal korzysta z pełnego $b-Ax$.

**Postać reszty.** Oznaczmy $J(x,y)=(-y,x)$, $J^2=-I$. W torze
`LinearizedDynamicPencil::apply_Aomega_real_split` dla
$\exp(+i\omega t)$, $\omega=2\pi f$ w $\mathrm{rad/s}$, z
$Hq=\delta H_\mathrm{eff}-H_{\parallel}q$ w $\mathrm{A/m}$,
bezwymiarowym $\alpha$ i $K=-\gamma_0 JH$ mamy

```{math}
:label: eq-rf-native-strong-to-weak

A=-K+i\omega(I-\alpha J),\qquad
T_\ell=\frac{\mu_0}{\gamma_0} D_\ell J_\ell,\qquad
T_\ell A_\ell=\mu_0 D_\ell
\left[-H_\ell+\frac{i\omega}{\gamma_0}(J_\ell+\alpha I)\right].
```

$\mu_0$ jest w $\mathrm{N/A^2}$. Reszta silna $r=b-Aq$ jest w
$\mathrm{s^{-1}}$. Po pomnożeniu przez $T_\ell$ jest w dżulach i
może być parowana z przyrostem bezwymiarowym. Dla przeciwnych faz
zmienia się znak $\omega$. Transfer pozostaje rzeczywisty. Blok GMRES
przechowuje najpierw całe Re, potem całe Im, w każdej części parami
$(x_i,y_i)$ w kolejności współczynników.

```{math}
:label: eq-rf-native-dual-restriction

R_\mathrm{weak}=P^\ast,\qquad
R_H=D_1^{-1}P^\ast D_2,\qquad
R_\mathrm{RF}=T_1^{-1}P^\ast T_2=-J_1D_1^{-1}P^\ast D_2J_2,\qquad
q^\ast T_1 R_\mathrm{RF} r=(Pq)^\ast T_2 r.
```

Pierwsza restrykcja działa na gotowe funkcjonały słabe, druga na
pola silne, trzecia na natywną resztę precesyjną z takim samym
skalowaniem na obu poziomach. Przy różnej orientacji płaszczyzn
$J_2 P$ na ogół różni się od $P J_1$. Użycie samego $P^\ast$ na
natywnej reszcie pomija również skalowanie wierszy
$1/(\mu_0 W_{2i})$. Przy wspólnym $M_s$ czynnik ten redukuje się
w ilorazie wag do ilorazu objętości. Żadna z tych restrykcji nie
jest ogólnie lewą odwrotnością $P$.

**Koszt i połączenie z GMRES.** Dla $n$ aktywnych wierzchołków
i $e$ aktywnych krawędzi zapisujemy dwa rzeczywiste bloki $2\times2$
i dwa indeksy u32 na krawędź, $V,W$ na obu poziomach. Dane zasadnicze
zajmują $72e+16(2n+e)$ bajtów przy 8-bajtowym double, bez narzutu
kontenerów i walidacji. Kontrola unikalności sortuje pomocnicze
pary tylko w fazie przygotowania. Każde podniesienie i każda
restrykcja wykorzystuje $O(n+e)$ czasu bez alokacji, dodatkowej
kwadratury i rozwiązania Poissona. Przy zmianie stanu, materiału,
geometrii lub maski konieczne jest nowe przygotowanie. Zapis
krzywizny nie dowodzi obecności stopni swobody P2 magnetyzacji.

W `ProductionCpuDrivenResponseProblem` prawostronny operator dla
GMRES przyjmuje $2(n+e)$ rzeczywistych stopni stycznych na część.
Rzeczywista długość bufora to $4(n+e)$. Dla korekty zgrubnej używa
$R_\mathrm{RF}$ na reszcie i $P$ na przyroście. Operator
zgrubny powinien mieć tę samą konwencję, np.
$A_c=R_\mathrm{RF}\widetilde A P$ dla jawnego, tańszego modelu
$\widetilde A$. GMRES nadal sprawdza resztę pełnego operatora P2.
Publiczne `open_cpu_v2` przyjmuje wiersze po kompakcji bez mapy
krawędzi. Włączenie przez Rust wymaga jawnego przekazania mapy
z tej samej generacji co współczynniki i wiersze. Brak danych, błąd
walidacji albo błąd operatora mają zatrzymać wybrany wariant.

**Bramki weryfikacji.** Test `fem_bernstein_tangent_transfer_contract`
ma porównać interpolację kartezjańską i wszystkie parowania
w podwójnej precyzji dla obu części zespolonych, niezależnych obrotów
ramek i niekolinearnych momentów. Ma wykryć pominięcie $J$, użycie
$V$ zamiast $W$, błędną orientację, nieaktywne końce, niepoprawne
długości i powtórzoną parę. Na dwóch komórkach Q2 o różnym
$M_s$ wymagane są analityczne momenty P1 i P2 oraz kontrola po
odłączeniu materiału na jednej komórce. Kryterium względne momentów
$2\cdot10^{-12}$, parowanie skalowane sumą modułów składników.
Wynik testu algebraicznego nie kwalifikuje czasu ani zbieżności
dla woodpile. Test integracyjny powinien porównać pełne reszty,
zespolone amplitudy i względne fazy przy $\mu_0 H=0{,}7734693876390623$
T, $45^\circ$ i $f=14{,}263$ GHz z identycznym stanem i siatką.
Trzeba raportować czas przygotowania, pamięć, liczbę wywołań Poissona
i liczbę iteracji przy niezmienionych progach solvera.

#### Opcjonalny prawostronny preconditioner dwupoziomowy

Samodzielny adapter CPU przyjmuje wyłącznie pojedynczy punkt otwartego
problemu magnetycznego z `LinearizedDynamicPencil` i
$\exp(+i\omega t)$. Wewnętrzny model do tworzenia korekty korzysta z
gotowych bloków $H_{ii}$ w $\mathrm{A/m}$ używanych do blokowego Jacobiego,
w tym z lokalnie zmiennego $H_\parallel$ i diagonali wymiany. Zachowuje
natywną normalizację wierszową. Dla każdej pary wymiany
$s_{ij}=-2 K^\mathrm{ex}_{ij}$ w dżulach, zarejestrowanej jeden raz,

```{math}
:label: eq-rf-two-level-model

\widetilde A_{ii}=\gamma_0 J H_{ii}+i\omega(I-\alpha_i J),\qquad
\widetilde A_{ij}=\gamma_0 J\frac{s_{ij}}{\mu_0 W_{2i}}E_i^\mathsf{T}E_j,
\qquad C=R_\mathrm{RF}\widetilde A P.
```

$\widetilde A$ i $C$ mają jednostkę $\mathrm{s^{-1}}$. Nielokalne
sprzężenia poza wymianą pozostają w fizycznym operatorze $A$.
Nie odtwarzamy całej macierzy $A$ i nie wykonujemy dodatkowego rozwiązania
Poissona przy aplikacji korekty. Każdy blok pary stopni jednej komórki
P2 trafia po obu rzutach wyłącznie na przekątną P1 lub na pary
wierzchołków połączone aktywną krawędzią tej komórki. Wymaga to
spójnego grafu Tet4. Nieznana para końców zatrzymuje przygotowanie.

Niech $D_f=\operatorname{blockdiag}\widetilde A$ i $C=L+D+U$,
z częścią ściśle dolną, diagonalną i ściśle górną w blokach zespolonych
$2\times2$. Używamy stałego, liniowego operatora

```{math}
:label: eq-rf-two-level-correction

z=D_f^{-1}r,\qquad
t=r-\widetilde A z=-(\widetilde A-D_f)z,\qquad
B r=z+P(D+U)^{-1} D (D+L)^{-1}R_\mathrm{RF} t.
```

Część zgrubna to jeden przebieg blokowego Gaussa–Seidla
w przód i jeden w tył, startujący od zera. Część dokładna w skali pojedynczego
współczynnika stosuje odwrotność lokalnego bloku P2. Poprawkę reszty
obliczamy jednym przejściem po parach wymiany, dla obu części
zespolonych razem. Wybór korekty multiplikatywnej pozwala uzyskać
dokładne rozwiązanie dla operatora z samych bloków diagonalnych.
Operator nie gwarantuje zmniejszenia liczby iteracji
dla dowolnego rezonansu. Weryfikacji wymaga także koszt przygotowania.
Dla $g$ par wymiany w P2 i maksymalnego stopnia wierzchołka $d$
przygotowanie ma koszt $O((n+e+g)\log(2+d))$, dodatkowa pamięć wynosi $O(n+e)$,
a koszt jednej aplikacji $O(n+e+g)$. Nie ma gęstej macierzy globalnej.
Znormalizowany wyznacznik bloku nie większy od
$64\,\epsilon_\mathrm{double}$ blokuje inwersję i zgłasza błąd.
Próg chroni lokalne dzielenie. Nie zmienia tolerancji GMRES.

`backends/fem/cpu/frequency_domain/bernstein_two_level.cpp` udostępnia
`solve_bernstein_two_level_cpu`. Wywołujący przekazuje jawny kontekst
FEM i `block_jacobi_effective_field_blocks` z tego samego przygotowania.
W punkcie utworzenia `schur_pencil` w `driven_response_solver.cpp`
wymagany jest odrębny jawny wybór tego adaptera przed konfiguracją
innego preconditionera. Adapter zachowuje oryginalny operator, limity
i kryteria prawdziwej reszty. Nie przyjmuje już skonfigurowanego
wariantu, ścieżki zastępczej, układu periodycznego ani zadania GPU.
Domyślny wybór silnika i wszystkie wiersze zewnętrznego API pozostają
bez zmian. Bramka `fem_bernstein_two_level_contract` ma zweryfikować
zespoloną próbę $||ABb-b||/||b||$ na małym niekolinearnym modelu,
zgodność rozwiązania z oryginalnym GMRES i jawne odmowy.

**Kontrola algebraiczna przed kompilacją.** Niezależne macierze zespolone
w NumPy zbudowano jako $P=E_2^\mathsf{T}(S\otimes I_3)E_1$ i przez
rozwiązanie $(D_1J_1)R=P^\ast D_2 J_2$. Dla danych z testu transferu
względny błąd parowania wyniósł $1{,}37\cdot10^{-16}$, a po zastąpieniu
$R_\mathrm{RF}$ przez $R_H$ wyniósł $1{,}36$. Na obu permutacjach
komórki $F/h=(x+0{,}8xy,y,z)$ kwadratura Duffy’ego po siedem punktów
Gaussa w każdym kierunku dała momenty zgodne z wzorami analitycznymi
do $3{,}45\cdot10^{-15}$ względnie. Dla gęstego przykładu z testu
dwupoziomowego niezależna wartość próby to $0{,}11577450161180974$.
Jawny rozkład trójkątny i sekwencyjne aktualizacje wierszy różniły się
o $1{,}94\cdot10^{-16}$ względnie.

Osobną kontrolę wyboru korekty wykonano na **jednym** takim
czworościanie o $h=12$ nm, $A_\mathrm{ex}=9$ pJ/m, $M_s=490$ kA/m,
$\gamma_0=2{,}211\cdot10^5$ m/(A s) i $f=14{,}263$ GHz.
Przyjęto kąty ramek $(0{,}01i,0{,}21i,0{,}23i)$ rad w konstrukcji
testu, $\alpha_i=0{,}02+0{,}001i$ dla $i=0,\ldots,9$,
$H_{ii}=-(610000+2K^\mathrm{ex}_{ii}/(\mu_0 W_{2i}))I_2$ w A/m
i dodatkowe **syntetyczne** sprzężenie $-12000\,d d^\mathsf{T}$
w A/m jedynie w operatorze zewnętrznym,
$d_j=\sin(0{,}35j+0{,}1)$ dla $j=0,\ldots,19$.
Wskaźnik uwarunkowania w normie drugiej wyniósł odpowiednio
$27{,}47$ dla $A$, $24{,}35$ dla $AD_f^{-1}$ i $3{,}05$ dla $AB$.
To macierze kontrolne. Nie zawierają pełnego operatora rozmagnesowania
woodpile. Na drugim, silnie niekolinearnym przykładzie z testu
dwupoziomowego wynik po samym Jacobim ($1{,}278$) i po dodaniu P1
($1{,}278$) był zbliżony. Nie ma dotychczas pomiaru skrócenia czasu
natywnego Solve.

Dla $n=49\,215$ i $e=247\,657$ transfer potrzebuje około
$23\,368\,696$ B. Przy typowym układzie struktur 64-bitowych,
8-bajtowych wskaźnikach i 16-bajtowym `complex<double>`
adapter wymaga jeszcze około $71\,643\,000$ B
($152n+144e+96(n+e)$) plus narzut alokatora i bufor liczników
podczas przygotowania. Liczby nie obejmują operatorów fizycznych,
grafu wymiany, Arnoldiego ani pamięci MFEM. To oszacowanie
pojemności, a pomiar szczytu RSS pozostaje osobną bramką.



| Symbol | Znaczenie w tej części | Jednostka SI |
|---|---|---|
| $B_i,\lambda_i,S,q$ | Wielomiany bazowe, współrzędne, podniesienie stopnia, przyrost | $1$ |
| $E_i,P,J_\ell,\mathbf m_{0i}$ | Ramki, prolongacja, obrót i stan | $1$ |
| $V_{\ell i}$ | Objętość współczynnika na poziomie | $\mathrm{m^3}$ |
| $W_{\ell i},D_\ell$ | Wagi momentu i ich macierz diagonalna | $\mathrm{A\,m^2}$ |
| $M_s,H,H_{ii}$ | Magnetyzacja nasycenia, zaburzenie pola i blok własny | $\mathrm{A/m}$ |
| $\mu_0$ | Przenikalność próżni | $\mathrm{N/A^2}$ |
| $\gamma_0$ | Współczynnik precesji dla pola H | $\mathrm{m/(A\,s)}$ |
| $K,A,\widetilde A,C,\omega,r,t$ | Operatory i ich przybliżenia, częstość kołowa oraz reszty | $\mathrm{s^{-1}}$ |
| $T_\ell$ | Przejście od reszty silnej do słabej | $\mathrm{J\,s}$ |
| $\alpha_i,R_\mathrm{weak},R_H,R_\mathrm{RF},z$ | Tłumienie, restrykcje i wstępna korekta | $1$ |
| $K^\mathrm{ex}_{ij},s_{ij}$ | Sztywność wymiany i waga pary | $\mathrm{J}$ |
| $D_f,L,D,U$ | Bloki przekątne oraz dolna, diagonalna i górna część operatora zgrubnego | $\mathrm{s^{-1}}$ |
| $B$ | Odwzorowanie reszty na poprawkę | $\mathrm{s}$ |

### Jawny wybór transferu P2–P1 w odpowiedzi wymuszonej CPU

**Konfiguracja i zakres.** Istniejące pole `solver_preconditioner`
studium odpowiedzi częstotliwościowej mapuje się na
`FrequencyResponseSolverPolicyIR.preconditioner`. Wartość
`bernstein_two_level` odpowiada
`FrequencyResponsePreconditionerIR::BernsteinTwoLevel`. Żadna wartość
domyślna ani mechanizm wyboru sprzętu nie aktywują nowej metody.
`solver_method` pozostaje pominięte albo `auto`. Na otwartym
problemie FEM CPU jest to `production_cpu_host_gmres`. Jawne
`schur_reduced` dotyczy obecnie domen periodycznych.
Preconditioner działa po prawej stronie, bez dodatkowego pola w IR.
Nie zmienia względnego ani bezwzględnego progu reszty, limitu iteracji
ani długości restartu.

Obowiązują warunki otwartej ścieżki mapowanej CPU. Wymaga ona jawnie
CPU w podwójnej precyzji, magnetyzacji P2 Bernsteina i zakrzywionej
geometrii Q2 na Tet4, liniowego LLG, dodatniej wymiany ze swobodną
granicą, stałego pola i jednorodnego wymuszenia oraz wspólnego
obszaru z powietrzem i otwartym Poissonem. Tylko jeden punkt
$f>0$ w Hz, $\omega=2\pi f$ w rad/s, faza $\exp(+i\omega t)$,
bez periodyczności, DMI, anizotropii i mechaniki. Składanie obsługuje
jednorodną wartość $M_s$ i wiersze z momentami DG0. Dopuszczenie
publicznego obliczenia wielomateriałowego DG0 nadal zależy od
odrębnej kwalifikacji stanu równowagi i dynamiki. Syntetyczny test
ABI z samą wymianą i polem sprawdza przeniesienie danych, a test
Rust z dostawcą Poissona obejmuje rzeczywisty operator.

**Przeniesienie przez ABI.** W `reserved_contract_flags` kod 6 w polu
`FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK` jest dostępny
wyłącznie w nowym wywołaniu `open_cpu_v4`. Rozmiary obowiązujących
żądań C i C++, poprzednie wersje i wartości kodów 0–5 pozostają
niezmienione. Wymagamy wersji bieżącej żądania i jego pełnego rozmiaru.
Sama flaga 6 bez mapy oraz mapa bez flagi 6 są błędami. Zmienne
środowiska starszej ścieżki nie mogą utworzyć tej mapy.

Dla $n$ aktywnych wierzchołków i $e$ aktywnych krawędzi w obszarze
magnetycznym mamy $N=n+e$. Aktywne współczynniki są uporządkowane
rosnąco według globalnego numeru MFEM. Po usunięciu powietrza
pierwsze $n$ tworzy poziom P1. Wejście `edge_vertices` zawiera
$2e$ liczb u32, dwa indeksy zwarte dla każdej kolejnej krawędzi
w tej samej kolejności, w której przekazujemy $m_0$, pola i masy.
Wymagamy $0\le a_k<b_k<n$. Pozycja pary odpowiada współczynnikowi
$n+k$ przy numeracji od zera. Układ par pochodzi z
`P2MagnetizationSpace.edge_vertices` i jawnej maski aktywnych
współczynników. Wykorzystujemy tę samą numerację MFEM przy tworzeniu
wierszy i wyborze aktywnych wierzchołków. Nie sortujemy listy globalnie
po parach. Kolejność `MeshIR.quadratic_geometry.edges` opisuje
geometrię Lagrange’a i może być inna.

Dla wierszy w tej samej kolejności obowiązuje

```{math}
:label: eq-rf-v4-control-measures

V_i=\int_{\Omega_m}B_i\,dV,\qquad
W_i=\int_{\Omega_m}M_s B_i\,dV,\qquad
s_i=\frac{2}{\mu_0 W_i},\qquad
M_{s,i}^{\mathrm{obs}}=\frac{W_i}{V_i}.
```

$V_i$ w $\mathrm{m^3}$ jest sumą wiersza masy MFEM na faktycznej
mapie Q2. Dla jednego materiału $W_i=M_s V_i$ w $\mathrm{A\,m^2}$.
Dla DG0 wchodzą oryginalne momenty z kwadratury i obserwacyjne
$W_i/V_i$ w $\mathrm{A/m}$. Mnożnik wiersza $s_i$ działa na
współczynniki wymiany w J i daje pole w A/m. Zapisane skalowanie
weryfikujemy z dokładnością $64\,\epsilon_\mathrm{double}$
względem jedności dla obu iloczynów $s_i\mu_0 W_i/2$ i
$M_{s,i}^{\mathrm{obs}}V_i/W_i$. Po zbudowaniu ortonormalnych
ramek z tego samego stanu inicjalizujemy transfer. Obowiązuje
$R=-J_1D_1^{-1}P^\ast D_2 J_2$ dla $D_\ell=\mathrm{diag}(W_{\ell i}I_2)$
i $J(x,y)=(-y,x)$, zgodnie z równaniem
{eq}`eq-rf-native-dual-restriction`. Wektory pozostają w formacie
rozdzielonych części Re i Im. Wektor odpowiedzi opisuje
bezwymiarową amplitudę przyrostu magnetyzacji. Właściwa reszta
jest zawsze liczona ze wszystkich składników operatora P2.

**Własność i dowody.** Wywołanie jest synchroniczne. Rust utrzymuje
pożyczone bufory aż do jego powrotu. C++ przygotowuje transfer na czas
jednego rozwiązania. Nie ma globalnego stanu, drugiego odczytu pliku
ani wnioskowania o numeracji z grafu wymiany. Jawny klient C przekazuje
pary i wiersze należące do tej samej siatki. Natywna kontrola
liczebności, zakresów, unikalności, incydencji, wag i grafu nie
odtworzy z samych tablic niezależnej tożsamości siatki. Dla ścieżki
Rust pełny układ wiąże istniejący skrót mapy MFEM i preflight źródła.
Przed wejściem do ABI porównujemy skrót `coefficient_map_sha256` oraz
liczbę aktywnych współczynników z układem użytym przy budowie transferu.

Natywny solver raportuje `bernstein_p2_p1_gs_right`, stronę prawą
i liczby aktywnych wierzchołków i krawędzi. Sukces bez dowodu
zastosowania wybranego preconditionera jest błędem. Wymagamy także
dodatniego licznika wywołań `right_preconditioner_apply_count`.
Licznik uwzględnia próbę wstępną oraz wywołania w GMRES. Używamy istniejącej
ścieżki diagnostyki wyniku i manifestu, bez dodatkowego pliku.
Brak mapy, błędna numeracja, inne urządzenie lub niespójny stan
zatrzymują ścieżkę bez przejścia na starsze ABI lub inny solver.

**Rozwiązanie kontrolne.** W małym teście ABI równowaga jest
współliniowa z polem $H_0=6\cdot10^5\,\mathrm{A/m}$,
$\gamma_0=2.211\cdot10^5\,\mathrm{m/(A\,s)}$,
$\alpha=0.02$, $f=14.263\,\mathrm{GHz}$.
Stały przyrost leży w jądrze wymiany, nawet przy różnych
$V_i$. Dla wymuszenia $h=1\,\mathrm{A/m}$ z prawą stroną
$(0,-\gamma_0 h)$ i $z=\gamma_0 H_0+i\omega\alpha$ mamy

```{math}
:label: eq-rf-v4-control-response

\begin{pmatrix}i\omega & z \\ -z & i\omega\end{pmatrix}
\binom{x}{y}=\binom{0}{-\gamma_0 h},
\qquad \max(|x|,|y|)=\frac{\gamma_0 h\,|z|}{|z^2-\omega^2|}.
```

Ostatnia równość wykorzystuje $|z|>\omega$ w tym punkcie.
Porównać maksimum zespolonej odpowiedzi z tolerancją względną
$10^{-9}$ i rzeczywistą resztę z zadanym progiem $10^{-11}$.

**Bramki.** Sprawdzić przepływ od jawnej wartości IR do kodu 6,
odrzucenie P1, geometrii liniowej, GPU, wielu częstotliwości
i niespójnej mapy. Potwierdzić przekazanie nieleksykograficznej
kolejności par z pominięciem stopni powietrza. Bezpośrednio przez
ABI porównać pole i prawdziwą resztę, status konfiguracji
oraz zgłoszenie błędu bez przyjętego rozwiązania. W teście
13 komórek porównać odpowiedź i absorpcję z niezależnym, gęstym
wzorcem na tej samej geometrii. Testy nie zastępują pomiaru czasu,
liczby zastosowań Poissona ani faz w pełnym woodpile.


| Symbol | Znaczenie w tej części | Jednostka SI |
|---|---|---|
| $V_i$ | Objętość przypisana do współczynnika | $\mathrm{m^3}$ |
| $W_i$ | Moment przypisany do współczynnika | $\mathrm{A\,m^2}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N/A^2}$ |
| $s_i$ | Skalowanie wiersza wymiany | $\mathrm{A/(J\,m)}$ |
| $M_{s,i}^{\mathrm{obs}}$ | Lokalna magnetyzacja nasycenia do obserwacji | $\mathrm{A/m}$ |
| $\gamma_0$ | Współczynnik żyromagnetyczny dla pola H | $\mathrm{m/(A\,s)}$ |
| $h$ | Amplituda wymuszenia poprzecznego | $\mathrm{A/m}$ |
| $z$ | Częstość zespolona ze składnikiem tłumienia | $\mathrm{s^{-1}}$ |
| $\omega$ | Częstość kołowa | $\mathrm{rad/s}$ |
| $x,y$ | Zespolone składowe poprzeczne | $1$ |

#### Jawny wybór korekty w badaniu RF

W Pythonie `study.stages.add_frequency_response(..., solver_preconditioner="bernstein_two_level")`
zapisuje wybór w `study.solver_policy.preconditioner`. Ten sam parametr znajduje się w
zakładce **Solver** etapu **Frequency Response**. Brak wartości pozwala użyć
dotychczasowego wyboru. Wartość `auto` jest zachowywana jako jawna intencja.
Zmiana ustawienia nie zmienia rzędu geometrii, bazy magnetyzacji, tłumienia,
kryterium zbieżności ani punktu częstotliwości. Pole należy do etapu,
a skróty zależne od jego treści muszą rozróżniać jawne wybory.

Dla tego wariantu wymagamy FEM CPU w podwójnej precyzji, mapy kwadratowej,
magnetyzacji P2, wymiany z warunkiem naturalnym, jednorodnego wymuszenia
i rozwiązania Poissona na wspólnej domenie z powietrzem.
Dopuszczamy jedną częstotliwość dodatnią w hercach, punkt Γ, swobodne
warunki spinowe i otwartą magnetostatykę. Metoda solvera ma być pominięta
albo ustawiona na `auto`. Zastosowanie jest prawostronne.
Testy źródłowe obejmują zapis, ponowne otwarcie i odmowę konfiguracji poza
zakresem. Odrębne potwierdzenie natywne musi porównać pole zespolone,
moc i normę reszty obliczoną pełnym operatorem P2 przy tych samych progach.
Dla FEM GPU i obu realizacji FDM ta korekta jest niedostępna.
Żądanie urządzenia nie może zostać zmienione w celu wykonania korekty.

### Przekazanie relaksacji do odpowiedzi wymuszonej w sesji

Dla jawnego żądania `equilibrium_source="relax"` w parze etapów
PG-BB i RF źródłem jest dokładnie końcowy stan pierwszego etapu.
Wykonanie wykorzystuje port `final_state` i pełny zestaw współczynników
w przestrzeni P1 lub P2. Zachowujemy żądanie użytkownika oddzielnie
od sposobu przekazania danych. Nie zastępujemy niezależnego jawnego
stanu P1 z `provided` wynikiem poprzedniego etapu.

Przed użyciem tego stanu potwierdzamy zakończenie odpowiedniego zadania,
zgodność zapisanej próbki oraz spełnienie kryterium relaksacji.
Wymagany jest zgodny powód zatrzymania, metryka oraz skończona wartość
nieprzekraczająca progu momentu lub rozstępu energii. W szczególności
samo osiągnięcie limitu kroków nie wystarcza. Przy braku dowodu przerywamy
przekazanie. Na geometrii kwadratowej dodatkowo obowiązuje zgodność
modelu oraz świeży pomiar momentu w operatorze RF z progiem
$0{,}003\,\mathrm{A/m}$, również po zatrzymaniu na plateau energii.
Ten sam dowód zakończenia obowiązuje dla jawnego połączenia etapów P1,
gdy plan wciąż zawiera żądanie relaksacji. Zapisany port wejściowy
ani brak metadanych o zamianie na `provided` nie zwalniają z kontroli.
Na liniowym P1 z jawnym połączeniem zachowujemy dostępne algorytmy
relaksacji. W parze z automatycznym przekazaniem oraz przy zakrzywionej
geometrii wymagany jest PG-BB.
Te reguły dotyczą wymuszenia i nie zmieniają certyfikacji modów własnych.

### Przemiatanie pola i częstotliwości w trybie liniowym

W [przykładzie dwóch pól](../../examples/fem_fmr_field_map.py) każdy krok osi
pola ma własną relaksację PG-BB. Dla statycznej siatki FEM P1 w trybie ścisłym
FP64 stan końcowy jest początkiem następnej relaksacji. Odpowiedzi RF przy
danym polu korzystają z tej samej zaakceptowanej równowagi. Po zmianie pola
stan początkowy wymaga ponownego zbadania zbieżności. Podział na pasma nie
zmienia listy próbek w Hz. Wykonanie rozdziela je według indeksu w
`frequency_values_hz`, zachowuje kolejność odwiedzin i sprawdza tożsamość
stanu, siatki oraz modelu. Odpowiedź w dziedzinie częstotliwości w tym
przepływie obejmuje FEM. FDM CPU i FDM GPU mają odrębne ścieżki czasowe.

Dla wybranej częstotliwości pokazujemy nachylenie między dwiema sąsiednimi
wizytami $i$ i $i+1$. Dla gęstości mocy $p$ jest to
$(p_{i+1}-p_i)/[\mu_0(H_{i+1}-H_i)]$ w $\mathrm{W\,m^{-3}\,T^{-1}}$.
Zachowujemy znak kroku pola. Przy powtórzeniu pola lub braku zweryfikowanej
próbki w dowolnym końcu przedziału pomijamy wartość. Po zmianie gałęzi
iloraz różnicowy opisuje wyłącznie wskazaną parę wizyt.

W iteracyjnym solverze GMRES można zacząć następny punkt pasma od poprzedniego
rozwiązania $q$ tylko wtedy, gdy norma reszty równania
{eq}`eq-0700-forced-pencil` przy **nowej** częstości $\omega$ jest mniejsza
od normy prawej strony $b$. Przy remisie lub wzroście wybieramy zerowy wektor
i resztę równą rzutowanemu wymuszeniu. Porównanie korzysta z pierwszego
pomiaru reszty w bieżącym punkcie, więc nie wymaga dodatkowego mnożenia
przez operator. Na GPU dane wejściowe projekcji Floqueta muszą przetrwać
zerowanie pamięci roboczej. W obu realizacjach nadal obowiązuje końcowa
kontrola reszty oryginalnego operatora. Licznik maksymalnej liczby iteracji
ma podawać maksimum z wykonanych iteracji na punkt.

Próba kontrolna porównuje punkty po obu stronach rezonansu oraz wynik
z osobnych pasm. Dla projekcji GPU wymaga niezerowego wektora spełniającego
więzy Floqueta i porównania z niezależnym rzutem. Dowód działania dla CPU
i GPU wymaga osobnych uruchomień. Pomiary sieci, koszt inicjalizacji pasm
i estymacja pamięci nie potwierdzają zbieżności.

### Dwa małe wzorce odpowiedzi na tej samej siatce

Natywny test FEM CPU korzysta z niezależnego złożenia macierzy w NumPy i SciPy.
Kula ma promień 15 nm i 20 komórek magnetycznych. Dwie otaczające warstwy
powietrza tworzą 120 dodatkowych czworościanów. Druga próbka zajmuje
wycinek walca o kącie 45°, promieniach 125 i 155 nm i wysokości 60 nm.
Obejmuje 18 komórek niklu i 252 komórki powietrza. Każda siatka ma wspólną
geometrię Lagrange’a stopnia dwa. Potencjał jest kwadratowy z zerowym śladem
na zewnętrznej powierzchni powietrza, włącznie z jej krawędziami.
Powierzchnia ta wynika z połączeń siatki. Rozmiar okna wizualizacji nie
wyznacza warunku brzegowego. Rozkład na czworościany, ich krzywizna
oraz oznaczenia materiału muszą być jednakowe w obu obliczeniach.

Przyjęto $M_s=400000\,\mathrm{A/m}$, $A=8\cdot10^{-12}\,\mathrm{J/m}$,
$\alpha=0{,}008$ i $\gamma_B=193{,}6\cdot10^9\,\mathrm{rad/(s\,T)}$.
W Pythonie parametr żyromagnetyczny dla pola w A/m wynosi
$\gamma_H=\mu_0\gamma_B$. Pole statyczne w płaszczyźnie ma indukcję
$0{,}7734693876390623\,\mathrm{T}$ pod kątem 0° dla kuli i 45° dla wycinka.
Początkowa magnetyzacja jest odchylona w tej płaszczyźnie o dalsze 25°.
Relaksacja PG-BB musi wykonać pracę i spełnić limit $0{,}003\,\mathrm{A/m}$.
Wymuszenie ma amplitudę 1 mT wzdłuż dodatniej osi $z$ i częstotliwość
14,263 GHz. Przyjmujemy zależność $\exp(+i\omega t)$.
Mierzymy surową zespoloną odpowiedź kartezjańską bez skalowania
lub niezależnego obracania fazy w podobszarach.

Zapis `study.fem_geometry_order("quadratic")` wraz z
`study.fem_magnetization_order(1)` lub `study.fem_magnetization_order(2)`
ustala w ProblemIR `backend_policy.discretization_hints.fem.geometry_order`
i `backend_policy.discretization_hints.fem.order`. Geometrię przekazują
`mesh.quadratic_geometry.edges` i `mesh.quadratic_geometry.points_m`.
W kolejności leksykograficznej sąsiadów odniesienia porównujemy współczynniki
po związaniu krawędzi rzeczywistymi parami wierzchołków MFEM.
Współczynnik Bernsteina przy krawędzi nie jest wartością pola w jej środku.

Wzorzec oblicza objętość dwiema drogami, przez całkę powierzchniową
i całkę objętościową. Dla stanu przyjętego przez natywną relaksację
rozwiązuje bezpośrednio układ Poissona oraz układ styczny opisany wyżej.
Odpowiedź jednorodnej kuli może być mało wrażliwa na błąd geometrii,
dlatego sprawdzamy również energię i niejednorodną odpowiedź wycinka.
Próg błędu energii dotyczy układu na tej samej dyskretyzacji. Odniesienie do
ciągłej kuli analitycznej mierzyłoby także błąd dyskretyzacji.

```{math}
:label: curved-fixture-acceptance

\begin{aligned}
E_{\mathrm d}^{\mathrm{ref}} &= \tfrac12\mu_0\,\phi^{\mathsf T}K_\phi\phi,\\
\varepsilon_V &= \frac{|V_{\mathrm{Ni}}-V_{\partial}|}{V_{\partial}}\le 10^{-12},\\
\varepsilon_E &= \frac{|E_{\mathrm d}-E_{\mathrm d}^{\mathrm{ref}}|}{E_{\mathrm d}^{\mathrm{ref}}}\le 10^{-8},\\
\varepsilon_z &= \frac{\lVert z-z_{\mathrm{ref}}\rVert_2}{\lVert z_{\mathrm{ref}}\rVert_2}\le 10^{-4},\\
\rho &= \frac{\lVert b-Lu\rVert_2}{\lVert b\rVert_2}\le 10^{-9}.
\end{aligned}
```

Warunek na $\rho$ dotyczy reszty ponownie obliczonej w układzie natywnym
po ostatniej iteracji. Oceniamy go oddzielnie od różnicy względem rozwiązania
bezpośredniego. Dodatkowo rozkładamy tę samą geometrię z cięciwami
wyłącznie w macierzy sztywności Poissona, aby sprawdzić czułość testu.
Na identycznym wycinku P2 porównujemy przebieg podstawowy z trzema
wariantami `solver_preconditioner` o wartościach `bernstein_two_level`,
`bernstein_poisson` i `bernstein_poisson_ras`. Warunkiem porównania jest ten sam odcisk siatki,
mapy współczynników i stanu początkowego RF. Dla sprzężonej korekcji
pozostaje 225 stopni potencjału po odjęciu brzegu Dirichleta, w tym
16 stopni wierzchołkowych. Liczymy obie reszty względne do $10^{-9}$,
liczbę iteracji i wywołań pola. Czas CLI i maksimum pamięci rezydentnej
procesu z `wait4` obejmują całą próbę z relaksacją.
Wszystkie przypadki wymagają FEM CPU w podwójnej precyzji.
Są to testy małych zadań, bez kwalifikacji wydajności, innych oddziaływań,
FEM GPU, obu realizacji FDM i pełnego modelu woodpile.



| Symbol | Znaczenie w tej części | Jednostka SI |
|---|---|---|
| $E_{\mathrm d}^{\mathrm{ref}}$ | Energia demagnetyzacji z niezależnego rozwiązania | $\mathrm{J}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{H/m}$ |
| $\phi$ | Potencjał skalarny w swobodnych stopniach Poissona | $\mathrm{A}$ |
| $K_\phi$ | Macierz sztywności Poissona dla potencjału | $\mathrm{m}$ |
| $\varepsilon_V$ | Błąd względny objętości | $1$ |
| $V_{\mathrm{Ni}}$ | Objętość dyskretnych komórek niklu | $\mathrm{m^3}$ |
| $V_{\partial}$ | Objętość z całki na powierzchni | $\mathrm{m^3}$ |
| $\varepsilon_E$ | Błąd względny energii | $1$ |
| $E_{\mathrm d}$ | Energia demagnetyzacji w przyjętym stanie | $\mathrm{J}$ |
| $\varepsilon_z$ | Błąd względny odpowiedzi wektorowej | $1$ |
| $z$ | Zespolona odpowiedź magnetyzacji znormalizowanej | $1$ |
| $z_{\mathrm{ref}}$ | Odpowiedź bezpośrednia dla tego samego stanu | $1$ |
| $\rho$ | Prawdziwa względna reszta rozwiązania natywnego | $1$ |
| $b$ | Prawa strona po obrocie LLG | $\mathrm{s^{-1}}$ |
| $L$ | Operator silny układu stycznego | $\mathrm{s^{-1}}$ |
| $u$ | Współczynniki styczne odpowiedzi zespolonej | $1$ |

Przed porównaniem odtwarzamy z pierwotnej siatki numerację używaną przez
plan wspólnej domeny. Pierwsze są wierzchołki materiału magnetycznego,
następnie pozostałe wierzchołki. Parę końców każdej krawędzi przenosimy
przez tę samą permutację. Zachowujemy punkty krzywizny i orientację ścian.
Interfejsy w planie poprzedzają brzeg zewnętrzny, z zachowaniem pierwotnych
numerów ścian. Nie dopasowujemy geometrii do wyniku solvera.

Porównujemy rzeczywistą resztę z tolerancją solvera i niezależnym limitem
$10^{-9}$. Osobno sprawdzamy różnicę między resztą śledzoną i obliczoną
ponownie. Jeśli różnica względem większej z nich przekracza 10%,
raport zachowuje status `degraded`. W tym przypadku kontrola dopuszcza
wynik wyłącznie wtedy, gdy obie reszty są nieujemne i nie przekraczają
ani 64 odległości między 1 a następną liczbą FP64, ani jednej dziesiątej
tolerancji solvera. Jest to test diagnostyczny dla wartości bliskich zeru.
Kontrole normy ważonej, rzeczywistej reszty i zespolonego wektora względem
rozwiązania bezpośredniego pozostają obowiązkowe.

Przypadki wykonuje profil CI `accepted-control-cpu` na zbudowanym programie
`fullmag` po sprawdzeniu linkowanej biblioteki i adapterów. Dla każdej próby
zachowujemy źródło, sumę kontrolną siatki, końcowy stan, zapis wektorów
i porównanie `curved-geometry/comparison.json`. Oba etapy muszą wskazywać
ten sam skrypt, przebieg i kompilację. Pole `frequency_response_equilibrium_request`
potwierdza żądanie stanu po relaksacji. Z wartości końcowych, topologii v3,
punktów geometrii Q2, maski magnetycznej, mapy P2 i parametrów modelu
statycznego odtwarzamy niezależnie `mapped_uniform_handoff_sha256`.
Sprawdzamy też zgodność danych wejściowych zachowanych w manifeście
i oddzielnym raporcie przed Solve. Kontrola wymaga tożsamości
stanu końcowego relaksacji i początkowego RF, kontroli obu kopii pola XYZ
i stycznego oraz rzeczywistej reszty. Test dwupoziomowy wymaga
co najmniej jednego zastosowania operatora z 16 wierzchołkami i 47 krawędziami
próbki magnetycznej. Brak lub niespójność danych oznacza brak potwierdzenia.
Raport z niezależnych obliczeń bez wykonania CLI nie spełnia tej bramki.

### Pomiar reszty z uwzględnieniem momentu

Po ponownym zastosowaniu pełnego operatora obliczamy obie normy z tego
samego wektora. Dla aktywnych współczynników magnetycznych i obu
składowych ramki stycznej przyjmujemy

```{math}
:label: eq-rf-moment-residual

\lVert r\rVert_W^2 = \sum_i W_i \sum_{a=1}^2 |r_{ia}|^2,\qquad
\rho_W = \frac{\lVert r\rVert_W}{\sqrt{\sum_i W_i \sum_{a=1}^2 |b_{ia}|^2}} .
```

| Symbol | Znaczenie w tej części | Jednostka SI |
|---|---|---|
| $r_i$ | Para zespolonych składowych natywnej reszty w węźle | $\mathrm{s^{-1}}$ |
| $b_i$ | Para składowych prawej strony po obrocie LLG | $\mathrm{s^{-1}}$ |
| $W_i$ | Moment magnetyczny przypisany współczynnikowi | $\mathrm{A\,m^2}$ |
| $\rho_W$ | Reszta względna ważona momentami | $1$ |
| $\lVert r\rVert_W$ | Norma bezwzględna reszty z wagami momentu | $\mathrm{A^{1/2}\,m\,s^{-1}}$ |

Wagi są całkami z iloczynu nasycenia i funkcji bazowej. Dla stałego
nasycenia wystarcza iloczyn nasycenia i objętości współczynnika.
Powietrze nie uczestniczy w sumie. Dodatnia norma wymuszenia oraz
skończone wagi i składowe są konieczne do publikacji liczby względnej.
Zachowujemy kryterium GMRES w normie euklidesowej. Druga norma służy
do kontroli błędu na siatkach o zróżnicowanej objętości i nasyceniu.

Dla otwartego problemu FEM CPU pole `moment_residual` w danych punktu
RF zawiera `relative_residual_w_norm`, `rhs_w_norm`, `residual_w_norm`
i źródło wag. W razie odrzucenia próby z dostępną resztą metryka należy
do diagnostyki. Odrzucony punkt nie dostarcza fali. Licznik
`dynamic_demag_apply_count` obejmuje pomyślne działania na rzeczywistych
wektorach od próby wstępnej GMRES do sprawdzenia reszty. Części rzeczywista
i urojona są liczone osobno. Przy zweryfikowanym Poissonie na geometrii
kwadratowej podajemy też `dynamic_poisson_apply_count`. Przygotowanie
równowagi i eksport nie wchodzą do tego pomiaru. W jednopunktowych
próbach CPU na kuli i powłoce dostawca pola
`matrix_free_demag_tangent_provider` wykonuje po jednym rozwiązaniu
Poissona na każde rzeczywiste działanie sztywności. Sprawdzamy równość
obu liczników z `stiffness_apply_count` dla zerowej liczby działań
`complex_stiffness_apply_count`. Nie wyprowadzamy kosztu Poissona
z liczby iteracji GMRES. Nie zmieniamy skryptu,
ProblemIR ani kryteriów pozostałych realizacji.

### Niezależne sprawdzenie zapisanej odpowiedzi w osiach xyz

Dla kuli i wycinka powłoki w obu rzędach magnetyzacji po wczytaniu
współczynników z wyniku ponownie składamy operator z niezależnej
kwadratury i eliminujemy potencjał. W tej kontroli stosujemy indukcję
w teslach, znak czasu dodatni i wymuszenie 1 mT w kierunku osi z.
Przyjmujemy

```{math}
:label: eq-rf-cartesian-check

\begin{aligned}
 P_m &= I-mm^{\mathsf T}, & B_e &= B_0-Dm, & \delta B &= -Dz,\\
 b_c &= -\gamma m\times B_f,\\
 r_c &= P_m\left[b_c-i\omega(z-\alpha m\times z)
 -\gamma(z\times B_e+m\times\delta B)\right].
\end{aligned}
```

| Symbol | Znaczenie w tej części | Jednostka SI |
|---|---|---|
| $m$ | Stan końcowy relaksacji | $1$ |
| $z$ | Natywna amplituda zespolona w osiach kartezjańskich | $1$ |
| $P_m$ | Rzut na przestrzeń styczną w stanie równowagi | $1$ |
| $D$ | Operator wymiany i demagnetyzacji ze znakiem energii | $\mathrm{T}$ |
| $B_0$ | Indukcja zewnętrzna | $\mathrm{T}$ |
| $B_e$ | Statyczna indukcja efektywna | $\mathrm{T}$ |
| $B_f$ | Amplituda wymuszenia | $\mathrm{T}$ |
| $\delta B$ | Zmiana indukcji wewnętrznej | $\mathrm{T}$ |
| $\gamma$ | Dodatnia wartość bezwzględna stosunku żyromagnetycznego dla indukcji | $\mathrm{s^{-1}T^{-1}}$ |
| $\alpha$ | Tłumienie Gilberta | $1$ |
| $\omega$ | Częstość kołowa wymuszenia | $\mathrm{s^{-1}}$ |
| $b_c$ | Wymuszenie w osiach kartezjańskich | $\mathrm{s^{-1}}$ |
| $r_c$ | Reszta wyznaczona z odpowiedzi zapisanej przez program | $\mathrm{s^{-1}}$ |

Dzielimy normę reszty przez niezerową normę wymuszenia w tej samej
metryce. W obu normach z poprzedniej sekcji sumujemy trzy składowe
kartezjańskie. Rzut eliminuje składową normalną do sfery, a zgodność
samej amplitudy z pełnym rozwiązaniem bezpośrednim kontrolujemy osobno.
Obie względne reszty policzone dla **natywnej** odpowiedzi muszą być
skończone i nie przekraczać $10^{-9}$. Wyniki kontroli trafiają do
`reference_residual_at_native_z` i `reference_moment_residual_at_native_z`.
Pole `reference_residual` dotyczy osobno rozwiązania bezpośredniego.
Kontrola jest częścią porównania CLI i zachowuje wymagania dla reszt
operatora natywnego, interfejs Pythona i ProblemIR.

### Sprzężona korekta magnetyzacji i potencjału

Użytkownik może osobno zlecić `solver_preconditioner="bernstein_poisson"`
albo `solver_preconditioner="bernstein_poisson_ras"`. Wariant
`solver_preconditioner="bernstein_poisson_fp32"` stosuje pełny rozkład.
Inspektor Frequency Response przekazuje tę samą wartość pola
`study.solver_policy.preconditioner` do `FrequencyResponsePreconditionerIR`.
To doświadczalny wariant dla jednej dodatniej częstotliwości,
P2 na geometrii kwadratowej, CPU FP64, jednego materiału i wspólnej domeny
z powietrzem. Obowiązują warunki wyboru `bernstein_two_level` oraz
potwierdzenie bieżącej równowagi. Bezpośrednie wywołanie ABI
`open_cpu_v5` wymaga kodu 7 (cykl dwupoziomowy) lub 8 (RAS),
poprawnego kontekstu MFEM i jawnej mapy aktywnych współczynników.
W API skryptowym runner sprawdza ponownie moment siły. W bezpośrednim
wywołaniu C obowiązek potwierdzenia stanu i zgodności operatora
z przekazanym kontekstem spoczywa na wywołującym. Kod 6 zachowuje algorytm v4.
Automatyczny wybór pozostaje bez zmian. Brak danych, obsługi urządzenia
lub budżetu oznacza odmowę wykonania wybranego wariantu.

W całej domenie zachowujemy potencjał P2 i tę samą macierz po nałożeniu
warunków Dirichleta albo Robina. Kolumny magnetyczne występują tylko
w materiale. Dla zespolonej amplitudy z dodatnim znakiem częstości
zachodzi

```{math}
:label: eq-rf-poisson-mixed

S_{k,ia}=\int_{\Omega_m} M_s N_i e_{ia}\cdot\nabla\psi_k\,dV,
\qquad K\phi=Su,\qquad T=\frac{\mu_0}{\gamma_0}WJ,
\qquad
\mathcal M=\begin{bmatrix}
 T A_0 & \mu_0 I_* S^* \\
 \mu_0 I_* S & -\mu_0 I_*^2 K
\end{bmatrix},\qquad
g=\begin{bmatrix}Tr\\ 0\end{bmatrix}.
```

Współrzędne potencjału w wektorze poprawki to $\phi/I_*$.
Dla jednorodnego materiału wybieramy jako skalę prądową iloczyn
nasycenia i pierwiastka sześciennego ze średniej objętości przypisanej
do współczynnika. Eliminacja
tej części i cofnięcie mnożnika $T$ daje w silnym równaniu człon
$-\gamma_0 J W^{-1} S^* K^{-1} S$. Statyczna składowa podłużna
pozostaje w $A_0$. Ponowne mnożenie odzyskanego pola przez nasycenie
zmieniłoby skalę operatora. Całki i macierz wynikają z tej samej
transformacji geometrii i układu stopni co dynamiczny Poisson.

```{math}
:label: eq-rf-mixed-defect

L=\operatorname{diag}(P,Q),\qquad
\mathcal M_c=L^*\mathcal M L,\qquad
g_c=L^*(g-\mathcal M y).
```

| Symbol | Znaczenie w tej części | Jednostka SI |
|---|---|---|
| $S$ | Macierz źródła potencjału z amplitud stycznych | $\mathrm{A\,m}$ |
| $N_i$ | Magnetyczna funkcja bazowa Bernsteina | $1$ |
| $\psi_k$ | Funkcja bazowa swobodnego potencjału Lagrange’a | $1$ |
| $e_{ia}$ | Wektor lokalnej ramki stycznej | $1$ |
| $K$ | Macierz Poissona po warunkach brzegowych | $\mathrm{m}$ |
| $\phi$ | Zaburzenie potencjału magnetycznego | $\mathrm{A}$ |
| $I_*$ | Stała skala potencjału ustalona przed iteracjami | $\mathrm{A}$ |
| $W$ | Diagonalna macierz momentów powtórzonych dla obu składowych | $\mathrm{A\,m^2}$ |
| $J$ | Obrót pary stycznej o dodatnie ćwierć obrotu | $1$ |
| $\gamma_0$ | Współczynnik żyromagnetyczny dla pola H | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{H/m}$ |
| $T$ | Przeliczenie silnej reszty LLG na formę słabą | $\mathrm{J\,s}$ |
| $A_0$ | Operator RF bez dynamicznego pola demagnetyzacji | $\mathrm{s^{-1}}$ |
| $\mathcal M$ | Sprzężona macierz w postaci słabej | $\mathrm{J}$ |
| $P$ | Przedłużenie styczne P1 do P2 | $1$ |
| $Q$ | Przedłużenie potencjału na swobodnych stopniach | $1$ |
| $L$ | Przedłużenie obu części układu | $1$ |
| $y$ | Wspólny wektor korekty amplitudy i skalowanego potencjału | $1$ |
| $g$ | Słaba prawa strona korekty | $\mathrm{J}$ |
| $u$ | Wektor współczynników stycznych magnetyzacji | $1$ |
| $r$ | Silna reszta operatora na płaszczyznach stycznych | $\mathrm{s^{-1}}$ |

#### Cykl dwupoziomowy

W potencjale P1 przedłużenie przypisuje krawędzi średnią końców
w numeracji przestrzeni potencjału. Ustalone stopnie są zerowe.
W magnetyzacji przedłużenie uwzględnia rzut ramki stycznej.
Początkowe przybliżenie jest zerowe przy każdej aplikacji.

1. Na poziomie dokładnym wykonujemy jeden przebieg blokowy w przód.
   Blok obejmuje wierzchołek magnetyczny, incydentne krawędzie, obie
   składowe styczne i swobodne współczynniki potencjału w tych punktach.
   Pozostałe stopnie potencjału dostają pojedyncze wiersze.
2. Ograniczamy pełny defekt po tym przebiegu, także jego część potencjałową.
   Pominięcie źródła od dotychczasowej poprawki zmienia operator. Na poziomie
   zgrubnym łączymy wierzchołkowe pary styczne z odpowiadającym im
   potencjałem. Wykonujemy przebieg w przód i w tył od zera.
3. Po przedłużeniu i dodaniu poprawki kończymy przebiegiem odwrotnym
   na poziomie dokładnym. Do GMRES wraca tylko część magnetyczna,
   już w natywnej normalizacji.

Kolejność i liczba przebiegów są stałe. Lokalne rozkłady LU służą
wszystkim iteracjom jednego punktu. Macierz globalna pozostaje rzadka.
Nie przenosimy rozwiązania poprzedniej aplikacji. Budżet zasobów
obejmuje obie przestrzenie, współczynniki rozkładów i przygotowanie.
Pojedynczy blok ma najwyżej 192 składowe zespolone. Domyślny limit 5 GiB
dotyczy pamięci korekcji, w tym eksportu macierzy. Baza Kryłowa
i pełny operator mają osobne limity. Pole `bernstein_poisson_workspace_bytes`
podaje zachowany rozmiar danych korekcji bez narzutu alokatora.
Przygotowanie zgłasza zbyt duży albo osobliwy blok. Rzeczywista reszta
korzysta z pełnego operatora wraz z rozwiązaniem Poissona.

#### Ograniczona addytywna metoda Schwarza (RAS)

Dla kodu 8 stosujemy tę samą macierz sprzężoną i tę samą prawą stronę
z równania {eq}`eq-rf-poisson-mixed`. Wykonujemy jeden przebieg lokalnych rozwiązań. W kolejnych podziałach
sortujemy współczynniki magnetyczne według współrzędnej o największej
rozpiętości, rozstrzygamy remisy indeksem i dzielimy w medianie.
Każdy rdzeń zawiera najwyżej 400 współczynników. Do rdzenia dodajemy
wszystkie współczynniki elementów magnetycznych przyległych do rdzenia.
Do tak rozszerzonego zbioru obu składowych stycznych dołączamy swobodne
stopnie potencjału z przyległych elementów w materiale i powietrzu.
Sąsiedztwo wyznacza wspólny węzeł P2, także środek krawędzi.
Węzły z ustalonym potencjałem uczestniczą w określeniu sąsiedztwa.

Na każdym podobszarze rozwiązujemy główny podukład macierzy sprzężonej
z ograniczoną prawą stroną i zerowym przedłużeniem na zewnątrz.
Zapisujemy wyłącznie obie składowe magnetyczne rdzenia. Każda para
trafia do korekcji dokładnie raz. Globalną resztę wyznacza pełny
operator fizyczny. Dla jednego punktu częstotliwości rozkład LU
każdego podukładu definiuje stałą korekcję liniową. Wariant wymaga CPU
z oneMKL, bez obliczeń na dysku. Stosujemy FP64, sekwencyjne porządkowanie
METIS i rozwiązanie bez poprawiania iteracyjnego. Odrzucamy perturbację
pivotów. Ponowne złożenie korzysta z tych samych wierszy i wartości.

Domyślny budżet 5 GiB obejmuje macierz sprzężoną, mapy, wektory robocze i szacunki
pamięci rozkładów. Po odjęciu niezbędnych tablic rezerwujemy połowę
pozostałego miejsca na pojedynczy rozkład roboczy. Pozostałe miejsce
służy do przechowywania rozkładów kolejnych podobszarów. Po analizie
symbolicznej sprawdzamy oszacowanie pamięci przed faktoryzacją numeryczną.
Gdy pojedyncze zadanie nie mieści się w rezerwie, przerywamy przygotowanie.
Brakujące rozkłady odtwarzamy po jednym w RAM przy każdym zastosowaniu
korekcji. Zmniejsza to zużycie pamięci kosztem czasu obliczeń.

Raport zawiera liczbę podobszarów, największy rozmiar lokalnego układu
zespolonego, liczbę zachowanych rozkładów (`bernstein_ras_cached_parts`),
liczbę ponownych faktoryzacji po przygotowaniu (`bernstein_ras_refactor_count`),
szacowany szczyt (`bernstein_ras_peak_estimate_bytes`) i pamięć utrzymywaną
między wywołaniami (`bernstein_poisson_workspace_bytes`). Estymacja
pomija narzut alokatora, bazy GMRES i operator fizyczny. Rzeczywisty
szczyt pamięci procesu mierzymy osobno.

#### Pojedynczy rozkład całego układu w FP32

Opcja `solver_preconditioner="bernstein_poisson_fp32"` stosuje tę samą
macierz sprzężoną i to samo przeliczenie reszty $g=(Tr,0)$ co RAS.
Przechowujemy jeden rozkład rzadkiej macierzy zespolonej. Skalujemy
ją obustronnie diagonalą o wpisach $D_{ii}=|\mathcal M_{ii}|^{-1/2}$.
Wartość bezwzględna uwzględnia ujemny znak bloku potencjału. Skala
ma jednostkę $\mathrm{J}^{-1/2}$, a macierz skalowana jest bezwymiarowa.
Przygotowanie odrzuca zera na diagonali i wartości nieskończone.

Najpierw tworzymy $D\mathcal M D$ w FP64. Po konwersji do FP32
wykonujemy analizę symboliczną i jeden rozkład numeryczny w pamięci.
Każdą prawą stronę $Dg$ rozwiązujemy w FP32 po unormowaniu jej jednym
dodatnim skalarem, który cofamy po przejściu do FP64. Zerowa prawa
strona daje zerową poprawkę. Po przemnożeniu przez $D$ zwracamy tylko
część magnetyczną. Zastosowanie przybliżonej odwrotności nie zastępuje
obliczenia pola demagnetyzacji w pełnym operatorze.

Osobne wektory kierunków i ich korekt w prawostronnym GMRES pozwalają
przechować faktyczne poprawki z błędami zaokrągleń. Wymuszenie, operator,
bazy Kryłowa, ponowne obliczenie $b-Ax$ i obie normy pozostają w FP64.
Przyjmujemy wyłącznie rozwiązanie spełniające dotychczasowe progi.
Brak obsługi jednoprecyzyjnego rozkładu, przekroczenie limitu, osobliwość,
przerwanie obliczeń lub poprawka zawierająca NaN lub nieskończoność wykluczają publikację.
Weryfikacja obejmuje znak siły, potencjał o znaku przeciwnym do bloku
magnetycznego, wiele skal wymuszenia, faktyczną liczbę rozkładów i porównanie
pola z niezależnym rozwiązaniem FP64 na zagęszczonym sektorze powłoki.

Dla trzech sprzężonych wariantów Pythona dodatkowy limit
`solver_preconditioner_workspace_bytes` przechodzi do
`study.solver_policy.preconditioner_workspace_bytes`. Jawna wartość
to całkowita liczba bajtów od 1 do 68 719 476 736. Brak pola zachowuje
5 GiB. W v6 przed utworzeniem transferu sprawdzamy, czy mieszczą się
pary końców, dane obu przestrzeni, tablica stopni i tymczasowe kopie
miar. Przed ekstrakcją Poissona odejmujemy pamięć par i gotowego transferu.
Osobno rezerwujemy pamięć Kryłowa. Konfiguracja nie zwiększa limitu
uruchomienia ani cgroup. Ścieżka `open_cpu_v6` przekazuje limit i kod
7, 8 albo 9. Kod 9 wybiera pełny rozkład FP32. ABI v5 zachowuje kody 7 i 8
oraz stały budżet. Raport odróżnia rezerwę, oszacowanie szczytu i pamięć
utrzymywaną między zastosowaniami. Po analizie symbolicznej ponownie
sprawdzamy budżet, zanim ruszy faktoryzacja. Porównanie czasu i RSS
wymaga tej samej siatki, operatora, stanu, pola i liczby wątków.

#### Weryfikacja korekt sprzężonych

Kontrola wymaga zgodności liniowej w granicach dokładności zastosowanej
arytmetyki, powtarzalności, poprawnego znaku
po eliminacji, zgodności z bezpośrednim wzorcem powłoki i odrzucenia
nieaktualnej mapy oraz braku pamięci. Miarą wydajności dla wycinka
o promieniu 1200 nm jest osiągnięcie obu reszt względnych najwyżej
$10^{-5}$ w co najwyżej 30 iteracjach przy pomiarze czasu, szczytu
pamięci oraz liczby wywołań Poissona. Jest to cel eksperymentu.
Mały test powłoki nie rozstrzyga wyników na pełnej strukturze.

W drugiej próbie tej samej powłoki dzielimy grubość 30 nm na dwie
części, kąt 45° na cztery części i długość 60 nm na cztery części.
Każdy z 32 bloków Ni ma sześć czworościanów Q2. Po dodaniu powietrza
otrzymujemy 864 czworościany. Pozostaje 75 aktywnych wierzchołków,
330 krawędzi i 847 swobodnych współczynników potencjału. Próba P2
z RAS musi użyć dwóch podobszarów przy limicie 400 współczynników
magnetycznych w rdzeniu. Żaden lokalny układ nie może objąć wszystkich
1657 niewiadomych. Wariant FP32 ma objąć wszystkie 1657 niewiadomych
jednym rozkładem przy jawnej rezerwie 1 GiB. Porównanie sprawdza
odciski topologii, mapy P2 i stanu przekazanego z relaksacji. Liczba
użyć rozkładu ma być równa liczbie zaaplikowanych korekt GMRES.
Stosujemy ten sam skrypt wymuszenia oraz te same progi
równowagi, energii, wag, zespolonego wektora i czterech reszt względnych,
co w pierwszej próbie. Porównujemy z niezależnym rozwiązaniem bezpośrednim
dla zagęszczonej siatki i jej własnego stanu końcowego. Brak podziału lub
odczyt danych z siatki 63 współczynników ma spowodować odmowę.
Odróżniamy to sprawdzenie składania korekcji od pomiaru na wycinku
1200 nm.

#### Pamięć GMRES z prawostronną korekcją P2 na CPU

Dla $N$ aktywnych współczynników magnetycznych i długości restartu
$r$ jeden rzeczywisty zapis zespolonego wektora stycznego zajmuje
$B = 32N$ bajtów. Warianty 6, 7, 8 i 9 przechowują obie bazy o łącznym
rozmiarze $(2r+1)B$. Po uwzględnieniu dziesięciu równoważnych buforów,
macierzy Hessenberga, obrotów, współczynników i historii reszt potrzeba
co najmniej $(2r+11)B+8[r(r+1)+4r+65]$ bajtów podczas iteracji.
Wartość $r$ uwzględnia limit iteracji i parametry wykonania.

Warianty 7, 8 i 9 zachowują dane korekcji podczas iteracji. Do dolnej
granicy GMRES dodajemy zatem budżet korekcji, domyślnie 5 GiB. Jest to rezerwa
na jednoczesne wykorzystanie obu obszarów pamięci. Mniejszy układ
może faktycznie zająć znacznie mniej. Wykonanie zaakceptowane
rezerwuje większą z otrzymanej sumy oraz oszacowania publikacji.
Dla $N=296872$ i $r=512$ sama iteracja wymaga 9 834 518 792 bajtów,
a wraz z domyślną rezerwą na korekcję wymagamy 15 203 227 912 bajtów.

Przed wywołaniem natywnego solvera w Linuksie sprawdzamy dostępną
pamięć hosta, odczytane ograniczenia cgroup v2 i limit zadania Slurm.
Brak skończonego limitu zwykłej grupy pozwala użyć pamięci hosta.
Błąd odczytu lub nieweryfikowalny zakres zadania Slurm zatrzymuje
przygotowanie. To odczyt chwilowy. Poza sprawdzonym budżetem pozostają
operator fizyczny i narzut alokatora. Komunikat o braku pamięci podaje
rozmiar i długość restartu. Nie skracamy restartu automatycznie.

### Pełna masa i więzy w węzłach Lagrange'a P2

Przesunięcie rezonansu zlokalizowanego na końcu cienkiej powłoki
może zmienić fazę przy ustalonej częstości. Wariant `lagrange_consistent`
zmienia dyskretyzację zarówno w równowadze, jak i w linearyzacji.
Wariant `bernstein_lumped` pozostaje ustawieniem standardowym.
Wybór bazy magnetyzacji nie zastępuje wyboru mapy geometrycznej.
Rozważamy jeden materiał, stałe nasycenie i sztywność wymiany,
jednorodne pole, swobodną wymianę i ciągły potencjał w niklu
i powietrzu. Na zewnętrznym brzegu stosujemy zerowy potencjał
albo warunek Robina z dodatnim współczynnikiem. Tetraedry mogą
mieć mapę liniową lub kwadratową. Całkujemy iloczynową regułą
Gaussa po transformacji Duffy’ego, po pięć punktów na kierunek. Rozszerzenie dotyczy FEM CPU
w podwójnej precyzji. FDM CPU, FDM GPU i FEM GPU nie realizują tej
opcji. Stan kwalifikacji jest niezależny od zgodności skryptu.

W węzłach wierzchołkowych i środkach krawędzi nakładamy normę jeden
na **wartość pola**. W zapisie Bernsteina wartość w środku krawędzi
jest połową współczynnika krawędzi i jedną czwartą sumy wartości końców.
Normowanie współczynników przed zmianą bazy zmienia zbiór dopuszczalnych
stanów. W przestrzeni Lagrange'a poszczególne całki z funkcji kształtu
mogą być ujemne. Nie dzielimy przez nie reszty.

```{math}
:label: eq-rf-lagrange-equilibrium

m_h=\sum_i N_i m_i,\qquad \|m_i\|=1,\qquad
h=\frac{B_0}{\mu_0 M_s},\quad
d^2=\frac{2A}{\mu_0 M_s^2},\qquad
K_{kl}=\int_\Omega\nabla\psi_k\cdot\nabla\psi_l\,dV,\qquad
(Gm)_k=\int_{\Omega_m}\nabla\psi_k\cdot m_h\,dV,\qquad Kp=Gm .
```

Potencjał jest podzielony przez nasycenie, więc pole własne w jednostkach
nasycenia wynosi $-\nabla p$. Energia to suma wymiany
$A\int_{\Omega_m}\|\nabla m_h\|^2dV$, składnika Zeemana
$-M_s\int_{\Omega_m}B_0\cdot m_h\,dV$ i energii pola
$\mu_0 M_s^2 p^T Kp/2$. Przybliżamy mnożnik przez rzut punktowy
z tożsamości $m\cdot\Delta m=-\|\nabla m\|^2$ dla ciągłego pola
jednostkowego. Interpolant wewnątrz elementu może odchylać się od
sfery. Dzielimy przez lokalną normę do kwadratu, a degeneracja
lub brak skończonych danych oznacza przerwanie.

```{math}
:label: eq-rf-lagrange-multiplier

\lambda_q=\frac{(h-\nabla p)_q\cdot m_h(q)-d^2\|\nabla m_h(q)\|^2}
                      {\|m_h(q)\|^2},\qquad
S_{ij}=\int_{\Omega_m}\left(d^2\nabla N_i\cdot\nabla N_j+
  \lambda N_iN_j\right)dV,\qquad b_i(v)=\int_{\Omega_m}N_i v\,dV,\qquad
U^T r=U^T\left(Sm+G^Tp-b(h)\right)=0 .
```

Dwukolumnowa rama styczna w każdym węźle tworzy macierz blokową
$U$. Statyczna iteracja Newtona stosuje przybliżony jakobian z zamrożonym
mnożnikiem. Rozwiązujemy poniższy układ przy zerowej częstości z prawą
stroną $(-U^Tr,0)$, ograniczamy obrót, normalizujemy wartości węzłowe
i przeliczamy potencjał oraz mnożnik. Dla $M_{ij}=\int_{\Omega_m}N_iN_j\,dV$ rozwiązujemy
$(U^T(M\otimes I)U)H=M_s U^Tr$. Największa norma dwójki
współrzędnych $H$ odpowiadającej jednemu węzłowi daje miarę
stacjonarności w A/m. Podajemy również względną resztę.
Sama stacjonarność nie potwierdza stabilności minimum.

```{math}
:label: eq-rf-lagrange-driven

D_{ij}=\int_{\Omega_m} N_i N_j\left([m_h]_\times+\alpha I\right)dV,\qquad
\begin{bmatrix}
U^T(S+i\omega D/(\gamma_B\mu_0 M_s))U & U^T G^T\\
GU & -K
\end{bmatrix}
\begin{bmatrix}u\\ \delta p\end{bmatrix}
=\begin{bmatrix}U^T b(B_{\rm rf}/(\mu_0 M_s))\\0\end{bmatrix},\qquad
\delta m=Uu .
```

Iloczyn wektorowy działa z lewej. Skalarne bloki $S$ działają
na każdą składową. Przyjmujemy $\exp(+i\omega t)$ i dodatnie
$\gamma_B=\gamma_0/\mu_0$. Potencjał RF ma ten sam brzeg co statyczny.
Weryfikujemy resztę pełnego układu po podstawieniu w FP64,
włącznie z równaniem potencjału. Rozkład FP32 i kolejne poprawki
nie zastępują tej kontroli. Limit pamięci, przekroczenie liczby
poprawek, niezgodny stan lub nieobsługiwana metoda kończą próbę
z diagnostyką. Brak podmiany na P1 lub masę skupioną.

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $m_h$ | Interpolant magnetyzacji zredukowanej | $1$ |
| $N_i$ | Funkcja Lagrange'a na magnesie | $1$ |
| $m_i$ | Wartość w węźle | $1$ |
| $h$ | Pole zredukowane | $1$ |
| $B_0$ | Indukcja zewnętrzna w próżni | $\mathrm{T}$ |
| $\mu_0$ | Przenikalność próżni | $\mathrm{H/m}$ |
| $M_s$ | Magnetyzacja nasycenia | $\mathrm{A/m}$ |
| $d$ | Długość wymiany | $\mathrm m$ |
| $A$ | Sztywność wymiany | $\mathrm{J/m}$ |
| $K$ | Sztywność potencjału | $\mathrm m$ |
| $\psi_k$ | Funkcja kształtu potencjału | $1$ |
| $G$ | Sprzężenie potencjału i magnetyzacji | $\mathrm{m^2}$ |
| $\Omega_m$ | Obszar magnetyczny | $\mathrm{m^3}$ |
| $\Omega$ | Cała domena | $\mathrm{m^3}$ |
| $p$ | Potencjał statyczny przez nasycenie | $\mathrm m$ |
| $\lambda_q$ | Mnożnik w punkcie kwadratury | $1$ |
| $S$ | Sztywność i całka z mnożnikiem | $\mathrm{m^3}$ |
| $b_i$ | Wymuszenie dla pola zredukowanego | $\mathrm{m^3}$ |
| $U$ | Osadzenie ramy stycznej | $1$ |
| $r$ | Słaba reszta równowagi | $\mathrm{m^3}$ |
| $D$ | Macierz żyroskopii i tłumienia | $\mathrm{m^3}$ |
| $\alpha$ | Tłumienie Gilberta | $1$ |
| $I$ | Macierz jednostkowa | $1$ |
| $\omega$ | Częstość kołowa | $\mathrm{rad/s}$ |
| $\gamma_B$ | Współczynnik żyromagnetyczny dla indukcji | $\mathrm{rad/(T\,s)}$ |
| $u$ | Współrzędne styczne amplitudy | $1$ |
| $\delta p$ | Zredukowany potencjał RF | $\mathrm m$ |
| $B_{\rm rf}$ | Wymuszenie RF | $\mathrm T$ |
| $\delta m$ | Zespolona odpowiedź magnetyzacji | $1$ |

W Pythonie przed etapami ustawiamy `study.fem_magnetization_order(2)`,
`study.fem_p2_formulation("lagrange_consistent")` i odpowiednią mapę geometryczną.
Dla tej opcji pominięte metody otrzymują `algorithm="tangent_newton"`
i `solver_method="lagrange_direct_fp32"`. Domyślny próg Newtona to 0,001 A/m.
Domyślna względna tolerancja odpowiedzi to $10^{-9}$, z limitem 10 korekt.
Zastosowanie rozkładu FP32 zachowuje obliczanie reszty w FP64. Zgodność potwierdzają geometria,
indeksy aktywne, materiał, pole stałe, sposób liczenia demagnetyzacji
i identyczny stan węzłowy. W RF ponownie kontrolujemy równowagę
do $0{,}003\,\mathrm{A/m}$. Metadane mają rozróżniać postać równań,
kryterium relaksacji, rzeczywistą resztę i rozkład mieszanej precyzji.
Sama zmiana macierzy dynamicznej przy zachowaniu stanu uzyskanego
przez normowanie współczynników Bernsteina nie realizuje tego wariantu.

Dla FEM CPU `lagrange_consistent` jeden etap RF może obejmować serię
częstotliwości. `study.stages.add_frequency_response(frequencies_hz=...)`
przyjmuje niepustą sekwencję dodatnich i skończonych wartości w Hz.
Plan zachowuje kolejność `frequencies_hz.values_hz`. W każdym punkcie
podstawiamy $\omega=2\pi f$ do równania {eq}`eq-rf-lagrange-driven`,
gdzie $f$ jest częstotliwością w $\mathrm{Hz}$. Pole stałe, rzeczywiste
jednorodne wymuszenie o zerowej fazie i stan po bezpośrednio poprzedzającym
etapie Newtona pozostają wspólne. Każde rozwiązanie niezależnie sprawdza
moment oraz resztę. Punkt RF nie zmienia stanu dla kolejnego punktu.
Zmiana pola stałego wymaga osobnego wyznaczenia równowagi.

Rozwiązania liczymy kolejno, ze zwalnianiem rozkładu po każdym punkcie.
Pola zespolone są indeksowane od zera w `response/field_payloads.zarr`.
Tylko ukończenie wszystkich punktów pozwala opublikować pełną serię.
Przerwanie lub błąd nie uprawniają do interpretowania częściowych danych
jako kompletnego widma. Test porównawczy wymaga zgodności pól zespolonych
z osobnymi rozwiązaniami przy tym samym stanie, kolejności odczytu
i pojedynczej częstotliwości w dotychczasowym układzie plików.

W etapie równowagi parametr `study.fem_demag_solver(newton_workspace_bytes=...)`
ogranicza pamięć roboczą sprzężonego rozwiązania Newtona i Poissona w bajtach.
Rezerwacja obejmuje także rozkład potencjału utrzymywany między poprawkami.
Etap RF stosuje osobny limit `solver_preconditioner_workspace_bytes`.
Pominięcie danego parametru pozostawia dla tego etapu 5 GiB. Limity nie sumują
się przy wykonaniu sekwencyjnym. Nie określają całej pamięci procesu.
Wartość użyta w każdym etapie trafia do `workspace_budget_bytes` w diagnostyce.
Przekroczenie budżetu zatrzymuje obliczenia bez zmiany metody lub tolerancji.

Przy warunku Robina dodajemy do $K_{kl}$ całkę brzegową
$\int_{\partial\Omega}\beta\psi_k\psi_l\,dS$ z $\beta$ w odwrotnych
metrach. Ta sama poprawka obowiązuje w statyce i RF.

Warunkiem kwalifikacji jest kontrola całek, znaku sprzężenia, przejścia
stanu i zespolonej odpowiedzi na małej próbce. Następnie dla odciętego
kapturka porównujemy pole zespolone i rozkład modu blisko 14,263 GHz
bez dopasowania fazy. Dopiero po tych próbach porównujemy 28 końców
pełnej próbki z filmem S6 z [pracy Guo i in.](https://doi.org/10.1002/smll.202508983)
i [archiwum obliczeń](https://doi.org/10.5281/zenodo.18552513).
Badamy osobno zależność od siatki, promienia powietrza i pola.
Poza tym zakresem pozostają dynamika czasowa, wartości własne,
wiele materiałów i kwalifikacja GPU.

## Boundary conditions

Periodic and Floquet studies use the convention in
`docs/physics/0710-periodic-and-floquet-boundary-conditions.md`.

For a nonzero-k Floquet FEM study, every selected periodic pair must be enforced
inside the active operator. Backends that do not enforce the selected pair set
must reject the study.
If explicit Floquet pair metadata contains both translation and phase, the
runtime validates `phase_rad = -k dot translation (mod 2*pi)` before the current
unsupported solve path. A mismatch is a metadata validation error.

The native FEM production CPU driven-response lane can include dynamic
demagnetization for legal k=0/open or gamma-equivalent requests by supplying the
linearized operator with a backend demag-tangent provider `delta_H_demag[delta_m]`.
This is a matrix-free magnetic tangent operator, not a full nonzero-k
Bloch/Floquet demag-k operator. The `periodic_airbox_k0` CPU slice additionally
uses the same provider with scalar-potential diagnostics for the shared-domain
airbox path.

The native FEM production GPU driven-response lane currently enforces the
gamma-point/free-boundary magnetic slice and the k=0 static-periodic magnetic
slice. It supports exchange, Zeeman, uniform uniaxial anisotropy, and uniform
or nodal Gilbert damping through a CUDA tangent operator; ordinary k=0 dynamic
demag is supplied by the backend demag-tangent provider and is therefore a
hybrid GPU/operator-provider path, not a fully device-resident GPU Poisson
operator. Static-periodic response requires complete
`mesh.periodic_node_pairs` and boundary-pair translation/tolerance metadata and
publishes static-periodic diagnostics. A development GPU slice also accepts
nonzero-k Floquet metadata only for a no-demag projected response with local
terms and a supplied exchange-edge tangent operator; DMI, nonzero-k dynamic
demag, magnetostatic periodic constraints, and full periodic exchange-graph
assembly remain outside this slice. The high-level planner may reach this slice
only for explicit GPU, magnetic-body, no-demag/no-DMI requests with complete
periodic pair metadata. The runner treats `FrequencyExcitationIR.field_au_per_m` as the
reference-cell drive amplitude and applies `phase_rad=-k dot translation` to
paired tangent-drive DOFs before the native solve. The implementation projects
the complex real/imaginary response block onto the supplied Floquet pair phase
relations and reports `floquet_phase_projection=true`. This is not a full
Bloch-reduced production operator. Nonzero-k Floquet/Bloch response with
dynamic demag, DMI, periodic Poisson, full mesh-periodic exchange reduction, or
magnetoelastic
coupling must fail with explicit capability diagnostics on the GPU lane; it
must not be rerouted through dense validation or CPU response.

## Demagnetization policy

Dynamic demagnetization at `k = 0` can be included by the current native FEM CPU
driven-response operator through a matrix-free backend demag-tangent provider.
Nonzero-k dynamic demagnetization for the modal Floquet FEM CPU path is
source-visible through the shared-domain `floquet_airbox` bridge, but it is not
yet qualified for production results. An explicitly planned CPU request may
reach that source path; without managed execution, residual evidence, and
mesh/airbox/mode-count convergence its result remains unqualified. The driven
response product and incomplete or unsupported combinations with nonzero-k
Floquet demag must fail with an explicit capability error rather than falling
back to a K0 or isolated operator.

The public `magnetostatic_bc` value for the future nonzero-k FEM path is
`floquet_airbox`. It is distinct from `periodic_airbox_k0`:

- `periodic_airbox_k0` means zero-phase periodic magnetization and zero-phase
  scalar-potential constraints for the shared-domain airbox;
- `floquet_airbox` means Bloch/Floquet phase constraints for the dynamic
  magnetic perturbation `delta_m` and the dynamic magnetostatic scalar
  potential `delta_phi` on the selected in-plane periodic cuts.

`floquet_airbox` is therefore a physics model request, not a backend hint. Until
the source-visible coupled demag-k bridge has passed managed execution and
validation, a request with `magnetostatic_bc="floquet_airbox"` must preserve
the requested intent in IR and provenance. If its exact CPU modal path is
available, it may be attempted and must remain marked unqualified; otherwise
it must fail explicitly with a capability error. It must not be rewritten to
`periodic_airbox_k0`, `open`, dense validation fallback, or an unrelated CPU
Poisson solve.

The dynamic scalar potential sign convention is:

```text
delta_H_demag = -grad(delta_phi)
div(grad(delta_phi)) = div(Ms * delta_m)
div(-grad(delta_phi)) = -div(Ms * delta_m)
```

Any weak form may multiply both sides by `-1`, but artifacts and tests must
preserve the physical relation `delta_H_demag = -grad(delta_phi)`. Required
validation includes a demag energy sign check, an ellipsoid or equivalent
field-sign oracle, and symmetry of the k=0 demag Hessian.

## Poisson-airbox `k=0` modal eigensolve implementation

The active implementation contract for full-coupled Poisson-airbox `k=0`
modal eigensolve is:

`docs/plans/active/fd_sovler_masterplan/20_dynamic_solver_audit_revalidation_and_remediation.md`.

The native SLEPc selected-spectrum adapter exists. Its current real-scalar
real-axis target is not the required `sigma=i omega_target` transformation, and
real shared-domain MFEM Poisson-airbox modal assembly remains open. The PA-E1
synthetic dense payload remains an algebra-validation oracle only; plan 18 is
supporting implementation history, not authority to promote the capability.

If the response unknown is dimensionless `delta_m`, response observables must
include `Ms` where required by SI units:

```text
delta_M = Ms * delta_m
chi = delta_M / h_drive
observable_name = absorbed_by_magnetization
p_abs = - 0.5 * mu0 * Ms * omega * Im(conj(h_drive) dot delta_m)
P_abs = integral p_abs dV
```

This is the absorbed power delivered to the magnetization for the
`exp(+i omega t)` convention and interaction energy `-mu0 M dot H_drive`. The
production convention must pass the gate that positive Gilbert damping gives
positive absorbed power near resonance. A value
`delta_m / h_drive` is not dimensionless susceptibility; it has units `m/A`
and must be labeled as such if exported.

FDM time-domain periodicity is axis-wise. CPU reference and CUDA FDM support
periodic exchange wrapping, and truncated-image periodic demagnetization where
the plan supplies periodic axes and image counts.

## Validation

The minimal validation set for this contract is:

- phase convention roundtrip in IR,
- macrospin undamped check `omega = gamma0 * H0`,
- modal/eigen k=0 bias-field sweep for a uniform state must match either the
  macrospin Larmor law or the in-plane thin-film Kittel formula declared in the
  run metadata before larger periodic-airbox modal cases can be used as
  production evidence,
- macrospin damping sign and linewidth mapping for `exp(i omega t)`,
- absorbed power positive near resonance for positive Gilbert damping,
- susceptibility scaling and units with `Ms`,
- dynamic Poisson sign check through `H = -grad(phi)`,
- periodic pair validation and duplicate-node rejection,
- explicit Floquet phase consistency validation against `-k dot translation`,
- periodic/Floquet rejection when pair constraints are not enforced,
- `Floquet(k=0) == Periodic`,
- exchange-only reciprocal dispersion `f(k) = f(-k)` when DMI and other
  nonreciprocal terms are disabled,
- exchange-only Floquet modal dispersion must match the analytic effective-field
  scale `H_ex(k) = 2 A k^2 / (mu0 Ms)` within the stated mesh-discretization
  tolerance,
- production-facing spin-wave dispersion validation must include narrow,
  physically typical one-dimensional sweeps rather than only broad or
  all-direction k-space scans: Damon-Eshbach geometry with in-plane `k`
  perpendicular to the equilibrium magnetization and backward-volume geometry
  with in-plane `k` parallel to the equilibrium magnetization. The sweep
  extent and modal/frequency window are validation parameters, not universal
  limits: the historical low-k preset uses `|k| <= 3e6 rad/m` and `0..5 GHz`,
  while the C1 cell uses `|k| = pi/a` and a window covering its higher
  frequencies. Every chosen range must be compared with the applicable
  analytic dispersion for the documented material, film thickness, bias field,
  demag model, and boundary assumptions,
- default regression tests should therefore parameterize the DE and BV
  geometries and their validity ranges separately; exhaustive all-direction
  k-space maps are optional stress or exploration tests, not the normal
  publication acceptance route,
- explicit capability error for nonzero-k Floquet demag that distinguishes
  "missing `magnetostatic_bc=floquet_airbox`" from "`floquet_airbox` requested
  but the source-visible demag-k lane is not yet qualified",
- V2 artifacts containing `path_s`, `k`, `branch_id`, and residual diagnostics.

## Contract index for this page

(problem-statement)=
Frequency-domain authoring has two products: `modal_eigen` returns eigenmodes
of the linearized LLG pencil, while `driven_response` solves a forced harmonic
system at the requested frequencies. A response at one frequency is therefore
not evidence that a modal dispersion path was solved.

(governing-equations)=
```{math}
:label: eq-0700-modal-pencil
L q = \lambda B_\alpha q, \qquad \lambda=\mathrm{i}\omega.
```

```{math}
:label: eq-0700-forced-pencil
(\mathrm{i}\omega B_\alpha-L)q=b.
```

```{math}
:label: eq-0700-floquet-phase
\delta_m^{\mathrm{dst}}=\delta_m^{\mathrm{src}}
\exp(-\mathrm{i}\,k\cdot\Delta\mathbf r).
```

```{math}
:label: eq-0700-modal-width-provenance
\begin{aligned}
\Delta f_{\nu,\mathrm{FWHM}} &= 2|\operatorname{Im}f_\nu| &&\text{(complex eigenfrequency)},\\
&= 2\alpha_{\mathrm{eff},\nu}\operatorname{Re}f_\nu &&\text{(effective damping)},\\
\alpha_{\mathrm{eff},\nu} &= \alpha E_\nu. &&\text{(Gilbert-model estimate)}
\end{aligned}
```

```{math}
:label: eq-0700-qualitative-modal-envelope
\mathcal{E}_{\mathrm{rel}}(f) =
\frac{\displaystyle\sum_{\nu\in\mathcal{M}_+}
\eta_\nu\frac{\Gamma_\nu^2}{(f-f_\nu)^2+\Gamma_\nu^2}}
{\displaystyle\max_{f'\in\mathcal{F}}\sum_{\nu\in\mathcal{M}_+}
\eta_\nu\frac{\Gamma_\nu^2}{(f'-f_\nu)^2+\Gamma_\nu^2}},
\qquad \Gamma_\nu=\frac{\Delta f_{\nu,\mathrm{FWHM}}}{2}.
```

(symbols-and-si-units)=
| Token | Meaning | SI unit |
|---|---|---|
| $q$ | tangent-plane unknown | $1$ |
| $\omega$ | angular frequency | $\mathrm{rad\,s^{-1}}$ |
| $B_\alpha$ | gyrotropic/mass operator | $\mathrm{m^3}$ |
| $L$ | linearized restoring operator | $\mathrm{m^3\,s^{-1}}$ |
| $b$ | projected RF drive | $\mathrm{m^3\,s^{-1}}$ |
| $k$ | Bloch wave vector | $\mathrm{rad\,m^{-1}}$ |
| $\lambda$ | modal eigenvalue | $\mathrm{s^{-1}}$ |
| $\Delta\mathbf r$ | pair translation | $\mathrm{m}$ |
| $\nu$ | mode index | $1$ |
| $\alpha$ | material Gilbert damping parameter | $1$ |
| $E_\nu$ | Verba-Korber modal ellipticity factor used by the Gilbert estimate | $1$ |
| $\alpha_{\mathrm{eff},\nu}$ | effective modal damping | $1$ |
| $\operatorname{Re}f_\nu$ | real part of the complex modal frequency | $\mathrm{Hz}$ |
| $\operatorname{Im}f_\nu$ | imaginary part of the complex modal frequency | $\mathrm{Hz}$ |
| $\eta_\nu$ | source-reported dimensionless modal weight | $1$ |
| $f$ | frequency on the qualitative display grid | $\mathrm{Hz}$ |
| $f_\nu$ | resonance frequency of mode $\nu$ | $\mathrm{Hz}$ |
| $f'$ | frequency used when normalizing the displayed curve | $\mathrm{Hz}$ |
| $\Delta f_{\nu,\mathrm{FWHM}}$ | modal full width at half maximum with recorded provenance | $\mathrm{Hz}$ |
| $\Gamma_\nu$ | half-width used by the illustrative modal shape | $\mathrm{Hz}$ |
| $\mathcal{M}_+$ | set of modes with positive reported $\eta_\nu$ | $1$ |
| $\mathcal{F}$ | finite set of sampled frequencies in the displayed curve | $\mathrm{Hz}$ |
| $\mathcal{E}_{\mathrm{rel}}$ | maximum-normalized illustrative modal envelope | $1$ |

(assumptions-and-validity)=
The linearization assumes a supplied or accepted equilibrium with normalized
magnetization and tangent perturbations. Floquet phases use the declared pair
translation and the `exp(-i k dot translation)` convention. A finite airbox,
an unqualified dynamic-demag provider, or an unsupported damping policy cannot
be treated as an open-space or zero-wave-vector substitute.

(python-api)=
| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `study.fem_p2_formulation` | `str` | `"bernstein_lumped"` | $1$ | bernstein_lumped or lagrange_consistent with order 2 | Normalization and mass formulation | FEM CPU double | `backend_policy.discretization_hints.fem.p2_formulation` |
| `study.stages.add_relax.algorithm` | `str` | `llg_overdamped` | $1$ | tangent_newton for lagrange_consistent | Static equilibrium iteration | FEM CPU double for tangent_newton | `study.algorithm` |
| `study.stages.add_frequency_response.solver_method` | `str \| None` | `None` | $1$ | lagrange_direct_fp32 for lagrange_consistent | Driven solution method | FEM CPU double for lagrange_direct_fp32 | `study.solver_policy.method` |
| `study.fem_magnetization_order` | `Literal[1, 2]` | `1` | $1$ | P2 requires explicit FEM CPU double on Tet4 connectivity with a linear or supported quadratic geometry map | polynomial order of magnetization | P1 as before, P2 for PG-BB and forced LLG | `backend_policy.discretization_hints.fem.order` |
| `study.stages.add_frequency_response.solver_preconditioner` | `str \| None` | `None` | $1$ | Supported keys are `auto`, `none`, `block_jacobi`, `demag_coarse`, `graph_demag_coarse`, `bernstein_two_level`, `bernstein_poisson`, `bernstein_poisson_ras` and `bernstein_poisson_fp32`. All Bernstein options require one open, uniform drive at Γ with solver method auto. | Explicit preconditioner choice for the driven linear system. | Bernstein two-level is experimental on FEM CPU double with P2 on mapped tetrahedra. | `study.solver_policy.preconditioner` |
| `study.fem_demag_solver.newton_workspace_bytes` | `int \| None` | `None` | B | Integer from 1 to 68719476736 for `lagrange_consistent` only. | Workspace limit for the coupled Newton and Poisson solve. The default is 5 GiB. The RF stage has a separate limit. | FEM CPU double, tangent Newton. | `backend_policy.discretization_hints.fem.demag_solver_policy.newton_workspace_bytes` |
| `study.stages.add_frequency_response.solver_preconditioner_workspace_bytes` | `int \| None` | `None` | B | Integer from 1 to 68719476736 for a coupled Bernstein Poisson preconditioner or `lagrange_direct_fp32`. | Maximum additional memory for the coupled correction. The default is 5 GiB. | FEM CPU double with P2 on supported tetrahedra. | `study.solver_policy.preconditioner_workspace_bytes` |
| `study.stages.add_frequency_response.frequencies_hz` | `Sequence[float]` | `required` | $\mathrm{Hz}$ | finite non-empty positive sequence | driven-frequency samples | FEM CPU/GPU authoring; runtime gated | `studies[].frequency_response.frequencies_hz` |

```python
# %%
import fullmag as fm

study = fm.study("frequency_response_contract")
study.engine("fem")
study.stages.add_frequency_response(
    frequencies_hz=[2.0e9],
    include_demag=True,
)
```

(problem-ir)=
The stage lowers to a frequency-response entry in `StudyIR`, preserving the
requested frequency list, drive, wave vector, boundary model, demagnetization
choice, and requested execution lane. The planner resolves a FEM CPU or FEM
GPU route without changing the authored product to `modal_eigen`.

(round-trip-and-failure-semantics)=
Round-trip serialization preserves requested intent and resolved execution.
Validation errors reject non-finite or empty frequency lists, incompatible
phase metadata, missing equilibria, and unsupported combinations. An
unavailable lane returns an explicit capability error; it does not silently
fall back to a K0 solve, an analytic curve, or another device.

(discrete-realization)=
The FEM tangent operator applies the gyrotropic mass and restoring operators in
the declared phase convention. FEM CPU can use the native matrix-free
frequency-response path for qualified K0 cases; FEM GPU has a narrower,
explicitly gated response slice. FDM time-domain periodicity is a separate
realization and is not a frequency-domain FEM result.

(implementation-mapping)=
Source identities for public authoring, native operator application, and the
runner dispatch are listed below. The source map records the same identities
so documentation validation cannot drift from the implementation.

(validation)=
Source checks cover phase serialization, operator units, and forced-versus-
modal product separation. Runtime acceptance additionally requires non-empty
response rows, residuals, phase certificates, demag sign checks, and mesh and
airbox convergence for any nonzero-k claim. These checks are distinct from an
analytic comparison curve. The eigensolve UI regression checks that missing
weights remain unavailable, partial coverage does not render as zero, and the
illustrative envelope requires complete weights and provenance-tagged positive
linewidths.

(limitations)=
Nonzero-k dynamic demagnetization is source-visible on the FEM CPU
`floquet_airbox` boundary but has no managed qualification in this snapshot.
The GPU response slice rejects dynamic demag, full periodic exchange, and DMI
outside its explicit capability subset. No frequency-domain result is promoted
to release evidence without a completed runtime receipt and physics gate.

(scientific-bibliography)=
Kalinikos and Slavin, *Theory of dipole-exchange spin wave spectrum for
ferromagnetic films*, J. Phys. C 19 (1986), DOI:10.1088/0022-3719/19/35/7013.

(source-code-index)=
| Path | Symbol | Responsibility |
|---|---|---|
| `crates/fullmag-runner/src/frequency_response/lagrange.rs` | `execute` | Kolejne rozwiązania przy stałej równowadze FEM CPU. |
| `crates/fullmag-runner/src/frequency_response/lagrange_artifacts.rs` | `write_point` | Indeksowany zapis zespolonych pól RF. |
| `backends/fem/cpu/lagrange_p2/lagrange_p2.cpp` | `solve` | Wspólne obliczenia stanu węzłowego i wymuszonej odpowiedzi z pełną masą styczną. |
| `packages/fullmag-py/src/fullmag/model/study.py` | `class FrequencyResponse` | Validate public driven-response parameters. |
| `packages/fullmag-py/src/fullmag/world.py` | `frequency_response_stage` | Lower stage-first authoring to the frequency-response IR. |
| `apps/control-room/src/shared/domain/analysis/modeDiagnostics.ts` | `computeGlobalModeMetrics` | Derive the complex-frequency width or estimate modal damping and FWHM from Gilbert damping and ellipticity; preserve zero damping exactly. |
| `apps/control-room/src/modules/analysis-eigensolve/eigensolveModel.ts` | `parseSingleNativeModeRecord` | Preserve source-reported widths or map complex-frequency/effective-damping widths while recording provenance. |
| `apps/control-room/src/shared/domain/analysis/modeDiagnostics.test.ts` | `preservesZeroGilbertDampingWithoutManufacturingPositiveLinewidth` | Verify exact zero damping yields zero derived FWHM and no artificial positive width. |
| `apps/control-room/src/modules/analysis-eigensolve/eigensolveModel.ts` | `buildQualitativeFmrEnvelope` | Build only a complete, maximum-normalized modal shape with positive provenance-tagged linewidths; this is not a response solver. |
| `apps/control-room/src/modules/analysis-eigensolve/components/EigenmodeSpectrumCard.tsx` | `EigenmodeSpectrumCard` | Show source-reported modal weights and their coverage/response limitation. |
| `apps/control-room/src/modules/analysis-eigensolve/FmrProvenance.test.ts` | `it` | Regress source-only η, partial coverage, linewidth provenance, and qualitative-envelope admission. |
| `backends/fem/include/frequency_domain/linearized_dynamic_pencil.hpp` | `apply_Aomega` | Apply the phase-aware forced dynamic pencil. |
| `backends/fem/src/frequency_domain/driven_response_solver.cpp` | `apply_mfem_production_cpu_canonical_pencil` | Pass the magnetic field and mass rows with the phase convention of the RF drive. |
| `crates/fullmag-runner/src/frequency_response.rs` | `try_execute_fem_frequency_response_native_production_cpu` | Dispatch the native FEM CPU response lane. |
| `crates/fullmag-plan/src/mesh.rs` | `mixed_p1_v3_scope_failed_predicates` | Reject unsupported mixed v3 studies before lowering. |
| `crates/fullmag-plan/src/fem.rs` | `validate_magnetic_response_material_transfer` | Guard against losing element coefficients when converting a modal proxy. |
| `crates/fullmag-ir/src/plan.rs` | `uniaxial_response_ms` | Select uniform magnetic Ms for the scalar anisotropy field or report incompatible material data. |
| `crates/fullmag-runner/src/frequency_response.rs` | `production_rf_uniaxial_field_uses_only_uniform_magnetic_ms` | Test signed Ku1, an air node and a nonuniform Ms refusal with and without exchange. |
| `backends/fem/cpu/frequency_domain/production_cpu_driven_response.cpp` | `solve_frequency_gmres` | Pomiar reszty po zastosowaniu operatora. |
| `crates/fullmag-runner/src/artifacts.rs` | `bind_mapped_equilibrium_layout` | Wspólny opis materiału i pola etapów PG-BB i RF. Test `mapped_uniform_requires_matching_pg_bb_for_both_orders`. |
| `crates/fullmag-runner/src/frequency_response/accepted_input.rs` | `mapped_uniform_handoff_sha256` | Wiązanie stanu jednorodnego materiału i parametrów statycznych. Test `mapped_uniform_requires_matching_pg_bb_for_both_orders`. |
| `crates/fullmag-runner/src/frequency_response.rs` | `verify_mapped_equilibrium` | Pomiar momentu z błędem Poissona i kontrola wymiany w modelu RF. Test `mapped_uniform_rejects_nonstationary_field_aligned_input`. |
| `crates/fullmag-runner/src/frequency_response.rs` | `write_mapped_magnetic_volumes` | Miary na nośniku magnetycznym P1 lub P2. Test `validate_native`. |
| `crates/fullmag-cli/src/orchestrator.rs` | `needs_modal_relaxation_certificate` | Oddzielenie wymagań modalnych od kontroli przed RF. Test `mapped_p1_pg_bb_binds_nonuniform_state_to_driven_rf_without_sampled_initializer`. |
| `crates/fullmag-runner/src/frequency_response.rs` | `validate_dg0_response_input` | Warunki wejścia na etapie odpowiedzi. Test `mapped_dg0_rejects_stale_map_unbound_state_and_unsupported_rf`. |
| `crates/fullmag-runner/src/frequency_response/accepted_input.rs` | `mapped_dg0_handoff_sha256` | Wiązanie stanu z mapą i parametrami. Test `mapped_dg0_rejects_stale_map_unbound_state_and_unsupported_rf`. |
| `crates/fullmag-runner/src/frequency_response/open_p1.rs` | `mapped_exchange_discrepancy` | Kontrola zgodności pól przed liniaryzacją. Test `mapped_dg0_pg_bb_transfers_accepted_nonuniform_state_to_native_response`. |
| `backends/fem/src/frequency_domain/driven_response_solver.cpp` | `ResponsePointObservableJson build_response_point_observable_json` | Moc i projekcja z momentami w liczniku. Test `mapped_dg0_response_matches_dense_gilbert_fields_and_absorption`. |
| `crates/fullmag-runner/src/frequency_response/p2_tests.rs` | `mapped_dg0_response_matches_dense_gilbert_fields_and_absorption` | Odniesienie dla pola zespolonego i mocy. Test `mapped_dg0_response_matches_dense_gilbert_fields_and_absorption`. |
| `crates/fullmag-runner/src/frequency_response/p2_tests.rs` | `mapped_dg0_pg_bb_transfers_accepted_nonuniform_state_to_native_response` | Przekazanie relaksacji do RF. Test `mapped_dg0_pg_bb_transfers_accepted_nonuniform_state_to_native_response`. |
| `backends/fem/cpu/frequency_domain/operators/bernstein_exchange_rows.cpp` | `assemble_bernstein_transfer_rf_rows` | Numeracja par i momenty z jednego złożenia MFEM. Test `fem_bernstein_tangent_transfer_contract`. |
| `backends/fem/cpu/frequency_domain/operators/bernstein_tangent_transfer.cpp` | `restrict_residual` | Sprzężenie i obrót w lokalnych ramach. Test `fem_bernstein_tangent_transfer_contract`. |
| `backends/fem/src/frequency_domain/linearized_dynamic_pencil.cpp` | `apply_Aomega_real_split` | Znak częstości i układ zespolony. Test `fem_bernstein_tangent_transfer_contract`. |
| `backends/fem/cpu/frequency_domain/bernstein_poisson.cpp` | `solve_bernstein_poisson_cpu` | Złożenie macierzy sprzężonej i jawne wywołanie korekcji po prawej stronie. |
| `backends/fem/cpu/frequency_domain/operators/bernstein_poisson_ras.cpp` | `BernsteinPoissonRas::prepare` | Podział siatki, układy lokalne i ograniczenie rozwiązania do rdzeni. |
| `backends/fem/tests/frequency_domain/bernstein_poisson_ras_contract.cpp` | `void verify_restricted_correction` | Kontrola lokalnej korekcji, podziału i limitu zasobów. |
| `backends/fem/cpu/frequency_domain/operators/bernstein_poisson_fp32.cpp` | `BernsteinPoissonFp32::prepare` | Skalowanie macierzy, jeden rozkład FP32 i sprawdzenie pamięci. |
| `backends/fem/tests/frequency_domain/bernstein_poisson_fp32_contract.cpp` | `void verify_mixed_inverse` | Rozwiązanie ze znanym wynikiem i odrzucanie niepoprawnego rozkładu. |
| `crates/fullmag-ir/src/study.rs` | `validate_preconditioner_workspace` | Zgodność limitu pamięci z wyborem korekcji. |
| `backends/fem/cpu/frequency_domain/operators/bernstein_mixed_cycle.cpp` | `BernsteinMixedCycle::prepare` | Budowa macierzy Galerkina i rozkładów blokowych. |
| `backends/fem/cpu/mfem/interactions/demag_poisson_rf_blocks.cpp` | `extract_demag_poisson_rf_blocks` | Odczyt macierzy z warunkami brzegowymi i całkowanie sprzężenia. |
| `backends/fem/tests/frequency_domain/bernstein_mixed_cycle_contract.cpp` | `void reference_cycle` | Porównanie pełnego cyklu z obliczeniem gęstym. |
| `backends/fem/cpu/frequency_domain/production_cpu_driven_response.cpp` | `void record_moment_residual` | Kontrola reszty w normie ważonej momentem. |
| `crates/fullmag-runner/src/frequency_response.rs` | `qualify_poisson_apply_count` | Powiązanie liczby zastosowań pola z realizacją Poissona. |
| `backends/fem/cpu/frequency_domain/bernstein_two_level.cpp` | `solve_bernstein_two_level_cpu` | Przygotowanie przybliżonej korekty zgrubnej. Test `fem_bernstein_two_level_contract`. |
| `backends/fem/tests/frequency_domain/bernstein_tangent_transfer_contract.cpp` | `void tangent_contract` | Weryfikacja dualności i obrotu. Test `fem_bernstein_tangent_transfer_contract`. |
| `backends/fem/tests/frequency_domain/bernstein_two_level_contract.cpp` | `void two_level_contract` | Sprawdzenie korekty i reszty. Test `fem_bernstein_two_level_contract`. |
| `crates/fullmag-runner/src/frequency_response.rs` | `build_native_production_payload_for_rows` | Wybór wariantu, miary i diagnostyka. Test `bernstein_two_level_carries_mfem_edges_and_real_gmres_proof`. |
| `crates/fullmag-runner/src/frequency_response/open_p2.rs` | `compact_bernstein_edges` | Maska i kolejność aktywnych par. Test `bernstein_two_level_compacts_air_holes_without_reordering_mfem_edges`. |
| `crates/fullmag-runner/src/native_fem/frequency_domain.rs` | `solve_native_driven_frequency_response` | Sprawdzenie buforów i wybór ABI. Test `bernstein_two_level_requires_a_single_open_mapped_cpu_p2_point`. |
| `backends/fem/src/api.cpp` | `solve_open_cpu_response` | Kontrola skali, ramek i transferu. Test `fem_bernstein_two_level_contract`. |
| `backends/fem/src/frequency_domain/driven_response_solver.cpp` | `solve_mfem_production_cpu_problem` | Rzeczywisty operator i prawostronny GMRES. Test `fem_bernstein_two_level_contract`. |
| `packages/fullmag-py/src/fullmag/model/study.py` | `SUPPORTED_FREQUENCY_RESPONSE_PRECONDITIONERS` | Wybór jawny w DSL. |
| `crates/fullmag-ir/src/study.rs` | `FrequencyResponsePreconditionerIR` | Zapis w opcji etapu RF. |
| `crates/fullmag-plan/src/fem.rs` | `plan_fem_frequency_response` | Odmowa niezgodnego urządzenia, rzędu lub geometrii. |
| `apps/control-room/src/modules/inspector/panels/StudyStageAuthoringModel.ts` | `studyStageDraftToSceneStage` | Zapis ustawień etapu z Inspectora. |
| `packages/fullmag-py/tests/test_fem_geometry_order.py` | `test_two_level_preconditioner_survives_scene_and_script` | Przekazanie do skryptu i ponowne obniżenie do ProblemIR. |
| `scripts/ci/quadratic_reference.py` | `RF` | Bezpośrednie rozwiązanie odpowiedzi przy ustalonym stanie relaksacji. Test `test_strong_response_and_geometry_control`. |
| `scripts/ci/quadratic_reference.py` | `integrate` | Niezależna całka objętości i macierze próbki oraz powietrza. Test `test_strong_response_and_geometry_control`. |
| `scripts/ci/quadratic_fixture.py` | `prepare` | Skrypt i sprawdzenie objętości w obu etapach ProblemIR. Test `test_frozen_magnetic_volume_and_interface_counts`. |
| `scripts/ci/run_quadratic_response.py` | `run_case` | Wykonanie przypiętego skryptu i powiązanie dowodu CLI z danymi. Test `test_curved_solve_is_bound_to_the_same_cpu_job_and_fresh_output`. |
| `scripts/ci/validate_quadratic_response.py` | `validate_native` | Porównanie geometrii, równowagi, energii, zespolonych współczynników i reszty. Test `test_native_map_is_a_permutation_on_magnetic_coefficients_only`. |
| `scripts/ci/validate_quadratic_response.py` | `reference_residuals_at_native_z` | Niezależne równanie xyz na zapisanym polu i normy L2 oraz W. Test `test_native_xyz_residual_rejects_bad_wave_despite_good_solver_diagnostics`. |
| `packages/fullmag-py/src/fullmag/model/discretization.py` | `validate_fem_magnetization_order` | Select the order of the magnetic field independently of the geometry. |
| `crates/fullmag-plan/src/fem/p2.rs` | `validate_request` | Reject unsupported quadratic magnetic workloads. |
| `crates/fullmag-runner/src/native_fem/p2_magnetization.rs` | `p2_magnetization_space` | Bind edge coefficients and distinguish the active support from air. |
| `backends/fem/cpu/frequency_domain/operators/bernstein_exchange_rows.cpp` | `extern "C" FULLMAG_FEM_API int fullmag_fem_bernstein_rf_rows_v1` | Assemble signed stiffness and positive magnetic volumes on Tet4. |
| `crates/fullmag-runner/src/frequency_response/p2_tests.rs` | `p2_rf_exchange_native_p1_and_p2_follow_the_complex_uniform_mode` | Compare native complex response, residual, power and susceptibility with the uniform analytical solution. |
| `crates/fullmag-runner/src/frequency_response/open_p1.rs` | `assemble` | Assemble signed P1 stiffness and lumped row scales on magnetic tetrahedra. |
| `crates/fullmag-runner/src/frequency_response/open_p1.rs` | `internal_longitudinal_field` | Project static internal fields in magnetic-node order. |
| `backends/fem/cpu/frequency_domain/mfem_linearized_operator.cpp` | `apply_mfem_linearized_cpu_operator` | Apply row scaling and the longitudinal shift before precession. |
| `backends/fem/cpu/frequency_domain/production_cpu_driven_response.cpp` | `solve_frequency_gmres` | Początkowa reszta na kolejnej częstotliwości. |
| `backends/fem/gpu/cuda/frequency_domain/driven_response_gpu.cu` | `launch_device_block_operator` | Rozłączne bufory projekcji i wejścia. |
| `backends/fem/gpu/cuda/frequency_domain/driven_response_gpu.cu` | `extern "C" int fullmag_fem_frequency_domain_solve_mfem_gpu_device_krylov` | Wybór stanu początkowego GPU według normy reszty. |
| `crates/fullmag-plan/src/sweep_invalidation.rs` | `slice_sweep_frequency_band` | Zachowanie próbek przy podziale pasma. |
| `crates/fullmag-api/src/accepted_relax_equilibrium.rs` | `materialize_fmr_map_handoff` | Stan początkowy i równowaga przypisane do właściwej wizyty. |
| `backends/fem/tests/frequency_domain/driven_response_contract_test.cpp` | `void test_production_cpu_macrospin_absolute_phase` | Compare exported complex XYZ with the analytic Gilbert susceptibility. |
| `backends/fem/tests/frequency_domain/frequency_domain_contract.cpp` | `void mfem_open_p1_rows_match_cartesian_torque_derivative` | Difference the Cartesian torque on nonparallel spins with unequal masses. |
