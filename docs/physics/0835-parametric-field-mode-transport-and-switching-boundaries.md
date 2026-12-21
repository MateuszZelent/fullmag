# Physical domain: parametric field-dependent modal transport, switching boundaries, and 2D $(B, \mathbf{k})$ branch tracking

## Solver family: backend-neutral modal postprocessing over FDM and FEM

### Execution backends: CPU and GPU (planned across all four lanes)

#### Numerical subsystem: minimal-rotation $\mathrm{SO}(3)$ parallel transport, hysteresis switching detection, Kuhn–Munkres assignment, and 2D sheet holonomy

(problem-statement)=
## Problem statement

Tracking linearized spin-wave eigenmodes across an external bias-field sweep $\mathbf{B}_{\mathrm{ext}}^{(i)}$ (or any material/control parameter that rotates the local equilibrium magnetization $\mathbf{m}_0^{(i)}(\mathbf{r}_q)$) cannot rely on raw Cartesian inner products between $\delta\mathbf{m}_m^{(i)}$ and $\delta\mathbf{m}_n^{(i+1)}$:

1. Because linearized perturbations satisfy local tangency $\mathbf{m}_0^{(i)}(\mathbf{r}_q) \cdot \delta\mathbf{m}_m^{(i)}(\mathbf{r}_q) = 0$, rotating $\mathbf{m}_0^{(i)} \mapsto \mathbf{m}_0^{(i+1)}$ tilts the tangent plane $T_{\mathbf{m}_0(\mathbf{r}_q)} S^2$ and artificially suppresses the naive Cartesian overlap even for an unchanged physical mode.
2. Across a discontinuous magnetic switching event (coercive reversal, vortex-core polarity flip, or domain annihilation), $\mathbf{m}_0^{(i)}$ jumps abruptly and can become locally antiparallel ($\mathbf{m}_0^{(i)} \cdot \mathbf{m}_0^{(i+1)} \to -1$), where minimal-rotation parallel transport is singular and forcing branch continuation across incompatible magnetic textures is physically invalid.
3. On a 2D parametric grid $(B_i, \mathbf{k}_j)$, independent 1D tracking along $B$ or $\mathbf{k}$ breaks down at spectral degeneracies (level crossings and narrow avoided crossings), whereas global graph tracking with elementary-plaquette holonomy checks preserves sheet identity and exposes topological degeneracies.

**Evidence and qualification status:** This note establishes the canonical mathematical contract, SI unit normalization, Python DSL $\to$ `ProblemIR` / `study_pipeline.v3` mapping, and verification criteria for Milestone M0. All four solver/device lanes (**FDM CPU**, **FDM GPU**, **FEM CPU**, **FEM GPU**) are explicitly **`planned`** (`validation_state = unvalidated`, `validated_workloads = []`). Existing repository anchors cover only single-equilibrium $\mathbf{k}$-path unsquared overlap tracking (`crates/fullmag-runner/src/eigen/tracking.rs`, `tracking_mass.rs`), stage-internal $K_0$-only `BiasFieldSweep`, and `StudyPipelineDocument` (which currently defaults its serialized `version` to `"study_pipeline.v1"` under the Rust alias `StudyDocumentV2`, while `StudyPlan` uses `study_plan.v1`–`study_plan.v4`); no production execution or GPU parity is claimed by this note. See [ADR 0093](../adr/0093-parametric-study-loops-and-pcss-dag-orchestration.md) and [Parametric Study Loops v1](../specs/parametric-study-loops-v1.md).

(planned-parametric-mode-transport)=
(governing-equations)=
## Governing equations

### Linearized equilibrium-tangent decomposition and SI field conversion

At parameter step $i$ and discrete magnetic site $\mathbf{r}_q$ ($q \in \mathcal{Q}$), the unit equilibrium magnetization $\mathbf{m}_0^{(i)}(\mathbf{r}_q) \in S^2$ and complex linearized modal eigenvector $\delta\mathbf{m}_m^{(i)}(\mathbf{r}_q) \in \mathbb{C}^3$ obey the $\exp(\mathrm{i}\omega t)$ harmonic ansatz with local tangency:

```{math}
:label: eq-equilibrium-tangent-decomposition
\mathbf{m}^{(i)}(\mathbf{r}_q, t)
= \mathbf{m}_0^{(i)}(\mathbf{r}_q)
  + \operatorname{Re}\!\left[\delta\mathbf{m}_m^{(i)}(\mathbf{r}_q)\,\mathrm{e}^{\mathrm{i}\omega_m^{(i)} t}\right],
\qquad
\left\|\mathbf{m}_0^{(i)}(\mathbf{r}_q)\right\|_2 = 1,
\qquad
\mathbf{m}_0^{(i)}(\mathbf{r}_q) \cdot \delta\mathbf{m}_m^{(i)}(\mathbf{r}_q) = 0.
```

All internal solver and `ProblemIR` magnetic fields use SI magnetic field strength $\mathbf{H}_{\mathrm{ext}}$ in $\mathrm{A\,m^{-1}}$; magnetic flux density $\mathbf{B}_{\mathrm{ext}}$ in $\mathrm{T}$ is a display/authoring conversion through the vacuum permeability $\mu_0$, and angular frequency relates to physical eigenfrequency $f_m^{(i)}$ by $2\pi$:

```{math}
:label: eq-field-unit-conversion
\mathbf{H}_{\mathrm{ext}} = \frac{\mathbf{B}_{\mathrm{ext}}}{\mu_0},
\qquad
\mu_0 = 4\pi \times 10^{-7}\;\mathrm{H\,m^{-1}},
\qquad
\omega_m^{(i)} = 2\pi f_m^{(i)}.
```

### Minimal-rotation $\mathrm{SO}(3)$ parallel transport

Between adjacent parameter steps $i$ and $i+1$ on a fixed discrete site set $\mathcal{Q}$, define the local rotation axis vector $\mathbf{v}_i(\mathbf{r}_q)$ and cosine alignment $c_i(\mathbf{r}_q)$:

```{math}
:label: eq-minimal-rotation-parallel-transport
\mathbf{v}_i(\mathbf{r}_q) = \mathbf{m}_0^{(i)}(\mathbf{r}_q) \times \mathbf{m}_0^{(i+1)}(\mathbf{r}_q),
\qquad
c_i(\mathbf{r}_q) = \mathbf{m}_0^{(i)}(\mathbf{r}_q) \cdot \mathbf{m}_0^{(i+1)}(\mathbf{r}_q),
\qquad
R_i(\mathbf{r}_q) = \mathbf{I} + [\mathbf{v}_i(\mathbf{r}_q)]_\times + \frac{1}{1 + c_i(\mathbf{r}_q)}[\mathbf{v}_i(\mathbf{r}_q)]_\times^2,
```

valid strictly for $c_i(\mathbf{r}_q) > -1 + \varepsilon_{\mathrm{rot}}$ with antiparallel guard $\varepsilon_{\mathrm{rot}} = 10^{-6}$, where the skew-symmetric cross-product matrix $[\mathbf{v}]_\times$ satisfies $[\mathbf{v}]_\times \mathbf{u} = \mathbf{v} \times \mathbf{u}$ for every $\mathbf{u} \in \mathbb{R}^3$:

```{math}
:label: eq-skew-symmetric-matrix
[\mathbf{v}_i(\mathbf{r}_q)]_\times =
\begin{pmatrix}
0 & -v_{i,z}(\mathbf{r}_q) & v_{i,y}(\mathbf{r}_q) \\
v_{i,z}(\mathbf{r}_q) & 0 & -v_{i,x}(\mathbf{r}_q) \\
-v_{i,y}(\mathbf{r}_q) & v_{i,x}(\mathbf{r}_q) & 0
\end{pmatrix}.
```

Exact algebraic properties for unit vectors with $c_i(\mathbf{r}_q) > -1 + \varepsilon_{\mathrm{rot}}$:
- **Exact transport:** $R_i(\mathbf{r}_q)\,\mathbf{m}_0^{(i)}(\mathbf{r}_q) = \mathbf{m}_0^{(i+1)}(\mathbf{r}_q)$ with zero twist about the geodesic normal (Levi-Civita parallel transport on $S^2$).
- **Smooth identity limit:** As $\mathbf{m}_0^{(i+1)} \to \mathbf{m}_0^{(i)}$, $\mathbf{v}_i \to \mathbf{0}$ and $1 + c_i \to 2$, so $R_i(\mathbf{r}_q) \to \mathbf{I}$ without small-angle cancellation or division by $\sin\theta$.
- **Isometric tangent mapping:** $R_i(\mathbf{r}_q)^\top R_i(\mathbf{r}_q) = \mathbf{I}$ and $\det R_i(\mathbf{r}_q) = +1$, so $R_i(\mathbf{r}_q)$ maps $T_{\mathbf{m}_0^{(i)}(\mathbf{r}_q)} S^2$ isometrically onto $T_{\mathbf{m}_0^{(i+1)}(\mathbf{r}_q)} S^2$ and preserves the Hermitian norm of $\delta\mathbf{m}_m^{(i)}(\mathbf{r}_q)$.

