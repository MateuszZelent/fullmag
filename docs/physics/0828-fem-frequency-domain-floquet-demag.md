# FEM frequency-domain Floquet demagnetization

- Status: canonical physics contract for a planned modal and driven-response
  extension; nonzero-k dynamic demagnetization is not production qualified
- Owner: FEM frequency-domain magnetic and magnetostatic interaction
- Related canonical pencil: 0831-fem-dynamic-pencil-modal-response-and-krylov.md
- Related architecture decision: docs/adr/0031-fem-nonzero-k-dispersion-representations.md

This page freezes the magnetostatic part of the nonzero-k contract. It does not
claim that the current runner, FEM ABI, CPU lane, GPU lane or user interface
executes the complete operator.

(problem-statement)=
## 1. Problem statement

Frequency-domain studies linearize the magnetization around an accepted
equilibrium and use complex phasors. A forced response and a natural mode are
different products: a response has an external RF drive, while an eigensolve
has no independent drive and returns an eigenvalue and a mode profile. A
response peak can be a diagnostic candidate, but it is not an eigenmode.

For a periodic three-dimensional cell, the dynamic magnetization and dynamic
scalar potential must satisfy the same Bloch phase on every paired magnetic and
airbox face. A zero-k periodic Poisson provider cannot be reused at nonzero k.
For a translationally invariant waveguide, a transverse 2D envelope uses a
shifted derivative and a modified Helmholtz operator instead. These are two
representations of two different geometrical assumptions.

The canonical Fullmag convention is exp(+i omega t - i k dot r), with
lambda = i omega. The implementation must preserve requested wave vector,
resolved representation, precision, device and failure provenance. It must
reject an unavailable nonzero-k demagnetization request rather than silently
substituting an isolated or K0 operator.

The local Micromagnetics Module User's Guide is a workflow reference. It
describes a custom Physics Builder .jar module (PDF 6--8 of the 71-page
repository copy), separates Frequency Domain from Eigenfrequency, gives a
Floquet phase example, and couples a dynamic Ms*dmX/Y/Z field through a
second magnetic-fields interface. It does not establish a native standard
COMSOL LLG implementation or qualify Fullmag.

(governing-equations)=
## 2. Governing equations

### 2.1 Full Bloch field in a periodic 3D cell

The physical dynamic phasor is a periodic envelope multiplied by the Bloch
phase:

```{math}
:label: eq-0828-full-bloch-ansatz
\widetilde{\mathbf m}_{n\mathbf k}(\mathbf r)
=\mathbf u_{n\mathbf k}(\mathbf r)
\exp(-\mathrm{i}\mathbf k\cdot\mathbf r),
\qquad
\mathbf u_{n\mathbf k}(\mathbf r+\mathbf R)=\mathbf u_{n\mathbf k}(\mathbf r),
\qquad
\mathbf m_0(\mathbf r)\cdot\mathbf u_{n\mathbf k}(\mathbf r)=0.
```

The finite-element unknown is the full complex phasor. Its element
derivatives are ordinary gradients. The Bloch phase is represented by a
complex constraint or prolongation map $C(\mathbf k)$ on the magnetic tangent
coefficients and the scalar potential. The constrained action can therefore be
written as $C(\mathbf k)^\mathsf{H} A C(\mathbf k)$ without changing the
physical differential operator. Applying a shifted gradient to the same full
phase-constrained field would count k twice.

With $\widetilde{\mathbf M}=M_s\widetilde{\mathbf m}$, the dynamic
magnetostatic field is:

```{math}
:label: eq-0828-full-bloch-demag
\widetilde{\mathbf M}_{n\mathbf k}=M_s\widetilde{\mathbf m}_{n\mathbf k},
\qquad
\nabla^2\widetilde\phi_{n\mathbf k}
=\nabla\cdot\widetilde{\mathbf M}_{n\mathbf k}
\quad\text{in }\Omega_m,
\qquad
\nabla^2\widetilde\phi_{n\mathbf k}=0
\quad\text{in }\Omega_a,
\qquad
\widetilde{\mathbf h}_{d,n\mathbf k}
=-\nabla\widetilde\phi_{n\mathbf k}.
```

The ordinary-gradient weak form over the shared magnetic-plus-air cell is:

```{math}
:label: eq-0828-full-bloch-weak
\int_{\Omega}\nabla v^\ast\cdot\nabla\widetilde\phi_{n\mathbf k}\,\mathrm dV
=\int_{\Omega_m}\nabla v^\ast\cdot
\widetilde{\mathbf M}_{n\mathbf k}\,\mathrm dV.
```

For a source point and destination point related by
$\Delta\mathbf r=\mathbf r_{\mathrm{dst}}-\mathbf r_{\mathrm{src}}$, use one
phase for both fields:

```{math}
:label: eq-0828-full-bloch-constraint
p=\exp(-\mathrm{i}\mathbf k\cdot\Delta\mathbf r),
\qquad
\widetilde{\mathbf m}_{\mathrm{dst}}=p\widetilde{\mathbf m}_{\mathrm{src}},
\qquad
\widetilde\phi_{\mathrm{dst}}=p\widetilde\phi_{\mathrm{src}},
\qquad
T_{\mathrm{dst}}q_{\mathrm{dst}}
=pQ T_{\mathrm{src}}q_{\mathrm{src}},
\qquad
q_{\mathrm{dst}}
=p(T_{\mathrm{dst}}^\mathsf{T}Q T_{\mathrm{src}})q_{\mathrm{src}}.
```

$Q$ is the physical vector transformation for the periodic map and is the
identity for a pure translation. Constraint construction covers complete
corner and edge classes. The phase product around every closed cycle must be
path independent. The scalar potential has the same phase, while the normal
flux uses opposite outward normals on paired faces:

```{math}
:label: eq-0828-flux-condition
\partial_n\widetilde\phi_{\mathrm{dst}}
+p\,\partial_n\widetilde\phi_{\mathrm{src}}=0.
```

At k=0, $p=1$ and the seam is ordinary periodicity. Apply a mean-zero gauge
only if the assembled scalar operator actually has a constant nullspace. An
open or Robin exterior can be coercive even with lateral periodic faces.

### 2.2 Transverse waveguide envelope

The 2.5D representation is valid only when geometry, materials, equilibrium and
boundary data are invariant along the propagation axis $\hat{\mathbf z}$. It
uses a 2D transverse envelope, has no longitudinal seam pairs, and does not
use $C(\mathbf k)$:

```{math}
:label: eq-0828-waveguide-envelope-demag
D_{\mathbf k}=\nabla_\perp-\mathrm{i}k\hat{\mathbf z},
\qquad
(\nabla_\perp^2-k^2)\phi
=\nabla_\perp\cdot\delta\mathbf M_\perp-\mathrm{i}k\delta M_z,
\qquad
\mathbf h_{d,\perp}=-\nabla_\perp\phi,
\qquad
h_{d,z}=\mathrm{i}k\phi.
```

The scalar k is signed along $\hat{\mathbf z}$. Weak integrals and energies
are per unit waveguide length; potential and fields retain their SI units.
Znak $-\mathrm{i}k\delta M_z$ powyżej dotyczy równania silnego.
Po całkowaniu przez części dodatnia prawa strona słaba ma dodatni
człon osiowy, natomiast w kontrakcie descriptora $P\phi+A_{\phi q}q=0$
oba człony źródła w $A_{\phi q}$ są ujemne. Pełne wyprowadzenie i
regresję mieszanego źródła podaje {ref}`waveguide-weak-source-sign`.
The $k\mathbin{\to}0$ limit is a separate 2D
operator check; it does not prove equivalence to removing seams from a 3D
periodic cell. This is the planned S09 path inspired by TetraX arbitrary
cross-section propagating modes.

### Certyfikacja eliminacji potencjału w bounded FEM CPU

W `build_floquet_dynamic_demag_k_real_split` każda kolumna rozwiązania
potencjału jest podstawiana do oryginalnego bloku P, łącznie z wierszem
pominiętym przy pinowaniu. Norma maksimum błędu jest dzielona przez normę
maksimum oryginalnego RHS (dolne ograniczenie 1e-300 w tych samych jednostkach).
Próg względny wynosi 1e-8, bez jednostki. Nieskończony lub większy residual
powoduje operator_error przed publikacją macierzy Schura. Certyfikat
`potential_solve_certified` jest prawdziwy dopiero po wszystkich RHS.
Pinowanie nie naprawia niezgodnego źródła; zgodność pominiętego równania jest
obowiązkowa. Nie dowodzi to identyfikacji nullspace ani pełnego residualu modu.
Parametry publicznego Python/IR nie zmieniają się. Ta kontrola dotyczy bounded
FEM CPU; nie kwalifikuje FEM GPU ani backendów FDM.
Diagnostyka modalna zachowuje `floquet_potential_certificate`; pole
`full_modal_residual_certified=false` oddziela tę kontrolę od V9.

Wewnętrzny `FloquetPotentialReconstruction` zachowuje oryginalne bloki
zredukowane po Schurze. `reconstruct_floquet_potential` odtwarza potencjał
ze znakiem przeciwnym do rozwiązania P inverse A_phiq q, zgodnie z dolnym
równaniem descriptora. Wynik zawiera kompleksowy potencjał, residual i status;
niezgodny gauge nie publikuje pola. Właściciel ogranicza ten oracle do 512
DOF na blok. Adapter dense SLEPc (nearest/window) przekazuje teraz każdy zaakceptowany
wektor do `certify_floquet_realified_mode`. Rekonstrukcja zachowuje tę samą
bezwzględną tolerancję pivotowania co oryginalna faktoryzacja P; nie zastępuje
jej stałym progiem podczas odtwarzania modu. Tolerancja musi być dodatnia
i skończona; nie zmienia to progu residualu 1e-8.
Dwa sektory realifikacji są
rekonstruowane oddzielnie; zapisany potencjał ma nadal podwojony układ
współczynników zespolonych, nie jest bezpośrednio phasorem XYZ ani polem Zarr.
Kontrola oryginalnego równania magnetycznego używa stiffness sprzed dodania
Schura, odtworzonego sprzężenia z potencjałem i gyrotropic mass. Norma maksimum
residualu jest dzielona przez maksimum sumy modułów tych trzech wkładów
wiersza (floor 1e-300 w tych samych jednostkach). Względny próg wynosi 1e-8;
zero eigenvector, niepoprawny wymiar i niefinite dane są odrzucane.
Certyfikat dotyczy algebraicznego descriptora po ograniczeniach. Geometryczne
BC, rozwinięcie potencjału na pełnej siatce i zbieżność V9 nadal są otwarte.
Contour z kontekstem rekonstrukcji jest jawnie odrzucany do czasu integracji.
Wynik natywny per-mode zawiera residuale oraz potential_vector_real/imag;
`floquet_geometric_bc_certified=false` zapobiega awansowi do pełnego V9.

### 2.3 Modal pencil and original residual

The same tangent LLG pencil is used by both representations, but each sample
has its own constrained operator:

```{math}
:label: eq-0828-modal-pencil
L(\mathbf k)q=\lambda B_\alpha(\mathbf k)q,
\qquad
\lambda=\mathrm{i}\omega,
\qquad
\omega=\omega_r+\mathrm{i}\Gamma,
\qquad
f=\frac{\omega_r}{2\pi}.
```

For a full descriptor with a scalar potential, acceptance reconstructs the
original blocks and evaluates:

