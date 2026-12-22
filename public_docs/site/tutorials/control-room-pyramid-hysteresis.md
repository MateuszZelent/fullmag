---
title: 3D Permalloy Pyramid Hysteresis — Multi-Axis, Grains, Nucleation Spot & Spin Injection (FEM GPU)
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-control-room-pyramid-hysteresis)=
# 3D Permalloy Pyramid Hysteresis — Multi-Axis, Grains, Nucleation Spot & Spin Injection (FEM GPU)

In contrast to an infinite 2D periodic film—where translation symmetry forces uniform reversal and
produces zero-torque Stoner–Wohlfarth saddle lock-in (see
{doc}`control-room-pbc-hysteresis-supervisor`)—a **finite 3D magnetic nanostructure** has corners,
slanted faces, and a sharp apex that create non-uniform demagnetizing fields even when intrinsic
magnetocrystalline anisotropy is zero ($K_{u1} = 0$). A square-based Permalloy pyramid
($200 \times 200 \times 50\ \mathrm{nm}$) is a classic benchmark geometry for 3D finite-element
micromagnetics because its four $26.57^\circ$ slanted triangular faces cannot be captured without
staircase artifacts on a coarse Cartesian grid, and its **3D configurational shape anisotropy**
yields three qualitatively different hysteresis loops along its principal crystallographic axes:

- **Edge axis $[100]$ ($\mathbf{H} \parallel \hat{\mathbf{x}}$):** broad square-shouldered reversal
  with $\lvert H_c\rvert = 44.28\ \mathrm{mT}$, $\lvert M_r\rvert = 0.882$, and loop area
  $153.33\ \mathrm{mT}$.
- **Face-diagonal axis $[110]$ ($\mathbf{H} \parallel \hat{\mathbf{x}} + \hat{\mathbf{y}}$):**
  purely geometric corner-assisted softening drops coercivity by **$-42\%$** to
  $\lvert H_c\rvert = 25.70\ \mathrm{mT}$ and shrinks the loop area by **$2.43\times$** to
  $63.01\ \mathrm{mT}$, with remanence $\lvert M_r\rvert = 0.624 \approx 0.882 / \sqrt{2}$.
- **Apex out-of-plane axis $[001]$ ($\mathbf{H} \parallel \hat{\mathbf{z}}$):** strong vertical
  demagnetization suppresses remanence to $\lvert M_r\rvert = 0.023$ (a residual out-of-plane
  vortex/apex core) with a pinched loop ($\lvert H_c\rvert = 13.38\ \mathrm{mT}$, area
  $10.97\ \mathrm{mT}$) sweeping out to $\pm 700\ \mathrm{mT}$.

Beyond multi-axis shape anisotropy, this tutorial demonstrates **three practical reversal-control
techniques** on the exact same shared-domain FEM tetrahedral mesh:

1. **Online `HysteresisSupervisor` vs. fixed-step (`Off`)** — comparing a fixed $10\ \mathrm{mT}$
   grid against bounded ring-buffer rollback and adaptive field refinement down to
   $0.625\ \mathrm{mT}$ at the switching knee (and plateau acceleration up to $16\ \mathrm{mT}$).
2. **Preflight microstructural realism (`GrainsPreset` and `NucleationSpot`)** — adding 3D Voronoi
   polycrystalline grains ($35\ \mathrm{nm}$ mean size, random in-plane anisotropy axes) to reveal
   Barkhausen steps and cut coercivity by **$-48\%$** ($22.96\ \mathrm{mT}$), or softening a single
   basal corner (`radius_m=35 nm`, `scale=0.55`) to lower coercivity by **$-33\%$**
   ($29.82\ \mathrm{mT}$) and introduce measurable corner-symmetry bias ($H_{\mathrm{eb}} = -0.49\ \mathrm{mT}$).
3. **Current-perpendicular-to-plane Spin Injection (`SlonczewskiSTT`)** — injecting a steady
   spin-polarized current ($J_z = 3.0\times 10^{11}\ \mathrm{A/m}^2$, polarizer
   $\hat{\mathbf{p}} = +\hat{\mathbf{x}}$) through the pyramid using `DynamicsSettleStep` and the
   Supervisor's automatic **non-conservative mode** (`energy_lyapunov_enabled = False`), shifting
   the loop asymmetrically to $H_c^+ = +81.82\ \mathrm{mT}$, $H_c^- = -67.03\ \mathrm{mT}$
   ($H_{\mathrm{eb}} = +7.40\ \mathrm{mT}$), creating asymmetric remanence
   ($M_r^+ = +0.8814$ vs. $M_r^- = -0.9106$), and driving a $15\times$ larger transient
   out-of-plane core excursion ($\max\lvert m_z\rvert = 0.066$).

Every curve, energy decomposition, decision-log event, 3D FEM cross-section slice, and Control Room
screenshot in this tutorial comes from verified `NVIDIA GeForce RTX 4080 SUPER` **FEM CUDA GPU
FP64** executions (`execution_engine = "fem_native_gpu"`, `precision = "double"`, `fallback_count = 0`,
`hot_loop_compute_h2d_bytes = 0`, `hot_loop_compute_d2h_bytes = 0`,
`hot_loop_compute_host_sync_count = 0`). An explicit GPU request never falls back silently to CPU;
if CUDA is unavailable, the study stops. To run on CPU instead, select **CPU** when creating the
study (the GPU wall times reported below will not apply). See
{doc}`/getting-started/installation` and {doc}`/getting-started/choosing-a-solver` for setup and
execution-lane details.

**Downloadable geometry asset:**
Save {download}`permalloy-pyramid-200x200x50.stl <../_static/examples/tutorials/permalloy-pyramid-200x200x50.stl>`
before starting Step 1.

| Study parameter | Value | Physical / numerical role |
| --- | --- | --- |
| Solver & precision | **FEM · GPU (CUDA) · Double (`f64`)** | Persistent `PersistentNativeFemSession`, zero per-step GPU rebuilds |
| 3D geometry (STL) | Square-based pyramid, base $200 \times 200\ \mathrm{nm}$ ($z=0$), apex $(0,0,50)\ \mathrm{nm}$ | Exact volume $V = \frac{1}{3}L^2 h = 666\,666.7\ \mathrm{nm}^3$; face slope $26.57^\circ$ |
| Shared-domain FEM mesh | `6,042` nodes (`1,697` magnetic), `36,160` tetrahedra (`5,962` magnetic) | Conformal `hmax = 10 nm` on pyramid ($99.76\%$ of exact volume) + `80 nm` airbox |
| Demagnetization solver | `poisson_robin` ($1/r$ open-boundary Robin closure), quadratic $P_2$ potential | Guarded `cuDSS` FP64 direct Cholesky (`48,825` DOFs; `135 ms` single factorization) |
| Relaxation preconditioner | `study.fem_bb_preconditioner("exchange_mass")` | Preconditioned device-resident PG-BB (`0.09–0.23 s/point`, `10–27` BB iterations) |
| Base material (Permalloy) | $M_s = 800\ \mathrm{kA/m}$, $A_{\mathrm{ex}} = 13\ \mathrm{pJ/m}$, $\alpha = 0.02$, $K_{u1} = 0$ | Exchange length $l_{\mathrm{ex}} = \sqrt{2 A_{\mathrm{ex}} / (\mu_0 M_s^2)} = 5.69\ \mathrm{nm}$ |
| Field sweep axes | $[100]$ (`±120 mT`), $[110]$ (`±120 mT`), $[001]$ (`±700 mT`) | Three distinct configurational-anisotropy reversal paths |
| Realism & transport runs | Voronoi `GrainsPreset` ($35\ \mathrm{nm}$), corner `NucleationSpot` ($35\ \mathrm{nm}$), `SlonczewskiSTT` | Polycrystalline Barkhausen steps, corner pinning bias, non-conservative STT shift |
| Per-point settle policy | Conservative: `MinimizeStep(projected_gradient_bb)` $\to$ `RelaxStep(llg_overdamped)`; STT: `DynamicsSettleStep(heun_dynamics_settle)` | Energy-monotone minimization for static runs; time-domain settle for non-conservative STT |
| Snapshot policy | `HysteresisStorage(magnetization="every_step")` | Saves full 3D nodal magnetization on all `1,697` pyramid nodes at every step |