### Discontinuous magnetic switching and hysteresis jump criterion

Before evaluating $R_i(\mathbf{r}_q)$, the tracker computes the maximum pointwise equilibrium change $\Delta m_{\max}(i \to i+1)$ and minimum alignment cosine $c_{\min}(i \to i+1)$ over all active magnetic sites $q \in \mathcal{Q}$:

```{math}
:label: eq-switching-boundary-criterion
\Delta m_{\max}(i \to i+1) = \max_{q \in \mathcal{Q}} \left\|\mathbf{m}_0^{(i+1)}(\mathbf{r}_q) - \mathbf{m}_0^{(i)}(\mathbf{r}_q)\right\|_2,
\qquad
c_{\min}(i \to i+1) = \min_{q \in \mathcal{Q}} \left(\mathbf{m}_0^{(i)}(\mathbf{r}_q) \cdot \mathbf{m}_0^{(i+1)}(\mathbf{r}_q)\right).
```

A typed `SwitchingBoundary` event is emitted between parameter steps $i$ and $i+1$ whenever

```{math}
:label: eq-switching-boundary-trigger
\Delta m_{\max}(i \to i+1) > \Delta m_{\mathrm{switch}}
\qquad \text{or} \qquad
c_{\min}(i \to i+1) \le -1 + \varepsilon_{\mathrm{rot}},
```

with canonical defaults $\Delta m_{\mathrm{switch}} = 0.35$ (corresponding to a maximum single-step rotation angle $2\arcsin(0.175) \approx 20.16^\circ$) and $\varepsilon_{\mathrm{rot}} = 10^{-6}$. Whenever Eq. {eq}`eq-switching-boundary-trigger` triggers:
1. $R_i(\mathbf{r}_q)$ is **not** evaluated at singular points, guaranteeing zero `NaN` or `Inf` values even for exact $180^\circ$ magnetization reversals ($c_i = -1$).
2. All pre-jump modal branches terminate cleanly at step $i$.
3. Fresh post-jump branch identifiers start at step $i+1$, and the boundary record $(i, i+1, \Delta m_{\max}, c_{\min})$ is written to `parametric_cube/tracking/switching_boundaries.v1.json`.

### Normalized mass-weighted phase-invariant modal overlap

For any non-switching transition $i \to i+1$ on a shared fixed mesh/grid topology with positive site mass weights $w_q > 0$, the phase-invariant parallel-transported modal overlap between mode $m$ at step $i$ and mode $n$ at step $i+1$ is:

```{math}
:label: eq-transported-modal-overlap
O_{mn}(i \to i+1)
= \frac{\left|\sum_{q \in \mathcal{Q}} w_q \left(R_i(\mathbf{r}_q)\delta\mathbf{m}_m^{(i)}(\mathbf{r}_q)\right)^\dagger \cdot \delta\mathbf{m}_n^{(i+1)}(\mathbf{r}_q)\right|^2}
{\left(\sum_{q \in \mathcal{Q}} w_q \left\|\delta\mathbf{m}_m^{(i)}(\mathbf{r}_q)\right\|_2^2\right)\left(\sum_{q \in \mathcal{Q}} w_q \left\|\delta\mathbf{m}_n^{(i+1)}(\mathbf{r}_q)\right\|_2^2\right)}
\in [0, 1].
```

By Cauchy–Schwarz and orthogonality of $R_i(\mathbf{r}_q)$, $O_{mn}(i \to i+1) \in [0, 1]$ is strictly invariant under independent complex phase rotations $\delta\mathbf{m}_m^{(i)} \mapsto \mathrm{e}^{\mathrm{i}\varphi_m}\delta\mathbf{m}_m^{(i)}$ and $\delta\mathbf{m}_n^{(i+1)} \mapsto \mathrm{e}^{\mathrm{i}\varphi_n}\delta\mathbf{m}_n^{(i+1)}$ as well as positive scalar rescaling. On consistent P1 tetrahedral FEM meshes, the diagonal volume weight sum generalizes directly to the consistent P1 mass inner product $\tilde{\mathbf{u}}^\dagger \mathbf{M}_3 \mathbf{v}$ already owned by `ConsistentP1TrackingMetric`.

**Squared vs unsquared convention:** `parametric_tracking.rs` evaluates the **squared** overlap $O_{mn} \in [0, 1]$ uniformly on both outer-axis ($B$) and inner-axis ($\mathbf{k}$) edges so 2D graph confidence scores $s(e)$ are directly comparable across axes. By contrast, legacy standalone $\mathbf{k}$-only `crates/fullmag-runner/src/eigen/tracking.rs::mass_weighted_overlap_outcome` evaluates the **unsquared** amplitude magnitude $|\langle \mathbf{u}, \mathbf{v} \rangle_w| / (\|\mathbf{u}\|_w \|\mathbf{v}\|_w) \in [0, 1]$ and retains its default `overlap_floor = 0.50` to guarantee zero regression on existing $\mathbf{k}$-path tests and historical artifacts. Parametric field-transport tracking uses default `overlap_floor = 0.55` on the squared metric (corresponding to unsquared amplitude overlap $\sqrt{0.55} \approx 0.742$).

### Hungarian assignment (`overlap_hungarian`) with floor and frequency window

Let $M_i$ and $M_{i+1}$ denote the numbers of raw eigenmodes at steps $i$ and $i+1$, and define the maximum-cardinality rectangular matching size $r = \min(M_i, M_{i+1})$. Given $O_{mn}(i \to i+1)$, the tracker builds the rectangular $M_i \times M_{i+1}$ cost matrix $C_{mn}(i \to i+1)$ using the overlap floor $O_{\mathrm{floor}}$ (default $0.55$ for parametric tracking), optional frequency window $\Delta f_{\mathrm{win}}$ (`frequency_window_hz`), and sentinel blocking cost $C_{\mathrm{block}} = r + 1 > r$. Solving standard rectangular Kuhn–Munkres (Hungarian) assignment over the set $\mathcal{M}_{i,i+1}$ of **maximum-cardinality** matchings of size $r$ guarantees that maximizing the count of allowed matched pairs strictly dominates any disallowed edge (even if every allowed pair had cost $1$), and among equal-cardinality matchings minimizes $\sum (1 - O_{mn})$ (equivalently maximizing $\sum O_{mn}$). Pruning matched pairs that still carry $C_{mn} = C_{\mathrm{block}}$ yields the final allowed assignment $\pi^*$:

```{math}
:label: eq-hungarian-branch-assignment
C_{mn}(i \to i+1) =
\begin{cases}
1 - O_{mn}(i \to i+1), & O_{mn}(i \to i+1) \ge O_{\mathrm{floor}} \text{ and } \bigl(\Delta f_{\mathrm{win}} = \infty \text{ or } \left|f_n^{(i+1)} - f_m^{(i)}\right| \le \Delta f_{\mathrm{win}}\bigr), \\
C_{\mathrm{block}}, & \text{otherwise},
\end{cases}
\qquad
r = \min(M_i, M_{i+1}),
\qquad
C_{\mathrm{block}} = r + 1,
\\
\pi_{\mathrm{full}}^* = \arg\min_{\pi \in \mathcal{M}_{i,i+1}} \sum_{(m,n) \in \pi} C_{mn}(i \to i+1),
\qquad
\pi^* = \left\{(m,n) \in \pi_{\mathrm{full}}^* : C_{mn}(i \to i+1) < C_{\mathrm{block}}\right\}.
```

Because $\pi_{\mathrm{full}}^*$ is constrained to fixed maximum cardinality $r$, the trivial empty matching $\emptyset$ is never feasible when $r \ge 1$; after pruning blocked edges, any mode in step $i$ absent from $\pi^*$ terminates cleanly, and any mode in step $i+1$ absent from $\pi^*$ starts a fresh branch identifier.

### 2D $(B, \mathbf{k})$ sheet labeling via Maximum-Confidence Spanning Tree and plaquette holonomy