```{math}
:label: eq-0828-original-residual
\begin{aligned}
r_q&=A_{qq}q+A_{q\phi}\phi-\lambda B_{qq}q,\\
r_\phi&=A_{\phi q}q+P\phi+c\eta,\\
r_g&=c^\mathsf{T}\phi,\\
\epsilon_{\mathrm{full}}&=\max(\epsilon_q,\epsilon_\phi,\epsilon_g).
\end{aligned}
```

The reduced or preconditioned residual is diagnostic only. A reported mode
needs the full residual, phase and frame seam errors, scalar-potential
continuity, gauge policy and normalization.

#### Kontrakt transportu residuali w artefaktach

Natywny producent `eigen_native_artifacts.rs::native_modal_artifacts`
rozróżnia `residual_absolute_l2` oraz `residual_relative_l2`. Historyczna
kolumna CSV `residual_norm` przenosi wartość **bezwzględną**. Jej skala
zależy od normalizacji operatora i wektora; nie wolno porównywać jej z
bezwymiarowym progiem względnym 1e-8. Definicję względnego residualu
należy zachować z jego natywnego producenta, wraz z informacją o tym,
czy dotyczy oryginalnego, czy zredukowanego układu.

`SingleKModeResult` i `modal_manifest::summarize_mode` muszą zachowywać
obie wielkości oddzielnie. Brak względnego residualu oznacza brak dowodu,
nie wartość zero ani kopię residualu bezwzględnego. Konsument starszego
artefaktu bez tego pola pozostawia odbiór względnego residualu jako
NOT VERIFIED. Kontrola w `scripts/validate_de_smoke_rows.py::validate_rows`
sprawdza jedynie skończoność i nieujemność kolumny bezwzględnej; sama
nie kwalifikuje żadnego modu. Ten kontrakt nie zmienia fizyki, DSL/IR ani
zakresu dostępnych realizacji CPU/GPU. Naprawa źródłowa transportu i jej
wykonanie w runtime wymagają oddzielnych dowodów.

(symbols-and-si-units)=
### 2.4 Symbols and SI units

| Field or symbol | Meaning | SI unit |
|---|---|---|
| $\mathbf r$ | spatial position | $\mathrm{m}$ |
| $t$ | time | $\mathrm{s}$ |
| $\mathbf m$, $\mathbf m_0$, $\widetilde{\mathbf m}_{n\mathbf k}$ | normalized magnetization, accepted equilibrium and dynamic phasor | $1$ |
| $\mathbf u_{n\mathbf k}$ | periodic Bloch envelope | $1$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\widetilde{\mathbf M}_{n\mathbf k}$ | dynamic magnetization phasor | $\mathrm{A\,m^{-1}}$ |
| $\widetilde\phi_{n\mathbf k}$ | full Bloch scalar-potential phasor | $\mathrm{A}$ |
| $\phi$ | transverse waveguide scalar-potential envelope | $\mathrm{A}$ |
| $\widetilde{\mathbf h}_{d,n\mathbf k}$ | dynamic demagnetizing-field phasor | $\mathrm{A\,m^{-1}}$ |
| $v$ | scalar-potential test function | $1$ |
| $\mathbf k$ | Bloch wave vector | $\mathrm{rad\,m^{-1}}$ |
| $k$ | signed wave number along the waveguide axis | $\mathrm{rad\,m^{-1}}$ |
| $\Delta\mathbf r$ | paired-face translation | $\mathrm{m}$ |
| $\mathbf R$ | lattice translation | $\mathrm{m}$ |
| $p=\exp(-\mathrm{i}\mathbf k\cdot\Delta\mathbf r)$ | Floquet phase | $1$ |
| $C(\mathbf k)$ | complex full-Bloch constraint or prolongation map | $1$ |
| $T$, $T_{\mathrm{src}}$, $T_{\mathrm{dst}}$ | tangent-frame maps | $1$ |
| $q$, $q_{\mathrm{src}}$, $q_{\mathrm{dst}}$ | tangent-plane coefficients | $1$ |
| $Q$ | physical vector transformation across a pair | $1$ |
| $\nabla$, $\nabla_\perp$ | ordinary and transverse spatial gradients | $\mathrm{m^{-1}}$ |
| $\partial_n$ | outward normal derivative on a paired face | $\mathrm{m^{-1}}$ |
| $D_{\mathbf k}=\nabla_\perp-\mathrm{i}k\hat{\mathbf z}$ | waveguide shifted gradient | $\mathrm{m^{-1}}$ |
| $\hat{\mathbf z}$ | propagation direction | $1$ |
| $\delta\mathbf M_\perp$, $\delta M_z$ | transverse and longitudinal waveguide magnetization components | $\mathrm{A\,m^{-1}}$ |
| $\Omega$, $\Omega_m$, $\Omega_a$ | full cell, magnetic and air subdomains | $\mathrm{m^3}$ |
| $\mathrm dV$ | volume measure | $\mathrm{m^3}$ |
| $\omega$, $\omega_r$, $\Gamma$ | complex angular frequency, oscillation and decay rates | $\mathrm{rad\,s^{-1}}$ |
| $\lambda$ | generalized eigenvalue | $\mathrm{s^{-1}}$ |
| $f$ | cyclic frequency | $\mathrm{Hz}$ |
| $L$ | dynamic restoring operator | $\mathrm{m^3\,s^{-1}}$ |
| $B_\alpha$ | damped gyrotropic or mass operator | $\mathrm{m^3}$ |
| $A_{qq}$ | Hermitian magnetic stiffness block in the volume-tested dynamic weak form | $\mathrm{m^3\,s^{-1}}$ |
| $A_{q\phi}$ | potential-to-magnetic coupling block | $\mathrm{m^3\,A^{-1}\,s^{-1}}$ |
| $A_{\phi q}$ | magnetic-to-potential coupling block | $\mathrm{A\,m}$ |
| $P$ | scalar Poisson block | $\mathrm{m}$ |
| $c$, $\eta$ | conditional gauge vector and multiplier | $\mathrm{m^3}$, $\mathrm{A\,m^{-2}}$ |
| $r_q$, $r_\phi$, $r_g$ | original magnetic, scalar and gauge residuals | $\mathrm{m^3\,s^{-1}}$, $\mathrm{A\,m}$, $\mathrm{A\,m^3}$ |
| $\epsilon_q$, $\epsilon_\phi$, $\epsilon_g$, $\epsilon_{\mathrm{full}}$ | normalized residuals | $1$ |
| $\operatorname{Re}$, $\exp$, $\mathrm{i}$, $\pi$, $(\cdot)^\mathsf{T}$, $(\cdot)^\mathsf{H}$, $(\cdot)^\ast$, $\cdot$, $\max$ | real part, exponential, imaginary unit, circle constant, transpose, Hermitian transpose, conjugation, contraction and maximum | $1$ |
| $K_{u1}$ | Jednorodna pierwsza stała anizotropii jednoosiowej | $\mathrm{J\,m^{-3}}$ |
| $\hat{\mathbf u}$ | Jednostkowa oś anizotropii | $1$ |
| $\mathbf a$, $\mathbf b$ | Zespolone styczne wariacje magnetyzacji | $1$ |
| $\mathcal H_u[\mathbf a,\mathbf b]$ | Anizotropowy człon drugiej wariacji energii na sferze jednostkowej | $\mathrm{J}$ |
| $B_0$ | Indukcja statycznego pola w płaszczyźnie filmu | $\mathrm{T}$ |
| $\gamma_T$ | Współczynnik żyromagnetyczny dla pola w teslach | $\mathrm{rad\,s^{-1}\,T^{-1}}$ |
| $f_{k=0}$ | Częstotliwość jednorodnego modu przy zerowym wektorze falowym | $\mathrm{Hz}$ |
| $B_{qq}$ | undamped gyrotropic block of the generalized magnetic pencil | $\mathrm{m^3}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{T\,m\,A^{-1}}$ |
| $s$ | operator normalization scale from `operator_scale` | $\mathrm{s\,m^{-3}}$ |
| $c_\sigma$ | real shift coefficient $s\omega_\sigma$ for the gyrotropic block | $\mathrm{m^{-3}}$ |
| $\omega_\sigma$ | real shift angular frequency | $\mathrm{rad\,s^{-1}}$ |
| $f_\sigma$ | real shift cyclic frequency | $\mathrm{Hz}$ |
| $H_{\sigma,qq}$, $H_{\sigma,q\phi}$, $H_{\sigma,\phi q}$, $H_{\sigma,\phi\phi}$ | scaled augmented shift blocks in the order of {eq}`eq-0828-floquet-gpu-cudss-augmented-shift` | $1$, $\mathrm{A^{-1}}$, $\mathrm{T\,s\,m^{-1}}$, $\mathrm{T\,s\,A^{-1}\,m^{-1}}$ |

(assumptions-and-validity)=
## 3. Assumptions and validity

- The equilibrium is accepted on the same mesh, material state, geometry and
  boundary topology as the linearization.
- In the CPU Relax-to-Eigen handoff, the native and independent P1 exchange
  operators can produce different floating-point residuals for spatially
  constant magnetization, where the exact exchange field vanishes. When the
  maximum absolute component in both exchange fields is at most
  $10^{-6}\,\mathrm{A/m}$, `fem/eigen_equilibrium.rs` uses the existing
  $10^{-6}\,\mathrm{A/m}$ field certificate floor in the exchange comparison.
  The static handoff comparison also applies its relative term. The Floquet
  solve and the relaxation convergence criterion have separate checks.
- A 3D full Bloch cell uses ordinary gradients and complex phase constraints
  on both magnetic and magnetostatic fields. It never also uses $D_{\mathbf k}$.
- The waveguide envelope requires translational invariance along its axis and
  uses $D_{\mathbf k}$ without longitudinal phase pairs.
- The scalar-potential gauge is conditional on an actual nullspace.
- Complex fields are first-class outputs. Gilbert damping makes the pencil
  non-Hermitian; a damping-enabled modal result needs left/right or equivalent
  nonnormal diagnostics.
- The local COMSOL manual is not a native implementation oracle. Its DMI
  boundary-condition warning (PDF 25, printed page 20 in the 71-page copy)
  requires independent Fullmag seam and interface tests.
- TetraX comparison is meaningful only for its translationally invariant
  waveguide/layer assumptions; it is not a 3D arbitrary-periodic-cell oracle.

(discrete-realization)=
## 4. Discrete realization

### 4.1 FEM 3D full Bloch

(full-bloch-contract)=

Operator Poissona jest składany na wspólnej siatce magnetyka i powietrza,
zwykłymi gradientami pełnego pola. Warunki fazowe działają na obu polach.
Dla benchmarku COMSOL potencjał ma jawny jednorodny Dirichlet na górze i dole
pudełka: zbiór węzłów istotnych musi zostać domknięty przez klasy periodyczne.
Eliminacja obejmuje również wiersze źródła magnetycznego. Nie wolno zastępować
tego brzegu warunkiem Neumanna lub Robina; przy tym Dirichlecie nie narzucamy
dodatkowej średniej zerowej potencjału.

Natywna ścieżka sparse jest wdrażana we wspólnym właścicielu MFEM/SLEPc.
Rust przekazuje geometrię, zaakceptowaną równowagę i fazy, bez materializacji
gęstych macierzy K/M. Bounded dense pozostaje odrębną ścieżką referencyjną;
limit takiej ścieżki nie wyznacza dopuszczalnego rozmiaru modelu produkcyjnego.
Nie ma jeszcze potwierdzonego wykonania pełnego benchmarku nonzero-k.

