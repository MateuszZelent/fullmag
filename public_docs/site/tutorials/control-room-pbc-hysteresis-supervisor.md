---
title: Infinite 2D-PBC Thin-Film Hysteresis with Supervisor (FDM GPU)
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-control-room-pbc-hysteresis-supervisor)=
# Infinite 2D-PBC Thin-Film Hysteresis with Supervisor (FDM GPU)

Simulating magnetization reversal in an infinitely extended thin film with 2D periodic boundary
conditions (PBC) exposes one of the most common failure modes in computational micromagnetics:
**artificial zero-torque saddle lock-in**. Without lateral edges or material disorder, a uniformly
magnetized film swept exactly along its easy or hard uniaxial anisotropy axis experiences zero
cross-product torque $\mathbf{m} \times \mathbf{H}_{\mathrm{eff}} = \mathbf{0}$ even after the
state becomes energetically unstable. An unsupervised energy minimizer or overdamped LLG sweep
freezes at $m_{\parallel} = +1$ all the way to $-160\ \mathrm{mT}$, producing a completely flat
non-switching loop ($H_c = \text{undefined}$, loop area $0\ \mathrm{mT}$).

This tutorial walks step by step through authoring, running, and analyzing six GPU-accelerated
2D-PBC hysteresis studies of a uniaxial thin film ($\mu_0 H_K = 100.0\ \mathrm{mT}$) across both
the **easy axis** ($\mathbf{H} \parallel \hat{\mathbf{x}}$) and the **hard axis**
($\mathbf{H} \parallel \hat{\mathbf{y}}$), comparing three `HysteresisSupervisor` control modes:

1. **`supervisor="off"`** — baseline unsupervised sweep demonstrating exact saddle lock-in on both
   axes.
2. **`supervisor="auto"`** — online adaptive field stepping, bounded ring-buffer rollback,
   a $T = 0$ stability test of suspected saddles (smallest eigenvalue of the energy Hessian) with
   descent along the unstable mode, recovering both the sharp
   Stoner–Wohlfarth easy-axis switch and the reversible linear hard-axis slope $m_y = H_y / H_K$
   without mutating the sample Hamiltonian.
3. **`supervisor="pbc_realistic"`** — preflight Voronoi polycrystalline disorder (`25 nm` grains,
   $\sigma_{M_s} = 3\%$, $\sigma_{K_{u1}} = 5\%$, $5^\circ$ easy-axis dispersion cone) combined
   with online supervision to model realistic nucleation softening and grain-to-grain ripple.

Every curve, energy decomposition, decision-log event, 2D spatial texture snapshot, and Control
Room analysis screenshot in this guide comes from verified `NVIDIA GeForce RTX 4080 SUPER` FDM
CUDA FP64 executions (`fallback_count = 0`, zero hot-loop host-device transfers, zero backend
rebuilds across sweep points). An explicit GPU request never falls back silently to CPU; if CUDA
is unavailable, the requested GPU study stops. To run on CPU instead, select CPU when creating the
study (the GPU wall times reported below will not apply). See {doc}`/getting-started/installation`
and {doc}`/getting-started/choosing-a-solver` for setup and execution-lane details.

| Study parameter | Value | Physical / numerical role |
| --- | --- | --- |
| Solver & precision | **FDM · GPU (CUDA) · Double (`f64`)** | Persistent `cuFFT` demag session, zero per-step GPU allocations |
| Periodic unit cell | $L_x \times L_y \times d = 160 \times 160 \times 5\ \mathrm{nm}^3$ | Thin-film periodic cell ($V = 1.28 \times 10^{-22}\ \mathrm{m}^3$) |
| Structured grid | $40 \times 40 \times 1$ cells ($\Delta x = \Delta y = 4\ \mathrm{nm}$, $\Delta z = 5\ \mathrm{nm}$) | Lateral cell size $< l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$ ($\Delta / l_{\mathrm{ex}} = 0.70$) |
| Material parameters | $M_s = 800\ \mathrm{kA/m}$, $A_{\mathrm{ex}} = 13\ \mathrm{pJ/m}$, $\alpha = 0.5$ | Standard thin-film ferromagnet ($l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$) |
| Uniaxial anisotropy | $K_{u1} = 40\ \mathrm{kJ/m}^3$, easy axis $\hat{\mathbf{u}}_K = +\hat{\mathbf{x}}$ | Exact anisotropy field $\mu_0 H_K = 2 K_{u1} / M_s = 100.0\ \mathrm{mT}$ |
| Boundary conditions | 2D PBC ($\pm X, \pm Y$ periodic, $\pm Z$ open), `truncated_images=(8, 8, 0)` | Approximates an infinite thin film with flat in-plane demagnetization |
| Field sweep schedule | Major loop $\pm 160\ \mathrm{mT}$, base step $\Delta B = 10\ \mathrm{mT}$, `positive_saturation` | Easy axis `in_plane_x` ($+\hat{\mathbf{x}}$) and hard axis `in_plane_y` ($+\hat{\mathbf{y}}$) |
| Per-point settle tree | `MinimizeStep(projected_gradient_bb, tolT=50 A/m, tolE=1e-28 J)` $\to$ `RelaxStep(llg_overdamped, alpha=1.0)` | Torque-controlled convergence even on soft hard-axis curvature |
| Control modes tested | `supervisor="off"`, `"auto"`, `"pbc_realistic"` | Unsupervised lock-in vs. $T = 0$ variational escape vs. Voronoi grains |
| Snapshot policy | `HysteresisStorage(magnetization="every_step")` | Saves full 2D magnetization texture at every accepted field step |

---

## 1. Physical Model: Stoner–Wohlfarth Saddles in 2D-PBC Films

### 1.1 Free-energy landscape and exact analytical benchmarks

In a laterally infinite thin film with 2D periodic boundary conditions along $x$ and $y$, strong
out-of-plane demagnetization ($\mu_0 M_s = 1.0053\ \mathrm{T} \gg \mu_0 H_K = 100.0\ \mathrm{mT}$)
confines the equilibrium magnetization to the film plane ($\mathbf{m} = (\cos\theta, \sin\theta, 0)$).
For a uniform coherent state under an in-plane applied field $\mu_0 \mathbf{H} = \mu_0 H (\cos\psi, \sin\psi, 0)$,
the Stoner–Wohlfarth free energy of the unit cell volume $V = L_x L_y d$ is:

```{math}
:label: eq-pbc-hysteresis-sw-energy
E(\theta; H, \psi) = -K_{u1} V \cos^2\theta - \mu_0 M_s V H \cos(\theta - \psi) + E_{\mathrm{demag}}^{\mathrm{in\text{-}plane}},
```