For a 2D parametric grid $V = \{(i, j) : 0 \le i < N_B,\; 0 \le j < N_k\}$ spanning bias field $B_i$ and wavevector $\mathbf{k}_j$:
- Adjacent grid edges $e = (u, v)$ connect $(i, j) \leftrightarrow (i+1, j)$ (excluding edges severed by a `SwitchingBoundary`) and $(i, j) \leftrightarrow (i, j+1)$ (where $\mathbf{m}_0$ is invariant, so $R = \mathbf{I}$, using the same squared overlap Eq. {eq}`eq-transported-modal-overlap`).
- Any edge whose pruned Hungarian assignment is empty ($\pi_e^* = \emptyset$, e.g., when every candidate pair falls below $O_{\mathrm{floor}}$ or outside $\Delta f_{\mathrm{win}}$) is excluded from the active edge set $E$ (and therefore from $T^*$), ensuring that the minimum-overlap confidence score $s(e)$ is always evaluated over a non-empty matching.
- A Maximum-Confidence Spanning Forest $T^*$ over connected components of $G = (V, E)$ propagates global 2D sheet labels $\nu$ along the highest-confidence paths, routing around isolated point degeneracies:

```{math}
:label: eq-2d-mcst-sheet-labeling
s(e) = \min_{(m,n) \in \pi_e^*} O_{mn}(e) \in [0, 1] \quad (\pi_e^* \ne \emptyset),
\qquad
T^* = \arg\max_{T \in \mathcal{T}(G)} \sum_{e \in T} s(e).
```

To detect spectral degeneracies (diabolical crossings or unresolved avoided crossings) inside any intact $2 \times 2$ elementary plaquette $\square_{i,j}$ formed by $(i,j) \to (i+1,j) \to (i+1,j+1) \to (i,j+1) \to (i,j)$, the tracker evaluates the closed-loop permutation holonomy $\Pi_{\square_{i,j}}$ on the subset of modes continuously matched across all four boundary edges of $\square_{i,j}$ and computes the binary holonomy indicator $h(\square_{i,j})$:

```{math}
:label: eq-plaquette-holonomy-diagnostic
\Pi_{\square_{i,j}}
= \pi_{(i,j+1)\to(i,j)}^* \circ \pi_{(i+1,j+1)\to(i,j+1)}^* \circ \pi_{(i+1,j)\to(i+1,j+1)}^* \circ \pi_{(i,j)\to(i+1,j)}^*,
\qquad
h(\square_{i,j}) = \mathbf{1}\!\left[\Pi_{\square_{i,j}} \ne \mathrm{id}\right] \in \{0, 1\}.
```

If any boundary edge of $\square_{i,j}$ is severed by a `SwitchingBoundary`, excluded by $\pi_e^* = \emptyset$, or drops a tracked mode partway around the loop, the tracker emits a typed `PlaquetteIncompleteWarning` diagnostic naming the broken edge(s) rather than fabricating a permutation, while evaluating $\Pi_{\square_{i,j}}$ only on the continuously matched surviving subset. Whenever $h(\square_{i,j}) = 1$, sheet transport around the plaquette permutes at least two modes; the tracker emits a `PlaquetteHolonomyWarning` diagnostic and marks the bordering intervals for `AdaptiveBisectionPolicy` refinement rather than concealing the ambiguity.

(symbols-and-si-units)=
## Symbols and SI units

Every token below matches the exact LaTeX notation used in Eqs. {eq}`eq-equilibrium-tangent-decomposition`–{eq}`eq-plaquette-holonomy-diagnostic`. Dimensionless quantities are denoted by $1$.

| LaTeX Token | Scientific Meaning | SI Unit |
|---|---|---|
| $i$ | outer parametric sweep step index (e.g. bias field index) | $1$ |
| $j$ | inner parametric wavevector sample index along $\mathbf{k}$-path | $1$ |
| $m$ | raw modal eigenindex at step $i$ | $1$ |
| $n$ | raw modal eigenindex at step $i+1$ | $1$ |
| $q$ | discrete active magnetic site index (FDM cell or FEM node) | $1$ |
| $\mathcal{Q}$ | ordered index set of active magnetic sites on a fixed mesh/grid | $1$ |
| $\mathbf{r}_q$ | Cartesian spatial coordinate of active magnetic site $q$ | $\mathrm{m}$ |
| $t$ | physical time | $\mathrm{s}$ |
| $\mathbf{m}^{(i)}(\mathbf{r}_q, t)$ | total unit magnetization vector at parameter step $i$ | $1$ |
| $\mathbf{m}_0^{(i)}(\mathbf{r}_q)$ | unit equilibrium magnetization vector at parameter step $i$ | $1$ |
| $\mathbf{m}_0^{(i+1)}(\mathbf{r}_q)$ | unit equilibrium magnetization vector at parameter step $i+1$ | $1$ |
| $\delta\mathbf{m}_m^{(i)}(\mathbf{r}_q)$ | complex linearized modal eigenvector for mode $m$ at step $i$ | $1$ |
| $\delta\mathbf{m}_n^{(i+1)}(\mathbf{r}_q)$ | complex linearized modal eigenvector for mode $n$ at step $i+1$ | $1$ |
| $\mathrm{i}$ | imaginary unit satisfying $\mathrm{i}^2 = -1$ | $1$ |
| $\omega_m^{(i)}$ | modal angular eigenfrequency of mode $m$ at step $i$ | $\mathrm{rad\,s^{-1}}$ |
| $f_m^{(i)}$ | physical modal eigenfrequency of mode $m$ at step $i$ | $\mathrm{Hz}$ |
| $f_n^{(i+1)}$ | physical modal eigenfrequency of mode $n$ at step $i+1$ | $\mathrm{Hz}$ |
| $\mathbf{B}_{\mathrm{ext}}$ | external magnetic flux density (authoring/display quantity) | $\mathrm{T}$ |
| $\mathbf{H}_{\mathrm{ext}}$ | external magnetic field strength (canonical solver SI quantity) | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | vacuum magnetic permeability $4\pi \times 10^{-7}$ | $\mathrm{H\,m^{-1}}$ |
| $\mathbf{k}$ | Bloch/Floquet spin-wave wavevector | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf{v}_i(\mathbf{r}_q)$ | local cross-product rotation vector $\mathbf{m}_0^{(i)} \times \mathbf{m}_0^{(i+1)}$ | $1$ |
| $v_{i,x}(\mathbf{r}_q), v_{i,y}(\mathbf{r}_q), v_{i,z}(\mathbf{r}_q)$ | Cartesian components of $\mathbf{v}_i(\mathbf{r}_q)$ | $1$ |
| $[\mathbf{v}_i(\mathbf{r}_q)]_\times$ | $3 \times 3$ skew-symmetric cross-product operator for $\mathbf{v}_i(\mathbf{r}_q)$ | $1$ |
| $c_i(\mathbf{r}_q)$ | local equilibrium alignment cosine $\mathbf{m}_0^{(i)} \cdot \mathbf{m}_0^{(i+1)}$ | $1$ |
| $\mathbf{I}$ | $3 \times 3$ real identity matrix | $1$ |
| $R_i(\mathbf{r}_q)$ | minimal-rotation $\mathrm{SO}(3)$ parallel-transport matrix at site $q$ | $1$ |
| $\varepsilon_{\mathrm{rot}}$ | antiparallel singularity guard threshold (default $10^{-6}$) | $1$ |
| $\Delta m_{\max}(i \to i+1)$ | maximum Euclidean equilibrium change across active sites | $1$ |
| $c_{\min}(i \to i+1)$ | minimum equilibrium alignment cosine across active sites | $1$ |
| $\Delta m_{\mathrm{switch}}$ | discontinuous switching-boundary threshold (default $0.35$) | $1$ |
| $w_q$ | positive discrete magnetic volume or mass weight at site $q$ | $\mathrm{m^3}$ |
| $O_{mn}(i \to i+1)$ | normalized mass-weighted phase-invariant parallel-transported overlap | $1$ |
| $O_{\mathrm{floor}}$ | minimum acceptable squared modal overlap for parametric branch linking (default $0.55$) | $1$ |
| $\Delta f_{\mathrm{win}}$ | optional maximum eigenfrequency jump window (`frequency_window_hz`) | $\mathrm{Hz}$ |
| $M_i, M_{i+1}$ | counts of raw eigenmodes at steps $i$ and $i+1$ | $1$ |
| $r$ | maximum-cardinality rectangular matching size $\min(M_i, M_{i+1})$ | $1$ |
| $C_{mn}(i \to i+1)$ | bipartite assignment cost entry for mode pair $(m, n)$ | $1$ |
| $C_{\mathrm{block}}$ | sentinel rejection cost $r + 1 > r$ for disallowed mode pairs | $1$ |
| $\mathcal{M}_{i,i+1}$ | set of maximum-cardinality one-to-one matchings of size $r = \min(M_i, M_{i+1})$ | $1$ |
| $\pi_{\mathrm{full}}^*$ | optimal maximum-cardinality Kuhn–Munkres assignment prior to blocked-edge pruning | $1$ |
| $\pi^*$ | pruned optimal bipartite mode assignment retaining only allowed pairs | $1$ |
| $G$ | 2D parametric grid adjacency graph $(V, E)$ excluding switching cuts | $1$ |
| $e$ | undirected adjacency edge $(u, v)$ in the 2D parametric graph $G$ | $1$ |
| $s(e)$ | edge minimum-overlap confidence score for edge $e$ | $1$ |
| $\mathcal{T}(G)$ | set of spanning forests over connected components of $G$ | $1$ |
| $T^*$ | Maximum-Confidence Spanning Forest for global 2D sheet labeling | $1$ |
| $\square_{i,j}$ | intact $2 \times 2$ elementary plaquette at grid indices $(i, j)$ | $1$ |
| $\Pi_{\square_{i,j}}$ | composed closed-loop permutation around plaquette $\square_{i,j}$ | $1$ |
| $h(\square_{i,j})$ | binary plaquette holonomy indicator ($1$ if $\Pi_{\square_{i,j}} \ne \mathrm{id}$) | $1$ |