---

## 1. Physical Model: 3D Shape Anisotropy, Vortex Reversal & Spin Injection

### 1.1 Pyramid geometry and configurational shape anisotropy ($K_{u1} = 0$)

The downloadable STL defines a watertight square-based pyramid spanning
$x \in [-100, +100]\ \mathrm{nm}$, $y \in [-100, +100]\ \mathrm{nm}$, and
$z \in [0, 50]\ \mathrm{nm}$:

```{math}
:label: eq-pyramid-volume-slope
V_{\mathrm{exact}} = \frac{1}{3} L^2 h = \frac{1}{3}(200\ \mathrm{nm})^2 (50\ \mathrm{nm}) = 666\,666.7\ \mathrm{nm}^3,
\qquad
\theta_{\mathrm{slope}} = \arctan\!\left(\frac{h}{L/2}\right) = \arctan(0.5) \approx 26.57^\circ.
```

Because Permalloy has negligible intrinsic magnetocrystalline anisotropy ($K_{u1} = 0$), the total
conservative micromagnetic free energy is governed purely by the competition between exchange
stiffness and the 3D stray field solved on the conformal pyramid-plus-airbox mesh:

```{math}
:label: eq-pyramid-energy
E_{\mathrm{tot}}[\mathbf{m}] = \int_{\Omega_{\mathrm{mag}}}
\left[
A_{\mathrm{ex}} \lVert \nabla \mathbf{m} \rVert^2
- \frac{1}{2}\mu_0 M_s \mathbf{m} \cdot \mathbf{H}_{\mathrm{d}}[\mathbf{m}]
- \mu_0 M_s \mathbf{m} \cdot \mathbf{H}_{\mathrm{ext}}
\right] \mathrm{d}V.
```

Even with $K_{u1} = 0$, the finite $200 \times 200 \times 50\ \mathrm{nm}$ pyramid breaks rotational
symmetry in three ways:

1. **In-plane vs. out-of-plane aspect ratio ($L/h = 4$):**
   The flat base and $26.57^\circ$ facets make the out-of-plane demagnetizing factor $N_{zz}$ much
   larger than $N_{xx} = N_{yy}$. Sweeping along $[001]$ therefore requires $\pm 700\ \mathrm{mT}$
   even to reach $m_z = 0.915$, and removing the field collapses the magnetization back into the
   basal plane with a small out-of-plane core component ($\lvert M_r\rvert = 0.023$).
2. **Fourfold in-plane configurational anisotropy ($[100]$ vs. $[110]$):**
   Although a square has equal linear demagnetizing factors ($N_{xx} = N_{yy}$), the **non-uniform
   flower/leaf magnetization** near the four sharp basal corners lowers its magnetostatic energy
   differently depending on whether the field aligns along a base edge ($[100]$) or a diagonal
   ($[110]$). At $H = 0$, both in-plane runs relax into the same low-energy $[100]$-oriented leaf
   state ($M_r^{[100]} = 0.8820$), so its projection onto the $[110]$ diagonal is purely geometric:

   $$M_r^{[110]} \approx M_r^{[100]} \cos 45^\circ = \frac{0.8820}{\sqrt{2}} = 0.6237 \quad (\text{measured: } 0.6239).$$

   Under reverse field, pushing along $[110]$ exerts a finite torque on the $[100]$-preferred leaf
   state immediately, triggering corner-assisted reversal at $25.70\ \mathrm{mT}$ instead of
   $44.28\ \mathrm{mT}$ (**$-42\%$** lower coercivity and **$2.43\times$** smaller loop area).
3. **Microstructural disorder vs. single-corner defect:**
   Adding 3D Voronoi grains (`grain_size_m=35 nm`, $K_{u1} = 25\ \mathrm{kJ/m}^3$ with random
   in-plane axes, $\sigma_{M_s} = 5\%$, $\sigma_{K_{u1}} = 10\%$) creates distributed nucleation
   pockets and domain-wall pinning sites—cutting coercivity to $22.96\ \mathrm{mT}$ (**$-48\%$**)
   with visible Barkhausen plateaus while preserving symmetric reversal ($H_{\mathrm{eb}} = 0.00\ \mathrm{mT}$).
   In contrast, placing a single `NucleationSpot` near one corner (`position_frac=(0.15, 0.15, 0.15)`,
   $r = 35\ \mathrm{nm}$, `scale=0.55` on $A_{\mathrm{ex}}$) breaks spatial inversion symmetry
   between the two branches, lowering $\lvert H_c\rvert$ to $29.82\ \mathrm{mT}$ (**$-33\%$**) and
   creating a $-0.49\ \mathrm{mT}$ branch asymmetry.

### 1.2 Non-conservative spin injection (`SlonczewskiSTT`) and Supervisor adaptation

When a steady spin-polarized current density $\mathbf{J} = (0, 0, +J_z)$ with polarizer
$\hat{\mathbf{p}} = +\hat{\mathbf{x}}$ traverses the pyramid along the stack normal
$\hat{\mathbf{n}}_{\mathrm{stack}} = +\hat{\mathbf{z}}$, the Landau–Lifshitz–Gilbert equation
acquires the non-conservative Slonczewski damping-like and field-like spin-transfer torques:

```{math}
:label: eq-pyramid-llg-stt
\frac{\partial \mathbf{m}}{\partial t}
= -\frac{\gamma_0}{1 + \alpha^2}
\left[
\mathbf{m} \times \mathbf{H}_{\mathrm{eff}}
+ \alpha\, \mathbf{m} \times (\mathbf{m} \times \mathbf{H}_{\mathrm{eff}})
\right]
+ \boldsymbol{\tau}_{\mathrm{DL}}(\mathbf{m}, \hat{\mathbf{p}}, J_z)
+ \boldsymbol{\tau}_{\mathrm{FL}}(\mathbf{m}, \hat{\mathbf{p}}, J_z).
```

Three physical consequences follow directly from {eq}`eq-pyramid-llg-stt`:

1. **Non-zero equilibrium conservative torque:** At a current-driven stationary point
   ($\partial \mathbf{m}/\partial t = \mathbf{0}$), the conservative micromagnetic torque balances
   the injected spin torque rather than vanishing:
   $\lVert \mathbf{m} \times \mathbf{H}_{\mathrm{eff}}\rVert = \lVert \boldsymbol{\tau}_{\mathrm{STT}}\rVert / \gamma_0 \neq 0$
   (on this pyramid, $\sim 3.4\ \mathrm{kA/m}$ at canted corners). A conservative energy minimizer
   (`MinimizeStep`) or torque-threshold `RelaxStep` therefore cannot settle a driven STT state.
   Instead, use **`fm.DynamicsSettleStep(method="heun_dynamics_settle", damping=0.35, max_steps=450, max_physical_time_s=0.75e-9)`**
   with adaptive `rk45` time integration.
2. **Unidirectional bias shift ($H_{\mathrm{eb}} = +7.40\ \mathrm{mT}$) and asymmetric remanence:**
   Because conventional current $+J_z$ corresponds to electron flow along $-\hat{\mathbf{z}}$, the
   injected spin angular momentum preferentially stabilizes the $-\hat{\mathbf{x}}$ state relative
   to $+\hat{\mathbf{x}}$. Reversing from $-\hat{\mathbf{x}} \to +\hat{\mathbf{x}}$ requires a
   larger positive field ($H_c^+ = +81.82\ \mathrm{mT}$), whereas reversing from
   $+\hat{\mathbf{x}} \to -\hat{\mathbf{x}}$ happens earlier ($H_c^- = -67.03\ \mathrm{mT}$),
   producing an effective exchange-bias-like shift $H_{\mathrm{eb}} = (H_c^+ + H_c^-)/2 = +7.40\ \mathrm{mT}$
   and asymmetric remanence ($M_r^+ = +0.8814$ vs. $M_r^- = -0.9106$).