with anisotropy energy scale $K_{u1} V = 5.12\ \mathrm{aJ}$, Zeeman scale at $160\ \mathrm{mT}$ of
$\mu_0 M_s V H = 16.384\ \mathrm{aJ}$, and exact anisotropy switching field:

```{math}
:label: eq-pbc-hysteresis-hk
\mu_0 H_K = \frac{2 K_{u1}}{M_s} = \frac{2 \times 40\times 10^3\ \mathrm{J/m}^3}{800\times 10^3\ \mathrm{A/m}} = 0.1000\ \mathrm{T} = 100.0\ \mathrm{mT}.
```

With `demag="truncated_images"` and macro-image copies `(8, 8, 0)`, the residual in-plane
demagnetizing energy is small and isotropic in the $xy$-plane
($E_{\mathrm{demag}}^{\mathrm{in\text{-}plane}} = 0.0426\ \mathrm{aJ} \approx 0.83\%$ of $|E_{\mathrm{ani}}|$),
so the in-plane anisotropy field remains $\mu_0 H_K = 100.0\ \mathrm{mT}$ to four significant
digits. Differentiating {eq}`eq-pbc-hysteresis-sw-energy` yields the torque and local curvature:

```{math}
:label: eq-pbc-hysteresis-derivatives
\frac{\partial E}{\partial \theta} = K_{u1} V \sin(2\theta) + \mu_0 M_s V H \sin(\theta - \psi),
\qquad
\frac{\partial^2 E}{\partial \theta^2} = 2 K_{u1} V \cos(2\theta) + \mu_0 M_s V H \cos(\theta - \psi).
```

This yields two clean analytical limiting cases:

- **Easy axis ($\psi = 0^\circ$, $\mathbf{H} \parallel +\hat{\mathbf{x}}$):**
  The state $\theta = 0$ ($\mathbf{m} = +\hat{\mathbf{x}}$) is a local minimum for $H > -H_K$,
  has zero torque $\partial E / \partial \theta = 0$ for *all* $H$, and flips its curvature to
  $\partial^2 E / \partial \theta^2 = 2 K_{u1} V (1 + H / H_K) < 0$ for $H < -H_K$. Ideal $T = 0$
  switching is a rectangular loop with:

  $$H_c^{\pm} = \pm 100.0\ \mathrm{mT}, \qquad M_r^{\pm} = \pm 1.000, \qquad A_{\mathrm{loop}} = 4 \mu_0 H_K = 400.0\ \mathrm{mT}.$$

- **Hard axis ($\psi = 90^\circ$, $\mathbf{H} \parallel +\hat{\mathbf{y}}$):**
  Starting from positive saturation $\theta = \pi/2$ ($\mathbf{m} = +\hat{\mathbf{y}}$), the
  saturated state is stable only for $H \ge H_K$, where
  $\partial^2 E / \partial \theta^2 = 2 K_{u1} V (H/H_K - 1) \ge 0$. As soon as the field drops
  below $+H_K$ ($|H| < H_K$), $\theta = \pi/2$ remains a **zero-torque stationary point**
  ($\partial E / \partial \theta = 0$) whose curvature turns strictly negative
  ($\partial^2 E / \partial \theta^2 < 0$): a **pitchfork bifurcation**. The true minimum rotates
  smoothly toward the easy axis, producing an anhysteretic, reversible linear response:

  $$m_y(H_y) = \operatorname{clip}\!\left(\frac{H_y}{H_K},\; -1,\; +1\right), \qquad H_c = 0\ \mathrm{mT}, \qquad M_r = 0, \qquad A_{\mathrm{loop}} = 0\ \mathrm{mT}.$$

### 1.2 Why unsupervised 2D-PBC sweeps freeze — and how the Supervisor escapes

Because a 2D-PBC uniform grid has no sample edges to nucleate boundary curls and no built-in
transverse field bias, floating-point symmetry preserves $\mathbf{m} \times \mathbf{H}_{\mathrm{eff}} = \mathbf{0}$
on **both** axes whenever $\mathbf{m}$ starts parallel to $\mathbf{H}$:

1. **Easy-axis anti-aligned saddle ($|H_x| > H_K$, $\mathbf{m} \cdot \hat{\mathbf{H}} \approx -1$):**
   The field opposes $\mathbf{m}$, yet $\mathbf{m} \times \mathbf{H} = \mathbf{0}$.
2. **Hard-axis unloading saddle ($|H_y| < H_K$, $\mathbf{m} \cdot \hat{\mathbf{H}} \approx +1$):**
   The field is still co-aligned with $\mathbf{m}$, yet unloading below $H_K$ makes $\theta = \pi/2$
   unstable against rotation toward $\pm\hat{\mathbf{x}}$. FullMag's Supervisor detects both cases
   automatically (Detector 4a for anti-aligned saddles and Detector 4b for co-aligned uniaxial
   hard-axis unloading saddles).

When a saddle is suspected, `supervisor="auto"` first tests whether the state is a minimum at all.
On single-grid FP64 FDM (CPU and GPU) it computes the **smallest eigenvalue $\lambda_{\min}$ of the
energy Hessian** for rotations of $\mathbf{m}$ at fixed $|\mathbf{m}| = 1$:

$$\lambda_{\min} = H_K - |H| \quad \text{(easy axis, anti-aligned)}, \qquad
\lambda_{\min} = |H| - H_K \quad \text{(hard axis, aligned)}.$$

- **$\lambda_{\min} > 0$:** the state is a local minimum. It is kept and logged as
  `minimum_certified`. No perturbation and no thermal kick is applied.
- **$\lambda_{\min} \le 0$, Stage A (descent along the unstable mode + $T = 0$ re-settle):** the
  magnetization is rotated along the eigenvector of $\lambda_{\min}$ to the first energy minimum on
  that path and settled again.
- **Stage B (lane-gated thermal kick + $T = 0$ quench):** only if $\lambda_{\min} \le 0$ and Stage A
  found no lower state, the supervisor runs a short stochastic Brown-field kick
  ($T_{\mathrm{kick}} = 150\ \mathrm{K}$ for $50\ \mathrm{ps}$) followed by a strict $T = 0$ quench.

A new state is accepted **only** if its energy is strictly lower; otherwise the exact pre-probe
magnetization $\mathbf{m}_{\mathrm{base}}$ is restored from the device-resident ring buffer.

The coherent $k = 0$ mode goes unstable first on this cell. At $L = 160\ \mathrm{nm}$ the lowest
nonzero wavevector $k_1 = 2\pi / L$ carries an exchange penalty of

$$\mu_0 H_{\mathrm{ex}}(k_1) = \frac{2 A_{\mathrm{ex}}}{M_s} \left(\frac{2\pi}{L}\right)^2 \approx 50.1\ \mathrm{mT},$$