(assumptions-and-validity)=
## Assumptions and validity

1. **Fixed discrete site ordering (`spectral_only` and `equilibrium_fixed_mesh`):** Eq. {eq}`eq-transported-modal-overlap` requires identical active site sets $\mathcal{Q}$ and matching mass weights $w_q$ between steps $i$ and $i+1$. Fullmag enforces this through immutable `topology_fingerprint` verification; geometry-mutating sweeps (`geometry_and_mesh`) MUST NOT apply pointwise index-by-index transport across incompatible meshes and must instead use mesh-independent Fourier/spatial projection or report an explicit topology-mismatch diagnostic.
2. **Small-amplitude linearized regime:** $\delta\mathbf{m}_m^{(i)}$ is a linearized harmonic eigenmode tangent to $\mathbf{m}_0^{(i)}$. Nonlinear finite-amplitude modes (HBM-S2, note `0842`) have distinct periodic-orbit continuation contracts and are outside this linear parallel-transport formula.
3. **Symplectic vs Hermitian mass metric:** Eq. {eq}`eq-transported-modal-overlap` uses the positive-definite Hermitian mass-weighted inner product, which is well-defined even for damped or weakly non-Hermitian eigenproblems where symplectic orthogonality is only approximate. For strictly conservative lossless problems, symplectic inner products $\langle \mathbf{u}, \mathrm{i}\mathbf{m}_0 \times \mathbf{v} \rangle$ are a complementary diagnostic; this contract pins the positive-definite mass metric so $O_{mn} \in [0, 1]$ holds unconditionally across both lossless and damped spectra.
4. **Switching-boundary discretization sensitivity:** A coarse step size $\Delta B$ across a rapid continuous coherent rotation can exceed $\Delta m_{\mathrm{switch}} = 0.35$ and emit a `SwitchingBoundary`. `AdaptiveBisectionPolicy` (see [spec §7](../specs/parametric-study-loops-v1.md#adaptive-bisection-policy)) distinguishes true discontinuous jumps (which remain sharp down to `min_step_si`) from under-resolved continuous rotations.
5. **Degenerate clusters:** Exact symmetry degeneracies ($\omega_m = \omega_{m'}$) admit arbitrary unitary mixing within the degenerate eigenspace; single-vector overlaps inside a degenerate cluster are gauge-dependent, and $h(\square_{i,j}) = 1$ or subspace-transport flags MUST remain visible in diagnostics.

(python-api)=
## Python API and authoring scope

The declarative study-loop DSL (`with study.sweep(...)`, `fm.SweepAxis`, `fm.linspace`, `fm.FieldRetention`, `study.stages.add_eigenmodes(..., mode_tracking=...)`, and extended `fm.ModeTracking` fields) is the **planned v1 public contract** (Milestones M1–M3). It is **not yet executable** in the current M0 runtime snapshot; existing `StudyBuilder` methods (`study.engine`, `study.device`, `study.mode`, `study.geometry`, `study.exchange`, `study.demag`, `study.b_ext`, `study.stages.add_relax`, `fm.KPath`, `fm.KPoint`) are already present in `packages/fullmag-py/src/fullmag/world.py` and `model/eigen.py`, while existing standalone `fm.ModeTracking` currently supports `method`, `frequency_window_hz`, `overlap_floor = 0.50` (unsquared), and `max_branch_gap` on single-equilibrium $\mathbf{k}$-paths.

### Exhaustive public parameter contract (planned v1)

| Python Qualified Name | Type | Default | SI Unit | Validation Domain & Errors | Physical Meaning | Backend Support | ProblemIR / `study_pipeline.v3` Destination |
|---|---|---|---|---|---|---|---|
| `study.sweep.name` | `str` | required | $1$ | non-empty `[a-zA-Z0-9_-]+`, unique within document | stable identifier for loop node and provenance | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].id` |
| `study.sweep.axes` | `Sequence[SweepAxis]` | required | $1$ | non-empty sequence of `SweepAxis` with unique `name` | ordered symbolic parametric sweep axes | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].axes[]` |
| `study.sweep.combinator` | `str` | `"product"` | $1$ | one of `"product"`, `"zip"`; `"zip"` requires equal axis lengths | multi-axis case combination rule | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].combinator` |
| `study.sweep.state_policy` | `str` | `"independent"` | $1$ | one of `"independent"`, `"continuation"`, `"pipelined_continuation"` | inter-case causal state policy and legal parallelism | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].state_policy.kind` |
| `study.sweep.field_retention` | `FieldRetention` | `FieldRetention(policy="all")` | $1$ | valid `FieldRetention` policy instance | 3D eigenmode and equilibrium chunk retention policy | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].field_retention` |
| `fm.linspace` | `Callable[[float, float, int], tuple[float, ...]]` | required | $1$ | finite `start`, `stop` and integer `count >= 1` | evenly spaced axis sample generator (planned M1 helper lowered into `SweepAxis.generator`) | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].axes[].generator` |
| `fm.SweepAxis.name` | `str` | required | $1$ | valid Python identifier unique in enclosing sweep scope | symbolic axis name exposed on context handle `sw.<name>` | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].axes[].name` |
| `fm.SweepAxis.values` | `Sequence[float]` | required | $\mathrm{A\,m^{-1}}$ | non-empty finite numeric sequence converted to canonical SI using `unit` ($\mathrm{A\,m^{-1}}$ default for field axes; general axes follow their `unit` SI conversion) | parametric axis sample coordinates normalized to the canonical SI unit of `unit` | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].axes[].values_si` |
| `fm.SweepAxis.unit` | `str` | `"A/m"` | $1$ | recognized SI or display unit (`"A/m"`, `"T"`, `"mT"`, `"rad/m"`, `"Hz"`, `"rad"`, `"deg"`, `"m"`, `"1"`) | authoring/display unit normalized to canonical SI | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].axes[].display_unit` |
| `fm.FieldRetention.policy` | `str` | `"all"` | $1$ | one of `"all"`, `"top_modes"`, `"stride"`, `"spectrum_only"` | selector for 3D modal eigenvector persistence | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].field_retention.policy` |
| `fm.FieldRetention.top_k` | `int \| None` | `None` | $1$ | required integer `>= 1` iff `policy == "top_modes"`, else `None` | number of retained modes per `(case_idx, k_idx)` | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].field_retention.top_k` |
| `fm.FieldRetention.stride` | `int \| None` | `None` | $1$ | required integer `>= 1` iff `policy == "stride"`, else `None` | outer-axis sampling stride (endpoints always kept) | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].field_retention.stride` |
| `fm.FieldRetention.store_equilibrium_m` | `bool` | `True` | $1$ | boolean | whether per-case 3D equilibrium magnetization is persisted | FDM/FEM CPU/GPU (planned) | `study_pipeline.nodes[].field_retention.store_equilibrium_m` |
| `fm.ModeTracking.method` | `str` | `"overlap_hungarian"` | $1$ | one of `"overlap_hungarian"`, `"overlap_greedy"` | bipartite branch assignment algorithm | FDM/FEM CPU/GPU (planned for field transport) | `study.stages[].mode_tracking.method` |
| `fm.ModeTracking.track_axes` | `tuple[str, ...]` | `("k",)` | $1$ | non-empty tuple of declared sweep axis names and/or `"k"` | axes included in 1D/2D branch and sheet tracking | FDM/FEM CPU/GPU (planned) | `study.stages[].mode_tracking.track_axes` |
| `fm.ModeTracking.overlap_floor` | `float` | `0.55` (parametric) / `0.50` (legacy `k`-only) | $1$ | finite float in `[0.0, 1.0]` | minimum squared transported overlap $O_{\mathrm{floor}}$ for parametric tracking (legacy standalone `k`-only retains unsquared `0.50` default) | FDM/FEM CPU/GPU (planned) | `study.stages[].mode_tracking.overlap_floor` |
| `fm.ModeTracking.switching_threshold` | `float` | `0.35` | $1$ | finite float in `(0.0, 2.0]` | maximum pointwise jump $\Delta m_{\mathrm{switch}}$ before emitting `SwitchingBoundary` | FDM/FEM CPU/GPU (planned) | `study.stages[].mode_tracking.switching_threshold` |
| `fm.ModeTracking.antiparallel_eps` | `float` | `1e-6` | $1$ | finite float in `(0.0, 1e-2]` | antiparallel cosine guard $\varepsilon_{\mathrm{rot}}$ preventing Rodrigues singularity | FDM/FEM CPU/GPU (planned) | `study.stages[].mode_tracking.antiparallel_eps` |
| `fm.ModeTracking.frequency_window_hz` | `float \| None` | `None` | $\mathrm{Hz}$ | `None` or finite positive float `> 0` | optional hard frequency jump cap $\Delta f_{\mathrm{win}}$ | FDM/FEM CPU/GPU (planned) | `study.stages[].mode_tracking.frequency_window_hz` |
| `fm.ModeTracking.max_branch_gap` | `int` | `1` | $1$ | integer `>= 0` | maximum skipped step gap along a continuous branch | FDM/FEM CPU/GPU (planned) | `study.stages[].mode_tracking.max_branch_gap` |
| `fm.ModeTracking.plaquette_holonomy_check` | `bool` | `True` | $1$ | boolean | enable $2 \times 2$ plaquette holonomy diagnostics on 2D $(B, \mathbf{k})$ grids | FDM/FEM CPU/GPU (planned) | `study.stages[].mode_tracking.plaquette_holonomy_check` |