3. **Automatic non-conservative Supervisor gating:**
   Because spin injection continuously pumps or extracts energy, total micromagnetic energy
   $E_{\mathrm{tot}}$ is **no longer a Lyapunov function**. At preflight, `HysteresisSupervisor`
   automatically detects `SlonczewskiSTT`, emits a **`Preflight Advisory`** logging
   `energy_lyapunov_enabled = False`, disables conservative energy-drop checks and variational
   saddle probes, and keeps **adaptive step shrinking, ring-buffer rollback, and plateau
   acceleration** fully active (`65/65` converged steps!).

```{admonition} FEM GPU performance tip: exchange-mass preconditioner + rollback vs. LLG escalation
:class: tip

On conformal 3D tetrahedral meshes, enabling `study.fem_bb_preconditioner("exchange_mass")`
preconditions the device-resident Barzilai–Borwein minimizer on the GPU, settling typical FEM
hysteresis points in **$0.09\text{--}0.23\ \mathrm{s}$** ($10\text{--}27$ iterations) while keeping
the `cuDSS` FP64 $P_2$ Cholesky factorization (`48,825` DOFs) resident across the entire sweep.
In `HysteresisSupervisor`, setting `solver_escalation="off"` on steep 3D switching cliffs lets the
supervisor immediately roll back and halve the field step ($10 \to 5 \to 2.5 \to 1.25 \to 0.625\ \mathrm{mT}$)
in $\sim 0.2\ \mathrm{s}$ instead of spending $\sim 50\ \mathrm{s}$ on a fixed-timestep fallback
LLG integration across an oversized jump.
```

---

## 2. Step-by-Step Control Room Authoring: FEM GPU Study & Pyramid Import

All Control Room authoring and analysis screenshots below were captured at native **Full HD
(`1920 × 1080`)** layout in Light theme on the live FullMag stack running on
`NVIDIA GeForce RTX 4080 SUPER`.

### Step 1: Create a FEM CUDA GPU (`f64`) study

From **Home**, click **New simulation** and choose:

- **Simulation name:** `Py_Pyramid_Hysteresis`
- **Solver family:** **FEM (Finite Element)** — required for conformal tetrahedral meshing of the
  slanted $26.57^\circ$ pyramid faces without voxel staircasing.
- **Precision:** **Double (`f64`)** — required for high-accuracy $P_2$ `cuDSS` scalar-potential
  demagnetization and tight relaxation tolerances.
- **Compute device:** **GPU (CUDA)** — selecting your local CUDA device (`NVIDIA GeForce RTX 4080 SUPER`).

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/01-new-fem-simulation.png
:alt: Control Room New simulation dialog configured for FEM, Double f64 precision, and GPU CUDA on NVIDIA GeForce RTX 4080 SUPER
:align: center
:width: 100%

Step 1: Creating a strict `FEM · GPU (CUDA) · Double (f64)` study from the Control Room Start Screen.
```

### Step 2: Import the `200 × 200 × 50 nm` Permalloy pyramid STL

1. Click **Home → Import** in the top ribbon.
2. Select the downloaded {download}`permalloy-pyramid-200x200x50.stl <../_static/examples/tutorials/permalloy-pyramid-200x200x50.stl>`.
3. Set **Coordinate length unit** to **Nanometres (`nm`)**, keep **Positive scale multiplier** at
   `1`, and click **Import surface**.
4. Rename the imported body to `Py_Pyramid` in the Inspector. Verify its bounding box spans
   $x \in [-100, +100]\ \mathrm{nm}$, $y \in [-100, +100]\ \mathrm{nm}$, and
   $z \in [0, 50]\ \mathrm{nm}$.

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/02-import-pyramid-stl.png
:alt: Control Room 3D viewport showing the imported 200 x 200 x 50 nm Py_Pyramid STL geometry with exact bounding box dimensions in the right-hand Inspector
:align: center
:width: 100%

Step 2: Imported watertight `200 × 200 × 50 nm` pyramid (`Py_Pyramid`) rendered in the 3D WebGL viewport.
```

### Step 3: Assign Permalloy material parameters

Select **Py_Pyramid → Material** in the Model Explorer and enter standard soft Permalloy:

- **Saturation magnetization ($M_s$):** `800` `kA/m` ($8.0 \times 10^5\ \mathrm{A/m}$)
- **Exchange stiffness ($A_{\mathrm{ex}}$):** `13` `pJ/m` ($1.3 \times 10^{-11}\ \mathrm{J/m}$)
  — Control Room automatically computes the exchange length $l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$.
- **Gilbert damping ($\alpha$):** `0.02`
- **Uniaxial anisotropy ($K_{u1}$):** `0` (pure 3D configurational shape anisotropy for the baseline
  multi-axis runs; raised to `25 kJ/m³` with random in-plane grain axes in the Voronoi polycrystal
  variant).

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/03-material-permalloy.png
:alt: Control Room Material Inspector on Py_Pyramid configured with Permalloy Ms 800 kA/m, Aex 13 pJ/m, exchange length 5.69 nm, and damping alpha 0.02
:align: center
:width: 100%

Step 3: Assigning Permalloy ($M_s = 800\ \mathrm{kA/m}$, $A_{\mathrm{ex}} = 13\ \mathrm{pJ/m}$, $l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$, $\alpha = 0.02$) to `Py_Pyramid`.
```

---

## 3. Shared-Domain Airbox, Open-Boundary Demag & Conformal Tetrahedral Mesh

### Step 4: Configure the `80 nm` airbox and `Poisson Robin` demagnetization

Open **Universe → Airbox** in the Model Explorer:

1. Enable **Author explicit exterior padding** and set **X = `80 nm`**, **Y = `80 nm`**,
   **Z = `80 nm`**, giving a comfortable $360 \times 360 \times 210\ \mathrm{nm}$ open-boundary
   stray-field enclosure around the pyramid.
2. Under **Physics → Demagnetization**, confirm **Poisson Robin Airbox ($1/r$ decay)** is active
   so the asymptotic magnetic scalar potential satisfies the open-boundary Robin condition on the
   outer airbox faces without artificial image reflections.

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/04-airbox-and-demag.png
:alt: Control Room Universe Airbox Inspector configured with 80 nm explicit exterior padding and Poisson Robin 1/r open-boundary demagnetization wireframe around the pyramid
:align: center
:width: 100%

Step 4: Explicit `80 nm` open-boundary airbox with `Poisson Robin Airbox (1/r decay)` closure surrounding `Py_Pyramid`.
```

### Step 5: Build the shared-domain tetrahedral mesh

Open **Mesh** in the Model Explorer and configure a fine, conformal tetrahedral discretization on
the pyramid coupled with geometric grading into the surrounding airbox:

- **Py_Pyramid mesh size:** `Global min element size = 3 nm`, `Global max element size = 10 nm`
  (well-resolved across the $50\ \mathrm{nm}$ height and slanted edges).
- **Airbox grading:** geometric growth rate `1.6` from `8 nm` at the pyramid boundary up to `35 nm`
  at the outer Robin faces.
- Click **Mesh → Build All → Accept & Build**. The completed shared-domain mesh contains `6,042`
  nodes (`1,697` magnetic pyramid nodes), `36,160` tetrahedra (`5,962` magnetic tetrahedra),
  reproducing $99.76\%$ of the analytical pyramid volume ($665\,088.8\ \mathrm{nm}^3$ vs.
  $666\,666.7\ \mathrm{nm}^3$) and yielding `48,825` quadratic $P_2$ scalar-potential DOFs for
  `cuDSS`.

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/05-fem-tetrahedral-mesh.png
:alt: Control Room Mesh Inspector displaying the built conformal tetrahedral mesh wireframe on the 200 x 200 x 50 nm pyramid with hmax 10 nm and hmin 3 nm
:align: center
:width: 100%