so non-uniform modes become unstable only about $50\ \mathrm{mT}$ past $H_K$. On larger cells this gap
closes and the lowest mode can be non-uniform.

FEM, FP32 and multilayer FDM have no $\lambda_{\min}$ test. There the supervisor applies a small
random and periodic tilt ($\theta_{\mathrm{probe}} = 0.02\ \mathrm{rad}$) to search for a lower state.
If it finds none it logs `no_escape_found`, which is not a certificate.

```{admonition} Numerical convergence note: energy tolerance on nanoscale cells
:class: tip

On a $160 \times 160 \times 5\ \mathrm{nm}$ cell, the entire anisotropy energy is only
$K_{u1} V = 5.12\ \mathrm{aJ} = 5.12 \times 10^{-18}\ \mathrm{J}$. With the default
`MinimizeStep(energy_tolerance=1e-20)`, a relative energy change of $0.2\%$ per step is enough to
halt Barzilai–Borwein early (`reason=Energy`) while residual torque still exceeds $300\ \mathrm{A/m}$
along the shallow hard-axis curve—inflating apparent hard-axis loop area to $\sim 69\ \mathrm{mT}$.
Tightening `energy_tolerance=1e-28` ($\approx 2 \times 10^{-11} K_{u1} V$) ensures the minimizer
stops strictly on the torque criterion (`torque_tolerance=50.0 A/m`), collapsing the hard-axis
hysteresis area by $300\times$ down to $0.228\ \mathrm{mT}$.
```

### 1.3 Interactive Stoner–Wohlfarth free-energy landscape

Use the interactive figure below to explore how stable minima (green dots,
$\partial^2 E / \partial \theta^2 > 0$) turn into zero-torque saddles (red crosses,
$\partial E / \partial \theta = 0$, $\partial^2 E / \partial \theta^2 < 0$) on both the easy axis
and the hard axis. Click the preset buttons (`Easy Saddle`, `Hard Saddle`, `Oblique 45°`) or drag
the applied field $\mu_0 H$ and field angle $\psi$ sliders.

<div class="fm-doc-fig" data-fm-hysteresis="sw-landscape"></div>

---

## 2. Create the FDM GPU Double-Precision Study in Control Room

1. Open FullMag Control Room and click **FDM simulation** in the Start Screen quick-start panel.
2. In the **New simulation** dialog:
   - Set **Simulation name** to `PBC Uniaxial Film Hysteresis`.
   - Confirm **Discretization** is **FDM**, **Floating-point precision** is **Double (`f64`)**,
     **Execution device** is **GPU (CUDA)**, and **CUDA GPU selection** is **Auto (Smart)**.
   - Click **Create simulation**.

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/01-new-simulation.png
:alt: Control Room New simulation dialog configured for PBC Uniaxial Film Hysteresis with FDM discretization, Double (f64) precision, and GPU (CUDA) Smart Auto selection
:align: center
:width: 100%

Creating the FDM GPU FP64 study in Control Room. Double precision is required for the supervisor's
Stage B thermal-kick qualification and eliminates FP32 energy-difference roundoff during variational
saddle probes.
```

---

## 3. Build the Periodic Unit-Cell Box and Uniaxial Material

### 3.1 Add the `160 × 160 × 5 nm` thin-film unit cell

1. Open the **Geometry** ribbon tab and click **Box**.
2. In the right-hand **Geometry** inspector:
   - Rename the object to `PBC_Film`.
   - Set **Size X** = `160 nm`, **Size Y** = `160 nm`, **Size Z** = `5 nm`
     (computed volume `128000 nm³`), centered at `(0, 0, 0)`.
   - Click **Fit view** in the 3D viewport toolbar to frame the film slab.

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/02-geometry-box.png
:alt: Control Room Geometry inspector for PBC_Film showing a 160 by 160 by 5 nm box (volume 128000 nm^3) rendered in the 3D WebGL viewport
:align: center
:width: 100%

The `160 × 160 × 5 nm` periodic unit cell (`PBC_Film`) in the 3D WebGL viewport.
```

### 3.2 Assign Permalloy-like stiffness with exact `100.0 mT` uniaxial anisotropy

1. In the **Model** explorer, select **Objects → PBC_Film → Material**.
2. Enter the material parameters:
   - **Saturation magnetization ($M_s$):** `800 kA/m` (Control Room displays the derived readout
     `μ0 Ms: 1.0053 T`).
   - **Exchange stiffness ($A_{\mathrm{ex}}$):** `13 pJ/m` (`lex: 5.69 nm`).
   - **Gilbert damping ($\alpha$):** `0.5`.
3. Under **Magnetocrystalline Anisotropy**:
   - Check **Enable uniaxial anisotropy**.
   - Set **First-order uniaxial anisotropy ($K_{u1}$):** `40 kJ/m³` (`Uniform`).
   - Set **Uniaxial symmetry axis** to $\hat{\mathbf{u}} = (1, 0, 0)$ (along $+\hat{\mathbf{x}}$).
   - Verify the live derived readout:
     **`Anisotropy field (Bk = 2·(Ku1 + 2·Ku2)/Ms): 0.1 T (100.0 mT)`**, classified as **Easy axis**.
4. Select **Objects → PBC_Film → Magnetic State** and set a uniform initial texture along
   $+\hat{\mathbf{x}}$ `(1, 0, 0)` (the hysteresis stage's `positive_saturation` protocol also
   saturates along the chosen sweep axis before the descending branch).

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/03-material-uniaxial.png
:alt: Control Room Material inspector for PBC_Film displaying Ms 800 kA/m, Aex 13 pJ/m (lex 5.69 nm), alpha 0.5, and Uniaxial anisotropy Ku1 40 kJ/m^3 along (1, 0, 0) with derived Bk = 0.1 T (100.0 mT)
:align: center
:width: 100%

Material and uniaxial anisotropy configuration for `PBC_Film`. The live anisotropy readout confirms
the exact analytical Stoner–Wohlfarth switching field $\mu_0 H_K = 100.0\ \mathrm{mT}$.
```

---

## 4. Configure 2D Periodic Boundary Conditions, Physics, and FDM Grid

### 4.1 Enable 2D PBC with truncated periodic demag images

1. In the **Model** explorer, open **Universe → Boundary Faces**.
2. Under **Exterior Faces**, toggle **±X Periodic** = **ON**, **±Y Periodic** = **ON**, and keep
   **±Z Periodic** = **OFF** (the film is infinite in-plane and $5\ \mathrm{nm}$ thick out of plane).
3. Under **Periodic demagnetization kernel**, choose **Truncated periodic images** and set
   **Macro-image count** to `X = 8`, `Y = 8`, `Z = 0`.
4. Confirm in **Global Physics** and **Objects → PBC_Film → Physics** that **Demagnetization
   (stray field)**, **Symmetric exchange**, and **Uniaxial anisotropy** are enabled.

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/04-pbc-2d-periodic.png
:alt: Control Room Universe Boundary Faces inspector showing +/-X and +/-Y Periodic enabled, +/-Z open, and Periodic demagnetization kernel set to Truncated periodic images with macro-image count X=8, Y=8, Z=0
:align: center
:width: 100%

2D periodic boundary conditions along $\pm X$ and $\pm Y$ with `(8, 8, 0)` truncated periodic
Newell demagnetizing images.
```