### Canonical planned stage-first Python DSL example (contract-only, not yet executable in M0)

Existing `StudyBuilder` calls (`engine`, `device`, `mode`, `geometry`, `exchange`, `demag`, `b_ext`, `stages.add_relax`, `KPath`, `KPoint`) match `packages/fullmag-py/src/fullmag/world.py`; planned M1–M3 additions (`study.sweep`, `fm.SweepAxis`, `fm.linspace`, `fm.FieldRetention`, `add_eigenmodes(..., mode_tracking=...)`, and extended `fm.ModeTracking` fields) are explicitly noted inline:

```python
# %% Study setup and explicit execution intent (existing StudyBuilder API)
import fullmag as fm

study = fm.study("yig-waveguide-fmr-dispersion-sweep")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")

wg = study.geometry(
    fm.Box(size=(2000e-9, 300e-9, 50e-9), name="waveguide"),
    name="waveguide",
)
wg.Ms = 140e3
wg.Aex = 3.5e-12
wg.alpha = 2e-4
wg.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))

study.exchange(enabled=True)
study.demag(realization="poisson_robin")

# %% Parametric field sweep with pipelined continuation (planned M1-M3 DSL additions)
with study.sweep(  # planned M1: declarative loop context manager
    "bias_field_scan",
    axes=[
        fm.SweepAxis(  # planned M1: symbolic axis lowered to canonical SI A/m
            "B_ext_x",
            fm.linspace(10e-3, 300e-3, 30),  # planned M1: axis generator helper
            unit="T",
        )
    ],
    combinator="product",
    state_policy="pipelined_continuation",
    field_retention=fm.FieldRetention(  # planned M1/M2: 3D modal retention policy
        policy="top_modes",
        top_k=6,
        store_equilibrium_m=True,
    ),
) as sw:
    study.b_ext(sw.B_ext_x, 2e-3, 0.0)
    study.stages.add_relax(stage_id="eq", tolA=1e-4)
    study.stages.add_eigenmodes(
        stage_id="eigen",
        count=12,
        k_sampling=fm.KPath(
            points=[fm.KPoint("G", (0.0, 0.0, 0.0)), fm.KPoint("Z", (0.0, 0.0, 25e6))],
            samples_per_segment=[40],
        ),
        mode_tracking=fm.ModeTracking(  # planned M3: parametric mode_tracking stage arg & fields
            method="overlap_hungarian",
            track_axes=("B_ext_x", "k"),
            overlap_floor=0.55,
            switching_threshold=0.35,
            antiparallel_eps=1e-6,
            frequency_window_hz=2.5e9,
            plaquette_holonomy_check=True,
        ),
    )
```

### Independent pure-Python mathematical verification of Eqs. (3)–(7)

The self-contained cell script below is executable with standard Python 3 (zero solver/runtime claim) and verifies Rodrigues orthogonality ($R_i^\top R_i = \mathbf{I}$, $\det R_i = +1$), exact $\mathbf{m}_0^{(i)} \mapsto \mathbf{m}_0^{(i+1)}$ mapping, tangency preservation ($\mathbf{m}_0^{(i+1)} \cdot (R_i \delta\mathbf{m}_m^{(i)}) = 0$), squared-overlap phase invariance, and both `SwitchingBoundary` triggers ($\Delta m_{\max} > 0.35$ and antiparallel $c \le -1 + \varepsilon_{\mathrm{rot}}$) with zero `NaN`:

```python
# %% Pure-Python verification of Rodrigues transport, overlap invariance, and switching guard
import cmath
import math


def cross(a, b):
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def dot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def check_switching_boundary(m_prev, m_next, delta_m_switch=0.35, eps_rot=1e-6):
    delta_m = math.dist(m_prev, m_next)
    c = dot(m_prev, m_next)
    return (delta_m > delta_m_switch) or (c <= -1.0 + eps_rot), delta_m, c


def rodrigues_transport(m_prev, m_next, eps_rot=1e-6):
    c = dot(m_prev, m_next)
    if c <= -1.0 + eps_rot:
        return None  # Antiparallel guard -> emit SwitchingBoundary without NaN
    vx, vy, vz = cross(m_prev, m_next)
    k = (
        (0.0, -vz, vy),
        (vz, 0.0, -vx),
        (-vy, vx, 0.0),
    )
    factor = 1.0 / (1.0 + c)
    r = [[1.0 if r_i == c_i else 0.0 for c_i in range(3)] for r_i in range(3)]
    for r_i in range(3):
        for c_i in range(3):
            k2_rc = sum(k[r_i][t] * k[t][c_i] for t in range(3))
            r[r_i][c_i] += k[r_i][c_i] + factor * k2_rc
    return r


def matvec_complex(mat, vec):
    return tuple(sum(mat[r_i][c_i] * vec[c_i] for c_i in range(3)) for r_i in range(3))


# %% Check exact transport, orthogonality, det=+1, tangency, phase invariance, and switching triggers
theta = 0.28  # rad (~16 deg): delta_m = 2*sin(0.14) ~= 0.279 < 0.35
m0_prev = (1.0, 0.0, 0.0)
m0_next = (math.cos(theta), math.sin(theta), 0.0)
triggered_smooth, delta_smooth, _ = check_switching_boundary(m0_prev, m0_next)
assert not triggered_smooth and delta_smooth < 0.35

r_mat = rodrigues_transport(m0_prev, m0_next)
assert r_mat is not None

# Verify exact transport R m0_prev == m0_next
mapped_m0 = tuple(sum(r_mat[r_i][c_i] * m0_prev[c_i] for c_i in range(3)) for r_i in range(3))
assert math.dist(mapped_m0, m0_next) < 1e-15

# Verify orthogonality R^T R == I and det(R) == +1
for a_i in range(3):
    for b_i in range(3):
        entry = sum(r_mat[t][a_i] * r_mat[t][b_i] for t in range(3))
        expected = 1.0 if a_i == b_i else 0.0
        assert abs(entry - expected) < 1e-15
det_r = (
    r_mat[0][0] * (r_mat[1][1] * r_mat[2][2] - r_mat[1][2] * r_mat[2][1])
    - r_mat[0][1] * (r_mat[1][0] * r_mat[2][2] - r_mat[1][2] * r_mat[2][0])
    + r_mat[0][2] * (r_mat[1][0] * r_mat[2][1] - r_mat[1][1] * r_mat[2][0])
)
assert abs(det_r - 1.0) < 1e-15

# Verify tangency preservation m0_next . (R dm_prev) == 0 and phase invariance of squared overlap
dm_prev = (0.0 + 0.0j, 1.0 + 0.0j, 0.0 + 1.0j)
r_dm_prev = matvec_complex(r_mat, dm_prev)
tangency_residual = abs(sum(m0_next[c_i] * r_dm_prev[c_i] for c_i in range(3)))
assert tangency_residual < 1e-15

dm_next = tuple(cmath.exp(1.23j) * x for x in r_dm_prev)
weights = (2.5e-24,)
num = abs(weights[0] * sum(a.conjugate() * b for a, b in zip(r_dm_prev, dm_next))) ** 2
den = (weights[0] * sum(abs(a) ** 2 for a in dm_prev)) * (
    weights[0] * sum(abs(b) ** 2 for b in dm_next)
)
overlap = num / den
assert abs(overlap - 1.0) < 1e-14

# Verify delta_m_max > 0.35 switching trigger (theta = 0.40 rad -> delta_m ~= 0.3973 > 0.35)
m0_jump = (math.cos(0.40), math.sin(0.40), 0.0)
triggered_jump, delta_jump, _ = check_switching_boundary(m0_prev, m0_jump)
assert triggered_jump and delta_jump > 0.35

# Verify exact 180-degree reversal triggers antiparallel guard cleanly with zero NaN
triggered_anti, _, c_anti = check_switching_boundary((1.0, 0.0, 0.0), (-1.0, 0.0, 0.0))
assert triggered_anti and c_anti <= -1.0 + 1e-6
assert rodrigues_transport((1.0, 0.0, 0.0), (-1.0, 0.0, 0.0)) is None
print("Rodrigues orthogonality, tangency, phase invariance, and switching guards verified.")
```