Step 5: Conformal shared-domain tetrahedral mesh (`hmax = 10 nm` on `Py_Pyramid`) built cleanly before running all seven hysteresis studies.
```

---

## 4. Spin Injection, Hysteresis Stage & Supervisor Authoring in Control Room

### Step 6: Current injection in Control Room vs. full FEM `SlonczewskiSTT` in Python

Under **Py_Pyramid → Transport**, Control Room lets you author a **Prescribed current density**
$\mathbf{J}_c = (0, 0, 300)\ \mathrm{GA/m}^2$ ($3.0\times 10^{11}\ \mathrm{A/m}^2$ along $+\hat{\mathbf{z}}$)
directly on the pyramid.

```{admonition} Current UI vs. Python authoring boundary for FEM Slonczewski STT
:class: note

In the current FEM Control Room authoring lane, Charge Transport (`Prescribed current density`
$\mathbf{J}_c$) is editable directly in the Inspector, while the standalone FEM `SlonczewskiSTT`
parameter form ($\hat{\mathbf{p}}$, $P$, $\Lambda$, $\epsilon'$, $t_F$, `stack_normal`) and
`DynamicsSettleStep` settle pipeline are authored in Python (see Section 10.3) and executed on
the FEM GPU runtime. Once saved, the resulting non-conservative hysteresis loop and Supervisor
advisory log open natively in Control Room **Analyze Studio** (shown in Steps 11 and 13 below).
```

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/06-spin-injection-stt.png
:alt: Control Room Charge Transport Inspector on Py_Pyramid showing prescribed vertical current density J_c = (0, 0, 300) GA/m^2
:align: center
:width: 100%

Step 6: Authoring vertical current density $\mathbf{J}_c = (0, 0, 300)\ \mathrm{GA/m}^2$ on `Py_Pyramid` in Control Room; full FEM `SlonczewskiSTT` parameters are paired in Python (Section 10.3).
```

### Step 7: Add the `[100]` Hysteresis stage with online `Auto` Supervisor

Open **Stages → Add stage → Hysteresis** and configure the in-plane `[100]` sweep:

- **Field range:** `-120 mT` to `+120 mT`, base step `10 mT`, **Major loop**, initial protocol
  **Positive saturation**.
- **Field orientation:** **In-plane +X (`[100]`)** (switch to custom vector `(1, 1, 0)` for the
  `[110]` diagonal sweep).
- **Supervisor & Nucleation Control:** switch between **`Off`** (fixed $10\ \mathrm{mT}$ grid) and
  **`Auto`** (adaptive step shrinking + ring-buffer rollback + plateau acceleration).

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/07-hysteresis-stage-auto.png
:alt: Control Room Hysteresis stage Inspector configured for -120 to +120 mT sweep with 10 mT base step along in-plane +X and Auto Supervisor enabled
:align: center
:width: 100%

Step 7: Hysteresis stage Inspector configured for the $\pm 120\ \mathrm{mT}$ `[100]` major loop with `Auto` Supervisor active.
```

### Step 8: Configure out-of-plane `[001]` sweep and Realism options (Voronoi grains & Nucleation spot)

For the out-of-plane `[001]` sweep, widen the field range to **`±700 mT`** with a **`50 mT`** base
step and select **Out-of-plane +Z (`oop_positive`)**. To explore microstructural nucleation control
from the UI, switch the Supervisor preset to **`PBC Realistic`** (or **`Custom`**), exposing the
**Consider Voronoi grains** and **Consider nucleation spot** controls—which map directly to
`fm.GrainsPreset` and `fm.NucleationSpot` in the canonical exported Python script.

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/08-hysteresis-stage-oop-and-realism.png
:alt: Control Room Hysteresis stage Inspector configured with 50 mT step and PBC Realistic controls exposing Consider Voronoi grains and Consider nucleation spot switches
:align: center
:width: 100%

Step 8: Out-of-plane step configuration (`50 mT` base step) and Supervisor realism switches (**Consider Voronoi grains** and **Consider nucleation spot**).
```

---

## 5. Multi-Axis Shape Anisotropy & Supervisor `Off` vs. `Auto` in Analyze Studio

Open **Home → Analyze Studio → Hysteresis** and load the saved GPU results to compare loops
side-by-side using the **Pinned Compare Matrix** and right-hand **Hysteresis Supervisor** drawer.

### 5.1 `[100]` Edge axis: Unsupervised (`Off`) vs. Supervised (`Auto`)

Unlike an infinite 2D-PBC film, the finite pyramid's four corners naturally break symmetry, so
even the unsupervised fixed-step sweep (`pyr_x_off`, $49$ points at $\Delta H = 10\ \mathrm{mT}$,
$33.08\ \mathrm{s}$) switches cleanly. However, pinning both runs in Analyze Studio reveals the
practical value of adaptive supervision on finite 3D nanostructures:

- On the fixed $10\ \mathrm{mT}$ grid (`pyr_x_off`), the switching cliff falls between grid points,
  overshooting coercivity to $H_c^+ = +44.45\ \mathrm{mT}$ / $H_c^- = -44.56\ \mathrm{mT}$
  ($H_{\mathrm{eb}} = -0.055\ \mathrm{mT}$ discretization bias) and inflating the trapezoidal loop
  area by **$+2.81\ \mathrm{mT}$** ($156.14$ vs. $153.33\ \mathrm{mT}$).
- With adaptive supervision (`pyr_x_auto`, $53$ accepted points), the Supervisor detects the sharp
  $\Delta m$ jump at $\pm 44\ \mathrm{mT}$, rolls back into its 3-slot device-resident ring buffer
  (`14` rollbacks), refines $\lvert \Delta H\rvert$ down to **$0.625\ \mathrm{mT}$** right across
  the switching knee, and accelerates back up to **$16.0\ \mathrm{mT}$** on flat saturation
  plateaus (`16` step grows)—pinning the symmetric switching field to
  $H_c^+ = +44.28\ \mathrm{mT}$, $H_c^- = -44.29\ \mathrm{mT}$ ($H_{\mathrm{eb}} = -0.004\ \mathrm{mT}$).

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/09-analyze-x-off-vs-auto.png
:alt: Control Room Analyze Studio 2-run overlay comparing pyr_x_off fixed 10 mT grid versus pyr_x_auto adaptive supervised loop along the [100] edge axis
:align: center
:width: 100%

Analyze Studio 2-run overlay along `[100]`: `pyr_x_off` (fixed $10\ \mathrm{mT}$ steps) overshoots the switching knee by $2.8\ \mathrm{mT}$ in loop area, whereas `pyr_x_auto` clusters adaptive $0.625\ \mathrm{mT}$ points directly across reversal.
```

### 5.2 Pure 3D geometric anisotropy: `[100]` vs. `[110]` vs. `[001]`

Pinning `pyr_x_auto`, `pyr_diag_auto`, and `pyr_z_auto` together in Analyze Studio displays the
entire 3D configurational anisotropy hierarchy of the $200 \times 200 \times 50\ \mathrm{nm}$
Permalloy pyramid—all at $K_{u1} = 0$:

- **`[100]` (`pyr_x_auto`):** highest coercivity ($\lvert H_c\rvert = 44.28\ \mathrm{mT}$), highest
  remanence ($\lvert M_r\rvert = 0.8820$), largest hysteresis area ($153.33\ \mathrm{mT}$).
- **`[110]` (`pyr_diag_auto`):** sweeping along the square diagonal pulls magnetization away from
  the corner-stabilized leaf axes, slashing coercivity by **$-42.0\%$** to $25.70\ \mathrm{mT}$,
  dropping remanence to $0.6239$ ($= 0.8820 \cos 45^\circ$), and shrinking loop area by
  **$2.43\times$** to $63.01\ \mathrm{mT}$ (`121` points, `22` rollbacks, `26` grows,
  $H_{\mathrm{eb}} = 0.000\ \mathrm{mT}$).
- **`[001]` (`pyr_z_auto`):** sweeping normal to the $200 \times 200\ \mathrm{nm}$ base fights
  strong perpendicular demagnetization, producing a tilted, nearly closed loop out to
  $\pm 700\ \mathrm{mT}$ ($\lvert H_c\rvert = 13.38\ \mathrm{mT}$, area $10.97\ \mathrm{mT}$).

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/10-analyze-three-axes-compare.png
:alt: Control Room Analyze Studio 3-run overlay comparing [100] edge, [110] diagonal, and [001] apex out-of-plane hysteresis loops of the Permalloy pyramid
:align: center
:width: 100%

Three-axis overlay (`[100]` vs. `[110]` vs. `[001]`): even at $K_{u1} = 0$, the finite 3D pyramid geometry produces three distinct reversal curves spanning an order of magnitude in loop area ($153.3 \to 63.0 \to 11.0\ \mathrm{mT}$).
```

Opening `pyr_z_auto` alone reveals the rich internal structure hidden inside the low-field region of
the $\pm 700\ \mathrm{mT}$ perpendicular loop: as the field drops below $\sim 300\ \mathrm{mT}$,
spins tilt into the basal plane while nucleating an out-of-plane vortex/apex core that survives to
$H = 0$ ($M_r^+ = +0.0233$, $M_r^- = -0.0236$) before snapping over at $\pm 13.4\ \mathrm{mT}$.
The Supervisor concentrates points from $50\ \mathrm{mT}$ down to $1.88\ \mathrm{mT}$ across the
core-nucleation and core-switching knees (`183` accepted points, `16` rollbacks, `18` grows).

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/14-analyze-z-oop-loop.png
:alt: Control Room Analyze Studio single-run view of pyr_z_auto out-of-plane [001] loop over +/-700 mT with 183 points, 16 rollbacks, and Supervisor decision log
:align: center
:width: 100%

Out-of-plane `[001]` sweep (`pyr_z_auto`, $\pm 700\ \mathrm{mT}$, $183$ points): adaptive refinement resolves the low-field vortex-core switch ($\lvert H_c\rvert = 13.38\ \mathrm{mT}$, $\lvert M_r\rvert = 0.023$) while stepping at $50\ \mathrm{mT}$ on the high-field tails.
```

---

## 6. Reversal Control Techniques: Grains, Corner Spot & Spin Injection (`SlonczewskiSTT`)

Pinning all four `[100]` sweeps on the common $\pm 120\ \mathrm{mT}$ scale—**Clean (`pyr_x_auto`)**,
**Voronoi Grains (`pyr_x_grains`)**, **Corner `NucleationSpot` (`pyr_x_spot`)**, and **Spin
Injection (`pyr_x_stt`)**—demonstrates how strongly microstructural disorder, local corner defects,
and spin-polarized currents reshape switching in the exact same 3D pyramid:

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/11-analyze-techniques-compare.png
:alt: Control Room Analyze Studio 4-run overlay along [100] comparing Clean, Voronoi Grains, Corner NucleationSpot, and asymmetric Spin Injection STT loops
:align: center
:width: 100%

Four-technique comparison along `[100]` ($\pm 120\ \mathrm{mT}$): Voronoi grains cut $H_c$ by $48\%$ with Barkhausen shelves, a single corner spot cuts $H_c$ by $33\%$ with $-0.49\ \mathrm{mT}$ asymmetry, and CPP `SlonczewskiSTT` shifts the entire loop by $H_{\mathrm{eb}} = +7.40\ \mathrm{mT}$ while expanding $H_c^+$ to $+81.82\ \mathrm{mT}$.
```

### 6.1 Polycrystalline Voronoi grains (`pyr_x_grains`)

Applying `pyr.apply_realism(grains=fm.GrainsPreset(grain_size_m=35e-9, seed=1337, ms_std_rel=0.05, ku1_std_rel=0.10, axis_distribution="uniform_in_plane"))`
with $K_{u1} = 25\ \mathrm{kJ/m}^3$ breaks the pyramid into random in-plane crystallites. In the
single-run Analyze Studio view, notice the unmistakable **Barkhausen intermediate plateau** around
$\pm 25\text{--}30\ \mathrm{mT}$ where a domain wall momentarily pins between grains before
completing reversal. The Supervisor automatically responds with `22` rollbacks and `26` grows
(`78` points, `77/78` converged), resolving the multi-step switching knee down to $0.625\ \mathrm{mT}$.

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/12-analyze-grains-supervisor.png
:alt: Control Room Analyze Studio single-run view of pyr_x_grains showing polycrystalline Barkhausen switching shelf at Hc 22.96 mT alongside the Supervisor panel with 22 rollbacks and Decision Log
:align: center
:width: 100%

Voronoi polycrystalline pyramid (`pyr_x_grains`): random $35\ \mathrm{nm}$ grains reduce coercivity from $44.28\ \mathrm{mT}$ to $22.96\ \mathrm{mT}$ ($-48\%$) and produce a resolved Barkhausen step logged across $22$ Supervisor rollbacks.
```

### 6.2 Non-conservative Spin Injection (`pyr_x_stt`) and Supervisor preflight advisory

Inspecting `pyr_x_stt` in Analyze Studio highlights two signatures of spin-injection-assisted
hysteresis that never appear in conservative sweeps:

1. **Asymmetric loop shift and tilted remanence:** Under $J_z = +3.0\times 10^{11}\ \mathrm{A/m}^2$
   ($\hat{\mathbf{p}} = +\hat{\mathbf{x}}$, $P = 0.56$, $\Lambda = 1.5$, $\epsilon' = 0.25$,
   $t_F = 25\ \mathrm{nm}$), the negative branch switches at $H_c^- = -67.03\ \mathrm{mT}$ while
   the positive branch holds until $H_c^+ = +81.82\ \mathrm{mT}$ ($H_{\mathrm{eb}} = +7.40\ \mathrm{mT}$),
   and remanence becomes asymmetric ($M_r^+ = +0.8814$ vs. $M_r^- = -0.9106$).
2. **Transparent non-conservative Supervisor governance:** Look at the right-hand **Hysteresis
   Supervisor** panel in the screenshot below—it displays the **`Non-conservative (STT/SOT)`**
   badge and **`Preflight Advisory #1`**, explicitly documenting that Lyapunov energy monotonicity
   and variational saddle probes were disabled (`energy_lyapunov_enabled = False`) while adaptive
   field stepping and rollback stayed active (`65/65` converged, `11` rollbacks, `13` grows).

```{figure} /_static/images/tutorials/control-room-pyramid-hysteresis/13-analyze-stt-nonconservative.png
:alt: Control Room Analyze Studio single-run view of pyr_x_stt showing asymmetric Slonczewski spin-injection hysteresis loop (Hc+ +81.82 mT, Hc- -67.03 mT, Heb +7.40 mT) with Non-conservative (STT/SOT) badge and Preflight Advisory 1 in the Supervisor panel
:align: center
:width: 100%

Spin-injection-assisted FEM GPU hysteresis (`pyr_x_stt`, $65/65$ converged): the Supervisor automatically switches to `Non-conservative (STT/SOT)` mode, logs `Preflight Advisory #1` disabling Lyapunov energy checks, and resolves the asymmetric $+7.40\ \mathrm{mT}$ bias shift.
```

---

## 7. Interactive Results Explorer & Dual 3D FEM Cross-Section Inspector

Both interactive figures below load the exact verified RTX 4080 SUPER FEM GPU FP64 dataset from
all seven runs (`_static/data/pyramid-hysteresis-tutorial-data.json`), including nodal
magnetization slices interpolated directly from the `1,697` magnetic pyramid FEM nodes.

### 7.1 Interactive 3D multi-axis & multi-technique $M(H)$ loop explorer

Switch presets between **Multi-Axis 3D Shape (`[100]` / `[110]` / `[001]`)**, **Reversal
Techniques (`Clean` / `Grains` / `Corner Spot` / `Spin Injection STT`)**, **Supervisor `Off` vs.
`Auto`**, or **All 7 Runs**. Toggle individual curves, enable the **out-of-plane $m_z$ vortex-core
overlay** (try it on `pyr_x_stt` to see the $m_z = +0.066$ switching excursion!), hover any point
or Supervisor marker, and drag-zoom or scroll-zoom around any switching knee.

<div
  class="fm-doc-fig"
  data-fm-pyramid-hysteresis="loop-explorer"
  data-src="_static/data/pyramid-hysteresis-tutorial-data.json"
></div>

### 7.2 Synchronized energy decomposition, adaptive $\lvert \Delta H\rvert$ & dual 3D FEM cross-sections (`xy` base + `xz` triangle)

Select any of the seven runs and scrub the point slider (or click directly on the energy or
adaptive-step timeline) to inspect simultaneously:

1. **Micromagnetic energy balance** ($E_{\mathrm{tot}}$, structural $E_{\mathrm{ex}} + E_{\mathrm{demag}} + E_{\mathrm{ani}}$,
   and Zeeman $E_{\mathrm{Z}}$ in $\mathrm{aJ}$): observe the smooth structural energy barrier
   around switching and the large $155.16\ \mathrm{aJ}$ demagnetizing cost when forcing the pyramid
   out of plane along `[001]`.
2. **Adaptive field step $\lvert \Delta H_i\rvert$ and out-of-plane $m_z(i)$ trace:** watch the
   Supervisor shrink steps down to $0.625\ \mathrm{mT}$ ($0.94\ \mathrm{mT}$ for STT,
   $1.88\ \mathrm{mT}$ for `[001]`) at every switching cliff and expand up to $16\text{--}50\ \mathrm{mT}$
   on flat plateaus.
3. **Dual 3D FEM cross-sections rendered from real tetrahedral nodal data:**
   - **Basal horizontal slice ($xy$ at $z \approx 5\ \mathrm{nm}$):** square footprint showing leaf
     splay, corner nucleation in `pyr_x_spot`, polycrystalline domain ripple in `pyr_x_grains`, and
     vortex circulation during `[001]` / STT switching.
   - **Vertical pyramid slice ($xz$ at $y = 0$):** exact triangular cross-section showing flux
     closure along the $26.57^\circ$ slanted facets and out-of-plane core tilt near the apex.

<div
  class="fm-doc-fig"
  data-fm-pyramid-hysteresis="slice-inspector"
  data-src="_static/data/pyramid-hysteresis-tutorial-data.json"
></div>

---

## 8. Quantitative 7-Run Benchmark Table & Zero-Fallback FEM GPU Provenance

The table below summarizes all seven verified `NVIDIA GeForce RTX 4080 SUPER` FEM CUDA GPU FP64
executions on the identical `6,042`-node (`36,160`-tet, `48,825` $P_2$ demag DOF) shared-domain
mesh. Across all **481 accepted field points** plus **103 rollback trials**, persistent
`PersistentNativeFemSession` telemetry recorded **`fallback_count = 0`**,
**`hot_loop_compute_h2d_bytes = 0`**, **`hot_loop_compute_d2h_bytes = 0`**, and
**`hot_loop_compute_host_sync_count = 0`**.

| Run | Axis | Technique / Mode | Points (conv) | Wall [s] | $H_c^+$ / $H_c^-$ [$\mathrm{mT}$] | $\lvert H_c\rvert$ [$\mathrm{mT}$] | $H_{\mathrm{eb}}$ [$\mathrm{mT}$] | $M_r^+$ / $M_r^-$ | Area [$\mathrm{mT}$] | $\max\lvert m_z\rvert$ | Rollbacks / Grows | Lyapunov |
| --- | --- | --- | ---: | ---: | --- | ---: | ---: | --- | ---: | ---: | --- | --- |
| `pyr_x_off` | `[100]` | Clean, `supervisor="off"` | `49` (`48`) | `33.08` | `+44.45` / `-44.56` | `44.50` | `-0.055` | `+0.8820` / `-0.8820` | `156.14` | `0.0031` | `0` / `0` | — |
| `pyr_x_auto` | `[100]` | Clean, supervised | `53` (`51`) | `163.29` | `+44.28` / `-44.29` | `44.28` | `-0.004` | `+0.8820` / `-0.8820` | `153.33` | `0.0045` | `14` / `16` | `True` |
| `pyr_diag_auto` | `[110]` | Clean diagonal, supervised | `121` (`119`) | `140.78` | `+25.70` / `-25.70` | `25.70` | `+0.000` | `+0.6239` / `-0.6239` | `63.01` | `0.0054` | `22` / `26` | `True` |
| `pyr_z_auto` | `[001]` | Clean OOP ($\pm 700\ \mathrm{mT}$) | `183` (`180`) | `157.43` | `+13.43` / `-13.33` | `13.38` | `+0.048` | `+0.0233` / `-0.0236` | `10.97` | `0.9151` | `16` / `18` | `True` |
| `pyr_x_grains` | `[100]` | Voronoi grains ($35\ \mathrm{nm}$) | `78` (`77`) | `176.03` | `+22.96` / `-22.96` | `22.96` | `+0.000` | `+0.8293` / `-0.8293` | `78.41` | `0.0133` | `22` / `26` | `True` |
| `pyr_x_spot` | `[100]` | Corner `NucleationSpot` | `62` (`61`) | `179.40` | `+29.33` / `-30.31` | `29.82` | `-0.487` | `+0.8801` / `-0.8801` | `105.09` | `0.0129` | `18` / `20` | `True` |
| `pyr_x_stt` | `[100]` | `SlonczewskiSTT` ($300\ \mathrm{GA/m}^2$) | `65` (`65`) | `483.53` | `+81.82` / `-67.03` | `74.43` | `+7.396` | `+0.8814` / `-0.9106` | `259.12` | `0.0660` | `11` / `13` | `False` |

### Key engineering takeaways

1. **Conformal 3D FEM captures configurational anisotropy directly from geometry:** With zero
   intrinsic anisotropy ($K_{u1} = 0$), the shared-domain tetrahedral mesh cleanly separates
   `[100]`, `[110]`, and `[001]` reversal physics and matches the analytical geometric remanence
   ratio $M_r^{[110]} / M_r^{[100]} = 0.6239 / 0.8820 = 0.7074$ ($\cos 45^\circ = 0.7071$ to
   $0.04\%$).
2. **Use `exchange_mass` preconditioning + adaptive rollback for fast FEM GPU loops:** Combining
   `cuDSS` FP64 $P_2$ Cholesky reuse with `study.fem_bb_preconditioner("exchange_mass")` and
   `solver_escalation="off"` keeps per-point FEM minimization under $0.25\ \mathrm{s}$ while
   resolving sharp 3D switching cliffs to $0.625\ \mathrm{mT}$.
3. **Match the settle pipeline to conservative vs. driven physics:** Conservative sweeps (`Clean`,
   `Grains`, `NucleationSpot`, `[110]`, `[001]`) minimize energy rapidly via `MinimizeStep`
   (`projected_gradient_bb`); driven spin-injection sweeps (`SlonczewskiSTT`) balance non-zero
   conservative torque against $\boldsymbol{\tau}_{\mathrm{STT}}$ and therefore use
   `DynamicsSettleStep` with automatic non-conservative Supervisor gating (`Lyapunov = False`).

---

## 9. Reproducible Python Scripts

Every study in this tutorial is fully reproducible from canonical FullMag Python scripts placed in
the same folder as `permalloy-pyramid-200x200x50.stl`.

### 9.1 Multi-axis conservative sweeps (`[100]` `Off` / `Auto`, `[110]` diagonal, `[001]` out-of-plane)

Switch `orientation` (or `direction=(1.0, 1.0, 0.0)`), the field range (`±120 mT` in-plane vs.
`±700 mT` out-of-plane), and `supervisor` (`"off"` vs. explicit `fm.HysteresisSupervisor(...)`) to
reproduce `pyr_x_off`, `pyr_x_auto`, `pyr_diag_auto`, and `pyr_z_auto`:

```python
# %% 3D Permalloy pyramid FEM GPU hysteresis (multi-axis conservative sweep)
import fullmag as fm

nm = 1.0e-9

# 1. FEM CUDA GPU FP64 study with 80 nm open-boundary Poisson-Robin airbox
study = fm.study("pyr_x_auto")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(mode="auto", padding=(80.0 * nm, 80.0 * nm, 80.0 * nm))
study.universe.mesh(
    minimum_element_size=8.0 * nm,
    maximum_element_size=35.0 * nm,
    maximum_element_growth_rate=1.6,
    grading="geometric",
)

# 2. Import 200 x 200 x 50 nm square-based Permalloy pyramid (K_u1 = 0)
pyr = study.geometry(
    fm.ImportedGeometry(
        source="permalloy-pyramid-200x200x50.stl",
        name="Py_Pyramid",
        units="nm",
    ),
    name="Py_Pyramid",
)
pyr.Ms = 800.0e3
pyr.Aex = 13.0e-12
pyr.alpha = 0.02
pyr.m = fm.texture.uniform(1.0, 0.0, 0.0)
pyr.mesh(
    maximum_element_size=10.0 * nm,
    order=1,
    compute_quality=False,
    per_element_quality=False,
)

# 3. Interactions, cuDSS P2 demag strategy, and exchange-mass BB preconditioner
study.exchange()
study.demag(realization="poisson_robin")
study.fem_demag_solver(
    solver="CG",
    preconditioner="AMG",
    rtol=1.0e-9,
    max_iterations=500,
    gpu_strategy="auto",
)
study.fem_bb_preconditioner("exchange_mass")
study.build_domain_mesh()

# 4. Preconditioned PG-BB minimizer with overdamped LLG safety fallback
settle = fm.SettleTree(
    default=fm.MinimizeStep(
        method="projected_gradient_bb",
        torque_tolerance=300.0,
        energy_tolerance=1.0e-23,
        max_steps=1500,
        on_non_convergence="run_next_algorithm",
    ),
    branches=(
        fm.SettleBranch(
            when="non_converged",
            run=fm.RelaxStep(
                method="llg_overdamped",
                alpha=1.0,
                torque_tolerance=300.0,
                max_steps=600,
                timestep_s=2.0e-13,
                on_non_convergence="continue_with_warning",
            ),
        ),
    ),
)

# 5. Supervised major loop:
#    - [100] edge:     orientation=fm.FieldOrientation.preset("in_plane_x"), +/-120 mT, step 10 mT
#    - [110] diagonal: direction=(1.0, 1.0, 0.0), +/-120 mT, step 10 mT
#    - [001] apex OOP: orientation=fm.FieldOrientation.preset("oop_positive"), +/-700 mT, step 50 mT
#    - Baseline Off:   supervisor="off"
study.stages.add_hysteresis_sweep(
    field_min_mT=-120.0,
    field_max_mT=120.0,
    field_step_mT=10.0,
    orientation=fm.FieldOrientation.preset("in_plane_x"),
    measurement_axis=fm.MeasurementAxis.field_axis(),
    branch_mode="major_loop",
    initial_protocol="positive_saturation",
    settle_pipeline=settle,
    storage=fm.HysteresisStorage(magnetization="every_step"),
    supervisor=fm.HysteresisSupervisor(
        mode="custom",
        adaptive_step=fm.AdaptiveFieldStep(
            enable_shrink=True,
            enable_grow=True,
            rollback_depth=2,
            preserve_exact_fields_mT=(0.0,),
        ),
        solver_escalation="off",
        perturbation_probe=fm.SaddleProbe(
            policy="auto",
            angle_rad=0.02,
            include_low_k_modes=True,
            seed=1337,
        ),
        thermal_kick=fm.ThermalKickPolicy(policy="off"),
        budget=fm.SupervisorBudget(
            max_rollbacks_per_branch=24,
            max_probes_per_branch=12,
            max_points_per_branch=250,
        ),
    ),
)
```

### 9.2 Preflight microstructural realism: Voronoi grains and corner `NucleationSpot`

To reproduce `pyr_x_grains` (polycrystalline Barkhausen switching, $\lvert H_c\rvert = 22.96\ \mathrm{mT}$),
apply `fm.GrainsPreset` before `study.build_domain_mesh()`:

```python
# %% 3D Voronoi polycrystalline Permalloy pyramid (35 nm grains, random in-plane Ku1)
import fullmag as fm

nm = 1.0e-9
study = fm.study("pyr_x_grains")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(mode="auto", padding=(80.0 * nm, 80.0 * nm, 80.0 * nm))
study.universe.mesh(
    minimum_element_size=8.0 * nm,
    maximum_element_size=35.0 * nm,
    maximum_element_growth_rate=1.6,
    grading="geometric",
)

pyr = study.geometry(
    fm.ImportedGeometry(source="permalloy-pyramid-200x200x50.stl", name="Py_Pyramid", units="nm"),
    name="Py_Pyramid",
)
pyr.Ms = 800.0e3
pyr.Aex = 13.0e-12
pyr.Ku1 = 25.0e3
pyr.anisU = (1.0, 0.0, 0.0)
pyr.alpha = 0.02
pyr.m = fm.texture.uniform(1.0, 0.0, 0.0)
pyr.mesh(maximum_element_size=10.0 * nm, order=1, compute_quality=False, per_element_quality=False)

pyr.apply_realism(
    grains=fm.GrainsPreset(
        grain_size_m=35.0 * nm,
        seed=1337,
        ms_std_rel=0.05,
        ku1_std_rel=0.10,
        axis_distribution="uniform_in_plane",
    )
)

study.exchange()
study.demag(realization="poisson_robin")
study.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1.0e-9, max_iterations=500, gpu_strategy="auto")
study.fem_bb_preconditioner("exchange_mass")
study.build_domain_mesh()