### 4.2 Discretize the unit cell (`40 × 40 × 1`, $\Delta / l_{\mathrm{ex}} = 0.70$)

1. Select **Mesh** in the **Model** explorer.
2. In **Discretization & Mesh**, set the FDM cell size to `dx = 4 nm`, `dy = 4 nm`, `dz = 5 nm`.
3. Verify the live diagnostics before clicking **Apply Grid Sizing**:
   - **Estimated grid:** `40 × 40 × 1` (`1600` magnetic cells).
   - **Cell:** `4 × 4 × 5 nm`.
   - **Max $\Delta / l_{\mathrm{ex}}$:** `0.70` (safely below $1.0$ to resolve lateral exchange and
     grain-boundary domain ripple in `PBC Realistic` mode).

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/05-fdm-grid.png
:alt: Control Room Mesh inspector showing Estimated grid 40 x 40 x 1, Cell 4 x 4 x 5 nm, and Max delta / l_ex = 0.70 ready to apply
:align: center
:width: 100%

Structured FDM grid sizing confirming $40 \times 40 \times 1$ cells with lateral discretization
$\Delta / l_{\mathrm{ex}} = 0.70$.
```

---

## 5. Author the Hysteresis Stage and Supervisor Modes

1. Open the **Study** ribbon tab and click **Hysteresis** to append a quasistatic hysteresis stage
   (`hysteresis-1`).
2. In the right-hand **hysteresis stage** inspector (`Authoring` tab):
   - **Field Orientation & Measurement Axis:** choose **Field axis preset** = **`In-plane +x`**
     for the easy-axis study (leave **Constant bias field (mT)** empty so exact symmetry is tested,
     and keep **Measurement axis** = **Along applied field**).
   - **Field Schedule, Saturation & Windows:** choose **Uniform field bounds**, set
     **Min field** = `-160 mT`, **Max field** = `160 mT`, **Field step** = `10 mT`,
     **Initial protocol** = `Positive saturation`, and **Branch mode** = `Major loop`.
   - **Snapshot Storage Policy:** set magnetization snapshots to **Every field point**.
   - **Supervisor & Nucleation Control:** select the desired **Control mode**:
     - **`Off`** — disables online adaptive stepping, rollback, and saddle probes (reproducing the
       naive PBC saddle lock-in).
     - **`Auto`** — enables adaptive step + rollback (`depth 2`), in-place `PG-BB → LLG` solver
       escalation, the $\lambda_{\min}$ stability test with Stage A descent, and lane-gated Stage B
       thermal kick + $T = 0$ quench while keeping Voronoi grains and nucleation spots in `Advise` mode (Hamiltonian
       untouched).
     - **`PBC Realistic`** — keeps all online supervision controls active and switches **Consider
       Voronoi grains** to **`Preflight Auto (PBC)`**, automatically applying reproducible
       polycrystalline disorder before the sweep begins.

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/06-hysteresis-stage-easy-auto.png
:alt: Control Room hysteresis stage inspector configured for the easy axis (In-plane +x) with Control mode Auto and all four online supervision policies enabled
:align: center
:width: 100%

Easy-axis hysteresis stage (`In-plane +x`) configured with `Supervisor & Nucleation Control` set
to **`Auto`**. Notice that `Consider Voronoi grains` remains in `Advise` mode so the ideal uniform
Hamiltonian is never mutated silently.
```

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/07-hysteresis-stage-pbc-realistic.png
:alt: Control Room hysteresis stage inspector with Control mode switched to PBC Realistic, activating Preflight Auto (PBC) Voronoi grains alongside adaptive stepping, rollback, and saddle probes
:align: center
:width: 100%

Switching **Control mode** to **`PBC Realistic`** promotes **Consider Voronoi grains** to
**`Preflight Auto (PBC)`**, applying a deterministic polycrystalline microstructure once before the
sweep starts so nucleation occurs physically without mid-loop Hamiltonian drift.
```

To configure the **hard-axis** study, change only **Field axis preset** from `In-plane +x` to
**`In-plane +y`** (perpendicular to the easy axis $\hat{\mathbf{u}}_K = +\hat{\mathbf{x}}$), keeping
the identical `-160..160 mT` schedule and comparing `Off`, `Auto`, and `PBC Realistic`.

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/08-hysteresis-stage-hard-auto.png
:alt: Control Room hysteresis stage inspector switched to Field axis preset In-plane +y for the hard-axis sweep with Control mode Auto
:align: center
:width: 100%

Hard-axis hysteresis stage (`In-plane +y`, perpendicular to $\hat{\mathbf{u}}_K = +\hat{\mathbf{x}}$)
with `Control mode: Auto`. Detector 4b monitors co-aligned unloading states below $H_K$ for
pitchfork-bifurcation lock-in.
```

---

## 6. Easy-Axis Reversal Results: `Off` vs. `Auto` vs. `PBC Realistic`

Open **Analyze Studio → Hysteresis** (or open the completed Zarr result folders via **Open a
source → Trajectory or folder**) to inspect each loop, its synchronized **Hysteresis Supervisor**
decision log, and multi-run overlays.

```{admonition} These runs predate the current stability test
:class: important

The screenshots, datasets and event counts in sections 6–8 were recorded before the supervisor
computed $\lambda_{\min}$. That version searched for saddles with a small random tilt, called every
state it could not leave `minimum_certified`, and applied the $150\ \mathrm{K}$ kick to true
metastable minima as well. The current version was run on the same cell (FDM GPU FP64, three seeds,
`examples/validation/hysteresis_stability_certificate.py`):

| Quantity | Theory | Runs shown below | Current supervisor |
|---|---:|---:|---:|
| $H_c^-$ | $-100\ \mathrm{mT}$ | $-99.0625\ \mathrm{mT}$ | between $-99.375$ and $-100.0\ \mathrm{mT}$ |
| $H_c^+$ | $+100\ \mathrm{mT}$ | $+97.8125\ \mathrm{mT}$ | between $+99.375$ and $+100.0\ \mathrm{mT}$ |
| Thermal kicks, easy axis | $0$ | $25$ | $0$ |
| Hard axis, largest $\lvert m_y - H_y/H_K\rvert$ | $0$ | $< 0.004$ for $\lvert H_y\rvert \le 95\ \mathrm{mT}$ | $0.005$ over the whole loop |

The interval is the last field step, $\Delta H_{\min} = 0.625\ \mathrm{mT}$. The switch does not depend
on the seed.
```