Normalizacja wyników używa spójnej masy P1 na elementach magnetycznych.
Wkłady tetraedru to V/10 na przekątnej i V/20 poza nią, z czynnikami
sprzężonej fazy wiersza i fazy kolumny. Przechowywanie wkładów elementowych
usuwa kwadratowy koszt pamięci tego postprocessingu i zachowuje normę starego
operatora referencyjnego. Nie jest to drugi właściciel assembly solvera.

Pełny potencjał jest rekonstruowany fazową prolongacją z tych samych
reprezentantów klas co operator. Pole demagnetyzujące jest eksportowane jako
ujemny gradient P1 w każdym tetraedrze, bez uśredniania na interfejsach.
Potencjał i magnetyzacja zachowują wspólną normalizację i fazę. Weryfikacja
wymaga porównania masy z referencją, testu faz na szwach, gradientu pola
liniowego oraz residuali oryginalnego układu po natywnym solve.

(floquet-cpu-uniform-ku1)=
### FEM CPU modalny z jednorodną anizotropią jednoosiową

W zachowawczym problemie własnym przy zerowym prądzie składnik
$-K_{u1}(\mathbf m\cdot\hat{\mathbf u})^2$ z
[noty anizotropii](0402-uniaxial-anisotropy.md) wnosi następujący człon
do stycznego hesjanu energii na sferze jednostkowej:

```{math}
:label: eq-0828-floquet-uniform-ku1
\mathcal H_u[\mathbf a,\mathbf b]
=2K_{u1}\int_{\Omega_m}
\left[
(\mathbf m_0\cdot\hat{\mathbf u})^2(\mathbf a^\ast\cdot\mathbf b)
-(\mathbf a^\ast\cdot\hat{\mathbf u})(\hat{\mathbf u}\cdot\mathbf b)
\right]\,\mathrm dV .
```

Operator FEM sumuje wkłady wymiany, pola statycznego i anizotropii
w bloku magnetycznym, po czym stosuje projekcję Floqueta. Pierwszy człon
hesjanu pochodzi z podłużnej składowej całkowitego pola równowagi.
Do osobnego bloku anizotropii trafia pochodna pola po stycznej
magnetyzacji, dzięki czemu wkład podłużny jest liczony raz. Dynamiczna
demagnetyzacja pochodzi z eliminacji potencjału z tego samego
problemu Poissona. Dla namagnesowania w płaszczyźnie filmu
z osią łatwą prostopadłą do płaszczyzny składnik proporcjonalny do
$(\mathbf m_0\cdot\hat{\mathbf u})^2$ znika, a dodatnie $K_{u1}$ obniża
sztywność kierunku poza płaszczyzną. Potencjał dynamiczny zachowuje
pełną zależność od $\mathbf k$.

`film.Ku1` i `film.anisU` stosują istniejące mapowanie materiału do
`ProblemIR` z noty 0402. Ustawienia sceny zachowują
`full_2x2`, `include_demag`, `floquet_airbox`, `FloquetBC`, `KPath`
i granice okna częstotliwości przy przekazaniu do wykonania. W trybie
dyspersji zapisanym w Inspektorze etap z niezerowym wektorem na ścieżce
zamawia też wynik dyspersji, gdy model bazowy nie ma takiego wyjścia.
Ścieżka obejmuje jednorodne $K_{u1}$, stałą oś i jednorodne $M_s$ na CPU
w podwójnej precyzji, przy ignorowanym tłumieniu. Test CoFeB ma pole statyczne w płaszczyźnie
filmu oraz zerowy prąd. Parametry testu pomijają sprzężenie
magnetoelastyczne. Anizotropia wyższego rzędu, przestrzennie zmienne
współczynniki, DMI oraz analogiczna kombinacja na GPU wymagają odrębnej
obsługi i dowodów wykonania.

Niezależna kontrola próbki $\mathbf k=0$ używa granicy jednorodnego
filmu w otwartej przestrzeni:

```{math}
:label: eq-0828-floquet-uniform-ku1-gamma
f_{k=0} = \frac{\gamma_T}{2\pi}
\sqrt{B_0\left(B_0+\mu_0 M_s-\frac{2K_{u1}}{M_s}\right)} .
```

Wzór sprawdza znak i skalę wkładu anizotropii. Skan testowy sprawdza
ponadto pary częstotliwości przy przeciwnych $\mathbf k$ dla jednorodnego
symetrycznego filmu oraz diagnostykę residualów magnetycznych i Poissona.
Zbieżność względem siatki i rozmiaru powietrza pozostaje osobną bramką.

(floquet-gpu-cudss-modal-scope)=
### 4.1.1 Planowany FEM GPU cuDSS: modalne Single-k

Status: wąski adapter natywny i jego fail-closed memory admission są widoczne
w źródle; integracja routingu Rust, managed runtime i kwalifikacja fizyczna
pozostają osobnymi bramkami. Dopóki nie przejdą, publiczny status GPU pozostaje
unsupported i jawne GPU nie może przejść na CPU. Ten opis nie twierdzi parytetu
z CPU.

Pierwsza realizacja dotyczy istniejącego `StudyIR::Eigenmodes` i dokładnie
jednego skończonego, niezerowego wektora `KSamplingIR::Single`, zachowując
jego znak i kolejność składowych. Wymaga jawnego `study.device("gpu",
precision="double")`, trybu strict, `operator="full_2x2"`, FEM P1/FP64,
materialowego `alpha=0` i `damping_policy="ignore"`. Istniejące pola
`FloquetBC`, `magnetostatic_bc="floquet_airbox"` i `study.pbc(...)` niosą
pełną fazową topologię; nie dodaje się nowego DSL ani pola ProblemIR.
`KSamplingIR::Path`, także ścieżka z jedną próbką, pozostaje poza zakresem tej
bramki GPU i nie wymaga teraz zmiany parsera k-path.

Domena magnetyczna i powietrzna muszą być jedną certyfikowaną shared-domain
siatką. Zestaw żądanych `pair_ids` musi dokładnie odpowiadać kompletnym parom
siatki i brzegów magnetycznych oraz powietrznych; faza musi zamykać się w
każdym cyklu naroży/krawędzi, a rama tangentowa zachowuje fizyczną mapę pary.
Co najmniej jedna faza na aktywnym magnetic seam musi być nietrywialna;
niezerowy wektor k, który daje wyłącznie fazy równe jedności, nie otwiera tej
ścieżki. Na nieparowanych otwartych ścianach stosuje się dokładnie warunek
brzegowy potencjału z bounded CPU FloquetAirbox, w szczególności obsługiwane
warianty Robin lub Dirichlet. Pure Neumann jest dopuszczalny tylko gdy native
preflight potwierdzi, że $P$ jest odwracalne (`require_invertible`); w tej
ścieżce nie dodaje się wektora gauge ani mnożnika. Nieudowodniona
odwracalność/nullspace kończy plan kontrolowanym błędem.

cuDSS otrzymuje pięć niezmienionych zespolonych bloków z tego samego MFEM
układu i signed-$\mathbf k$ constraint: $A_{qq}$, $B_{qq}$, $A_{q\phi}$,
$A_{\phi q}$ i $P$. Dla rzeczywistego shiftu $\omega_\sigma=2\pi f_\sigma$
normalizacja istniejącego pencil daje $s=\mathrm{operator\_scale}$ oraz
$c_\sigma=s\omega_\sigma$. Faktoryzowany operator ma postać:

```{math}
:label: eq-0828-floquet-gpu-cudss-augmented-shift
H_\sigma(\mathbf k)=
\begin{bmatrix}
s A_{qq}(\mathbf k)-\mathrm{i}c_\sigma B_{qq}(\mathbf k) & s A_{q\phi}(\mathbf k)\\
-s\mu_0 A_{\phi q}(\mathbf k) & -s\mu_0 P(\mathbf k)
\end{bmatrix},
\qquad
s=\mathrm{operator\_scale},\quad
c_\sigma=s\omega_\sigma,\quad
\omega_\sigma=2\pi f_\sigma\in\mathbb R.
```

Jest to warunek użycia hermitowskiej faktoryzacji, a nie zgoda na naprawianie
wejścia: $A_{qq}$ i $P$ muszą być Hermitian, $B_{qq}$ anti-Hermitian, a
sprzężenie musi spełniać równoważność skali SI:

```{math}
:label: eq-0828-floquet-gpu-cudss-block-identities
A_{qq}^{\mathsf H}=A_{qq},\qquad
P^{\mathsf H}=P,\qquad
B_{qq}^{\mathsf H}=-B_{qq},\qquad
A_{q\phi}=-\mu_0 A_{\phi q}^{\mathsf H}.
```

Przy rzeczywistym $c_\sigma$ warunki te czynią $H_\sigma$ Hermitowskim.
Implementacja sprawdza bloki oryginalne i odrzuca niezgodność; nie uśrednia
$A$ z $A^{\mathsf H}$, nie kopiuje jednego bloku sprzężenia do drugiego i nie
zmienia fazy, aby wymusić Hermitowskość. $H_\sigma$ jest układem shift dla
factorization/selected-spectrum, nie zastępuje pencil {eq}`eq-0828-modal-pencil`.
W projected Rayleigh--Ritz solve cuDSS Cholesky działa na Hermitowskim
augmentowanym shifted stiffness $H_\sigma$ (po kondensacji projekcji), a nie na
gyrotropic mass $G$ jako samodzielnym argumencie dodatnio-określonej
faktoryzacji. Indefiniteness $G$ nie wymaga dodatniej określoności tej metryki;
warunek anti-Hermitian w {eq}`eq-0828-floquet-gpu-cudss-block-identities`
nadal jest wymagany dla hermitowskiego shiftu.