study.stages.add_hysteresis_sweep(
    field_min_mT=-120.0,
    field_max_mT=120.0,
    field_step_mT=10.0,
    orientation=fm.FieldOrientation.preset("in_plane_x"),
    measurement_axis=fm.MeasurementAxis.field_axis(),
    branch_mode="major_loop",
    initial_protocol="positive_saturation",
    storage=fm.HysteresisStorage(magnetization="every_step"),
    supervisor=fm.HysteresisSupervisor(
        mode="custom",
        adaptive_step=fm.AdaptiveFieldStep(enable_shrink=True, enable_grow=True, rollback_depth=2, preserve_exact_fields_mT=(0.0,)),
        solver_escalation="off",
        perturbation_probe=fm.SaddleProbe(policy="auto", angle_rad=0.02, include_low_k_modes=True, seed=1337),
        thermal_kick=fm.ThermalKickPolicy(policy="off"),
    ),
)
```

To reproduce `pyr_x_spot` (single-corner exchange softening, $\lvert H_c\rvert = 29.82\ \mathrm{mT}$,
$H_{\mathrm{eb}} = -0.49\ \mathrm{mT}$), replace the Voronoi preset with a localized
`fm.NucleationSpot`:

```python
# %% Localized basal-corner NucleationSpot on the 200 x 200 x 50 nm Permalloy pyramid
import fullmag as fm