### 6.1 `Auto` mode: variational saddle escape and exact Stoner–Wohlfarth square loop

Without supervision (`pbc_easy_off`), all $65$ field points settle in $3.3\ \mathrm{s}$—yet the
magnetization stays frozen at $m_x = +1.000$ across the entire sweep from $+160\ \mathrm{mT}$ down
to $-160\ \mathrm{mT}$ and back, with total energy climbing to $+11.307\ \mathrm{aJ}$ at
$-160\ \mathrm{mT}$ (a high-energy unstable saddle!).

With **`supervisor="auto"`** (`pbc_easy_auto`, $52$ accepted points in $50.5\ \mathrm{s}$,
$13$ points saved via plateau acceleration):

1. **Preflight advisory (#1):** Before step 0, the supervisor flags exact ideal-symmetry lock-in
   risk (`uniform T=0 sample with axis-aligned sweep field and no transverse bias`) and displays
   a one-click advisory card in the right-hand **Hysteresis Supervisor** panel.
2. **Metastable barrier certification ($-40, -60, -80\ \mathrm{mT}$):** While $|H| < H_K$, the
   anti-aligned state $\mathbf{m} = +\hat{\mathbf{x}}$ is still a true local minimum separated by
   the Stoner–Wohlfarth barrier $E_b(H) = K_{u1} V (1 - |H|/H_K)^2$. Each random tilt re-settles back to
   $+\hat{\mathbf{x}}$ with $|\Delta E| < 10^{-23}\ \mathrm{J}$, restores the exact pre-probe
   state, and records `minimum_certified` ($13$ total certifications).
3. **Saddle escape (#6 at $-120\ \mathrm{mT}$):** As soon as the coarse step crosses $-H_K$,
   Stage A's coherent $k = 0 + k_1$ perturbation triggers a complete $180^\circ$ reversal
   ($\Delta m = 2.0000$, $\Delta E_{\mathrm{tot}} = -24.576\ \mathrm{aJ}$, logged as
   `saddle_escaped`).
4. **Rollback & switching bisection:** Detecting $\Delta m = 2.0 > \Delta m_{\max} = 0.06$, the
   supervisor rolls back to the saved ring-buffer snapshot before the jump and halves $\Delta H$
   repeatedly ($10 \to 5 \to 2.5 \to 1.25\ \mathrm{mT}$) to pinpoint both switching flanks:
   $H_c^- = -99.0625\ \mathrm{mT}$ and $H_c^+ = +97.8125\ \mathrm{mT}$
   ($|H_c| = 98.44\ \mathrm{mT}$, $M_r^{\pm} = \pm 1.0000$, loop area $393.75\ \mathrm{mT}$ vs.
   ideal $400.0\ \mathrm{mT}$).

Why did these runs give $|H_c| = 98.44\ \mathrm{mT}$ ($1.56\%$ below $100.0\ \mathrm{mT}$) instead of $100.0\ \mathrm{mT}$?
At $|H| = 98.5\ \mathrm{mT}$, the Stoner–Wohlfarth nucleation barrier shrinks to:

$$E_b(98.5\ \mathrm{mT}) = K_{u1} V \left(1 - \frac{98.5}{100.0}\right)^2 = 5.12\ \mathrm{aJ} \times (0.015)^2 = 1.15 \times 10^{-21}\ \mathrm{J} \approx 0.56\,k_B T_{\mathrm{kick}},$$

where $k_B T_{\mathrm{kick}} = 2.07 \times 10^{-21}\ \mathrm{J}$ at $T_{\mathrm{kick}} = 150\ \mathrm{K}$.
Once the barrier falls below $1\,k_B T_{\mathrm{kick}}$, the thermal kick can carry the cell over
it at $98\text{–}99\ \mathrm{mT}$, and the $T = 0$ quench accepts the lower-energy reversed state.
This is thermal activation of a true minimum, not a saddle escape, so it does not belong in a $T = 0$
loop. The current supervisor applies the kick only when $\lambda_{\min} \le 0$, which removes this
shift and the asymmetry between $H_c^-$ and $H_c^+$.

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/09-analyze-easy-auto-supervisor.png
:alt: Control Room Analyze Studio showing pbc_easy_auto rectangular Stoner-Wohlfarth loop (Hc 98.4 mT, |Mr| 1.000, Area 393.7 mT) alongside the right-hand Hysteresis Supervisor panel displaying 12 rollbacks, 14 saddle escapes, 13 minima certified, 25 thermal kicks, and the live Decision Log
:align: center
:width: 100%

Analyze Studio view of `pbc_easy_auto`. The loop recovers the textbook rectangular easy-axis
switching curve ($|H_c| = 98.44\ \mathrm{mT}$, $M_r = \pm 1.000$), while the right-hand
**Hysteresis Supervisor** inspector tracks rollbacks, saddle escapes, certified minima, and the
preflight symmetry advisory.
```

### 6.2 Three-way easy-axis comparison & Voronoi softening (`PBC Realistic`)

Pinning `pbc_easy_off`, `pbc_easy_auto`, and `pbc_easy_pbc_realistic` in **Pinned Compare Matrix**
highlights the physical contrast in a single chart:

- **`pbc_easy_off`** (flat horizontal line at $m_x = +1$): permanently trapped on the zero-torque
  saddle.
- **`pbc_easy_auto`** (sharp ideal loop, $|H_c| = 98.44\ \mathrm{mT}$): clean coherent reversal of
  the uniform film without altering $M_s$ or $K_{u1}$.
- **`pbc_easy_pbc_realistic`** ($|H_c| = 96.56\ \mathrm{mT}$, $H_c^+ = +97.19\ \mathrm{mT}$,
  $H_c^- = -95.94\ \mathrm{mT}$, $M_r = \pm 0.999972$, area $386.22\ \mathrm{mT}$): preflight
  Voronoi grains soften switching by $3.44\%$ relative to the ideal $H_K$ because the weakest
  grains (lower local $K_{u1}$ and slightly tilted easy axis) nucleate reversal first and trigger
  an exchange-coupled cascade across the periodic cell. The finite grain realization also produces
  a measurable $+0.625\ \mathrm{mT}$ seed-dependent asymmetry and reduces required saddle escapes
  from $14$ down to just $2$.

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/10-analyze-easy-compare-three.png
:alt: Control Room Analyze Studio 3-way overlay comparing pbc_easy_off (flat locked line at +1), pbc_easy_auto (square loop at 98.4 mT), and pbc_easy_pbc_realistic (softened Voronoi loop at 96.6 mT)
:align: center
:width: 100%

Three-way easy-axis comparison in Analyze Studio (`Compare Runs (3 pinned)`): unsupervised lock-in
(`pbc_easy_off`) vs. variational escape (`pbc_easy_auto`) vs. polycrystalline Voronoi nucleation
(`pbc_easy_pbc_realistic`).
```

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/11-analyze-easy-pbc-realistic.png
:alt: Control Room Analyze Studio inspecting pbc_easy_pbc_realistic with Hc 96.6 mT, |Mr| 1.000, Area 386.2 mT, and the Supervisor panel showing 14 rollbacks, 4 escalations, 2 saddle escapes, 12 certified minima, and zero symmetry advisories
:align: center
:width: 100%

Detailed `pbc_easy_pbc_realistic` inspection. Because preflight Voronoi grains are active
(`preflight_realism_applied: ["voronoi_grains:PBC_Film"]`), symmetry advisories drop to zero and
only $2$ saddle escapes are needed across the entire loop.
```

---

## 7. Hard-Axis Reversal Results: Escaping the Pitchfork Bifurcation

Sweeping along the **hard axis** ($\mathbf{H} \parallel +\hat{\mathbf{y}} \perp \hat{\mathbf{u}}_K$)
is an even tougher numerical test for a hysteresis supervisor: the state $\mathbf{m} = +\hat{\mathbf{y}}$
is **co-aligned** with the applied field during unloading from $+160\ \mathrm{mT}$ down to $0\ \mathrm{mT}$,
yet becomes an unstable saddle the instant $H_y$ drops below $+H_K = +100.0\ \mathrm{mT}$.

- **`pbc_hard_off`** ($65$ points, $3.2\ \mathrm{s}$): stays locked at $m_y = +1.000$ across the
  entire $\pm 160\ \mathrm{mT}$ sweep (`area = 0.00 mT`, $E_{\mathrm{tot}}(-160\ \mathrm{mT}) = +16.427\ \mathrm{aJ}$).
- **`pbc_hard_auto`** ($229/229$ converged points, $116.5\ \mathrm{s}$):
  1. For $H_y \in [110, 160]\ \mathrm{mT}$ ($H_y > H_K$), probes verify positive curvature and log
     `minimum_certified`, keeping $m_y = +1.000$.
  2. At $H_y = +90\ \mathrm{mT}$ ($< H_K$), Detector 4b triggers **Event #5** (`perturbation_probe`,
     Stage A), which escapes the hard-axis saddle immediately ($\Delta E_{\mathrm{tot}} = -0.0257\ \mathrm{aJ}$,
     $\Delta m = 0.242$).
  3. The supervisor rolls back toward $+100\ \mathrm{mT}$ and refines the entire rotation ramp
     $[-100, +100]\ \mathrm{mT}$ with adaptive step shrinking to maintain $\Delta m \le 0.06$ per
     step. The recovered loop tracks the exact analytical line $m_y = H_y / H_K$ within
     **$< 0.4\%$** across $[-95, +95]\ \mathrm{mT}$, with $H_c = 0.017\ \mathrm{mT}$,
     $|M_r| = 0.00017$, and loop area $0.228\ \mathrm{mT}$ (nearly reversible!).
- **`pbc_hard_pbc_realistic`** ($218$ points, $208.3\ \mathrm{s}$):
  The $5^\circ$ Voronoi easy-axis cone breaks $\theta = \pi/2$ symmetry from the start, so **zero
  saddle escapes** (`saddle_escapes = 0`) are needed. Magnetization smoothly tilts away from
  $+\hat{\mathbf{y}}$ across the pitchfork knee, leaving a small physical polycrystalline hysteresis
  ($|H_c| = 0.253\ \mathrm{mT}$, $|M_r| = 0.00254$, loop area $0.283\ \mathrm{mT}$,
  $H_{\mathrm{sat}} \approx 101.2\ \mathrm{mT}$).

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/12-analyze-hard-auto-reversible.png
:alt: Control Room Analyze Studio showing pbc_hard_auto reversible linear Stoner-Wohlfarth hard-axis curve (Hc 0.0 mT, |Mr| 0.000, Area 0.2 mT) with 12 rollbacks, 10 saddle escapes, and 15 certified minima in the Supervisor panel
:align: center
:width: 100%

Hard-axis reversal with `supervisor="auto"` (`pbc_hard_auto`). Detector 4b escapes the pitchfork
unloading saddle at $+H_K$ and traces the exact reversible linear Stoner–Wohlfarth ramp
$m_y = H_y / H_K$ ($|H_c| = 0.017\ \mathrm{mT}$, $|M_r| = 0.00017$, area $0.228\ \mathrm{mT}$).
```

```{figure} /_static/images/tutorials/control-room-pbc-hysteresis-supervisor/13-analyze-hard-compare.png
:alt: Control Room Analyze Studio 3-way hard-axis comparison overlaying pbc_hard_off (locked flat at +1), pbc_hard_auto (reversible linear curve), and pbc_hard_pbc_realistic (polycrystalline linear curve with 0.25 mT coercivity)
:align: center
:width: 100%

Three-way hard-axis comparison (`pbc_hard_off`, `pbc_hard_auto`, `pbc_hard_pbc_realistic`): both
supervised curves overlap cleanly along the exact Stoner–Wohlfarth diagonal while the unsupervised
baseline remains locked at $m_y = +1$.
```

---

## 8. Interactive Results Explorer & Energy / Texture Diagnostics

Both interactive figures below load the exact GPU FP64 datasets generated by the six runs in this
tutorial (`_static/data/pbc-hysteresis-tutorial-data.json`).

### 8.1 Interactive $M(H)$ loop & Supervisor marker explorer

Switch between **Easy Axis ($\mathbf{H}\parallel\hat{\mathbf{x}}$)**, **Hard Axis
($\mathbf{H}\parallel\hat{\mathbf{y}}$)**, and **Easy + Hard Overlay**. Toggle individual runs,
overlay the exact **Stoner–Wohlfarth analytical reference**, hover any curve point or Supervisor
event marker (green diamonds = `saddle_escaped`, red triangles = `rollback_and_shrink`, blue
circles = `minimum_certified`), and drag-zoom or scroll-zoom around the switching knees.

<div
  class="fm-doc-fig"
  data-fm-hysteresis="loop-explorer"
  data-src="_static/data/pbc-hysteresis-tutorial-data.json"
></div>

### 8.2 Synchronized per-term energy decomposition, adaptive $\Delta H(i)$, and 2D texture map

Select any of the six runs and scrub the point slider (or click directly on the energy or step-size
panels) to inspect:

1. **Per-term micromagnetic energies** ($E_{\mathrm{tot}}$, $E_{\mathrm{Zeeman}}$,
   $E_{\mathrm{ani}}$, $E_{\mathrm{demag}}$, $E_{\mathrm{ex}}$ in $\mathrm{aJ}$): observe the
   $-24.58\ \mathrm{aJ}$ drop at the easy-axis jump, the parabolic anisotropy exchange with Zeeman
   energy across the hard-axis ramp ($E_{\mathrm{ani}}$ falling from $0\ \mathrm{aJ}$ at saturation
   to $-5.12\ \mathrm{aJ}$ at $H_y = 0$), and the nonzero exchange energy ripple in `PBC Realistic`
   Voronoi runs.
2. **Adaptive field step $|\Delta H_i|$ and Supervisor event timeline:** watch plateau acceleration
   grow $|\Delta H|$ to $25.6\ \mathrm{mT}$ where $dm/dH \approx 0$ and shrink down to
   $1.25\ \mathrm{mT}$ right across switching and bifurcation regions.
3. **2D spatial magnetization map $\mathbf{m}(x, y)$** rendered with the standard HSL in-plane
   angle color wheel and vector arrows, showing uniform coherent rotation in `Auto` versus
   grain-by-grain polycrystal ripple in `PBC Realistic`.

<div
  class="fm-doc-fig"
  data-fm-hysteresis="energy-timeline"
  data-src="_static/data/pbc-hysteresis-tutorial-data.json"
></div>

---

## 9. Quantitative Benchmark Summary and Zero-Rebuild Telemetry

The table below summarizes all six verified `NVIDIA GeForce RTX 4080 SUPER` FDM CUDA FP64 runs
against the exact Stoner–Wohlfarth analytical values ($\mu_0 H_K = 100.0\ \mathrm{mT}$). Across all
six runs—totaling $687$ accepted field points plus hundreds of probe and rollback trials—persistent
session telemetry recorded **`fallback_count = 0`**, **`hot_loop_h2d_count = 0`**,
**`hot_loop_d2h_count = 0`**, and **`hot_loop_host_compute_count = 0`**.

| Run | Axis | Mode | Points (conv) | Wall time [s] | $H_c^+$ / $H_c^-$ [$\mathrm{mT}$] | $\|H_c\|$ [$\mathrm{mT}$] | $\|M_r\|$ | Area [$\mathrm{mT}$] | Rollbacks | Saddle probes / escapes / cert. | Thermal kicks / escalations |
| --- | --- | --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | --- | --- |
| **Analytical SW** | Easy | Exact $T=0$ | — | — | $+100.00$ / $-100.00$ | $100.00$ | $1.0000$ | $400.00$ | — | — | — |
| `pbc_easy_off` | Easy | `off` | `65` (`65`) | `3.33` | locked / locked | — | `1.0000` | `0.00` | `0` | `0` / `0` / `0` | `0` / `0` |
| `pbc_easy_auto` | Easy | `auto` | `52` (`51`) | `50.52` | `+97.81` / `-99.06` | `98.44` | `1.0000` | `393.75` | `12` | `27` / `14` / `13` | `25` / `0` |
| `pbc_easy_pbc_realistic` | Easy | `pbc_realistic` | `58` (`58`) | `83.32` | `+97.19` / `-95.94` | `96.56` | `1.0000` | `386.22` | `14` | `14` / `2` / `12` | `14` / `4` |
| **Analytical SW** | Hard | Exact $T=0$ | — | — | $0.00$ / $0.00$ | $0.00$ | $0.0000$ | $0.00$ | — | — | — |
| `pbc_hard_off` | Hard | `off` | `65` (`65`) | `3.19` | locked / locked | — | `1.0000` | `0.00` | `0` | `0` / `0` / `0` | `0` / `0` |
| `pbc_hard_auto` | Hard | `auto` | `229` (`229`) | `116.47` | `+0.0003` / `-0.0337` | `0.0170` | `0.0002` | `0.228` | `12` | `25` / `10` / `15` | `23` / `0` |
| `pbc_hard_pbc_realistic` | Hard | `pbc_realistic` | `218` (`213`) | `208.30` | `+0.2532` / `-0.2532` | `0.2532` | `0.0025` | `0.283` | `12` | `6` / `0` / `6` | `6` / `12` |

### Key engineering takeaways

1. **Never trust a flat 2D-PBC loop without checking $E_{\mathrm{tot}}(H)$:** Both `pbc_easy_off`
   and `pbc_hard_off` report $65/65$ converged steps with tiny residual torque—because a zero-torque
   saddle satisfies $|\mathbf{m} \times \mathbf{H}_{\mathrm{eff}}| = 0$ identically. Always verify
   that $E_{\mathrm{tot}}(-H_{\max}) \approx E_{\mathrm{tot}}(+H_{\max})$ or enable
   `supervisor="auto"`.
2. **Choose `auto` for clean theoretical benchmarks, `pbc_realistic` for physical films:** `auto`
   keeps the sample Hamiltonian exact and uses variational $T = 0$ probes to escape saddles on both
   easy and hard axes. `pbc_realistic` adds deterministic preflight Voronoi grain variation,
   modeling physical coercivity reduction and eliminating saddle lock-in naturally.
3. **Zero-rebuild GPU execution holds under rollback and probes:** Ring-buffer snapshots
   (`ring_buffer_slot_count = 3`), Stage A CUDA perturbation kernels, and Stage B thermal-kick
   buffers are pre-allocated once per stage on the persistent `cuFFT` session (`create_count = 1`),
   so rollbacks and probes never re-initialize CUDA or rebuild demagnetizing kernels.

---

## 10. Reproducible Python Script Equivalents

Every study authored in Control Room exports to an equivalent canonical FullMag Python script.
Change only `orientation` (`"in_plane_x"` vs. `"in_plane_y"`) and `supervisor` (`"off"`, `"auto"`,
or `"pbc_realistic"`) in the script below to reproduce all six GPU runs verbatim:

```python
# %% Infinite 2D-PBC uniaxial thin film hysteresis with online HysteresisSupervisor
import fullmag as fm

nm = 1.0e-9

# 1. FDM CUDA GPU FP64 study on a 40 x 40 x 1 periodic unit cell
study = fm.study("pbc_easy_auto")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.cell(4.0 * nm, 4.0 * nm, 5.0 * nm)

# 2. 160 x 160 x 5 nm film with exact mu0 * H_K = 2 * Ku1 / Ms = 100.0 mT along +X
film = study.geometry(fm.Box(160.0 * nm, 160.0 * nm, 5.0 * nm), name="PBC_Film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.Ku1 = 40.0e3
film.anisU = (1.0, 0.0, 0.0)
film.alpha = 0.5
film.m = fm.texture.uniform(1.0, 0.0, 0.0)

# 3. Micromagnetic interactions and 2D periodic boundary conditions
study.exchange()
study.demag()
study.pbc(x=True, y=True, demag="truncated_images", images=(8, 8, 0))

# 4. Torque-controlled settle tree (tight energy_tolerance for nanoscale cells)
settle = fm.SettleTree(
    default=fm.MinimizeStep(
        method="projected_gradient_bb",
        torque_tolerance=50.0,
        energy_tolerance=1.0e-28,
        max_steps=1500,
        on_non_convergence="run_next_algorithm",
    ),
    branches=(
        fm.SettleBranch(
            when="non_converged",
            run=fm.RelaxStep(
                method="llg_overdamped",
                alpha=1.0,
                torque_tolerance=50.0,
                max_steps=1500,
                timestep_s=2.0e-13,
                on_non_convergence="continue_with_warning",
            ),
        ),
    ),
)

# 5. Quasistatic major loop:
#    - Easy axis: fm.FieldOrientation.preset("in_plane_x")
#    - Hard axis: fm.FieldOrientation.preset("in_plane_y")
#    - Modes:     supervisor="off" | "auto" | "pbc_realistic"
study.stages.add_hysteresis_sweep(
    field_min_mT=-160.0,
    field_max_mT=160.0,
    field_step_mT=10.0,
    orientation=fm.FieldOrientation.preset("in_plane_x"),
    measurement_axis=fm.MeasurementAxis.field_axis(),
    branch_mode="major_loop",
    initial_protocol="positive_saturation",
    settle_pipeline=settle,
    storage=fm.HysteresisStorage(magnetization="every_step"),
    supervisor="auto",
)
```

For full manual control over each supervisor subsystem (rollback depth, probe angle, thermal kick
temperature, Voronoi grain statistics, or intervention budgets), pass an explicit
`fm.HysteresisSupervisor(...)` instance:

```python
# %% Fine-grained HysteresisSupervisor policy for hard-axis PBC benchmarks
import fullmag as fm

nm = 1.0e-9
study = fm.study("pbc_hard_custom_supervisor")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.cell(4.0 * nm, 4.0 * nm, 5.0 * nm)

film = study.geometry(fm.Box(160.0 * nm, 160.0 * nm, 5.0 * nm), name="PBC_Film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.Ku1 = 40.0e3
film.anisU = (1.0, 0.0, 0.0)
film.alpha = 0.5
film.m = fm.texture.uniform(0.0, 1.0, 0.0)

study.exchange()
study.demag()
study.pbc(x=True, y=True, demag="truncated_images", images=(8, 8, 0))

study.stages.add_hysteresis_sweep(
    field_min_mT=-160.0,
    field_max_mT=160.0,
    field_step_mT=10.0,
    orientation=fm.FieldOrientation.preset("in_plane_y"),
    measurement_axis=fm.MeasurementAxis.field_axis(),
    branch_mode="major_loop",
    initial_protocol="positive_saturation",
    storage=fm.HysteresisStorage(magnetization="every_step"),
    supervisor=fm.HysteresisSupervisor(
        mode="auto",
        adaptive_step=fm.AdaptiveFieldStep(
            enable_shrink=True,
            enable_grow=True,
            rollback_depth=2,
            preserve_exact_fields_mT=(0.0,),
        ),
        perturbation_probe=fm.SaddleProbe(
            policy="auto",
            angle_rad=0.02,
            include_low_k_modes=True,
            probe_every_n_locked=2,
            seed=1337,
        ),
        thermal_kick=fm.ThermalKickPolicy(
            policy="auto",
            temperature_K=150.0,
            duration_s=50.0e-12,
            timestep_s=1.0e-13,
            quench_to_zero_K=True,
            seed=271828,
        ),
        grains_policy="preflight_auto",
        grains_preset=fm.GrainsPreset(
            grain_size_m=25.0 * nm,
            seed=1337,
            ms_std_rel=0.03,
            ku1_std_rel=0.05,
            axis_distribution="cone",
            cone_angle_rad=0.0873,
        ),
        budget=fm.SupervisorBudget(
            max_rollbacks_per_branch=40,
            max_probes_per_branch=16,
            max_points_per_branch=500,
        ),
    ),
)
```

---

## 11. References and Further Reading

1. E. C. Stoner and E. P. Wohlfarth, *A mechanism of magnetic hysteresis in heterogeneous alloys*,
   Phil. Trans. R. Soc. Lond. A **240**, 599–642 (1948). [DOI](https://doi.org/10.1098/rsta.1948.0007)
2. W. F. Brown, Jr., *Micromagnetics*, Interscience Publishers, New York (1963).
3. G. Bertotti, *Hysteresis in Magnetism*, Academic Press, San Diego (1998).
4. A. Aharoni, *Demagnetizing factors for rectangular ferromagnetic prisms*, J. Appl. Phys.
   **83**, 3432–3434 (1998). [DOI](https://doi.org/10.1063/1.367113)
5. A. Vansteenkiste, J. Leliaert, M. Dvornik, M. Helsen, F. Garcia-Sanchez, and B. Van Waeyenberge,
   *The design and verification of MuMax3*, AIP Advances **4**, 107133 (2014). [DOI](https://doi.org/10.1063/1.4899186)

**Related FullMag documentation:**

- {doc}`control-room-pyramid-hysteresis` — companion finite 3D $200 \times 200 \times 50\ \mathrm{nm}$
  Permalloy pyramid FEM GPU tutorial covering multi-axis shape anisotropy (`[100]`, `[110]`,
  `[001]`), Voronoi grains, corner `NucleationSpot`, and non-conservative `SlonczewskiSTT` spin
  injection.
- {doc}`/python-api/studies/hysteresis` — full `Hysteresis`, `AutoFieldSchedule`, `SettleTree`,
  and `HysteresisSupervisor` Python API reference and ProblemIR contract.
- {doc}`/python-api/boundary-conditions/periodic-boundary-conditions` — 2D/3D periodic boundary
  conditions and truncated periodic demagnetizing kernels.
- {doc}`/frontend/inspectors/studies-and-stages` — Control Room stage authoring and interactive
  re-execution.
- {doc}`/frontend/visualization/charts-and-playback` — Analyze Studio hysteresis plotting,
  Supervisor decision log inspection, and multi-run comparison.
- {doc}`/validation/analytical-cases` — closed-form analytical benchmarks including Stoner–Wohlfarth
  2D-PBC hysteresis validation.
- {ref}`numerical-methods-performance-fdm-core` — persistent CUDA `cuFFT` sessions and zero-rebuild
  GPU sweep execution.
- {doc}`control-room-fdm-relaxation` — introductory FDM relaxation workflow in Control Room.
- {doc}`control-room-spin-wave-dispersion` — another GPU FDM Control Room tutorial with interactive
  figures.