(problem-ir)=
## ProblemIR, `study_pipeline.v3`, and Provenance

The planned canonical JSON fragment below (a 3-point illustrative excerpt matching [Parametric Study Loops v1 §2.1](../specs/parametric-study-loops-v1.md#study-pipeline-v3-schema) for $10, 155, 300\;\mathrm{mT}$ and transverse bias $2\;\mathrm{mT} \mapsto 1591.5494309189535\;\mathrm{A\,m^{-1}}$) shows how `with study.sweep(...)` lowers into `study_pipeline.v3` and `ProblemIR` with pure SI field expressions (`h_ext_a_per_m_expr`) and separate `requested_execution` vs `resolved_execution` provenance (preserving `auto` verbatim whenever authored):

```json
{
  "study_pipeline": {
    "version": "study_pipeline.v3",
    "nodes": [
      {
        "node_kind": "sweep",
        "id": "sweep_bias_field_scan",
        "label": "Bias Field B_x [10 -> 300 mT]",
        "enabled": true,
        "axes": [
          {
            "name": "B_ext_x",
            "target_path": "interactions.zeeman.field_a_per_m[0]",
            "generator": {
              "kind": "linspace",
              "start_si": 7957.747154594767,
              "stop_si": 238732.41463784303,
              "count": 3
            },
            "si_unit": "A/m",
            "display_unit": "T",
            "values_si": [7957.747154594767, 123345.0808962189, 238732.41463784303]
          }
        ],
        "combinator": "product",
        "state_policy": {
          "kind": "pipelined_continuation",
          "carry_ports": [
            {
              "from_stage_id": "eq",
              "from_port": "final_state",
              "to_stage_id": "eq",
              "to_port": "initial_state"
            }
          ],
          "rollback_supervisor": null,
          "sequential_prefix_until_stage_id": "eq"
        },
        "invalidation_scope": "equilibrium_fixed_mesh",
        "field_retention": {
          "policy": "top_modes",
          "top_k": 6,
          "stride": null,
          "store_equilibrium_m": true
        },
        "children": [
          {
            "node_kind": "primitive",
            "id": "set_field",
            "stage_kind": "set_field",
            "payload": {
              "h_ext_a_per_m_expr": ["$sw.B_ext_x", 1591.5494309189535, 0.0]
            }
          },
          {
            "node_kind": "primitive",
            "id": "eq",
            "stage_kind": "relax",
            "payload": { "torque_tolerance_a_per_m": 1e-4 }
          },
          {
            "node_kind": "primitive",
            "id": "eigen",
            "stage_kind": "eigenmodes",
            "payload": {
              "count": 12,
              "mode_tracking": {
                "method": "overlap_hungarian",
                "track_axes": ["B_ext_x", "k"],
                "overlap_floor": 0.55,
                "switching_threshold": 0.35,
                "antiparallel_eps": 1e-6,
                "frequency_window_hz": 2500000000.0,
                "max_branch_gap": 1,
                "plaquette_holonomy_check": true
              }
            }
          }
        ]
      }
    ]
  },
  "execution_provenance": {
    "requested_execution": {
      "backend": "fem",
      "device": "gpu",
      "precision": "double",
      "mode": "strict"
    },
    "resolved_execution": {
      "backend": "fem",
      "device": "gpu",
      "precision": "double",
      "mode": "strict",
      "gpu_uuid": "GPU-00000000-0000-0000-0000-000000000000",
      "fallback_used": false,
      "effective_max_parallelism": 20,
      "invalidation_scope": "equilibrium_fixed_mesh"
    }
  }
}
```

(round-trip-and-failure-semantics)=
## Round-trip and failure semantics

- **requested intent:** Authored `backend`, `device` (`auto | cpu | gpu`), `precision`, `mode`, `state_policy`, `field_retention`, and `ModeTracking` parameters are serialized verbatim into `study_pipeline.v3` / `ProblemIR` and copied unmodified into `fullmag-study-manifest.v1.json`. When `device="auto"` or `backend="auto"` is authored, the `"auto"` token MUST remain visible in `requested_execution` and MUST NEVER be overwritten by resolved values.
- **resolved execution:** Determined strictly by the planner and verified per executed shard from `fullmag.run_manifest.v1`. For PCSS MicroLab `proxima` GPU jobs and any explicit `device="gpu"` request, resolved execution records the concrete physical `GPU-<uuid>` and `fallback_used=false`. Missing or CPU-fallback receipts fail the shard closed.
- **Python-to-IR round-trip:** `with study.sweep(...)` lowers to `StudyPipelineNode::Sweep(SweepLoopNode)` without unrolling into $N$ duplicated Python blocks. Exporting back to Python reproduces the exact `with study.sweep(...)` block, symbolic `sw.<axis>` references, SI/display units, and `ModeTracking` / `FieldRetention` arguments. Legacy `study_pipeline.v1`/`v2` documents and stage-internal `BiasFieldSweepIR` remain readable losslessly without automatic mutation.
- **validation errors:** Non-finite axis samples, empty axis sequences, mismatched axis lengths under `combinator="zip"`, `overlap_floor` outside `[0, 1]`, `switching_threshold <= 0` or `> 2`, `antiparallel_eps <= 0`, `frequency_window_hz <= 0`, invalid `top_k`/`stride` for the selected `FieldRetention.policy`, `pipelined_continuation` without a stateless downstream stage, or mismatched active-site vector/weight lengths (`MassWeightedOverlapOutcome::LengthMismatch`) MUST fail closed with typed diagnostic errors before execution or publication.
- **unsupported combinations:** Explicit `device="gpu"` without an eligible GPU backend/lane fails closed with zero silent CPU fallback. Pointwise fixed-mesh parallel transport (Eq. {eq}`eq-transported-modal-overlap`) across differing `topology_fingerprint` meshes (`geometry_and_mesh`) is rejected fail-closed rather than silently pairing incompatible node tables. Requesting a 3D eigenvector omitted by `ModalFieldRetentionPolicy` fails closed with HTTP `409 mode_field_omitted_by_retention`; requesting a mode whose `source_mesh_identity` disagrees with the active viewport mesh fails closed with HTTP `409 stale_eigen_mode_mesh`.

(discrete-realization)=
## Discrete realization and 4-lane support matrix

All four solver/device lanes share the identical mathematical equations (Eqs. {eq}`eq-equilibrium-tangent-decomposition`–{eq}`eq-plaquette-holonomy-diagnostic`) in `crates/fullmag-runner/src/eigen/parametric_tracking.rs` (planned), while differing in discrete carrier representation and mass-weight ownership:

| Solver | Device | Status | Scope, Carrier & Qualification Reason |
|---|---|---|---|
| FDM | CPU | `planned` | Cell-centered active magnetic cells with uniform/nonuniform cell volume weights $w_q = V_q$; awaits M1–M3 loop lowering and modal sweep producer; `validation_state = unvalidated`. |
| FDM | GPU | `planned` | Same cell-volume weight contract after device-resident equilibrium/modal execution (`fallback_used = false`); awaits M2–M3 GPU modal sweep pipeline and managed CUDA receipt; `validation_state = unvalidated`. |
| FEM | CPU | `planned` | Active magnetic P1 nodes with lumped nodal volume weights $w_q = M_q^{\mathrm{lump}}$ or consistent P1 tetra mass (`ConsistentP1TrackingMetric`); extends existing `tracking.rs` / `eigen_sweep.rs`; awaits M1–M3 implementation and managed MFEM evidence; `validation_state = unvalidated`. |
| FEM | GPU | `planned` | Identical P1 nodal carrier and `topology_fingerprint` locking on PCSS `proxima` / local CUDA (`fallback_used = false`, verified `GPU-<uuid>`); awaits M2–M3 pipelined continuation and managed FEM GPU modal receipt; `validation_state = unvalidated`. |

### Realization-specific differences

- **FDM CPU & FDM GPU:** Active site set $\mathcal{Q}$ consists of active magnetic cells in canonical `(z, y, x)` (or multilayer per-layer) order with cell volume weights $w_q = \Delta x\,\Delta y\,\Delta z_q$. Because equilibrium magnetization $\mathbf{m}_0$ and eigenvectors $\delta\mathbf{m}$ live on identical cell centers, $R_i(\mathbf{r}_q)$ applies directly per cell. GPU runs must attest `resolved.device == "gpu"` before shard admission; tracking postprocessing executes deterministically in FP64 on the coordinator/worker over the verified complex eigenvectors.
- **FEM CPU & FEM GPU:** Active site set $\mathcal{Q}$ consists of ordered physical magnetic P1 nodes pinned by `source_mesh_topology_sha256` (`topology_fingerprint`). Under `equilibrium_fixed_mesh`, the nominal shared-domain mesh is built once and distributed via `shared_files`, guaranteeing identical `physical_node_indices` across all parameter steps and eliminating mesh-regeneration jitter. Consistent P1 mass embedding (`ConsistentP1TrackingMetric`) is preferred whenever tet4 element connectivity and positive volumes are present; lumped nodal weights are used as the explicit documented fallback only when consistent connectivity is absent and recorded in tracking provenance.

(implementation-mapping)=
## Implementation mapping

### Existing repository anchor modules (M0 baseline)

- `crates/fullmag-authoring/src/builder.rs` (`StudyPipelineNode`, `StudyPipelineDocument`): currently defaults its serialized `version` to `"study_pipeline.v1"` (`default_study_pipeline_version`, aliased as `StudyDocumentV2`, distinct from `StudyPlan`'s `study_plan.v1`–`study_plan.v4`) with `Primitive`, `Macro`, and `Group` nodes, to be extended to `"study_pipeline.v3"` with `StudyPipelineNode::Sweep(SweepLoopNode)`.
- `crates/fullmag-ir/src/eigen_contract.rs` (`ModeTrackingIR`): current standalone $\mathbf{k}$-path tracking IR (`overlap_floor = 0.50` default for legacy unsquared overlap), to be extended alongside shared `SwitchingBoundaryIR` / `PlaquetteHolonomyWarningIR` types in `crates/fullmag-ir` so `fullmag-application` and `fullmag-runner` stay acyclic (ADR 0093).
- `crates/fullmag-ir/src/study.rs` (`BiasFieldSweepIR`) and `crates/fullmag-runner/src/fem/eigen_sweep.rs` (`prepare_bias_field_sample_plan`): existing $K_0$-only physical bias-field sweep contract (retained for lossless backward compatibility).
- `crates/fullmag-runner/src/eigen/tracking.rs` (`track_branches`, `mass_weighted_overlap_outcome`) and `crates/fullmag-runner/src/eigen/tracking_mass.rs` (`ConsistentP1TrackingMetric`): existing fixed-equilibrium $\mathbf{k}$-path unsquared overlap evaluator and consistent P1 mass metric (preserved for legacy compatibility alongside the planned squared parametric tracker).
- `packages/fullmag-py/src/fullmag/model/eigen.py` (`class ModeTracking`, `class BiasFieldSweep`): existing Python dataclasses for tracking and $K_0$ bias-field sweeps.

### Planned target modules (Milestones M1–M3, not yet implemented in M0)

- `crates/fullmag-runner/src/eigen/parametric_tracking.rs` (planned): implements minimal-rotation Rodrigues transport (Eq. {eq}`eq-minimal-rotation-parallel-transport`), switching-boundary detection with antiparallel guard (Eqs. {eq}`eq-switching-boundary-criterion`–{eq}`eq-switching-boundary-trigger`), parallel-transported overlap (Eq. {eq}`eq-transported-modal-overlap`), Hungarian assignment (Eq. {eq}`eq-hungarian-branch-assignment`), and 2D $(B, \mathbf{k})$ MCST + plaquette holonomy diagnostics (Eqs. {eq}`eq-2d-mcst-sheet-labeling`–{eq}`eq-plaquette-holonomy-diagnostic`).
- `crates/fullmag-authoring/src/builder.rs` (planned `v3` extension): adds `StudyPipelineNode::Sweep(SweepLoopNode)` with lossless `v1`/`v2` deserialization.
- `crates/fullmag-plan/src/sweep_invalidation.rs` (planned): classifies every `SweepLoopNode` into `spectral_only`, `equilibrium_fixed_mesh`, or `geometry_and_mesh` and computes `effective_max_parallelism`.

(validation)=
## Validation

### Verified in M0 (documentation & mathematical self-check only)

1. Pure-Python verification of Eqs. {eq}`eq-minimal-rotation-parallel-transport`–{eq}`eq-transported-modal-overlap` confirms $\|R_i \mathbf{m}_0^{(i)} - \mathbf{m}_0^{(i+1)}\|_2 < 10^{-15}$, orthogonality $R_i^\top R_i = \mathbf{I}$ and $\det R_i = +1$, tangency preservation $|\mathbf{m}_0^{(i+1)} \cdot (R_i \delta\mathbf{m}_m^{(i)})| < 10^{-15}$, exact phase invariance of squared $O_{mn}$, and clean `SwitchingBoundary` triggering for both $\Delta m_{\max} > 0.35$ and exact $180^\circ$ antiparallel reversals with zero `NaN`.
2. Structural and contract validation via `.agents/skills/scientific-documentation-contract/scripts/validate_scientific_docs.py` on `0835-parametric-field-mode-transport-and-switching-boundaries.source-map.json`.

### Required before lane promotion (all currently `NOT VERIFIED`)

1. **Unit & algebraic tests (`parametric_tracking.rs`):** Synthetic rotating uniform mode ($O_{mn} = 1$ to $10^{-12}$), abrupt $180^\circ$ reversal (`SwitchingBoundary`, zero `NaN`), narrow two-mode avoided crossing (correct diabatic vs adiabatic switching under `overlap_hungarian`), and synthetic 2D $(B, \mathbf{k})$ diabolical point triggering $h(\square_{i,j}) = 1$.
2. **Physical benchmark validation:** Thin-film YIG Kittel $f(B)$ and Kalinikos–Slavin DE/BV dispersion $f(B, \mathbf{k})$ across field reversal with hysteresis switching boundary localization and managed CPU/GPU parity receipts.
3. **Managed cluster & Control Room QA:** PCSS MicroLab `proxima` GPU run with `fullmag.run_manifest.v1` verification (`fallback_used=false`), atomic `<stem>.zarr/parametric_cube`, `FMPC01` Rust/TS parity, `409` conflict handling, and visible 3D WebGL viewport mode inspection.

(limitations)=
## Limitations

- This note defines a **planned** mathematical and architectural contract for M0; no FDM or FEM CPU/GPU lane is currently executable or validated for `study_pipeline.v3` parametric sweeps or field-transported 2D $(B, \mathbf{k})$ tracking.
- Pointwise transport (Eq. {eq}`eq-transported-modal-overlap`) does not apply directly across geometry-mutating sweeps (`geometry_and_mesh`), which require an explicit mesh-independent Fourier or spatial-interpolation projection adapter.
- Strong hybridization over coarse field steps can drop diagonal overlap below `overlap_floor` even without a magnetic phase transition; `AdaptiveBisectionPolicy` refinement is required to resolve narrow avoided crossings cleanly.
- Exact symmetry degeneracies make single-vector branch labels inside the degenerate eigenspace gauge-dependent; callers must inspect `PlaquetteHolonomyWarning` and subspace-transport provenance rather than assuming unique individual labels through an exact crossing.

(scientific-bibliography)=
## Scientific bibliography

1. B. A. Kalinikos and A. N. Slavin (1986), *Theory of dipole-exchange spin wave spectrum for ferromagnetic films with mixed exchange boundary conditions*, Journal of Physics C: Solid State Physics **19**, 7013–7033, DOI: [10.1088/0022-3719/19/35/014](https://doi.org/10.1088/0022-3719/19/35/014).
2. R. Verba, G. Melkov, V. Tiberkevich, and A. Slavin (2012), *Collective spin-wave excitations in a two-dimensional array of coupled magnetic nanodots*, Physical Review B **85**, 014427, DOI: [10.1103/PhysRevB.85.014427](https://doi.org/10.1103/PhysRevB.85.014427).
3. L. Körber, G. Quasebarth, A. Otto, and A. Kákay (2021), *Finite-element dynamic-matrix approach for spin-wave dispersions in magnonic waveguides with arbitrary cross section*, AIP Advances **11**, 095006, DOI: [10.1063/5.0054169](https://doi.org/10.1063/5.0054169).
4. H. W. Kuhn (1955), *The Hungarian method for the assignment problem*, Naval Research Logistics Quarterly **2**, 83–97, DOI: [10.1002/nav.3800020109](https://doi.org/10.1002/nav.3800020109); J. Munkres (1957), *Algorithms for the Assignment and Transportation Problems*, Journal of the Society for Industrial and Applied Mathematics **5**, 32–38, DOI: [10.1137/0105003](https://doi.org/10.1137/0105003).
5. Fullmag internal governing contracts: [Note 0830 — FEM Poisson-airbox modal eigen](0830-fem-poisson-airbox-modal-eigen.md), [Note 0831 — FEM dynamic pencil modal response and Krylov](0831-fem-dynamic-pencil-modal-response-and-krylov.md), [ADR 0023](../adr/0023-physical-bias-sweep-and-frequency-domain-analysis-boundary.md), [ADR 0093](../adr/0093-parametric-study-loops-and-pcss-dag-orchestration.md), and [Parametric Study Loops v1](../specs/parametric-study-loops-v1.md).

(source-code-index)=
## Source-code index

### Verified existing repository anchors and planned-contract anchors

| Equation / Claim | Repository Path | Symbol / Anchor | Responsibility & Planned Target | Lane | Evidence Status |
|---|---|---|---|---|---|
| Minimal-rotation transport, switching boundaries, 2D MCST & holonomy (Eqs. 1–10) | `docs/physics/0835-parametric-field-mode-transport-and-switching-boundaries.md` | `DOC-ANCHOR:planned-parametric-mode-transport` | Planned contract for `crates/fullmag-runner/src/eigen/parametric_tracking.rs` (Rodrigues transport, switching guard, 2D sheet MCST & plaquette holonomy) | FDM/FEM CPU/GPU | `planned_contract` |
| `study_pipeline.v3` `SweepLoopNode` & `FieldRetention` schema | `docs/specs/parametric-study-loops-v1.md` | `DOC-ANCHOR:study-pipeline-v3-schema` | Planned contract for `crates/fullmag-authoring/src/builder.rs` (`SweepLoopNode`) and `crates/fullmag-ir` shared sweep structs | FDM/FEM CPU/GPU | `planned_contract` |
| 3-level `SweepInvalidationScope` & `SweepStatePolicy` rules | `docs/specs/parametric-study-loops-v1.md` | `DOC-ANCHOR:sweep-invalidation-and-state-policy` | Planned contract for `crates/fullmag-plan/src/sweep_invalidation.rs` (`spectral_only`, `equilibrium_fixed_mesh`, `geometry_and_mesh`, parallelism caps) | FDM/FEM CPU/GPU | `planned_contract` |
| Existing `StudyPipelineNode` authoring container (`study_pipeline.v1` / `StudyDocumentV2` baseline) | `crates/fullmag-authoring/src/builder.rs` | `StudyPipelineNode` | Current pipeline node enum (`Primitive`, `Macro`, `Group`; serialized default `study_pipeline.v1`); extension host for planned `Sweep(SweepLoopNode)` in `study_pipeline.v3` | shared | `source_visible` |
| Existing `ModeTrackingIR` shared IR struct | `crates/fullmag-ir/src/eigen_contract.rs` | `ModeTrackingIR` | Current shared mode-tracking IR (`overlap_hungarian`, legacy `k`-only `overlap_floor = 0.50`, `frequency_window_hz`, `max_branch_gap`) | shared | `source_visible` |
| Existing $K_0$ `BiasFieldSweepIR` physical field sweep | `crates/fullmag-ir/src/study.rs` | `BiasFieldSweepIR` | Existing SI `samples_a_per_m` physical bias-field sweep IR (retained for lossless compatibility) | FEM | `source_visible` |
| Existing fixed-equilibrium $\mathbf{k}$-path branch tracker | `crates/fullmag-runner/src/eigen/tracking.rs` | `track_branches` | Existing Kuhn–Munkres unsquared-overlap branch tracker along $\mathbf{k}$ at fixed $\mathbf{m}_0$ | FEM/FDM | `source_visible` |
| Existing mass-weighted overlap evaluator & length-mismatch guard | `crates/fullmag-runner/src/eigen/tracking.rs` | `mass_weighted_overlap_outcome` | Fail-closed active-node length check and legacy unsquared mass-weighted modal overlap ($|\langle u, v \rangle|/(\|u\|\|v\|)$) | FEM/FDM | `source_visible` |
| Existing consistent P1 tetrahedral mass metric | `crates/fullmag-runner/src/eigen/tracking_mass.rs` | `ConsistentP1TrackingMetric` | Exact consistent P1 tet4 mass inner product pinned to `source_mesh_topology_sha256` | FEM | `source_visible` |
| Existing $K_0$ bias-field sample continuation handoff | `crates/fullmag-runner/src/fem/eigen_sweep.rs` | `prepare_bias_field_sample_plan` | Existing per-sample relaxation/continuation seed preparation for $K_0$ bias sweeps | FEM | `source_visible` |
| Existing Python `ModeTracking` dataclass | `packages/fullmag-py/src/fullmag/model/eigen.py` | `class ModeTracking` | Existing public Python tracking configuration; extension point for `track_axes`, `switching_threshold`, `antiparallel_eps`, `plaquette_holonomy_check` | shared | `source_visible` |
| Existing Python `BiasFieldSweep` dataclass | `packages/fullmag-py/src/fullmag/model/eigen.py` | `class BiasFieldSweep` | Existing SI $\mathrm{A\,m^{-1}}$ physical sweep authoring dataclass | shared | `source_visible` |

### Planned target source modules (Milestones M1–M3 — not yet created in M0)

| Planned Module Path | Planned Symbols | Responsibility |
|---|---|---|
| `crates/fullmag-runner/src/eigen/parametric_tracking.rs` | `rodrigues_parallel_transport`, `detect_switching_boundary`, `transported_modal_overlap`, `track_parametric_2d_sheets`, `compute_plaquette_holonomy` | Numerical implementation of Eqs. {eq}`eq-minimal-rotation-parallel-transport`–{eq}`eq-plaquette-holonomy-diagnostic` |
| `crates/fullmag-authoring/src/builder.rs` | `SweepLoopNode`, `SweepAxisSpec`, `StudyPipelineNode::Sweep` | Canonical `study_pipeline.v3` loop container with lossless `v1`/`v2` reader |
| `crates/fullmag-plan/src/sweep_invalidation.rs` | `classify_sweep_invalidation_scope`, `effective_sweep_parallelism` | 3-level invalidation classifier (`spectral_only`, `equilibrium_fixed_mesh`, `geometry_and_mesh`) and parallelism cap enforcement |