nm = 1.0e-9
study = fm.study("pyr_x_spot")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(mode="auto", padding=(80.0 * nm, 80.0 * nm, 80.0 * nm))
study.universe.mesh(
    minimum_element_size=8.0 * nm,
    maximum_element_size=35.0 * nm,
    maximum_element_growth_rate=1.6,
    grading="geometric",
)

pyr = study.geometry(
    fm.ImportedGeometry(source="permalloy-pyramid-200x200x50.stl", name="Py_Pyramid", units="nm"),
    name="Py_Pyramid",
)
pyr.Ms = 800.0e3
pyr.Aex = 13.0e-12
pyr.alpha = 0.02
pyr.m = fm.texture.uniform(1.0, 0.0, 0.0)
pyr.mesh(maximum_element_size=10.0 * nm, order=1, compute_quality=False, per_element_quality=False)

pyr.apply_realism(
    nucleation_spot=fm.NucleationSpot(
        position_frac=(0.15, 0.15, 0.15),
        radius_m=35.0 * nm,
        parameter="auto",
        scale=0.55,
    )
)

study.exchange()
study.demag(realization="poisson_robin")
study.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1.0e-9, max_iterations=500, gpu_strategy="auto")
study.fem_bb_preconditioner("exchange_mass")
study.build_domain_mesh()