Kontrola prognozy pamięci cuDSS po analysis i reserve VRAM jest wspólna z K0;
szczegóły oraz ograniczenia tej prognozy opisuje {ref}`k0-cudss-memory-budget`
w nocie [0830](0830-fem-poisson-airbox-modal-eigen.md#k0-cudss-memory-budget).
Źródłowy cache bezwładności dla dokładnego scaled shift jest lokalny dla
jednego wywołania okna i nie deklaruje poprawy czasu.

Slice jest konserwatywna i wzajemna: materiał ma dokładnie `alpha=0`,
`damping_policy="ignore"`, a składowe operatora muszą spełniać wszystkie
tożsamości hermitowskie poniżej. Nie jest to założenie, by symetryzować
macierz. Każdy kandydat zachowuje niezależne certyfikaty oryginalnego zespolonego
równania magnetycznego i równania Poissona z {eq}`eq-0828-original-residual`,
obok signed wektora $\mathbf k$, konwencji
$p=\exp(-\mathrm{i}\mathbf k\cdot\Delta\mathbf r)$, fazy/frame seamów i
ciągłości potencjału. Sam residual przeskalowanego $H_\sigma$ ani residual
po eliminacji Schura nie wystarcza do publikacji. Niezgodny blok, faza,
open-face boundary, nullspace, residual lub budżet pamięci kończy wymuszone
GPU jawnie; fallbacku do CPU nie ma. Limit pamięci jest wspólnym kontraktem
`CudssModalShift` z noty [0830](0830-fem-poisson-airbox-modal-eigen.md).

Wynik native jest przenoszony przez istniejący typed ABI v18: wektor $q$ ma
fizyczną, zespoloną reprezentację interleaved, a wynik zachowuje wszystkie
osiem istniejących pól residuali/flag certyfikatu Floqueta. Wariant operatora
GPU jest oznaczony w C ABI jako kind 4 i w attestacji jako
`augmented_floquet_cudss_cuda`; nie wolno opisać go jako ogólnego GPU Krylov
albo jako adaptera K0.

Kwalifikacja wymaga przypadków in-budget i over-limit oraz kontrolowanego
małego periodic-cell porównania CPU/GPU dla obu $+\mathbf k$ i $-\mathbf k$.
Porównuje częstotliwości, profile po fazowym wyrównaniu, seam residuale,
oryginalne residuale magnetyczny i Poissona, wall time i zmierzone VRAM.
Dla tego konserwatywnego zakresu test ma sprawdzić wzajemną zgodność obu
znaków k, ale nie zastępuje niezależnej oceny poprawności fizycznej. Do
ukończenia managed qualification GPU nie jest deklarowane jako obsługiwane.

### 4.2 FEM 2.5D waveguide

(waveguide-envelope-contract)=

The planned S09 owner will assemble the transverse modified Helmholtz block,
the -i k delta M_z source and the +i k phi longitudinal field. It must reject
geometry or equilibrium that changes along the axis and must publish per-length
normalization and the k-to-zero policy.

### 4.3 FDM CPU/GPU boundary

FDM demagnetization uses a convolution or another FDM-specific kernel. It
cannot claim this FEM scalar-potential floquet_airbox realization. A future
FDM reference may supply independent frequency-versus-k data, but a time-domain
FFT peak is not a modal eigenvalue.

### 4.4 Support and qualification matrix

| Solver | Device | Status | Boundary |
|---|---|---|---|
| FEM | CPU | source_visible / unvalidated | Natywna assemblacja Floqueta i połączenie sparse SLEPc są obecne w źródłach; wykonanie i fizyka B4–B6 pozostają niezweryfikowane. |
| FEM | GPU | unsupported; narrow Single-k cuDSS slice source-visible, not qualified | The native adapter and source-level memory gate exist; managed compile/runtime and physical parity remain open, and forced GPU cannot fall back to CPU. |
| FDM | CPU | not-applicable | This page owns an FEM scalar-potential realization; FDM needs a separate convolution-k owner. |
| FDM | GPU | not-applicable | This page owns an FEM scalar-potential realization; FDM needs a separate convolution-k owner. |

(python-api)=
## 5. Python API

The page adds no public field. It reuses the existing stage-first
add_frequency_response and k_sampling authoring surface. This example is
copyable and demonstrates a nonzero-k Floquet request. The explicit `pbc`
declaration creates the lateral mesh seam pairs before domain-mesh creation;
the same x/y extent of the film and airbox makes those seams part of the
declared cell. Current planning must still reject the request because
`floquet_airbox` dynamic demagnetization is not qualified.

```python
# %% Imports and execution intent
import fullmag as fm

study = fm.study("floquet_demag_contract")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

# %% Geometry, material and accepted initial state
study.universe(
    mode="auto",
    size=(60e-9, 60e-9, 90e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=60e-9)
film = study.geometry(
    fm.Box(size=(60e-9, 60e-9, 10e-9), name="film"),
    name="film",
)
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.0
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
film.mesh(maximum_element_size=30e-9, order=1)
study.b_ext(0.05, 0.0, 0.0)
study.exchange()
study.demag(realization="poisson_robin")
study.pbc(x=True, y=True)
study.build_domain_mesh()

# %% Ordered equilibrium and response stages
study.stages.add_relax(
    algorithm="projected_gradient_bb",
    max_steps=1000,
    tolA=1e-3,
)
study.stages.add_frequency_response(
    frequencies_hz=(2.0e9, 4.0e9, 6.0e9),
    excitation_field_au_per_m=(0.0, 0.0, 1.0),
    excitation_phase_rad=0.0,
    observable="susceptibility_tensor",
    include_demag=True,
    equilibrium_source="relax",
    normalization="unit_l2",
    damping_policy="ignore",
    k_sampling=fm.KPath(
        points=(
            fm.KPoint("Gamma", (0.0, 0.0, 0.0)),
            fm.KPoint("X", (1.0e6, 0.0, 0.0)),
        ),
        samples_per_segment=(3,),
    ),
    bc=fm.FloquetBC(pair_ids=("x_faces", "y_faces")),
    magnetostatic_bc="floquet_airbox",
)
```

This block is a driven-response authoring example: `excitation_field_au_per_m`
is intentional and no eigenvalue is returned. For the natural-dispersion aim,
use the modal stage-first example in
`0831-fem-dynamic-pencil-modal-response-and-krylov.md` and retain the same
`pbc` topology, k sampling and Floquet phase contract.

The cuDSS implementation uses a modal request through that existing API. The
following is the eigenmode-stage fragment for a study whose accepted
equilibrium and shared-domain P1 mesh have already been prepared; it introduces
no new Python method or option:

```python
# %% Existing modal intent for one nonzero signed-k sample
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.stages.add_eigenmodes(
    count=1,
    target="nearest",
    target_frequency=4.0e9,
    operator="full_2x2",
    include_demag=True,
    equilibrium_source="relax",
    damping_policy="ignore",
    k_sampling=fm.KPoint("X", (1.0e6, 0.0, 0.0)),
    bc=fm.FloquetBC(pair_ids=("x_faces", "y_faces")),
    magnetostatic_bc="floquet_airbox",
)
```

The planner admits this strict GPU request when the mesh and boundary
conditions meet the constraints below. Public `target="nearest"` with a positive `target_frequency`
lowers through the existing `EigenTargetIR::Nearest` and native
`target_kind="nearest_frequency"`. `KPoint` lowers to one
`KSamplingIR::Single`; its signed finite vector is retained. The GPU contract
accepts no `KSamplingIR::Path`, including a one-sample path.

The relevant existing parameters are:

| Python parameter | Type | Default | SI unit | Validation domain and errors | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| add_frequency_response.frequencies_hz | Sequence[float] | required | $\mathrm{Hz}$ | Non-empty finite positive sequence; otherwise ValueError. | Driven-frequency samples. | FEM CPU/GPU authoring; runtime gated | study.frequencies_hz.values_hz. |
| add_frequency_response.excitation_field_au_per_m | tuple[float, float, float] | (0.0, 0.0, 1.0) | $\mathrm{A\,m^{-1}}$ | Exactly three finite components; otherwise ValueError. | Independent RF drive amplitude. | FEM CPU/GPU authoring; runtime gated | study.excitation.field_au_per_m. |
| add_frequency_response.excitation_phase_rad | float | 0.0 | $\mathrm{rad}$ | Finite after conversion; non-finite values raise ValueError. | Global RF-drive phase. | FEM CPU/GPU authoring; runtime gated | study.excitation.phase_rad. |
| add_frequency_response.include_demag | bool | True | $1$ | Boolean; unsupported physical combinations fail during planning. | Include the dynamic-demagnetization derivative. | FEM CPU/GPU authoring; nonzero-k gated | study.operator.include_demag. |
| add_frequency_response.k_sampling | object | None | $1$ | None, a 3-vector, KPoint or KPath; invalid input raises ValueError. | One k point or declared k path. | FEM CPU/GPU authoring; nonzero-k demag gated | study.k_sampling via coerce_k_sampling. |
| add_frequency_response.bc | str or PeriodicBC or FloquetBC or dict | free | $1$ | Supported spin-wave boundary; pair objects require non-empty IDs. | Dynamic magnetic seam or boundary condition. | FEM CPU/GPU authoring; runtime gated | study.spin_wave_bc. |
| add_frequency_response.magnetostatic_bc | str | open | $1$ | open, periodic_airbox_k0 or floquet_airbox; unsupported combinations fail closed. | Dynamic scalar-potential boundary model. | FEM CPU/GPU authoring; nonzero-k gated | study.magnetostatic_bc. |
| add_frequency_response.damping_policy | str | ignore | $1$ | ignore or include; invalid values raise ValueError. | Gilbert-damping participation in the pencil. | FEM CPU/GPU authoring; runtime gated | study.damping_policy. |
| study.pbc(x, y, z, demag, images) | bool axes plus optional image tuple | all false, demag=open, images=None | $1$ and $1$ | The selected axes must span matching periodic seams; `demag` is open, truncated_images or periodic_airbox_k0; invalid combinations raise ValueError. | Declare cell topology and generate the default FEM pair IDs `x_faces`, `y_faces`, `z_faces` before `build_domain_mesh`. | FEM CPU/GPU authoring; Floquet dynamic demag remains gated | study.periodic_boundary_conditions; study.default_mesh.periodic_pair_ids. |

For the modal slice above, the existing fields and their IR destinations are:

| Python parameter | Type | Default | SI unit | Validation domain and errors | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `add_eigenmodes.target` | `str` | `"lowest"` | $1$ | nearest requires a finite positive target_frequency; other target values raise ValueError. | Select modes nearest one requested frequency. | Existing authoring; the narrow GPU implementation requires managed end-to-end qualification. | study.target.kind |
| `add_eigenmodes.target_frequency` | `float \| None` | `None` | $\mathrm{Hz}$ | Required and positive for target="nearest". | Requested cyclic frequency for nearest selection. | Existing authoring; the narrow GPU implementation requires managed end-to-end qualification. | study.target.frequency_hz |
| `add_eigenmodes.operator` | `str` | `"linearized_llg"` | $1$ | full_2x2 is the required operator for this slice. | Full magnetic/scalar-potential modal operator. | Existing authoring; the narrow GPU implementation requires managed end-to-end qualification. | study.operator.kind |
| `add_eigenmodes.include_demag` | `bool` | `True` | $1$ | Must remain true for this coupled airbox slice. | Include the dynamic demagnetization derivative. | Existing authoring; the narrow GPU implementation requires managed end-to-end qualification. | study.operator.include_demag |
| `add_eigenmodes.damping_policy` | `str` | `"ignore"` | $1$ | ignore is required; include is outside this Hermitian slice. | Exclude Gilbert damping from the modal pencil. | Existing authoring; the narrow GPU implementation requires managed end-to-end qualification. | study.damping_policy |
| `add_eigenmodes.k_sampling` | `object \| None` | `None` | $1$ | KPoint or one finite 3-vector is one sample; KPath is rejected by this GPU slice. | Preserve the requested signed Bloch vector. | Existing authoring; GPU Floquet slice is KSamplingIR::Single only. | study.k_sampling |
| `add_eigenmodes.bc` | `str \| PeriodicBC \| FloquetBC \| dict` | `"free"` | $1$ | Explicit pair IDs must match the complete certified mesh pair sets. | Magnetic seam and phase constraints. | Existing authoring; the narrow GPU implementation requires managed end-to-end qualification. | study.spin_wave_bc |
| `add_eigenmodes.magnetostatic_bc` | `str` | `"open"` | $1$ | Must be floquet_airbox; non-paired open faces use the existing CPU lane's boundary condition. | Shared-domain complex scalar-potential boundary model. | Existing authoring; the narrow GPU implementation requires managed end-to-end qualification. | study.magnetostatic_bc |

(problem-ir)=
## 6. ProblemIR and normalization

The existing stage builder lowers the example to a first-class
frequency_response object. The relevant canonical fields are:

```json
{
  "kind": "frequency_response",
  "operator": {"kind": "linearized_llg", "include_demag": true},
  "k_sampling": {
    "kind": "path",
    "points": [
      {"label": "Gamma", "k_vector": [0.0, 0.0, 0.0]},
      {"label": "X", "k_vector": [1000000.0, 0.0, 0.0]}
    ],
    "samples_per_segment": [3],
    "closed": false
  },
  "spin_wave_bc": {
    "kind": "floquet",
    "pair_ids": ["x_faces", "y_faces"],
    "phase_convention": "exp_minus_i_k_dot_delta_r"
  },
  "periodic_boundary_conditions": {
    "axes": ["periodic", "periodic", "open"],
    "demag": "open"
  },
  "default_mesh": {
    "periodic_pair_ids": ["x_faces", "y_faces"]
  },
  "magnetostatic_bc": "floquet_airbox",
  "damping_policy": "ignore"
}
```

k_sampling is normalized by coerce_k_sampling; the legacy k_vector spelling is
an alias and cannot be supplied together with a non-equivalent sampling. SI
values remain in rad/m and A/m at the IR boundary. The planner adds resolved
representation and execution fields to provenance; it must not rewrite
floquet_airbox to periodic_airbox_k0 or to an isolated airbox.

For natural modes, `Eigenmodes.to_ir` already stores the modal intent in
`StudyIR::Eigenmodes`. The relevant existing fields are `study.operator`,
`study.target`, `study.k_sampling`, `study.spin_wave_bc`,
`study.magnetostatic_bc`, and `study.damping_policy`; the outer
`problem_meta.runtime_metadata.runtime_selection` preserves requested device,
precision and strict execution mode. Planner resolution remains separate and
must record the actual resolved device and engine. The GPU slice adds no
`ProblemIR` schema field and does not rewrite the requested signed k or
boundary model.

Its modal portion is represented by the existing schema:

```json
{
  "kind": "eigenmodes",
  "operator": {"kind": "full_2x2", "include_demag": true},
  "target": {"kind": "nearest", "frequency_hz": 4000000000.0},
  "k_sampling": {"kind": "single", "k_vector": [1000000.0, 0.0, 0.0]},
  "spin_wave_bc": {
    "kind": "floquet",
    "pair_ids": ["x_faces", "y_faces"],
    "phase_convention": "exp_minus_i_k_dot_delta_r"
  },
  "magnetostatic_bc": "floquet_airbox",
  "damping_policy": "ignore"
}
```

(round-trip-and-failure-semantics)=
## 7. Round-trip and failure semantics

Python and UI preserve requested intent. The planner records resolved execution
and evidence status separately. Validation errors reject malformed k samples,
missing Floquet pair IDs, non-finite frequencies or inconsistent boundary
types before a run. Unsupported combinations include dynamic floquet_airbox
without a complete complex operator, a full 3D request using the waveguide
envelope assumption, a waveguide request with changing axial geometry, and
forced GPU without a qualified device lane.

Partial or rejected artifacts retain the requested and resolved boundary
models, phase convention, representation, normalization, device, precision,
reason and latest residual. A failed capability check is a correct result. No
fallback may erase the physical k or report a K0 calculation as nonzero-k.

(frequency-subwindow-exhaustion-contract)=
### 7.1 Semantyka pustego podokna częstotliwości

W produkcyjnej ścieżce CPU/SLEPc `window_exhausted` oznacza wyłącznie czyste
wyczerpanie jednego podokna. EPS musi zgłosić dodatni powód zbieżności i co
najmniej jedną dodatnią parę własną, ale żadna z tych par nie może należeć do
bieżącego przedziału. W tym przypadku nie wolno mieć odrzuceń residualu,
błędów ewaluacji pary, nierzeczywistych wartości własnych, błędów wektora ani
nieudanej rekonstrukcji potencjału. Solver może wtedy przejść do następnego
podokna tego samego żądania częstotliwości.

Ujemny lub nieustalony powód EPS, odrzucenie oryginalnego residualu albo błąd
rekonstrukcji pozostają błędem solvera i zatrzymują agregację. Nie są zamieniane
na `window_exhausted` tylko dlatego, że wynik nie zawiera zaakceptowanego moda.
Żądanie `Nearest` zachowuje tę samą bramkę: brak zaakceptowanego moda nie jest
wynikiem częstotliwości. Ta klasyfikacja rozdziela postęp po sąsiednich
podoknach od certyfikacji residualu opisanego w {eq}`eq-0828-original-residual`;
nie podnosi statusu runtime ani kwalifikacji fizycznej.

(implementation-mapping)=
## 8. Implementation mapping

Walidator Floqueta kontroluje cykle fazowe i transport bazy stycznej.
W źródłach istnieją bounded providery, rekonstrukcja potencjału, certyfikacja
algebraiczna oraz publikacja wyników. Połączenie wspólnego operatora
MFEM z modalnym sparse SLEPc jest zaimplementowane w źródłach CPU.
Obecna polityka PETSc jest jednoprocesowa; nie stanowi dowodu skalowania MPI.
Źródła zawierają addytywny adapter `floquet_airbox_gpu_augmented_cudss`, engine
`native_fem.frequency_domain.floquet_airbox_gpu_augmented_cudss.v1`, attestation
operatora `augmented_floquet_cudss_cuda` oraz C ABI operator kind 4
`FULLMAG_FEM_MODAL_OPERATOR_AUGMENTED_FLOQUET_CUDSS_CUDA`. Adapter konsumuje
oryginalne zespolone bloki shared-domain przez augmentowany Hermitian shift;
nie dodaje publicznej opcji solvera. Source presence nie jest dowodem managed
kompilacji, routingu, runtime, parytetu ani kwalifikacji. Capability pozostaje
unsupported, a wymuszone GPU nie może przejść na CPU. Wiersze planned dla 2.5D
i pozostałych GPU pozostają otwarte; żaden wpis nie stanowi kwalifikacji
pełnego benchmarku COMSOL. Bieżące kryteria
wykonania B0–B6 zapisano w
`docs/superpowers/plans/2026-09-12-eigensolve-dispersion-implementation-status.md`.

| Claim | Lane | Repository path + stable symbol | Responsibility | Evidence status |
|---|---|---|---|---|
| Public response stage | common | packages/fullmag-py/src/fullmag/world.py + frequency_response_stage | Capture stage-first frequency, k and boundary intent. | source visible; runtime unvalidated |
| Response IR | common | packages/fullmag-py/src/fullmag/model/study.py + class FrequencyResponse | Validate and normalize k sampling and magnetostatic boundary. | source visible; source tests exist |
| Modal Python intent and IR | common | packages/fullmag-py/src/fullmag/model/study.py + class Eigenmodes | Reuse existing Eigenmodes, nearest target, signed single-k, FloquetBC and shared-domain fields; no schema change. | source visible; Python/IR round-trip tests exist |
| cuDSS Floquet native adapter | FEM GPU | backends/fem/src/frequency_domain/modal_eigen_solver.cpp + `solve_gpu_floquet_shared_domain` | Consume the five original complex shared-domain blocks, preserve signed k, and emit the dedicated adapter/engine/operator identity plus original Floquet certificates. | source visible; managed native test passed, full workflow and physical qualification pending |
| GPU planner fail-closed gate | FEM GPU | crates/fullmag-plan/src/fem.rs + floquet_airbox_dynamic_demag_gpu_plan_supported | Admit the narrow signed single-k configuration and reject unsupported GPU requests. | source visible; workflow qualification pending |
| Current execution fail-closed gate | FEM GPU | crates/fullmag-plan/src/fem.rs + resolve_floquet_airbox_dynamic_demag_execution | Resolve the dedicated CUDA engine for supported requests without CPU fallback. | source visible; workflow qualification pending |
| Current runner adapter gate | FEM GPU | crates/fullmag-runner/src/fem/eigen_capability.rs + native_gpu_modal_window_has_floquet_dynamic_demag_path | Require the matching Floquet mesh, phase and GPU capability. | source visible; workflow qualification pending |
| Phase contract | common | crates/fullmag-ir/src/eigen_contract.rs + PhaseConventionIR | Preserve exp_minus_i_k_dot_delta_r. | source visible |
| K-path expansion | common | crates/fullmag-runner/src/eigen/path.rs + expand_k_sampling | Expand declared k points and paths. | source visible; runtime unvalidated |
| Existing Floquet checks | FEM response | backends/fem/src/frequency_domain/driven_response_solver.cpp + validate_driven_response_floquet_phase_constraints | Check seam phase, frame and cycle consistency. | source visible; nonzero-k demag bridge exists, managed execution and physics unverified |
| Existing shared-domain assembly | FEM CPU | backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp + assemble_poisson_airbox_shared_domain | Keep the K0/shared-domain owner separate from Floquet-k. | source visible; physics unvalidated |
| Full Bloch tangent prolongation | FEM CPU | backends/fem/cpu/frequency_domain/operators/floquet_magnetic_operator.hpp + class FloquetTangentProlongation | Apply phase and tangent-frame transport with the interleaved local layout. | integrated in native CPU Floquet source; managed execution and physics unverified |
| Full Bloch reduced action | FEM CPU | backends/fem/cpu/frequency_domain/operators/floquet_magnetic_operator.hpp + class FloquetReducedMagneticOperator | Define the matrix-free C^H A C boundary. | integrated in native CPU Floquet source; managed execution and physics unverified |
| Contract regression | documentation | scripts/test_frequency_domain_math_contract_docs.py + test_dynamic_demag_and_response_observables_use_si_contract | Freeze algebra, units and honest support wording. | source visible; not numerical evidence |

(validation)=
## 9. Validation strategy

The following gates are required before capability promotion:

1. Algebra: random complex vectors, tangent-frame maps and corner cycles
   satisfy the same phase constraint in direct and C^H A C actions.
2. K0 parity: full Bloch at k=0 matches the qualified periodic provider where
   the scalar gauge and exterior boundaries are identical.
3. Demagnetization: manufactured potential, field-sign and energy tests,
   magnetic/scalar seam continuity, opposite-normal flux and three airbox
   padding refinements.
4. Exchange: a uniform saturated cell follows the k^2 curvature and has the
   expected reciprocal +k/-k result when nonreciprocal terms are off.
5. Supercell: a one-cell Gamma result agrees with a compatible explicit
   supercell after central-cell extraction.
6. Waveguide: the modified Helmholtz cross-section converges independently
   and its k-to-zero limit is tested against the separately assembled 2D case.
7. Product parity: modal frequency, driven resonance, mode profile and
   original descriptor residual agree within a predeclared error budget.
8. COMSOL/TetraX comparisons use exported results with exact SI parameters,
   topology, boundary policy, version and mesh; manuals and plots alone are
   not numerical evidence.
9. The cuDSS slice requires an in-budget run and an over-budget refusal before
   factorization, with stable fail-closed errors and no CPU fallback. Record
   requested GPU versus resolved engine/device in provenance and attest the
   actual operator as `augmented_floquet_cudss_cuda`.
10. On one small shared-domain periodic cell, compare explicit CPU and GPU
    results at both signed samples $+\mathbf k$ and $-\mathbf k$. Check
    frequencies, phase-aligned magnetic and scalar profiles, magnetic and
    Poisson original-equation residuals, complete pair sets, phase/seam
    constraints, device identity, wall time and measured VRAM. Establish the
    error budget before the comparison.
11. Source presence, an isolated algebra test, successful planning or a
    managed run without those numerical and device artifacts is not runtime
    or production qualification.

(limitations)=
## 10. Limitations and deferred work

Nonzero-k dynamic demagnetization, nonzero-k DMI, the full scalar-potential
coupled modal solve, the 2.5D waveguide owner and GPU execution are not
qualified by this note. The finite airbox is an open-space approximation.
Periodic Green functions, Ewald sums, FFT/FMM kernels and Fredkin--Koehler
coupling need separate interaction owners and evidence. Complex k at fixed
frequency, nonlinear finite-amplitude waves, automatic field-by-k scans and
magnetoelastic coupling are outside this contract.

The conditional gauge, damping sign, branch tracking and original residual
remain mandatory even when the first implementation uses a lossless CPU
selected-spectrum slice. The TetraX waveguide representation must not be used
for a periodic 3D cell, and a full Bloch implementation must not apply
$D_{\mathbf k}$ to already phase-constrained fields.

(scientific-bibliography)=
## 11. Scientific bibliography and presentation references

- C. Kittel, *On the Theory of Ferromagnetic Resonance Absorption*,
  Phys. Rev. 73, 155–161 (1948), [DOI](https://doi.org/10.1103/PhysRev.73.155).
- W. Yu, Micromagnetics Module User's Guide, V2.13, local repository copy
  docs/plans/active/fd_sovler_masterplan/MicromagneticsModuleUsersGuideV2.13.pdf,
  SHA-256 6c212ed2ee9580f2917118c58ed1caafec18488076a3e7bcb3eb15a64b5e49e1;
  Floquet PDF 27--28 (printed 22--23), standing-wave eigenfrequency PDF
  29--31 (printed 24--26), dynamic demagnetization PDF 40--43 (printed
  35--38), DMI boundary caveat PDF 25 (printed 20).
- Independent 74-page repository copy:
  docs/comsol/Manual_for_Micromagnetics_Module.pdf, SHA-256
  91f8f602d82bdec0a7b6c6947c1919e127c6d4f1a71c69819e328b7d54a06e2d.
  The two files are distinct byte-level copies; page claims above are anchored
  to the 71-page copy and cross-checked against the 74-page copy.
- W. Yu, Micromagnetic simulation with COMSOL Multiphysics,
  [COMSOL custom-module article](https://www.comsol.com/blogs/micromagnetic-simulation-with-comsol-multiphysics)
  and [Physics Builder exchange entry](https://www.comsol.com/community/exchange/883/).
- M. Mruczkiewicz et al., Weak Formulations for Calculating Spin Wave
  Dispersion Relation in Magnonic Crystals,
  [COMSOL paper abstract PDF](https://www.comsol.com/paper/download/181859/mruczkiewicz_abstract.pdf).
- TetraX authors, TetraX: a finite element micromagnetic solver for
  propagating spin waves in waveguides,
  [arXiv:2104.06943](https://arxiv.org/abs/2104.06943) and
  [numerical experiments documentation](https://tetrax.readthedocs.io/en/latest/usage/experiments.html).
- TetraX layer reduction:
  [arXiv:2207.01519](https://arxiv.org/abs/2207.01519). It is a
  translationally invariant layer/waveguide reference, not a proof for a
  general 3D periodic cell.
- Fullmag contracts:
  docs/physics/0831-fem-dynamic-pencil-modal-response-and-krylov.md,
  docs/specs/capability-matrix-v0.md and
  docs/architecture/backend-golden-masterplan.md.

(source-code-index)=
## 12. Source-code index

The following identities are repository-relative path plus stable symbol. They
identify source ownership and evidence boundaries; they do not turn source
visibility into runtime or physical qualification.

| Equation or claim | Lane | Repository path + stable symbol | Responsibility | Tests/evidence | Evidence status |
|---|---|---|---|---|---|
| All labelled full-Bloch field equations | FEM CPU/GPU planned | docs/physics/0828-fem-frequency-domain-floquet-demag.md + DOC-ANCHOR:full-bloch-contract | Freeze ordinary-gradient full Bloch demagnetization and seam constraints. | S03/S04 and V0--V4 pending | planned contract; no runtime evidence |
| Waveguide envelope equation | FEM CPU/GPU planned | docs/physics/0828-fem-frequency-domain-floquet-demag.md + DOC-ANCHOR:waveguide-envelope-contract | Freeze the separate shifted-gradient cross-section model. | S09/V5 pending | planned contract; no runtime evidence |
| Public response stage | common | packages/fullmag-py/src/fullmag/world.py + frequency_response_stage | Capture the public stage-first request. | Python source tests | source visible; runtime unvalidated |
| Periodic cell topology | common | packages/fullmag-py/src/fullmag/world.py + class StudyBuilder | Declare lateral axes and synchronize default FEM pair IDs before domain-mesh creation. | Python source tests; runtime unvalidated | source visible; runtime unvalidated |
| Response validation and IR | common | packages/fullmag-py/src/fullmag/model/study.py + class FrequencyResponse | Normalize frequencies, k sampling, BC and provenance fields. | Python/Rust round-trip tests | source visible |
| Phase convention | common | crates/fullmag-ir/src/eigen_contract.rs + PhaseConventionIR | Own the canonical phase spelling. | IR tests | source visible |
| Native pair-set admission | FEM CPU | crates/fullmag-runner/src/fem/eigen_capability.rs + native_floquet_pair_sets_match | native-pair-set-admission: exact requested/node/boundary ID sets | provider predicate regression, CI pending | source visible; runtime NOT VERIFIED |
| K-path expansion | common | crates/fullmag-runner/src/eigen/path.rs + expand_k_sampling | Expand single points and paths. | runner tests | source visible; runtime unvalidated |
| Floquet seam validation | FEM response | backends/fem/src/frequency_domain/driven_response_solver.cpp + validate_driven_response_floquet_phase_constraints | Validate phase cycles and tangent-frame transport. | focused source tests | source visible; demag-k bridge source-visible, managed/physics unvalidated |
| K0/shared-domain Poisson | FEM CPU | backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp + assemble_poisson_airbox_shared_domain | Preserve existing K0/provider owner. | existing FEM source tests | source visible; nonzero-k unvalidated |
| Native full Bloch prolongation | FEM CPU | backends/fem/cpu/frequency_domain/operators/floquet_magnetic_operator.hpp + class FloquetTangentProlongation | Foundational phase/frame map for interleaved local coefficients. | fem_floquet_magnetic_operator_contract; not compiled here | integrated in native CPU Floquet source; managed execution and physics unverified |
| Native reduced action | FEM CPU | backends/fem/cpu/frequency_domain/operators/floquet_magnetic_operator.hpp + class FloquetReducedMagneticOperator | Foundational C^H A C MFEM boundary. | same standalone contract test; not a FEM run | integrated in native CPU Floquet source; managed execution and physics unverified |
| Dynamic nonzero-k demagnetization oracle | FEM CPU | backends/fem/include/frequency_domain/floquet_dynamic_demag_k.hpp + build_floquet_dynamic_demag_k_real_split | Provide the bounded dense Schur oracle for complex nonzero-k dynamic demagnetization; mesh assembly and production qualification remain separate. | fem_floquet_dynamic_demag_k_contract source is present; managed compile/runtime unvalidated | integrated in source; managed execution and physics unverified |
| CPU Floquet airbox with uniform Ku1 | FEM CPU | backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp + assemble_poisson_airbox_shared_domain_payload | Form the magnetic and scalar-potential blocks before phase reduction. | Native FEM and passive CoFeB checks | source implementation |
| Tangent anisotropy and uniform-film reference | FEM CPU | docs/physics/0828-fem-frequency-domain-floquet-demag.md + DOC-ANCHOR:floquet-cpu-uniform-ku1 | Specify the constrained energy curvature and zero-k reference frequency. | Frequency and residual comparison | scientific contract |
| Accepted modal stage configuration | Control Room | crates/fullmag-application/src/script_stage_materialization.rs + materialize_pipeline_eigenmodes | Preserve the authored modal operator and magnetostatic boundary. | Accepted stage regression | source implementation |
| MFEM Floquet airbox bridge | FEM CPU | backends/fem/cpu/frequency_domain/floquet_airbox_operator.hpp + assemble_floquet_airbox_dynamic_demag_k | Materialize bounded `C(k)^H P_full(k) C(k)` and `C(k)^H A_{phi q}` blocks, then delegate Schur elimination to the dynamic demag-k provider; production mesh assembly and capability promotion remain separate. | fem_floquet_airbox_operator_contract source is present; managed compile/runtime unvalidated | integrated in source; managed execution and physics unverified |
| Waveguide nonzero-k demagnetization oracle | FEM CPU | backends/fem/include/frequency_domain/floquet_waveguide_demag_k.hpp + build_floquet_waveguide_demag_k_real_split | Provide the bounded 2.5D modified-Helmholtz and Schur oracle; transverse MFEM assembly and open-boundary convergence remain separate. | fem_floquet_waveguide_demag_k_contract source is present; managed compile/runtime unvalidated | integrated in source; managed execution and physics unverified |
| Shared harmonic pencil | common native | backends/fem/include/frequency_domain/linearized_dynamic_pencil.hpp + apply_Aomega | Preserve the shared i omega B_alpha minus L convention. | existing dynamic-pencil contract tests | source visible; managed physics unvalidated |
| CPU descriptor boundary | FEM CPU | backends/fem/cpu/frequency_domain/poisson_airbox_schur_matshell.hpp + solve_poisson_airbox_modal_eigen_cpu_schur | Reconstruct the full descriptor and original residual. | focused CPU Schur tests | source visible; managed qualification absent |
| Empty frequency subwindow classification | FEM CPU | backends/fem/cpu/frequency_domain/production_cpu_modal_eigen.cpp + subwindow_is_clean_empty_window | Continue only after a positively converged EPS set proves that the current interval is empty; keep EPS, residual and reconstruction failures fail-closed. | scripts/test_floquet_window_context_reuse_source.py + check_clean_empty_subwindow_continues_model | source visible; managed runtime unvalidated |
| Contract regression | documentation | scripts/test_frequency_domain_math_contract_docs.py + test_dynamic_demag_and_response_observables_use_si_contract | Protect SI and support wording. | focused documentation test | source visible; not numerical evidence |

| Reduced Floquet descriptor certificate | FEM CPU | backends/fem/cpu/frequency_domain/floquet_dynamic_demag_k.cpp + certify_floquet_realified_mode | source-floquet-descriptor-certification: reconstruct potential and test original reduced equations | isolated contract test passed; managed and geometric BC unverified | source visible |

| Spójna masa P1 wyników | FEM CPU postprocessing | crates/fullmag-runner/src/fem/eigen_mass_metric.rs + SharedDomainSparseMass | Norma z fazowymi wkładami elementowymi, bez gęstej macierzy | Test parytetu z referencją | source visible; runtime unvalidated |
| Pełny potencjał i gradient | FEM CPU postprocessing | crates/fullmag-runner/src/fem/eigen_physical_potential.rs + physical_potential_artifacts | Rekonstrukcja fazowa oraz gradient elementowy z tą samą skalą co dm | Test rekonstrukcji; pełny benchmark pozostaje wymagany | source visible; runtime unvalidated |

| Natywny modalny sparse Floquet | FEM CPU | backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp + solve_floquet_shared_domain_sparse_modal_spectrum_reusing_context | MatShell Schura, SLEPc i diagnostyka obu układów KSP | Test kontraktu źródłowego; kompilacja testów nieuruchomiona | implemented in source; managed execution and physics NOT VERIFIED |
| source-floquet-gpu-cudss-contract | FEM GPU planned | docs/physics/0828-fem-frequency-domain-floquet-demag.md + DOC-ANCHOR:floquet-gpu-cudss-modal-scope | Specify the narrow Single-k Hermitian augmented-shift slice; preserve unsupported status pending qualification. | Contract only | planned contract; no runtime evidence |
| source-floquet-cudss-factorization | FEM GPU | backends/fem/gpu/frequency_domain/modal_augmented_ritz.cu + solve_floquet_airbox_augmented_ritz | Factor the Hermitian augmented shift while retaining the gyrotropic mass as a separate projected block. | Managed native complex pencil test passed | source visible; workflow qualification pending |
| source-floquet-cudss-memory-admission | FEM GPU planned | docs/physics/0830-fem-poisson-airbox-modal-eigen.md + DOC-ANCHOR:k0-cudss-memory-budget | Specify shared post-analysis cuDSS memory admission for K0 and Floquet. | Contract only | planned contract; runtime pending |
| source-floquet-cudss-inertia-cache | FEM GPU | backends/fem/gpu/frequency_domain/modal_augmented_window_count.cpp + count_airbox_augmented_window | Reuse successful unperturbed inertia at an exact scaled shift within one solve; make no timing claim. | Managed native contract passed | source visible; workflow qualification pending |


| Kontrakt | Realizacja | Plik i symbol | Odpowiedzialność | Dowód | Status |
|---|---|---|---|---|---|
| Residuale natywne | FEM CPU/GPU | crates/fullmag-runner/src/fem/eigen_native_artifacts.rs + native_modal_artifacts | source-native-residual-artifacts: oddzielny eksport abs/relative | kontrola źródła producenta | runtime NOT VERIFIED |
| Transport residuali ścieżki | FEM CPU/GPU | crates/fullmag-runner/src/eigen/types.rs + SingleKModeResult | source-path-residual-data: brak względnego nie jest zerem | regresje transportu | runtime NOT VERIFIED |
| Podsumowanie residuali | FEM CPU/GPU | crates/fullmag-runner/src/eigen/artifacts/modal_manifest.rs + summarize_mode | source-path-residual-summary: zachowanie odrębnych wartości | regresje eksportu | runtime NOT VERIFIED |
| Kontrola CSV DE-SMOKE | FEM CPU postprocessing | scripts/validate_de_smoke_rows.py + validate_rows | source-de-row-preflight: skończony, nieujemny residual bezwzględny | test_validate_de_smoke_rows.py | źródłowe testy przeszły; bez kwalifikacji naukowej |

## Bramka zbieżności benchmarku — korekta audytu 2026-09-14

Kwalifikacja C0/C1/A1 wymaga trzech uporządkowanych poziomów siatki
(`coarse`, `medium`, `fine`) oraz, przy dynamicznym demag, trzech rosnących
odległości zewnętrznej granicy airboxu. Każdy poziom jest osobnym zestawem
natywnych artefaktów z tożsamością źródła i rozwiązanymi parametrami.
Porównanie dwóch przebiegów jest wyłącznie wstępną kontrolą, nie pełną
kwalifikacją zbieżności. C0 bez demag zachowuje jawne `not_applicable` dla airboxu.

Walidator porównuje oba sąsiednie przyrosty częstotliwości tych samych modów
w tych samych punktach k. Raportuje ich względne wartości i odrzuca wzrost
przyrostu większy od marginesu 1e-8 (bezwymiarowego progu porównania trendu,
nie estymaty błędu fizycznego). Nie wyznacza rzędu zbieżności ani granicy continuum
z samych trzech wartości. Kontrakt tolerancji częstotliwości pozostaje oddzielny
od residualu algebraicznego i od zakresu modelu KS n=0. Kontrola fazy i profilu
modalnego pozostaje osobnym wymaganiem; sama zgodność częstotliwości nie wystarcza.
Implementacja walidatora i jego syntetyczne testy nie są wykonaniem tej kampanii.

Kontrakt raportu i wejściowych dowodów ma wersję `v2`
(`fullmag.comsol-dispersion-scientific-gate.v2` oraz
`fullmag.comsol-dispersion-scientific-evidence.v2`). Dowody v1 nie są automatycznie
migrowane ani kwalifikowane: wymagają uzupełnienia rzeczywistych trzech przebiegów.


Podpis wejść porównania zachowuje target i siatkę w teście liczby modów,
rząd FE przy h-refinement oraz geometrię magnetyku i hmax przy zmianie airboxu.
Stałe pola nodalne można zapisać bez powtórzeń zależnych od liczby węzłów;
niejednorodnych pól nie wolno zastąpić średnią. Ich porównanie między siatkami
wymaga osobnej kontroli transferu/przestrzennej zgodności; obecna ścisła kontrola
może je odrzucić i nie stanowi jeszcze kwalifikacji A1. Wersje schematów
spectrum/branches/manifest są weryfikowane zarówno w głównym wyniku, jak i
we wszystkich dołączonych przebiegach porównawczych.


### Niezależna kontrola eksportowanych pól modalnych

Bramka wybiera pola przez `raw_mode_index` punktów śledzonych gałęzi, nie przez
utożsamienie numeru gałęzi z indeksem modu. Dla C1/A1 obejmuje osiem gałęzi
w eksportowanych punktach 0, 10, 20, 40, 50, 60; C0 obejmuje punkt Gamma.
Odczytuje rzeczywiste `vector.bin` w układzie little-endian float64
(real_x, imag_x, real_y, imag_y, real_z, imag_z) w pełnej kolejności węzłów.
Wektor k metadanych pola musi być zgodny z odpowiednią próbką widma.

Warunek kontrolowany na parach to dm_b = exp(-i k·R) dm_a. Wymagane są poprawne
rozmiary, skończone niezerowe pole, zgodność map i aktualnego hasha payloadu.
Hash mapy fazowej oraz residuum zadeklarowane przez solver nie zastępują tej
kontroli. Certyfikat pola dotyczy warunku Blocha, nie dowodzi samodzielnie
poprawności operatora LLG, równania Poissona, profilu n=0 ani zbieżności.
Dodatkowe kontrole q/phi, profilu modalnego i transferu równowagi między
siatkami pozostają odrębnymi bramkami kwalifikacji.

Błąd warunku Blocha jest normalizowany maksimum modułu składowej całego
niezerowego pola. Zerowy ślad na parze brzegów spełnia jednorodny warunek
(0 = exp(-i k·R) 0) i nie może odrzucać poprawnego modu z węzłem na brzegu.
Raport rozróżnia taki przypadek od informatywnego niezerowego śladu. Pole
zerowe w całej domenie pozostaje odrzucane. Dzielenie przez lokalny ślad
bliski zeru niesłusznie wzmacniałoby błędy zaokrągleń.


(n0-field-projection-contract)=
## Projekcja pola C1 na jednorodny profil n=0

<!-- DOC-ANCHOR:n0-field-projection-contract -->

Kontrola dotyczy C1 z równowagą wzdłuż osi x. Nie jest nowym solverem ani
rozszerzeniem publicznego Python/ProblemIR. Dane wejściowe to pełne węzły,
łączność Tet4, jawnie ustalone elementy magnetyczne, fizyczne pole modalne
i wektor k. Role domen muszą pochodzić z `FemMeshPartIR.element_selector`;
nie wolno utożsamiać indeksów aktywnych węzłów z pełnym porządkiem payloadu.

Dla objętości elementu $V_e$ i masy elementowej $M^e$ stosujemy masę zgodną
P1. Węzłowe wartości obwiedni $u_{i\alpha}$ otrzymujemy przez usunięcie fazy
fizycznego pola $d_{i\alpha}$; $\alpha$ oznacza składową kartezjańską.

```{math}
:label: eq-0828-n0-mass-envelope
M^e_{ij}=\frac{V_e}{20}(1+\delta_{ij}),\qquad
u_{i\alpha}=e^{+i\mathbf k\cdot\mathbf r_i}d_{i\alpha}.
```

Nie jest to dokładna transformacja funkcji P1 wewnątrz elementu: jest to
interpolant P1 zdemodulowanych wartości węzłowych. Błąd tej diagnostyki musi
być oceniany przy zagęszczaniu siatki. Zgodna masa $M$ powstaje wyłącznie
z elementów magnetycznych, a wektor $\mathbf 1$ ma wartość jeden na ich
wsparciu. Stała projekcja $c_\alpha$, reszta $r_\alpha$ i względny kwadrat
błędu profilu $\eta_0$ są określone przez:

```{math}
:label: eq-0828-n0-projection
c_\alpha=\frac{\mathbf 1^H M u_\alpha}{\mathbf 1^H M\mathbf 1},\qquad
r_\alpha=u_\alpha-c_\alpha\mathbf 1,\qquad
\eta_0=\frac{\sum_{\alpha=y,z}r_\alpha^H M r_\alpha}
{\sum_{\alpha=y,z}u_\alpha^H M u_\alpha}.
```

Resztę liczymy bezpośrednio; odejmowanie norm niemal równych pól jest
niestabilne dla profilu bliskiego stałemu. Wspólne skalowanie pola i masy
nie zmienia ilorazu. Zerowa norma poprzeczna uniemożliwia ocenę. Udział
podłużny $\eta_\parallel$ raportujemy oddzielnie:

```{math}
:label: eq-0828-n0-longitudinal
\eta_\parallel=\frac{u_x^H M u_x}{\sum_{\alpha=x,y,z}u_\alpha^H M u_\alpha}.
```

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $V_e$ | objętość magnetycznego tetraedru | $\mathrm{m^3}$ |
| $M^e$, $M$ | elementowa i złożona masa zgodna | $\mathrm{m^3}$ |
| $\delta_{ij}$ | delta Kroneckera | $1$ |
| $d_{i\alpha}$, $u_{i\alpha}$ | pole modalne i jego obwiednia węzłowa dla znormalizowanej magnetyzacji | $1$ |
| $c_\alpha$, $r_\alpha$ | stała projekcja i reszta obwiedni | $1$ |
| $\mathbf 1$ | wektor stałych wartości węzłowych | $1$ |
| $\eta_0$, $\eta_\parallel$ | względne kwadraty norm | $1$ |

Projekcja globalna sprawdza także harmoniczną w płaszczyźnie. Nie stanowi
uniwersalnej identyfikacji gałęzi DE przy lokalizacji powierzchniowej.
Nie ma domyślnego progu kwalifikacji: zakres k i tolerancja profilu wymagają
jawnego uzasadnienia benchmarku, niezależnego od tolerancji częstotliwości KS.

Realizacja: diagnostyka offline FEM CPU dla artefaktów C1; implementacja
helpera nie dowodzi wykonania FEM ani kwalifikacji fizycznej. FEM GPU nie
zostaje przez nią zakwalifikowane. FDM CPU/GPU wymagają własnej metryki siatki
regularnej i nie są objęte tym kontraktem Tet4.

Indeks źródeł: `crates/fullmag-runner/src/fem/eigen_mass_metric.rs` +
`SharedDomainSparseMass::from_topology` (masa); `crates/fullmag-ir/src/plan.rs`
+ `FemMeshPartSelector` (domeny). Równania projekcji wynikają bezpośrednio
z minimalizacji kwadratowej normy masowej względem stałego współczynnika.

| Kontrakt | Źródło | Symbol | Dowód |
|---|---|---|---|
| Projekcja n=0 | docs/physics/0828-fem-frequency-domain-floquet-demag.md | DOC-ANCHOR:n0-field-projection-contract | Definicja diagnostyki; kwalifikacja niewykonana |

| Numeryczna projekcja n=0 | scripts/comsol_n0_projection.py | tet4_n0_projection | Testy syntetyczne; bez kwalifikacji FEM |

Odczyt artefaktów wykonuje `scripts/comsol_n0_field_certificate.py` +
`measure_n0_field`: najpierw niezależny certyfikat fazy, następnie zgodność k
z próbką widma i ponowne sprawdzenie hashy odczytywanych bajtów. Zmiana pliku
między certyfikacją a pomiarem unieważnia wynik. Dekoder
`scripts/comsol_magnetic_support.py` + `tet4_cells` wymaga kanonicznej
łączności `FemConnectivityIR` (`types`, `offsets`, `nodes`);
`magnetic_element_indices` wymaga jawnego, pełnego i rozłącznego podziału
objętości `mesh_parts` na magnetyk i powietrze.

Status `measured` oznacza wyłącznie wykonany pomiar obwiedni. Nie oznacza
kwalifikacji modelu KS ani całej kampanii. Bramka `_validate_ks` w `scripts/validate_comsol_dispersion_scientific_gate.py`
wykonuje pomiar dla wskazanego surowego modu każdej kontroli BV/DE C1.
Wymaga zgodności hasha metadanych pomiaru z metadanymi numerycznego zestawu. Średnie pola w raporcie mają suffix
`_scaled` i są podane po podzieleniu wejściowego pola przez `field_scale`;
nie wolno interpretować ich jako nieprzeskalowanej amplitudy fizycznej.


### Kryterium profilu dla kontroli KS benchmarku C1

W `docs/guides/comsol-dispersion-benchmark/parameters.json` benchmark ustala
`ks_n0_profile.max_projection_residual = 0.01`: co najmniej 99% kwadratu normy
poprzecznej obwiedni ma należeć do stałej podprzestrzeni. Jest to jawne
kryterium wyboru profilu referencyjnego, nie oszacowanie błędu częstotliwości
KS. Osobne `max_longitudinal_leakage_fraction = 1e-8` ogranicza udział
podłużny. Oba parametry są bezwymiarowe; wymagane są skończone wartości
w przedziale otwartym (0, 1). Nie mają ukrytych wartości domyślnych.

Kryterium dotyczy tylko modów wskazanych w kontrolach BV/DE C1. Przekroczenie
progu oznacza brak kwalifikacji porównania z jednorodnym modelem n=0, nie
automatycznie błąd FEM. Pole z lokalizacją powierzchniową może poprawnie nie
spełnić kryterium. Pozostają niezależne wymagania zgodności częstotliwości,
siatki, airboxu i operatora. Dobór 99% jest konwencją tego benchmarku; jego
przydatność dla uzyskanych modów trzeba sprawdzić w kampanii, bez rozluźniania
progu po obejrzeniu niezgodnego wyniku.


### Zgodność zestawu par na wejściu native CPU

Dla shared-domain dynamic-demag Floquet żądane identyfikatory BC muszą
stanowić dokładnie ten sam niepusty zestaw co identyfikatory periodycznych
par węzłów i par brzegowych siatki. Duplicates w żądaniu, pusty zestaw, subset
lub dodatkowe ID blokują ten provider przed assembly; kolejność ID nie ma
znaczenia. Guard `native_floquet_pair_sets_match` nie zastępuje certyfikacji
bijekcji, translacji, fazy ani geometrii. Nie implementuje nowej semantyki
wybiórczych par i nie zmienia phase convention. Dotyczy native FEM CPU;
FEM GPU nie uzyskuje dzięki temu fallbacku ani kwalifikacji. FDM nie dotyczy.
Publiczne Python/ProblemIR zachowują pair_ids. Wykonanie nowych regresji
runnera i managed/numerical qualification pozostaje NOT VERIFIED.


## Korekta współczynnika nodalnego Ms — PR97/4248159278

(nodal-ms-floquet-source)=

W równaniach `eq-0828-full-bloch-demag` i `eq-0828-full-bloch-weak` materiałowy współczynnik Ms i amplituda tangentowa są interpolowane oddzielnie. Dla nodalnego P1 współczynnika obowiązuje $M_{s,h}(x)=\sum_l M_{s,l}N_l(x)$, a amplituda to $\delta m_h(x)=\sum_{j,c}q_{jc}e_c(j)N_j(x)$. Iloczyn tych interpolantów stanowi źródło; nie jest nim interpolacja węzłowego iloczynu Ms i amplitudy.

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $M_{s,h}$, $M_{s,l}$ | interpolowany współczynnik i jego wartości węzłowe | $\mathrm{A/m}$ |
| $N_l$, $N_j$ | funkcje kształtu skalarnego elementu | $1$ |
| $q_{jc}$ | amplituda tangentowa w węźle j, składowa c | $1$ |
| $e_c(j)$ | jednostkowa rama tangentowa węzła próbnego | $1$ |
| $x$ | punkt kwadratury | $\mathrm m$ |

Korekta źródłowa `floquet_bloch_scalar.cpp::assemble_floquet_bloch_scalar_tangent_source`: interpolować Ms ze wszystkich lokalnych DOF jeden raz w punkcie kwadratury i użyć tej wartości w każdej kolumnie źródła, zachowując ramy, orientacje, maskę, redukcję i znak operatora. Redukcja amplitud nie redukuje pola materiałowego. Dla nodalnego Ms zastosować co najmniej istniejącą politykę shared-domain: tet4 order5, prism6 order4; shifted-envelope zawiera dodatkowy iloczyn funkcji kształtu i wymaga wyższego stopnia niż dawny order2. Uniform Ms zachowuje dotychczasowy kontrakt. Request nie przyjmuje DG0; nie dodaje się ani nie deklaruje jego obsługi.

Korekta dotyczy S i pochodnych bloków sprzężeń/Schur, nie zmienia bezpośrednio P, Aqq ani Bqq. Niezależne regresje muszą objąć momenty heterogenicznego źródła (real/imaginary, tet4/prism6, obie reprezentacje) i limit k=0 względem istniejącego assemblera. Wyższe rzędy/zakrzywiona geometria oraz runtime/naukowa kwalifikacja pozostają NOT VERIFIED. Implementacja i regresje assembly przeszły natywny profil `floquet-source-moments`, GHA38298716226, selector `fem_floquet_bloch_scalar_contract`. Pełny modal eigensolve i kwalifikacja dyspersji pozostają NOT VERIFIED.


### Indeks źródeł korekty nodalnego Ms

| ID | Path + symbol | Dowód |
|---|---|---|
| source-nodal-ms-floquet-contract | `docs/physics/0828-fem-frequency-domain-floquet-demag.md` + `DOC-ANCHOR:nodal-ms-floquet-source` | plan korekty, nie kwalifikacja |
| source-nodal-ms-floquet-assembly | `backends/fem/cpu/frequency_domain/floquet_bloch_scalar.cpp` + `assemble_floquet_bloch_scalar_tangent_source` | native CPU/MFEM assembly GHA38298716226 PASS; full eigen/GPU/science NOT VERIFIED |

| source-nodal-ms-floquet-moments | `backends/fem/tests/frequency_domain/floquet_bloch_scalar_test.cpp` + `floquet_bloch_scalar_heterogeneous_source_moment_contract` | source prepared, native CI pending |
| source-nodal-ms-floquet-gamma | `backends/fem/tests/frequency_domain/floquet_bloch_scalar_test.cpp` + `floquet_bloch_scalar_heterogeneous_source_k0_consistency` | native CPU/MFEM assembly GHA38298716226 PASS; full eigen/GPU/science NOT VERIFIED |


(a1-external-frequency-gate)=
## Obowiązkowa zewnętrzna referencja A1 — PR97/4248159355

A1 nie ma obowiązującej kontroli slabowej Kittela/KS. `validate_comsol_dispersion_scientific_gate.py::_validate_a1_comsol_reference` musi odrębnie wymagać hash-bound referencji, zamiast uznawać brak zastosowania analityki za zgodność z COMSOL. Zestawy częstotliwości porównuje się lokalnie przy każdym kanonicznym k: 61 próbek i 8 najniższych dodatnich modów, 488 par, zachowując degeneracje i obie próbki Gamma. Błąd każdej pary to bezwzględna różnica podzielona przez częstotliwość referencyjną. Nie używa się branch_id jako rankingu referencji ani korzystnego podzbioru modów. Hash raportu lub deklaracja pass nie zastępują przeliczenia rzeczywistych CSV.

Próg znajduje się w `parameters.json.external_frequency_comparison.max_relative_error`; użytkownik zatwierdził 2026-10-12 wstępny próg 0.005 (0.5%) dla każdej pary częstotliwości. Null/brak/niefinityczna/niedodatnia wartość blokuje kwalifikację. Próg porównania został ustalony osobno od budżetu 0.5% zbieżności airboxu; równe wartości nie łączą tych kontroli.

Evidence v2 otrzymuje addytywny blok `external_frequency_reference` z `schema_version=fullmag.comsol-a1-reference.v1`, `manifest_path` i `manifest_sha256`. Manifest wiąże względnymi path/sha256 CSV częstotliwości, oryginalny eksport, mph, resolved-model export, provenance wykonania, równowagę, fazy brzegowe i wybór najniższych modów. Ścieżki escape/symlink/junction i zmiany bajtów przy starym hashu blokują odczyt. Istniejący numeric artifact binding Fullmag nadal obowiązuje.

Nie ma jeszcze wspieranego wykonawczego walidatora równoważności eksportu COMSOL. Dostarczony handoff opisuje mieszane znaki faz, a dawny comparator uczciwie raportuje frequency_only_unqualified. Pierwsza korekta może przeliczyć i opisać różnice, lecz także przy zerowym błędzie musi odrzucić nieobsługiwany dowód równoważności; nie przyjmuje samego JSON status=verified. Dodatnia kwalifikacja wymaga odrębnego, sprawdzalnego kontraktu rzeczywistego resolved model i danych zewnętrznych. Stan source/CI oraz kwalifikacja fizyczna są osobnymi dowodami.


### Indeks bramki zewnętrznej referencji A1

| ID | Path + symbol | Dowód |
|---|---|---|
| source-a1-external-reference-contract | `docs/physics/0828-fem-frequency-domain-floquet-demag.md` + `DOC-ANCHOR:a1-external-frequency-gate` | kontrakt, external equivalence NOT VERIFIED |
| source-a1-external-reference-gate | `scripts/validate_comsol_dispersion_scientific_gate.py` + `_validate_a1_comsol_reference` | source prepared, CI pending |
| source-a1-external-reference-regression | `scripts/test_validate_comsol_dispersion_scientific_gate.py` + `test_zero_error_and_declared_verified_proof_still_cannot_qualify` | source prepared, CI pending |


Native CPU/MFEM assembly korekty nodalnego Ms: GHA38298716226 PASS, clean090c13b,1/1CTest i marker hetero moments/Gamma observed. SLEPc OFF; dowód nie obejmuje pełnego eigensolve, GPU ani naukowej kwalifikacji dyspersji. Receipt d6b173bb /native log1ea7cf63, pełne SHA w ci-evidence-20261010.json.