study.stages.add_hysteresis_sweep(
    field_min_mT=-120.0,
    field_max_mT=120.0,
    field_step_mT=10.0,
    orientation=fm.FieldOrientation.preset("in_plane_x"),
    measurement_axis=fm.MeasurementAxis.field_axis(),
    branch_mode="major_loop",
    initial_protocol="positive_saturation",
    storage=fm.HysteresisStorage(magnetization="every_step"),
    supervisor=fm.HysteresisSupervisor(
        mode="custom",
        adaptive_step=fm.AdaptiveFieldStep(enable_shrink=True, enable_grow=True, rollback_depth=2, preserve_exact_fields_mT=(0.0,)),
        solver_escalation="off",
        perturbation_probe=fm.SaddleProbe(policy="auto", angle_rad=0.02, include_low_k_modes=True, seed=1337),
        thermal_kick=fm.ThermalKickPolicy(policy="off"),
    ),
)
```

### 9.3 Non-conservative Spin Injection (`SlonczewskiSTT` + `DynamicsSettleStep`)

To reproduce `pyr_x_stt` ($H_c^+ = +81.82\ \mathrm{mT}$, $H_c^- = -67.03\ \mathrm{mT}$,
$H_{\mathrm{eb}} = +7.40\ \mathrm{mT}$, $65/65$ converged), attach `fm.SlonczewskiSTT`, replace
`MinimizeStep` with `fm.DynamicsSettleStep`, and let `HysteresisSupervisor` enter non-conservative
mode automatically:

```python
# %% Non-conservative FEM GPU pyramid hysteresis under Slonczewski spin injection
import fullmag as fm

nm = 1.0e-9
study = fm.study("pyr_x_stt")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(mode="auto", padding=(80.0 * nm, 80.0 * nm, 80.0 * nm))
study.universe.mesh(
    minimum_element_size=8.0 * nm,
    maximum_element_size=35.0 * nm,
    maximum_element_growth_rate=1.6,
    grading="geometric",
)

pyr = study.geometry(
    fm.ImportedGeometry(source="permalloy-pyramid-200x200x50.stl", name="Py_Pyramid", units="nm"),
    name="Py_Pyramid",
)
pyr.Ms = 800.0e3
pyr.Aex = 13.0e-12
pyr.alpha = 0.35
pyr.m = fm.texture.uniform(1.0, 0.0, 0.0)
pyr.mesh(
    maximum_element_size=10.0 * nm,
    order=1,
    compute_quality=False,
    per_element_quality=False,
)

study.exchange()
study.demag(realization="poisson_robin")
study.fem_demag_solver(
    solver="CG",
    preconditioner="AMG",
    rtol=1.0e-9,
    max_iterations=500,
    gpu_strategy="auto",
)
study.solver(integrator="rk45", dt_initial=1.0e-12, dt_max=5.0e-12, max_err=1.0e-4)

# Steady vertical CPP spin injection along +z with polarizer along +x
study.spin_torque(
    fm.SlonczewskiSTT(
        current_density=(0.0, 0.0, 3.0e11),
        spin_polarization=(1.0, 0.0, 0.0),
        degree=0.56,
        lambda_asymmetry=1.5,
        epsilon_prime=0.25,
        free_layer_thickness_m=25.0 * nm,
        id="pyramid_cpp_spin_injection",
        target=fm.RegionRef("Py_Pyramid"),
        stack_normal=(0.0, 0.0, 1.0),
    )
)
study.build_domain_mesh()

# Driven spin-torque states balance |m x H_eff| = |tau_STT| != 0 -> use DynamicsSettleStep
settle = fm.SettlePipeline(
    [
        fm.DynamicsSettleStep(
            method="heun_dynamics_settle",
            damping=0.35,
            max_steps=450,
            max_physical_time_s=0.75e-9,
            on_non_convergence="continue_with_warning",
        ),
    ]
)

study.stages.add_hysteresis_sweep(
    field_min_mT=-120.0,
    field_max_mT=120.0,
    field_step_mT=15.0,
    orientation=fm.FieldOrientation.preset("in_plane_x"),
    measurement_axis=fm.MeasurementAxis.field_axis(),
    branch_mode="major_loop",
    initial_protocol="positive_saturation",
    settle_pipeline=settle,
    storage=fm.HysteresisStorage(magnetization="every_step"),
    supervisor=fm.HysteresisSupervisor(
        mode="custom",
        adaptive_step=fm.AdaptiveFieldStep(
            enable_shrink=True,
            enable_grow=True,
            rollback_depth=2,
            preserve_exact_fields_mT=(0.0,),
        ),
        solver_escalation="off",
        perturbation_probe=fm.SaddleProbe(policy="off"),
        thermal_kick=fm.ThermalKickPolicy(policy="off"),
        budget=fm.SupervisorBudget(
            max_rollbacks_per_branch=10,
            max_probes_per_branch=0,
            max_points_per_branch=120,
        ),
    ),
)
```

---

## 10. References and Further Reading

1. R. P. Cowburn, *Property variation with shape in magnetic nanoelements*, J. Phys. D: Appl.
   Phys. **33**, R1–R16 (2000). [DOI](https://doi.org/10.1088/0022-3727/33/1/201)
2. R. Hertel, *Micromagnetic simulations of magnetostatically coupled Nickel nanowires* and 3D
   finite-element micromagnetics, J. Appl. Phys. **90**, 5752 (2001).
   [DOI](https://doi.org/10.1063/1.1412275)
3. J. C. Slonczewski, *Current-driven excitation of magnetic multilayers*, J. Magn. Magn. Mater.
   **159**, L1–L7 (1996). [DOI](https://doi.org/10.1016/0304-8853(96)00062-5)
4. G. Bertotti, *Hysteresis in Magnetism*, Academic Press, San Diego (1998).
5. W. F. Brown, Jr., *Micromagnetics*, Interscience Publishers, New York (1963).

**Related FullMag documentation:**

- {doc}`control-room-pbc-hysteresis-supervisor` — companion infinite 2D-PBC thin-film tutorial
  demonstrating zero-torque saddle lock-in and $T = 0$ variational saddle escape on FDM GPU.
- {doc}`control-room-permalloy-pyramid-fem-mesh` — focused walkthrough comparing coarse vs. fine
  shared-domain tetrahedral meshes on a Permalloy pyramid STL.
- {doc}`/python-api/studies/hysteresis` — full `Hysteresis`, `SettleTree`, `DynamicsSettleStep`,
  `HysteresisSupervisor`, `GrainsPreset`, and `NucleationSpot` Python API and ProblemIR reference.
- {doc}`/python-api/interactions/spin-transfer-torque` — `SlonczewskiSTT`, `ZhangLiSTT`, and
  `TimeExpression` authoring contract.
- {doc}`/frontend/inspectors/studies-and-stages` — Control Room stage authoring and interactive
  re-execution.
- {doc}`/frontend/visualization/charts-and-playback` — Analyze Studio multi-run loop comparison,
  Supervisor decision log inspection, and 3D snapshot replay.
- {ref}`numerical-methods-performance-fem-gpu-kernels` — FEM GPU `exchange_mass` Barzilai–Borwein
  preconditioning and device-resident short-range kernels.
- {ref}`numerical-methods-performance-fem-gpu-demag` — guarded `cuDSS` FP64 direct Cholesky and
  open-boundary FEM demagnetization.
