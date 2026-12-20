---
title: Magnonic Crystal FMR Modes — FDM Time-Domain vs FEM Time-Domain vs FEM k=0 Eigensolve
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-control-room-magnonic-crystal-fmr)=
# Magnonic Crystal FMR Modes — FDM Time-Domain vs FEM Time-Domain vs FEM k=0 Eigensolve

A periodic array of holes changes the magnetic field inside a film. Some resonances
concentrate near the holes, while others extend through the film. This tutorial compares
those modes in a Permalloy ($\mathrm{Ni}_{80}\mathrm{Fe}_{20}$) film with a
$1\,\mu\mathrm{m}\times1\,\mu\mathrm{m}\times20\,\mathrm{nm}$ periodic unit cell.
The hole is called an *antidot*. Two time-domain runs measure ferromagnetic resonance (FMR);
a third calculation finds linear eigenmodes at the centre of the Brillouin zone,
$\Gamma$ ($k=0$). For a shorter introduction to mode inspection, see {doc}`eigensolve`.

1. **Part 1 — FDM Time-Domain FMR & Mode Imaging (`GPU · CUDA · f64`):** structured
   $100 \times 100 \times 1$ grid ($\Delta z = 20\,\mathrm{nm}$, 1 cell through thickness),
   2D periodic truncated-image demagnetization, broadband $\operatorname{sinc}$ RF pulse,
   continuous HDF5 streaming, and GPU `cuFFT` spatial mode extraction.
2. **Part 2 — FEM Time-Domain FMR & Mode Imaging (`GPU · MFEM/CUDA · f64`):** smooth
   boundary-conforming 1-layer thin-film tetrahedral mesh (`15,456` shared-domain nodes,
   `2,160` magnetic nodes across two $z$-planes) with exact periodic Poisson-airbox
   demagnetization, identical $\operatorname{sinc}$ RF excitation, and GPU `cuFFT` spectral
   analysis.
3. **Part 3 — FEM $k = 0$ Eigensolve from the Relaxed State (`CPU · SLEPc/MUMPS · f64`):**
   linearized Landau–Lifshitz–Gilbert (LLG) coupled $(q, \phi)$ generalized eigenvalue
   solution at the Brillouin-zone center $\Gamma = (0, 0, 0)$ on the same 1-layer FEM
   mesh and relaxed equilibrium. It returns both FMR-active symmetric modes and dark or
   antisymmetric modes, with coupled residuals near $10^{-15}$.
4. **Part 4 — Cross-Solver & Cross-Discretization Comparison:** compares frequencies, $\Delta f$
   (MHz and %), equilibrium energy, mode profiles, DOFs, and run times. The interactive explorer
   uses the three simulation datasets to show Cartesian staircasing and consistent vs. lumped FEM
   mass discretization.

Parts 1 and 2 use GPU (CUDA); Part 3 uses the CPU with SLEPc/MUMPS. **Auto (Smart)** selects an
available CUDA device; it does not switch a GPU request to CPU. To run on CPU, choose CPU when
creating the simulation. The reported GPU timings below come from an RTX 4080 SUPER. See
{doc}`/getting-started/installation` and {doc}`/getting-started/choosing-a-solver` for setup and
device selection.

| Study parameter | Value | Physical / numerical role |
| --- | --- | --- |
| Lattice unit cell | $a_x \times a_y \times d = 1000 \times 1000 \times 20\ \mathrm{nm}^3$ | 2D periodic square antidot magnonic crystal |
| Circular antidot hole | Radius $R = 200\ \mathrm{nm}$ ($D = 400\ \mathrm{nm}$), height $20\ \mathrm{nm}$ | $300\ \mathrm{nm}$ from rim to cell boundary, $600\ \mathrm{nm}$ between adjacent holes; magnetic fill fraction $87.434\%$ |
| Lateral periodicity | 2D periodic in $X$ and $Y$; open in $Z$ | Infinite square antidot lattice probed at $\Gamma$ ($k = 0$) |
| Through-thickness resolution | **1 cell / element layer** through $d = 20\ \mathrm{nm}$ | Uniform thickness profile ($p = 0$ in-plane magnonic modes) |
| Material (Permalloy) | $M_s = 800\ \mathrm{kA/m}$ ($\mu_0 M_s = 1.00531\ \mathrm{T}$), $A_{\mathrm{ex}} = 13\ \mathrm{pJ/m}$ | $l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$, zero anisotropy/DMI |
| Damping policy | $\alpha = 0.01$ (Time-Domain) · `ignore` ($\alpha = 0$, Eigensolve) | $O(\alpha^2) < 1\ \mathrm{MHz}$ conservative frequency shift |
| Static Zeeman bias | $\mathbf{B}_0 = (100,\, 0,\, 0)\ \mathrm{mT}$ along $+\hat{\mathbf{x}}$ | Uniform-film Kittel FMR reference $f_{\mathrm{K}} = 9.317\ \mathrm{GHz}$ |
| Broadband RF excitation (Parts 1–2) | Uniform global $\operatorname{sinc}$ pulse: $B_0^{\mathrm{rf}} = 1.0\ \mathrm{mT}\,\hat{\mathbf{z}}$, $f_c = 20\ \mathrm{GHz}$, $t_0 = 0.25\ \mathrm{ns}$ | Linear-regime $\Gamma$-point excitation ($0\text{–}20\ \mathrm{GHz}$ flat band) |
| Dynamics & streaming (Parts 1–2) | $T = 6.0\ \mathrm{ns}$, continuous HDF5 every $\Delta t_s = 12.5\ \mathrm{ps}$ (`481` frames) | $f_{\mathrm{Nyq}} = 40\ \mathrm{GHz}$, raw $\Delta f = 0.167\ \mathrm{GHz}$, $4\times$ padded $0.0416\ \mathrm{GHz}$ |
| FDM discretization (Part 1) | `100 × 100 × 1` grid ($\Delta x = \Delta y = 10\ \mathrm{nm},\ \Delta z = 20\ \mathrm{nm}$) | `8,736` active voxels (`87.36%` fill); `truncated_images (8, 8, 0)` |
| FEM discretization (Parts 2–3) | Shared-domain 1-layer P1 `Tet4` (`hmin = 12 nm`, `hmax = 40 nm`, airbox `1000 × 1000 × 600 nm`) | `15,456` local / `13,952` periodic nodes (`2,160` mag nodes, `81,580` tets); `periodic_airbox_k0` |

---

## 1. Physical Model: FMR Modes in a 2D Permalloy Antidot Crystal

Circular holes in the Permalloy film create a periodic internal-field landscape. Its FMR spectrum
contains modes localized near the holes and modes spread through the film. The field and reflection
symmetries help explain their frequencies and spatial profiles across the three workflows.

### 1.1 Inhomogeneous demagnetizing field and mode localization

When an in-plane static bias field $\mathbf{B}_0 = 100\ \mathrm{mT}\,\hat{\mathbf{x}}$ saturates
the antidot crystal, magnetic surface charges $\sigma_m = \mathbf{M}_0 \cdot \hat{\mathbf{n}}$
accumulate on the circular hole walls facing $\pm\hat{\mathbf{x}}$ ($x = \pm R,\ y \approx 0$).
Those dipolar charges deform the equilibrium magnetization into a symmetric **four-lobe flower/leaf
state** ($\max|m_y| \approx 0.56\text{–}0.67$) and split the internal static field into three regions. The $x$ component is

$$B_{\mathrm{int},x}(x,y)=B_0+\mu_0H_{\mathrm{demag},x}(x,y).$$

Here $H_{\mathrm{demag},x}$ is the field produced by the magnetization itself.
The sum shows where this field raises or lowers the applied bias.

1. **Localized $\pm X$ hole-edge wells ($x \approx \pm R,\ y \approx 0$):** opposing demagnetizing
   charges depress $B_{\mathrm{int},x}$ far below $100\ \mathrm{mT}$, forming deep potential wells
   that trap **localized edge modes** below the unpatterned Kittel frequency. For a
   uniformly magnetized film, the reference is

   $$f_{\mathrm K}=\frac{\gamma}{2\pi}\sqrt{B_0(B_0+\mu_0M_s)}.$$

   Here $\gamma$ is the gyromagnetic ratio in $\mathrm{rad\,s^{-1}\,T^{-1}}$.
   The reference is $9.317\ \mathrm{GHz}$ and the edge modes lie around
   $3.05\text{–}5.27\ \mathrm{GHz}$, depending on how the rim is discretized.
2. **Extended bulk / vertical-corridor matrix ($|x| > R$):** modest demagnetizing reduction between
   periodic hole columns supports the **dominant fundamental bulk FMR mode** just below
   $f_{\mathrm{K}}$ (converging across all three solvers around $8.83\text{–}8.89\ \mathrm{GHz}$),
   together with hybridized edge–neck modes ($8.0\text{–}8.5\ \mathrm{GHz}$).
3. **High-field continuous horizontal channels ($|y| > R$, running parallel to $\mathbf{B}_0$):**
   stray-field return flux from adjacent antidot poles *adds positively* to $\mathbf{B}_0$, raising
   $B_{\mathrm{int},x} > 100\ \mathrm{mT}$ and shifting the **horizontal-channel FMR mode** *above*
   $f_{\mathrm{K}}$ to $10.11\text{–}10.42\ \mathrm{GHz}$, followed by quantized standing modes at
   $10.83\text{–}13.30\ \mathrm{GHz}$.

### 1.2 Single-layer thin-film regime and periodic demagnetization operators

Both discretizations intentionally use **one cell/element layer through the $d = 20\ \mathrm{nm}$
film thickness** ($\Delta z = 20\ \mathrm{nm}$ in FDM; `through_thickness_elements = 1` with two
nodal $z$-planes at $z = \pm 10\ \mathrm{nm}$ in FEM). In a $20\ \mathrm{nm}$ Permalloy film
($l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$), the first perpendicular standing spin-wave (PSSW,
$p = 1$, $k_z = \pi/d$) mode varies across the film thickness. One layer approximates the fundamental
($p=0$) profile and cannot resolve higher thickness modes. A calculation intended to study
those modes needs additional layers and a convergence check.

In the time-domain studies, the unit magnetization $\mathbf{m}=\mathbf{M}/M_s$ evolves
under the Landau–Lifshitz–Gilbert (LLG) equation
({doc}`/physics/foundations/llg-equation`):

$$\frac{\partial \mathbf{m}}{\partial t} = -\frac{\gamma_0}{1 + \alpha^2} \left( \mathbf{m} \times \mathbf{H}_{\mathrm{eff}} + \alpha\, \mathbf{m} \times (\mathbf{m} \times \mathbf{H}_{\mathrm{eff}}) \right),$$

$$\mathbf{H}_{\mathrm{eff}}(\mathbf{r}, t) = \frac{2 A_{\mathrm{ex}}}{\mu_0 M_s}\nabla^2 \mathbf{m} + \mathbf{H}_{\mathrm{demag}}^{\mathrm{PBC}}[\mathbf{m}] + \frac{\mathbf{B}_0}{\mu_0} + \frac{B_0^{\mathrm{rf}}}{\mu_0}\,\operatorname{sinc}\!\left(2\pi f_c (t - t_0)\right)\hat{\mathbf{e}}_z.$$

The first torque makes the magnetization precess around the effective field
$\mathbf{H}_{\mathrm{eff}}$ in $\mathrm{A/m}$. The second, weighted by the dimensionless
Gilbert damping $\alpha$, drives it toward the field. Here $\gamma_0=\mu_0\gamma$,
where $\gamma$ is the gyromagnetic ratio in $\mathrm{rad\,s^{-1}\,T^{-1}}$.
The effective field combines exchange, the periodic demagnetizing field, the static bias,
and the RF pulse. The cutoff $f_c$ sets the ideal pulse bandwidth and $t_0$ is its centre time.

**FDM** and **FEM** implement 2D periodic demagnetization with different operators
({doc}`/numerical-methods/demag-solvers/periodic-demag`):

- **FDM (`truncated_images`, `images = (8, 8, 0)`):** sums the exact rectangular Newell demagnetizing
  tensor over $17 \times 17 = 289$ periodic lattice replicas
  $\mathcal{I} = \{-8,\dots,8\}\times\{-8,\dots,8\}\times\{0\}$ via GPU `cuFFT` convolution.
- **FEM (`periodic_airbox_k0`):** constructs the periodic prolongation matrix $P$ identifying
  equivalent DOFs on `x_faces` and `y_faces` of an exact-cell airbox ($1000 \times 1000 \times 600\ \mathrm{nm}^3$),
  solves the reduced periodic Poisson system $A_p u_p = b_p$ ($A_p = P^{\mathsf T} A_{\mathrm{open}} P$)
  with pure Neumann ($\beta = 0$) closure on the top/bottom airbox faces and a single gauge-pin
  constraint so $N_{zz} = 1$ with zero exterior stray-field leak.

### 1.3 Linearized LLG $k = 0$ eigenproblem and $D_{2h}$ selection rules

Instead of integrating in time and taking a discrete FFT, **Part 3 (FEM $k = 0$ Eigensolve)**
linearizes the conservative ($\alpha = 0$) LLG equation directly around the certified relaxed
equilibrium $\mathbf{m}_0(\mathbf{r})$ in the local orthonormal tangent-plane basis
$(\mathbf{e}_1, \mathbf{e}_2, \mathbf{m}_0)$ with $\delta\mathbf{m} = T\mathbf{q}$
({doc}`/numerical-methods/eigensolvers/linearized-llg`):

$$\begin{bmatrix} A_{qq} & A_{q\phi} \\ A_{\phi q} & P_{\phi} \end{bmatrix}
\begin{bmatrix} \mathbf{q}_n \\ \boldsymbol\phi_n \end{bmatrix}
= \mathrm{i}\omega_n
\begin{bmatrix} B_{qq} & 0 \\ 0 & 0 \end{bmatrix}
\begin{bmatrix} \mathbf{q}_n \\ \boldsymbol\phi_n \end{bmatrix},
\qquad f_n = \frac{\omega_n}{2\pi}.$$

In this equation, $\mathbf{q}_n$ contains the two transverse components of mode $n$ in
the local tangent basis, and $\boldsymbol\phi_n$ is its dynamic magnetostatic scalar
potential. The $A$ blocks describe the linearized field and its coupling to the potential.
$P_{\phi}$ is the magnetostatic block, and $B_{qq}$ represents the magnetic precession
term. The angular frequency $\omega_n$ is in $\mathrm{rad/s}$, with
$f_n=\omega_n/(2\pi)$ in hertz.

Eliminating the dynamic magnetostatic scalar potential $\boldsymbol\phi_n = -P_{\phi}^{-1} A_{\phi q}\mathbf{q}_n$
yields the periodic Schur-complement generalized eigenvalue problem solved via SLEPc Krylov–Schur
(`STSINVERT` + MUMPS). The reduced magnetic block is
$A_{qq}-A_{q\phi}P_{\phi}^{-1}A_{\phi q}$, with the potential gauge fixed before
solving for $\boldsymbol\phi_n$. The resulting mode is checked against the original
coupled equations using the residual $\varepsilon_{\mathrm{eig},n}$. A small
residual confirms that the discretized equations are satisfied.

The square cell and its equilibrium state admit reflection symmetries. In the symmetric
case, the parity of the driven magnetization component helps explain which modes appear in
the uniform RF spectrum:

- **FMR-active ("bright") modes** can have even parity in both directions and a nonzero spatially averaged
  dynamic moment $\int_{\Omega_m} \delta m_z\,dV \neq 0$, coupling directly to the spatially uniform
  RF pulse $\mathbf{B}_{\mathrm{rf}}(t) \parallel +\hat{\mathbf{z}}$ in Parts 1 and 2.
- **FMR-inactive ("dark") modes** carry odd parity along $x$ or $y$ (or strong internal phase
  cancellation, $\int \delta m_z\,dV \approx 0$). A uniform RF drive does not excite these modes,
  but the Part 3 $k = 0$ eigensolver returns them, including
  the antisymmetric partner of the fundamental hole-edge doublet and a dense band of dark
  backward-volume standing waves between $8.49$ and $8.77\ \mathrm{GHz}$.

---

## Part 1 — FDM Time-Domain FMR & Mode Imaging (GPU CUDA)

### 2.1 Create the FDM GPU workspace and build the antidot geometry

1. On the Control Room **Home** screen, click **FDM simulation** to open **New simulation**.
2. Enter **Simulation name:** `Py Magnonic Crystal FMR (FDM)`, select **Discretization: FDM**,
   **Floating-point precision: Double (`f64`)**, **Execution device: GPU (CUDA)**, and **CUDA GPU
   selection: Auto (Smart)** (resolving `NVIDIA GeForce RTX 4080 SUPER`). Confirm the summary card
   reads **FDM · GPU · Double precision**, then click **Create simulation**.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a01-fdm-new-simulation.png
:alt: Control Room New simulation dialog configured for Py Magnonic Crystal FMR (FDM) with FDM discretization, Double (f64) precision, and GPU (CUDA) on RTX 4080 SUPER
:class: fm-ui-figure
:width: 100%

**New simulation** dialog configured for **FDM**, **Double (`f64`)**, and
**GPU (CUDA)** (`Auto (Smart)` → `RTX 4080 SUPER`).
```

3. Build the perforated unit cell via Boolean subtraction (compare {doc}`control-room-perforated-film`):
   - Open **Geometry → Box**, set **New object name** to `Py_Antidot`, **Extent X = `1000 nm`**,
     **Extent Y = `1000 nm`**, **Thickness Z = `20 nm`**, and click **Apply**.
   - Open **Geometry → Cylinder**, set **New object name** to `Hole`, **Radius = `200 nm`**
     (diameter `400 nm`), **Height / thickness = `20 nm`** (matching the film thickness verbatim for
     exact 1-layer FEM compatibility in Parts 2–3), centered at `(0, 0, 0)`, and click **Apply**.
   - Select `Py_Antidot` first in the **Model** tree, **Ctrl-click** `Hole`, and choose
     **Geometry → Subtract A − B** (Boolean Difference). Confirm the resulting **Geometry stack**
     shows **Base: `Py_Antidot` Box (`1 × 1 × 0.02 µm`)** minus **`Hole` Cylinder (`r = 200 nm`)**.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a02-fdm-geometry-antidot.png
:alt: Control Room 3D viewport and Boolean Difference Geometry stack showing 1000 x 1000 x 20 nm Py_Antidot box minus centered R = 200 nm H = 20 nm Hole cylinder
:class: fm-ui-figure
:width: 100%

`Py_Antidot` unit cell constructed by **Boolean Difference** (`Box 1 × 1 × 0.02 µm`
minus centered `Cylinder R = 200 nm, H = 20 nm`). The rim lies `300 nm` from each
cell boundary, so adjacent holes are `600 nm` apart at their closest points.
```

### 2.2 Assign Permalloy material, uniform `+X` texture, 2D PBC, and broadband `sinc` drive

1. Expand **Objects → Py_Antidot → Material** in the **Model** tree, click **Assign from Library**,
   and select **`Permalloy (Ni80Fe20)`**:
   - $M_s = 800\ \mathrm{kA/m}$ ($\mu_0 M_s = 1.0053\ \mathrm{T}$), $A_{\mathrm{ex}} = 13\ \mathrm{pJ/m}$
     ($l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$), Gilbert damping $\alpha = 0.01$, zero uniaxial/cubic
     anisotropy and zero DMI. Click **Apply**.
2. Select **Py_Antidot → Magnetic Texture**, keep **Analytical preset: Uniform**, verify
   **Direction $\hat{\mathbf{m}} = (1, 0, 0)$** ($+\hat{\mathbf{x}}$, uniform red on the color
   sphere), and click **Apply Texture**.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a03-fdm-material-texture.png
:alt: Material inspector with Permalloy Ni80Fe20 assigned to Py_Antidot (Ms = 800 kA/m, Aex = 13 pJ/m, alpha = 0.01) alongside the 3D viewport
:class: fm-ui-figure
:width: 100%

`Permalloy (Ni80Fe20)` material constants assigned to `Py_Antidot`
($M_s = 800\ \mathrm{kA/m}$, $A_{\mathrm{ex}} = 13\ \mathrm{pJ/m}$, $\alpha = 0.01$,
$l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$).
```

3. Enable the periodic micromagnetic Hamiltonian:
   - Under **Py_Antidot → Physics**, verify **Exchange** and **Demagnetization** are active.
   - Select **Global Physics** in the **Model** tree and switch **Demagnetization (stray field)**,
     **External magnetic field (Zeeman)**, and **Periodic boundary conditions** **ON**.
   - Click **External magnetic field (Zeeman)**, enter Cartesian **`(100, 0, 0) mT`**, and click
     **Apply**.
   - Click **Periodic boundary conditions**, enable periodic axes **X** and **Y** (leaving **Z**
     open), select FDM periodic demag mode **`truncated_images`** with image counts **`(8, 8, 0)`**
     ($17 \times 17 = 289$ periodic lattice images), and click **Apply**.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a04-fdm-physics-zeeman-bc.png
:alt: Global Physics inspector showing Demagnetization, External magnetic field (Zeeman), and Periodic boundary conditions switched ON for the 2D periodic antidot lattice
:class: fm-ui-figure
:width: 100%

**Global Physics** with **Demagnetization**, **External magnetic field
($100\ \mathrm{mT}\ +\hat{\mathbf{x}}$)**, and **2D Periodic boundary conditions (`X`, `Y`;
`truncated_images` `(8, 8, 0)`)** enabled.
```

4. Add the spatially uniform broadband $\operatorname{sinc}$ RF pulse via **Command Search**
   (**Ctrl+Shift+P → Create Global Field Drive**) and configure it under **Global Physics →
   Regional field drive** (`rf-sinc`):

   | Regional field drive field | Value | Purpose |
   | --- | ---: | --- |
   | Name | `Uniform sinc pulse` | Spatially uniform $\Gamma$-point ($k = 0$) excitation |
   | Spatial profile / Target | **Uniform** / **Global** | Can excite $k=0$ modes with a nonzero net moment along the drive |
   | Amplitude ($B_0$) & Direction ($\hat{\mathbf{e}}_B$) | `1 mT` along `(0, 0, 1)` ($+\hat{\mathbf{z}}$) | Strictly linear regime, orthogonal to $\mathbf{M}_0 \parallel +\hat{\mathbf{x}}$ |
   | Time origin | **Stage local** | Active only during `Run 2` (off during `Relax 1`) |
   | Waveform / Cutoff ($f_c$) / Center ($t_0$) | **Sinc pulse** · `20 GHz` · `0.25 ns` | Flat spectral bandwidth across $0\text{–}20\ \mathrm{GHz}$ |

   Inspect the **$B(t)$** waveform preview, which peaks at `1 mT` at $t_0 = 0.25\ \mathrm{ns}$,
   then click **Apply**.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a05-fdm-rf-sinc-drive.png
:alt: Regional external field drive inspector for Uniform sinc pulse showing live B(t) preview peaking at 1 mT at t0 = 0.25 ns with 20 GHz cutoff and direction (0, 0, 1)
:class: fm-ui-figure
:width: 100%

**Uniform sinc pulse** (`1 mT` along $+\hat{\mathbf{z}}$, $f_c = 20\ \mathrm{GHz}$,
$t_0 = 0.25\ \mathrm{ns}$, **Stage local**) with its live temporal waveform preview.
```

### 2.3 Build the 1-layer FDM grid, configure `Relax → Run`, and execute on GPU

1. Select **Mesh** (**Discretization & Mesh**) in the **Model** tree. Set **Cell size** to
   **$\Delta x = 10\ \mathrm{nm}$**, **$\Delta y = 10\ \mathrm{nm}$**, **$\Delta z = 20\ \mathrm{nm}$**,
   click **Apply Grid Sizing**, and click **Build Structured Grid** (**Build Grid & Materialize
   Masks**).
2. Confirm the **Structured grid workflow** reaches **4/4 complete** with grid **`100 × 100 × 1`**
   (`10,000` total voxels, **`8,736` active Permalloy voxels** = `87.36%` realized fill fraction vs.
   `87.434%` analytical; `40` cells across the `400 nm` hole diameter).

```{note}
**Interpreting the Exchange Length Guard ($\Delta / l_{\mathrm{ex}} = 1.76$):** Control Room
transparently flags that $\Delta x = \Delta y = 10\ \mathrm{nm}$ exceeds Permalloy's exchange length
$l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$. For extended long-wavelength magnonic modes
   ($\lambda \gtrsim 200\ \mathrm{nm}$), $10\ \mathrm{nm}$ in-plane spacing keeps this GPU run
efficient for an initial comparison. The staircased $10\ \mathrm{nm}$ pixel boundary around the
curved $R = 200\ \mathrm{nm}$ antidot introduces strong artificial corner pinning on localized edge
modes. Part 4 compares this effect with smooth FEM.
```

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a06-fdm-grid-1layer.png
:alt: Discretization & Mesh inspector showing 4/4 complete 100 x 100 x 1 FDM grid (10 x 10 x 20 nm cells, 8,736 active material samples) and the Exchange length guard notice
:class: fm-ui-figure
:width: 100%

Materialized **`100 × 100 × 1`** FDM structured grid (`10 × 10 × 20 nm`, 1 cell
through the `20 nm` thickness, `8,736` active magnetic cells) ready for GPU execution.
```

3. Configure the two-stage pipeline under **Study → Stages**:
   - **`Relax 1` (`relax`):** select **LLG Overdamped** (`dt = 0.25 ps`, torque tolerance
     $\tau_{\mathrm{tol}} = 1.0 \times 10^{-6}\ \mathrm{T} = 0.796\ \mathrm{A/m}$), click **Apply**.
   - **`Run 2` (`excite`):** add via **Add Run Stage**, set **Duration = `6 ns`** (`24,000` RK4
     steps at `dt = 0.25 ps`), enable **Stage Autosave** with **Autosave target = `py_mc_fmr_fdm`**,
     **Series layout = `Continuous`**, **Storage format = `HDF5`**, **Scalar table = ON** every
     `5e-12 s` (`5.0 ps`, `1,201` rows), and **Field snapshots = `m`** every **`1.25e-11 s`**
     (`12.5 ps` → `481` frames, $f_{\mathrm{Nyq}} = 40\ \mathrm{GHz}$), with `Uniform sinc pulse`
     active only in `Run 2`. Click **Apply**.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a07-fdm-stages-autosave.png
:alt: Run 2 stage inspector configured for 6.0 ns dynamics with Stage Autosave streaming continuous HDF5 py_mc_fmr_fdm snapshots every 12.5 ps and scalar table every 5 ps
:class: fm-ui-figure
:width: 100%

Two-stage FDM study (`Relax 1` → `Run 2`, `6.0 ns`) with continuous HDF5
streaming (`py_mc_fmr_fdm.h5`, field `m` every `12.5 ps`, scalar table every `5.0 ps`).
```

4. Click **Compute** (or press **F5**). On an `NVIDIA GeForce RTX 4080 SUPER`:
   - **`Relax 1`** converges in **`3,959` steps** (`t_pseudo = 0.98975 ns`, **`20.581 s`** wall
     time) to `max_torque = 9.947e-7 T`, yielding $\langle m_x \rangle = 0.993920$,
     $\langle m_y \rangle = -7.09 \times 10^{-18}$, $\max|m_y| = 0.6723$, and total energy
     $E_{\mathrm{tot}} = -1.3461 \times 10^{-15}\ \mathrm{J}$ ($E_{\mathrm{ex}} = 1.2560 \times 10^{-18}\ \mathrm{J}$,
     $E_{\mathrm{demag}} = 4.1908 \times 10^{-17}\ \mathrm{J}$, $E_{\mathrm{Z}} = -1.3893 \times 10^{-15}\ \mathrm{J}$).
   - **`Run 2`** integrates `24,000` RK4 steps (`~141 s` dynamics, **`193.42 s`** total two-stage
     wall time) and streams `481` float64 frames (`116.4 MB`) to `py_mc_fmr_fdm.h5`.
5. Switch **Py_Antidot → Visualization** to **Color source = `Component Y`**, **Color map =
   `Viridis`**, and enable **Vectors** to verify the symmetric four-lobe dipolar flower/leaf
   equilibrium around the circular antidot.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a08-fdm-relaxed-equilibrium.png
:alt: Post-Relax 3D viewport colored by magnetization Component Y with Viridis colormap and vector arrows showing the symmetric 4-lobe dipolar flower equilibrium around the 400 nm antidot
:class: fm-ui-figure
:width: 100%

Relaxed FDM equilibrium state (`3,959` steps, `20.58 s`, $\langle m_x \rangle = 0.993920$,
$\max|m_y| = 0.6723$) displaying the characteristic four-lobe dipolar flower texture around the
`400 nm` antidot rim.
```

### 2.4 GPU `cuFFT` FMR spectrum and 2D/3D spatial mode visualization

1. Open `py_mc_fmr_fdm.h5` in **Analyze Studio → Postprocess**. From the active simulation, use
   **Results → Postprocess `.zarr` / `.h5`** to open the same tool. Configure the temporal FFT:
   - **Component:** `m_z` · **Baseline:** `Initial (m − m₀)` · **Taper Window:** `Hann` ·
     **Zero-Pad:** `4×` ($\Delta f = 0.04158\ \mathrm{GHz}$) · **Remove 0 Hz:** `ON` · **Transform
     Operation:** `FFT` · **Compute Device:** `GPU`.
   - Run **Incoherent** power averaging (`cuda_cufft_full`, **`354.3 ms`** on RTX 4080 SUPER) to
     expose all localized and extended resonances, and compare against **Coherent** mean
     (`345.8 ms`) to separate strongly uniform-RF-coupled modes from weakly coupled resonances.
2. Control Room detects **7 distinct `(even, even)` FMR peaks** between `3.05` and `13.30 GHz` and
   populates clickable peak pills directly below the spectrum (`#1 8.88 GHz Q=28` through
   `#7 13.30 GHz Q=37`):

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a09-fdm-analyze-postprocess-fmr.png
:alt: Analyze Postprocess GPU cuFFT temporal FFT spectrum of py_mc_fmr_fdm.h5 showing 7 detected magnonic crystal FMR peaks from 3.05 GHz to 13.30 GHz
:class: fm-ui-figure
:width: 100%

**Analyze Studio → Postprocess** GPU `cuFFT` FMR spectrum (`m_z`, `Hann`, `4×` pad,
`cuda_cufft_full`) identifying all 7 magnonic crystal resonances (`3.05–13.30 GHz`).
```

| Mode | Incoherent $f$ (GHz) | Coherent $f$ (GHz) | Rel. Power (dB, inc) | FWHM (MHz) | $Q$ | Localization (`edgeX` / `edgeY` / `bulk`) | Physical character |
| --- | ---: | ---: | ---: | ---: | ---: | :---: | --- |
| FDM #6 | `3.0497` | — | `-7.71` | `252.0` | `12.10` | `99.9% / 0.0% / 0.1%` | Localized $\pm X$ hole-edge fundamental well |
| FDM #3 | `8.4269` | `8.3651` | `-2.12` | `312.4` | `26.98` | `65.8% / 0.2% / 34.0%` | Extended hole-edge / inter-hole neck hybrid |
| FDM #1 | `8.8847` | `8.8871` | `0.00` | `313.5` | `28.34` | `3.7% / 0.2% / 96.2%` | **Dominant extended bulk / vertical-corridor FMR** |
| FDM #4 | `9.4264` | — | `-5.65` | `1566.1` | `6.02` | `20.9% / 2.2% / 76.9%` | Weakly coupled higher-order bulk mode (`coh/rms = 0.043`) |
| FDM #2 | `10.4225` | `10.4239` | `-0.79` | `303.9` | `34.30` | `3.9% / 10.7% / 85.5%` | **High-field continuous horizontal-channel FMR** (`87.0%` H-ch) |
| FDM #5 | `10.9554` | — | `-6.51` | `965.2` | `11.35` | `10.4% / 7.3% / 82.3%` | Higher-order quantized horizontal-channel mode |
| FDM #7 | `13.2958` | — | `-9.77` | `360.6` | `36.87` | `3.5% / 44.2% / 52.3%` | Transverse standing mode across $\pm Y$ hole constrictions |

3. Click **`#6 3.05 GHz Q=12`** (then switch to **2D** view with **Inferno** colormap) to image
   the localized hole-edge mode directly in real space: `99.9%` of its dynamic energy sits inside
   twin localized $\pm X$ dipolar wells at the hole poles ($x = 0.3\ \mathrm{\mu m}$ and
   $0.7\ \mathrm{\mu m}$ in unit-cell coordinates), confirmed by the live **1D Chord Cut** below the
   map (`Zero crossings: 2`).

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a10-fdm-mode1-edge-2d.png
:alt: Analyze 2D spatial mode map of py_mc_fmr_fdm.h5 at 3.05 GHz showing twin localized hole-edge wells at x = +/-200 nm and 1D horizontal chord cut
:class: fm-ui-figure
:width: 100%

**Analyze 2D** spatial amplitude map $|\tilde{m}_z(x, y)|$ at **`3.05 GHz`**
(`Peak #6`), revealing twin tightly localized dipolar wells at the $\pm X$ antidot poles (`99.9%`
edge energy).
```

4. Click **`#1 8.88 GHz Q=28`** in the right-hand **2D/3D Spatial Mode** panel to inspect the
   dominant extended bulk / vertical-corridor mode (`96.2%` outer matrix energy), then click **3D**
   and enable **Arrows** to inspect the full 3D vector precession amplitude.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a11-fdm-mode2-bulk-2d.png
:alt: Analyze 2D spatial mode map at 8.88 GHz showing the dominant extended vertical bulk/corridor FMR mode alongside the 2D/3D Spatial Mode peak selector panel
:class: fm-ui-figure
:width: 100%

**Analyze 2D** spatial amplitude map at **`8.88 GHz`** (`Peak #1`), showing the
dominant extended FMR mode filling the vertical bulk corridors between periodic antidot columns.
```

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/a12-fdm-mode-3d.png
:alt: Analyze 3D spatial mode visualization at 8.88 GHz with Inferno amplitude shading and 3D dynamic precession vector arrows
:class: fm-ui-figure
:width: 100%

**Analyze 3D** spatial mode visualization at **`8.88 GHz`** combining Inferno
$|\tilde{m}_z|$ shading with 3D dynamic magnetization arrows.
```

---

## Part 2 — FEM Time-Domain FMR & Mode Imaging (GPU MFEM/CUDA)

Repeat the same physical experiment on a smooth, boundary-conforming **1-layer
finite-element mesh** using FullMag's native **MFEM/CUDA** GPU solver—eliminating Cartesian
staircasing around the $R = 200\ \mathrm{nm}$ circular antidot.

### 3.1 Create the FEM GPU workspace with identical antidot geometry & Permalloy parameters

1. Open **Home → FEM simulation**, name it `Py Magnonic Crystal FMR (FEM-TD)`, select
   **Discretization: FEM**, **Floating-point precision: Double (`f64`)**, and **Execution device:
   GPU (CUDA)** (`Auto (Smart)` → `RTX 4080 SUPER`). *(If your Part 1 FDM session is still active,
   confirm **Replace the active simulation and its unsaved project changes** at the bottom before
   clicking **Create simulation**.)*

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/b01-fem-new-simulation.png
:alt: New simulation dialog configured for Py Magnonic Crystal FMR (FEM-TD) with FEM discretization, Double (f64) precision, and GPU (CUDA) on RTX 4080 SUPER
:class: fm-ui-figure
:width: 100%

**New simulation** dialog configured for **FEM**, **Double (`f64`)**, and
**GPU (CUDA)** (`fem-gpu` native MFEM/CUDA runtime).
```

2. Use the same geometry, material, texture, bias, and 2D periodicity as Part 1:
   - **Geometry:** `Box(1000, 1000, 20 nm)` minus centered `Cylinder(R = 200 nm, H = 20 nm)`.
     *(Use the same `20 nm` thickness as the film so the mesher creates one layer through $Z$.)*
   - **Material & Texture:** Permalloy ($M_s = 800\ \mathrm{kA/m}$, $A_{\mathrm{ex}} = 13\ \mathrm{pJ/m}$,
     $\alpha = 0.01$), Uniform $+\hat{\mathbf{x}}$ initial magnetization.
   - **Global Physics:** Exchange, Demagnetization (`poisson_robin`), External Zeeman
     `(100, 0, 0) mT`, and 2D Periodic Boundary Conditions on `X` and `Y` with FEM periodic demag
     policy **`periodic_airbox_k0`**.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/b02-fem-geometry-material.png
:alt: FEM Control Room workspace showing identical 1000 x 1000 x 20 nm antidot geometry and Permalloy material constants (Ms = 800 kA/m, mu0 Ms = 1.0053 T, l_ex = 5.69 nm, alpha = 0.01)
:class: fm-ui-figure
:width: 100%

Identical `1000 × 1000 × 20 nm` circular antidot and `Permalloy (Ni80Fe20)`
constitutive parameters authored in the FEM GPU workspace.
```

### 3.2 Configure the 1-layer thin-film tetrahedral mesh and exact-cell periodic airbox

1. Select **Universe → Airbox → Mesh → Parameters** ({doc}`/frontend/meshing/airbox-mesh`):
   - Set **Domain mode** to **Manual**, **Size = `1000 × 1000 × 600 nm`** (**Padding = `0, 0, 0 nm`**
     so the airbox lateral walls coincide identically with the periodic unit-cell faces `x_faces`
     and `y_faces` while extending $290\ \mathrm{nm}$ above and below the $20\ \mathrm{nm}$ film).
   - Set **Airbox $h_{\min} = 40\ \mathrm{nm}$**, **$h_{\max} = 150\ \mathrm{nm}$**, and **Growth
     rate = `1.6`**, then click **Apply Airbox Policy**.
2. Select **Objects → Py_Antidot → Mesh** ({doc}`/frontend/meshing/object-mesh` and
   {doc}`/numerical-methods/meshing/fem/ferromagnet/thin-film-tetrahedral`):
   - Set **$h_{\max} = 40\ \mathrm{nm}$** (`4e-08 m`), **$h_{\min} = 12\ \mathrm{nm}$** (`1.2e-08 m`),
     **Edge / Corner $h_{\max} = 30\ \mathrm{nm}$**, **FEM polynomial order = `P1 Linear (1)`**, and
     **Through-thickness elements = `1 layer (2 node planes)`** ($z = -10\ \mathrm{nm}$ and
     $z = +10\ \mathrm{nm}$). Click **Apply Object Policy**.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/b03-fem-mesh-policy-1layer.png
:alt: Py_Antidot Mesh inspector configured with hmax = 40 nm, hmin = 12 nm, P1 Linear (1) polynomial order, and Through-thickness elements set to 1 layer (2 node planes)
:class: fm-ui-figure
:width: 100%

**Py_Antidot Mesh** policy configuring **`P1 Linear (1)`** elements and
**`1 layer (2 node planes)`** through the `20 nm` film thickness (`hmin = 12 nm`, `hmax = 40 nm`).
```

3. Click **Build Shared-Domain Mesh** (or **Mesh → Domain Mesh → Rebuild Shared-Domain Mesh**).
   Verify the realized mesh counts and periodic topology:
   - **Local / true periodic nodes:** **`15,456` local / `13,952` true periodic** (`1,528` paired
     periodic nodes: `140` magnetic + `1,388` airbox on `x_faces` and `y_faces`).
   - **Elements:** **`81,580` P1 tetrahedra** (`5,940` magnetic + `75,640` airbox), `12,828`
     boundary faces, `Min edge = 7.98 nm`.
   - **Magnetic layer verification:** **`2,160` magnetic nodes** (`1,080` nodes per $z$-plane at
     $z = \pm 10\ \mathrm{nm}$, `through_thickness_element_layers = 1`), realized magnetic volume
     $1.7495 \times 10^{-20}\ \mathrm{m}^3$ (**`87.476%`** fill fraction vs. `87.434%` analytical—
     conforming to the circular antidot within $0.042\%$).

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/b04-fem-shared-domain-mesh.png
:alt: Realized Shared-Domain FEM Mesh showing 15,456 nodes, 81,580 elements, 12,828 boundary faces, 7.98 nm min edge, smooth circular antidot triangulation, and blue exact-cell periodic airbox wireframe
:class: fm-ui-figure
:width: 100%

Realized periodic **Shared-Domain Mesh** (`15,456` local nodes, `81,580`
tetrahedra, `12,828` boundary faces, `Min edge 7.98 nm`) enclosed by the exact-cell
`1000 × 1000 × 600 nm` periodic airbox wireframe.
```

### 3.3 Configure `Relax → Run` with uniform `sinc` pulse and execute on FEM GPU

1. Add the same **Uniform `sinc` pulse** under **Global Physics → Regional field drive**
   (`1.0 mT` along $+\hat{\mathbf{z}}$, $f_c = 20\ \mathrm{GHz}$, $t_0 = 0.25\ \mathrm{ns}$,
   **Stage local**, active only in `Run 2`).
2. Configure **Study → Stages**:
   - **`Relax 1` (`relax`):** **Projected Gradient (BB)** (`ProjectedGradientBb`), torque tolerance
     `1.0 A/m` (`1.2566e-6 T`).
   - **`Run 2` (`excite`):** **Duration = `6.0 ns`** (`RK4`, `dt = 0.2 ps`), **Stage Autosave**
     enabled with **Autosave target = `py_mc_fmr_fem`**, **Continuous**, **HDF5**, scalar table
     every `5e-12 s` (`1,201` rows), and field `m` every `1.25e-11 s` (`481` frames).

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/b05-fem-stages-sinc-run.png
:alt: FEM Run 2 stage inspector with Stage Autosave configured for continuous HDF5 py_mc_fmr_fem streaming every 12.5 ps and scalar table every 5 ps
:class: fm-ui-figure
:width: 100%

FEM **`Run 2`** stage (`6.0 ns`, `dt = 0.2 ps`) with continuous HDF5 streaming
(`py_mc_fmr_fem.h5`, field `m` every `12.5 ps`, table every `5.0 ps`).
```

3. Click **Compute** (**F5**) on the `RTX 4080 SUPER` (`FEM GPU double · native MFEM/CUDA`):
   - **`Relax 1`** converges in **`29` Projected Gradient BB steps** (`56.57 s` standalone wall
     time) to `max_torque = 6.949e-7 T` (`0.553 A/m`), yielding $\langle m_x \rangle = 0.995092$,
     $\max|m_y| = 0.562$, $E_{\mathrm{ex}} = 7.1317 \times 10^{-19}\ \mathrm{J}$,
     $E_{\mathrm{demag}} = 3.0745 \times 10^{-17}\ \mathrm{J}$ (**`26.6%` lower than the
     baseline `10 nm`, `(8, 8, 0)`-image FDM run**—combining FDM rim staircasing, finite
     periodic-image truncation, and periodic FEM $P_1$ scalar-potential discretization; see the
     exact decomposition in Section 5.3), $E_{\mathrm{Z}} = -1.3928 \times 10^{-15}\ \mathrm{J}$, and
     $E_{\mathrm{tot}} = -1.3613 \times 10^{-15}\ \mathrm{J}$.
   - **`Run 2`** completes `30,323` RK4 steps (**`513.38 s`** total two-stage wall time) and streams
     `481` float64 frames (`179.4 MB` / `171.0 MiB`, shape `[481, 46368]`) into `py_mc_fmr_fem.h5`.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/b06-fem-relaxed-equilibrium.png
:alt: Converged FEM Relax 1 telemetry showing Projected grad BB completed with max torque 6.948648e-7 T alongside the smooth 3D equilibrium state around the antidot
:class: fm-ui-figure
:width: 100%

Converged **`Relax 1`** telemetry (`ProjectedGradientBb`, `29` steps,
`max_torque = 6.95e-7 T`) and smooth boundary-conforming equilibrium state on the FEM GPU mesh.
```

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/b07-fem-run-completed-3d.png
:alt: Completed 6.0 ns FEM-TD GPU Run 2 telemetry showing 100% completion and Open in Analyze Postprocess button
:class: fm-ui-figure
:width: 100%

Completed `6.0 ns` **FEM-TD GPU** dynamics stage (`30,323` RK4 steps, `513.38 s`
total study wall time), ready for GPU `cuFFT` postprocessing via **Open in Analyze → Postprocess**.
```

### 3.4 GPU `cuFFT` FEM FMR spectrum and spatial mode note

1. Click **Open in Analyze → Postprocess** to open `py_mc_fmr_fem.h5` in **Analyze Studio → Postprocess**
   (`171.0 MiB`, `481 × 15456 × 1 × 1`), then run the same GPU `cuFFT` pipeline (`m_z`, `Initial (m − m₀)`,
   `Hann`, `4×` zero-pad, `GPU`: **`461.6 ms`** coherent / **`580.2 ms`** incoherent).
2. Control Room extracts **5 incoherent peaks** (`3.73, 8.05, 8.83, 10.11, 10.83 GHz`) and **4
   coherent FMR peaks** (`8.73, 8.97, 10.11, 10.89 GHz`):

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/b08-fem-analyze-fmr-spectrum.png
:alt: Analyze Postprocess GPU cuFFT spectrum of py_mc_fmr_fem.h5 showing 5 detected FEM time-domain FMR peaks at 3.73, 8.05, 8.83, 10.11, and 10.83 GHz
:class: fm-ui-figure
:width: 100%

**Analyze Studio → Postprocess** GPU `cuFFT` FEM FMR spectrum (`py_mc_fmr_fem.h5`)
showing the smooth-rim hole-edge mode shifted up to **`3.73 GHz`** (`+679 MHz` vs. FDM), dominant
bulk peak at **`8.83 GHz`**, and horizontal-channel peak at **`10.11 GHz`**.
```

| FEM-TD Peak | Incoherent $f$ (GHz) | Coherent $f$ (GHz) | Rel. Power (dB, inc) | FWHM (MHz, inc / coh) | $Q$ (inc / coh) | Nodal spatial character (`bulk` / `H-ch`) |
| --- | ---: | ---: | ---: | :---: | :---: | --- |
| FEM-TD #3 | `3.7285` | — | `-7.08` | `249.6 / —` | `14.94 / —` | Localized $\pm X$ hole-edge well (smooth conformal rim) |
| FEM-TD #5 | `8.0507` | — | `-10.48` | `3269.2 / —` | `2.46 / —` | Broad edge–corridor hybrid band |
| FEM-TD #1 | `8.8272` | `8.7299` | `0.00` | `444.3 / 300.5` | `19.87 / 29.06` | **Dominant extended bulk / channel FMR** (`77.7%` bulk / `64.7%` H-ch) |
| FEM-TD coh #3 | — | `8.9695` | `(-3.72 coh)` | `— / 651.1` | `— / 13.78` | Upper extended bulk FMR shoulder (`75.4%` bulk / `64.4%` H-ch) |
| FEM-TD #2 | `10.1082` | `10.1057` | `-2.92` | `341.3 / 279.0` | `29.62 / 36.22` | **High-field continuous horizontal-channel FMR** (`90.3%` bulk / `78.5%` H-ch) |
| FEM-TD #4 | `10.8331` | `10.8867` | `-8.03` | `1270.0 / 263.2` | `8.53 / 41.36` | Higher-order quantized horizontal-channel mode |

```{note}
**FEM-TD vs. FEM Eigensolve spatial mode visualization:** Because unstructured FEM trajectories
store flat nodal arrays (`[Nt, 3 * N_nodes]`), Control Room's **Analyze Studio → Postprocess** computes
the full 1D `FMR / χ(f)` spectrum on GPU while native 2D/3D unstructured `fem-surface` modal
rendering is provided directly in **Analyze Studio → Eigensolve** (Part 3). In Part 4 below, the
interactive **Spatial Mode Maps** tab also projects per-node FFT amplitudes from `py_mc_fmr_fem.h5`
directly onto the $z = +10\ \mathrm{nm}$ triangulation for side-by-side comparison against both FDM
and FEM $k = 0$ Eigensolve.
```

---

## Part 3 — FEM $k = 0$ eigensolve from the relaxed state (CPU SLEPc/MUMPS)

The time-domain runs estimate the spectrum from a finite trajectory; a uniform RF drive also
leaves dark modes unexcited. Here, compute the $\Gamma$-point ($k = 0$) eigenmodes from the
relaxed FEM equilibrium on the same `15,456`-node periodic mesh.

### 4.1 Create the FEM CPU eigensolve session and configure `Relax → Eigenmodes`

1. Open **Home → FEM simulation**, name it `Py Magnonic Crystal FMR (FEM Eigen)`, and select
   **FEM · Double (`f64`) · CPU** (`fem-cpu-native · native MFEM/hypre`).
2. Use the same geometry, material, texture, static bias (`100 mT +X`), 2D PBC
   (`periodic_airbox_k0`), airbox (`1000 × 1000 × 600 nm`), and 1-layer thin-film mesh policy** as
   Part 2—with **zero RF `field_drives`** (linearized eigenmode analysis solves the autonomous
   tangent-plane operator around static equilibrium without external time-dependent drives). Build
   the shared-domain mesh and verify identical counts (**`15,456` local nodes / `13,952` true
   periodic nodes, `81,580` tetrahedra, `2,160` magnetic nodes**).
3. Configure **Study → Stages**:
   - **`Relax 1` (`relax`):** `ProjectedGradientBb` (CPU), torque tolerance `1.0 A/m`.
   - **`Eigenmodes 2` (`eigen_gamma`):** add via **Command Search → Add Eigenmodes Stage**
     ({doc}`/python-api/studies/eigenmodes`). On the **Setup & Equilibrium** tab, set:
     - **Calculation mode:** **`FMR k = 0`**
     - **Target:** **`Band window`** with **`[2.5, 11.5] GHz`** and **`Modes N = 28`**
     - **Equilibrium source ($m_{\mathrm{eq}}$):** **`Preceding Relax stage`** (certified R4 handoff).

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/c01-fem-eigen-stage-setup.png
:alt: Eigenmodes 2 stage inspector Setup & Equilibrium tab configured for FMR k=0, N = 28 modes, Band window [2.5, 11.5] GHz, and Equilibrium source Preceding Relax stage
:class: fm-ui-figure
:width: 100%

**`Eigenmodes 2`** stage (**Setup & Equilibrium** tab) configured for **`FMR k = 0`**,
**`N = 28`**, **`Band window [2.5, 11.5] GHz`**, and certified handoff from **`Preceding Relax stage`**.
```

4. Switch to the **Physics & Wavevector** tab of **`Eigenmodes 2`** and configure the linearized
   periodic operator:
   - **Linearized operator ($\mathcal{L}$):** **`Full 2×2 transverse complex`** (`full_2x2`)
   - **Include demagnetization:** **ON**
   - **Damping policy ($\alpha$):** **`Conservative (α = 0)`** (`damping_policy = "ignore"`)
   - **Lateral boundary condition:** **`Custom / JSON BC`** → `{"kind":"periodic","pair_ids":["x_faces","y_faces"]}`
   - **Magnetostatic BC:** **`Periodic airbox (k = 0)`** (`periodic_airbox_k0`)
   - **Wavevector sampling:** single point $\Gamma = (0, 0, 0)\ \mathrm{rad/m}$.
   - Click **Apply**.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/c02-fem-eigen-bc-kpath.png
:alt: Eigenmodes 2 stage Physics & Wavevector tab showing Full 2x2 transverse complex operator, Include demagnetization ON, Conservative alpha = 0, Periodic airbox (k = 0), and periodic pair_ids x_faces and y_faces
:class: fm-ui-figure
:width: 100%

**`Eigenmodes 2`** (**Physics & Wavevector** tab) configured with **`Full 2×2`**,
dynamic demagnetization **ON**, **`Conservative (α = 0)`**, **`Periodic airbox (k = 0)`**, and
periodic lateral boundary pairs `["x_faces", "y_faces"]`.
```

### 4.2 Execute the eigensolve and inspect the certified 28-mode $\Gamma$ spectrum

1. Click **Compute** (**F5**):
   - **`Relax 1` (CPU)** converges in **`28` BB steps (`18.64 s`)** to `max_torque = 5.865e-7 T`
     (`0.467 A/m`), reproducing Part 2's GPU relaxed equilibrium to **7 significant digits**
     ($\langle m_x \rangle = 0.995092$, $E_{\mathrm{demag}} = 3.074517 \times 10^{-17}\ \mathrm{J}$,
     $E_{\mathrm{tot}} = -1.361293 \times 10^{-15}\ \mathrm{J}$).
   - **`Eigenmodes 2` (`k0_poisson_airbox_cpu_schur_slepc`)** assembles **`4,044` magnetic tangent
     DOFs ($q$) + `13,952` periodic scalar-potential DOFs ($\phi$) = `17,996` augmented DOFs** and
     solves all **`28` certified $\Gamma$-point eigenmodes (`5.2627–8.9524 GHz`)** in
     **`97.99 s`** (`233.29 s` total study wall time). Each mode has a coupled block residual
     **$\varepsilon_{\mathrm{full}} \le 7.53 \times 10^{-15}$**.
   - The built-in demag operator probe verifies global periodic thin-film demagnetizing factors
     $N_y = 0.008206$ and $N_z = 0.977243$ (reflecting the $12.5\%$ antidot aperture).
2. Open the result in **Analyze Studio → Eigensolve** from **Results → Eigenmodes**. Set
   `Gilbert α = 0.01`, choose **Load Modes (Cap 32)**, and enable **Show dimensionless shape
   diagnostics** to inspect the complete 28-mode eigenfrequency table, mode-field thumbnails,
   Hermitian overlap orthogonality matrix, effective mode volume $V_{\mathrm{eff}}/V$, precession
   ellipticity $|m_y|/|m_z|$, and RF coupling factors ($\mathrm{coh}_y$, $\mathrm{coh}_z$).

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/c03-fem-eigen-spectrum-table.png
:alt: Analyze Eigensolve workspace showing the solved 28-mode Gamma spectrum from 5.26 to 8.95 GHz with loaded mode thumbnails, Hermitian overlap matrix, and dimensionless shape diagnostics
:class: fm-ui-figure
:width: 100%

**Analyze Studio → Eigensolve** displaying all `28` certified $\Gamma = (0, 0, 0)$
eigenmodes (`5.2627–8.9524 GHz`, $\varepsilon_{\mathrm{full}} \le 7.53 \times 10^{-15}$), loaded
spatial thumbnails, Hermitian overlap matrix, and dimensionless modal diagnostics.
```

The table below summarizes the key FMR-active ("bright") and symmetry-forbidden ("dark") modes
resolved across the 28-mode $\Gamma$-point spectrum:

| Mode (UI #) | $f_n$ (GHz) | Coupled residual $\varepsilon_{\mathrm{full}}$ | Activity | $V_{\mathrm{eff}}/V$ | Ellipticity $\|m_y\|/\|m_z\|$ | $\mathrm{coh}_y$ / $\mathrm{coh}_z$ | Parity $(x, y)$ | Localization (`edgeX` / `bulk`) & physical role |
| --- | ---: | ---: | :---: | ---: | ---: | :---: | :---: | --- |
| `m00` (#1) | `5.2627` | `1.10e-15` | **Dark** | `0.0077` | `2.08` | `0.058 / 0.035` | `odd / even` | Fundamental $\pm X$ hole-edge doublet (antisymmetric) (`97.4% / 2.6%`) |
| `m01` (#2) | `5.2724` | `1.43e-15` | **Bright** | `0.0076` | `2.05` | `0.175 / 0.111` | `even / even` | **Fundamental $\pm X$ hole-edge doublet (symmetric)** (`98.1% / 1.9%`, `9.7 MHz` splitting) |
| `m02–m03` (#3–4) | `7.5890–7.7288` | `≤7.53e-15` | **Dark** | `0.007–0.009` | `1.38–1.44` | `≤0.046 / ≤0.012` | `mixed / odd` | 1st azimuthal-nodal hole-edge doublet (odd in $y$, `90–95%` edge) |
| `m04–m05` (#5–6) | `7.9924–8.0092` | `≤3.16e-15` | **Bright** | `0.036–0.038` | `1.98–2.02` | `0.157 / 0.066` | `mixed / even` | **Edge–neck hybrid doublet** (`m05 = 8.009 GHz` matches FEM-TD `8.051 GHz` to `-0.52%`) |
| `m09` (#10) | `8.4668` | `5.85e-16` | **Bright** | `0.0550` | `1.68` | `0.111 / 0.075` | `even / even` | Upper edge–neck hybrid (`47.7% / 51.9%`; matches FDM `8.427 GHz` to `+0.47%`) |
| `m10–m19` (#11–20) | `8.4913–8.7674` | `≤9.91e-16` | **Dark** | `0.179–0.380` | `1.89–2.42` | `≤0.030 / ≤0.027` | mixed / odd | **Dense band of 10 dark backward-volume standing waves** (`83–97%` bulk; not excited by uniform RF) |
| `m21` (#22) | `8.8179` | `1.66e-15` | **Super-bright** | `0.2830` | `2.04` | `0.314 / 0.182` | `even / even` | **Companion bright bulk / corridor mode** (`80.2%` bulk; matches FEM-TD `8.827 GHz` to `-0.11%`) |
| `m23` (#24) | `8.8586` | `3.23e-15` | **Super-bright** | `0.2848` | `2.47` | **`0.582 / 0.420`** | `even / even` | **Dominant fundamental bulk FMR mode** (`88.3%` bulk; strongest RF coupling; matches FDM `8.887 GHz` to `-0.32%`) |
| `m27` (#28) | `8.9524` | `1.02e-15` | **Bright** | `0.3293` | `1.90` | `0.164 / 0.101` | `mixed / even` | **Upper extended bulk shoulder** (`86.8%` bulk; matches FEM-TD coh `8.970 GHz` to `-0.19%`) |

### 4.3 Inspect smooth 2D and 3D `fem-surface` eigenmode profiles

1. Select **`Mode 2` (`m01`, `5.2724 GHz`, bright symmetric hole-edge mode)** and switch to **2D**
   view (`fem-surface`): notice the smooth, un-staircased dipolar-well localization tightly hugging
   both $\pm X$ circular rims (`98.1%` edge energy, $V_{\mathrm{eff}}/V = 0.0076$).

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/c04-fem-eigen-mode1-edge-2d.png
:alt: Analyze 2D smooth fem-surface spatial eigenmode visualization of bright symmetric hole-edge mode m01 (Mode 2, 5.27 GHz) localized at the circular +/-X antidot poles
:class: fm-ui-figure
:width: 100%

**Analyze 2D** (`fem-surface`) profile of bright symmetric hole-edge eigenmode
**`m01` (`Mode 2`, `5.2724 GHz`)**, showing smooth circular-rim localization (`98.1%` $\pm X$ edge
energy, $V_{\mathrm{eff}}/V = 0.0076$).
```

2. Select **`Mode 24` (`m23`, `8.8586 GHz`, dominant super-bright bulk FMR mode)** in **2D** and
   then **3D** with vector precession arrows enabled: the spatial profile matches Part 1's `8.88 GHz`
   extended vertical-corridor mode (`a11`–`a12`) in both localization geometry and `(even, even)`
   precession symmetry—now rendered directly on the smooth boundary-conforming triangular FEM mesh.

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/c05-fem-eigen-mode2-bulk-2d.png
:alt: Analyze 2D smooth fem-surface profile of super-bright dominant extended bulk FMR eigenmode m23 (Mode 24, 8.86 GHz)
:class: fm-ui-figure
:width: 100%

**Analyze 2D** (`fem-surface`) profile of super-bright dominant bulk FMR
eigenmode **`m23` (`Mode 24`, `8.8586 GHz`)** (`88.3%` outer bulk energy, $\mathrm{coh}_y = 0.582$,
$\mathrm{coh}_z = 0.420$).
```

```{figure} /_static/images/tutorials/control-room-magnonic-crystal-fmr/c06-fem-eigen-mode-3d.png
:alt: Analyze 3D WebGL smooth fem-surface visualization of dominant bulk eigenmode m23 (Mode 24, 8.86 GHz) on the compacted boundary-conforming Permalloy antidot surface with Inferno amplitude coloring and lifted dynamic precession arrows
:class: fm-ui-figure
:width: 100%

**Analyze 3D** WebGL `fem-surface` visualization of **`m23` (`Mode 24`,
`8.8586 GHz`)** rendered directly on the compacted boundary-conforming Permalloy antidot surface
(`R = 200 nm` circular hole, airbox culled) with Inferno amplitude coloring and lifted dynamic
precession vector arrows.
```

---

## Part 4 — Cross-Solver & Cross-Discretization Benchmark Comparison

The interactive figures compare the FMR spectra and mode profiles from Parts 1–3. They show the
28 bright and dark eigenmodes, absolute ($\mathrm{MHz}$) and relative ($\%$) frequency shifts,
synchronized 2D $|\tilde{m}_z(x, y)|$ maps, and measured wall-clock times.

<div
  class="fm-doc-fig"
  data-fm-mc-fmr="benchmark-suite"
  data-src="_static/data/mc-fmr-tutorial-data.json"
></div>

### 5.1 Static equilibrium comparison (FDM staircasing vs. conformal FEM)

Before comparing dynamic spectra, compare the relaxed static equilibrium states that define the
effective internal-field potential:

| Equilibrium quantity | Analytical | FDM GPU (`100×100×1`) | FEM GPU (Workflow B) | FEM CPU (Workflow C) | FEM vs. FDM shift |
| --- | ---: | ---: | ---: | ---: | ---: |
| Realized magnetic fill fraction | `87.434%` | `87.360%` | `87.476%` | `87.476%` | `+0.116 pp` (closer to exact circle) |
| Relaxed $\langle m_x \rangle$ | — | `0.993920` | `0.995092` | `0.995092` | `+0.00117` (less corner canting) |
| Peak transverse canting $\max\|m_y\|$ | — | `0.6723` | `0.5620` | `0.5620` | `-16.4%` (no $90^\circ$ pixel corners) |
| Exchange energy $E_{\mathrm{ex}}$ ($\mathrm{J}$) | — | `1.2560e-18` | `7.1317e-19` | `7.1317e-19` | `-43.2%` |
| Demagnetization energy $E_{\mathrm{demag}}$ ($\mathrm{J}$) | — | `4.1908e-17` | `3.0745e-17` | `3.0745e-17` | **`-26.6%`** |
| Zeeman energy $E_{\mathrm{Z}}$ ($\mathrm{J}$) | — | `-1.3893e-15` | `-1.3928e-15` | `-1.3928e-15` | `-0.25%` |
| Total energy $E_{\mathrm{tot}}$ ($\mathrm{J}$) | — | `-1.3461e-15` | `-1.3613e-15` | `-1.3613e-15` | `-1.13%` (GPU vs. CPU FEM agree to 7 digits) |

The FEM GPU (`Workflow B`) and FEM CPU (`Workflow C`) runs converge to the same relaxed equilibrium
within 7 significant digits. This lets us compare FEM Time-Domain and FEM $k = 0$ Eigensolve from
the same initial state. The `-26.6%` baseline $E_{\mathrm{demag}}$ difference
and `-43.2%` baseline $E_{\mathrm{ex}}$ difference between FDM (`10 nm`, `images = (8, 8, 0)`) and
coarse FEM (`h_edge = 30 nm`) do **not** come from a single artifact—the mesh and periodic-image
convergence audit in Section 5.3 decomposes them quantitatively into four distinct contributions:

1. **FDM Cartesian staircasing (`10 → 2.5 nm`):** removing pixel corners around the `400 nm` hole
   lowers FDM $E_{\mathrm{demag}}$ by `~10.7%` and raises rim exchange $E_{\mathrm{ex}}$ slightly
   from `1.256e-18` to `1.341e-18 J`.
2. **FDM periodic-image truncation (`(8, 8, 0) → (32, 32, 0)`):** increasing the Newell lattice sum
   from $17\times 17$ to $65\times 65$ images removes another `~6.0%` (`~7.5%` extrapolated to
   $\infty$) of finite-image truncation excess (`3.893e-17 → 3.659e-17 J` at `5 nm`, reaching
   `3.511e-17 J` at `2.5 nm`).
3. **Coarse FEM rim triangulation (`h_edge = 30 → 6 nm`):** the `-43.2%` baseline FEM
   $E_{\mathrm{ex}}$ deficit occurs because `h_edge = 30 nm` (`5.3 l_ex`) under-resolves the sharp
   rim canting; refining to `h_edge = 10 → 6 nm` (or `2` thickness layers) raises FEM
   $E_{\mathrm{ex}}$ monotonically from `7.45e-19 → 1.059e-18 → 1.160e-18 J` (`1.365e-18 J` for
   `2L`, `h_edge = 10 nm`), converging to fine FDM (`1.341e-18 J`).
4. **Periodic FEM $P_1$ scalar potential (`potential_order = 1`):** once both meshes and FDM
   periodic images are refined, a residual `~7–9%` thin-film $E_{\mathrm{demag}}$ offset remains
   (`3.18e-17 J` in periodic $P_1$ FEM vs. `~3.4–3.5e-17 J` in converged FDM), accounting for the
   remaining `~225 MHz` (`~2.1%`) offset on the high-field horizontal-channel mode (`M4`).

### 5.2 Three-way FMR frequency and shift comparison

| Magnonic crystal mode family | FDM-TD (GHz) | FEM-TD (GHz) | FEM $k=0$ Eigensolve (GHz) | $\Delta f$ (FEM-TD vs. FDM) | $\Delta f$ (FEM-Eig vs. FEM-TD) | $\Delta f$ (FEM-Eig vs. FDM) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| **M1:** Localized $\pm X$ hole-edge doublet | `3.050` | `3.729` | `5.263` (dark `m00`) / `5.272` (bright `m01`) | `+678.8 MHz` (`+22.26%`) | `+1543.9 MHz` (`+41.41%`) | `+2222.7 MHz` (`+72.88%`) |
| **M2:** Edge–neck hybrid doublet | `8.427` | `8.051` | `7.992` (`m04`) / `8.009` (`m05`) | `-376.2 MHz` (`-4.46%`) | **`-41.5 MHz` (`-0.52%`)** | `-417.7 MHz` (`-4.96%`) |
| **M2b:** Upper edge–neck hybrid | `8.427` | — | `8.467` (`m09`) | — | — | **`+39.9 MHz` (`+0.47%`)** |
| **Dark BV band** (`m10`–`m19`, 10 modes) | *(forbidden)* | *(forbidden)* | `8.491–8.767` | — | — | Resolved **only** by Eigensolve |
| **M3:** Dominant bulk / corridor FMR | `8.887` coh (`8.885` inc) | `8.827` inc (`8.730` coh) | `8.818` (`m21`) / **`8.859` (`m23`)** | **`-59.9 MHz` (`-0.67%`)** | **`-9.3 MHz` (`-0.11%`)** (`m21`) | **`-28.5 MHz` (`-0.32%`)** (`m23`) |
| **M3b:** Upper extended bulk shoulder | `9.426` | `8.970` (coh #3) | `8.952` (`m27`) | `-456.9 MHz` (`-4.85%`) | **`-17.1 MHz` (`-0.19%`)** | `-474.0 MHz` (`-5.03%`) |
| **M4:** Continuous horizontal-channel FMR | `10.424` | `10.106` | *(above `N=28` cutoff `8.95 GHz`)* | `-318.2 MHz` (`-3.05%`) | — | — |
| **M5:** Quantized horizontal-channel mode | `10.955` | `10.887` | *(above `N=28` cutoff `8.95 GHz`)* | **`-68.7 MHz` (`-0.63%`)** | — | — |

The comparison highlights three effects:

1. **Extended bulk modes agree within a percent:** For the bulk / vertical-corridor mode (`M3`),
   FDM gives `8.887 GHz`, FEM-TD gives `8.827 GHz` (incoherent), and FEM eigensolve gives
   `8.859 GHz` (`m23`) and `8.818 GHz` (`m21`). The differences are **`-28.5 MHz` (`-0.32%`)**
   and **`-9.3 MHz` (`-0.11%`)**.
   Likewise, on the edge–neck hybrid (`m05`, `-0.52%`) and upper bulk shoulder (`m27`, `-0.19%`),
   FEM Time-Domain and FEM $k = 0$ Eigensolve agree to better than $42\ \mathrm{MHz}$.
2. **Staircasing and periodic-image impact on curved antidot rims (`+678.8 MHz` / `+22.26%`):** On
   the tightly localized hole-edge mode (`M1`, $98\text{–}99.9\%$ confined within $\sim 25\ \mathrm{nm}$
   of the $x = \pm 200\ \mathrm{nm}$ rim), `10 nm` Cartesian pixel steps deepen the local
   demagnetizing well and redshift baseline FDM (`3.050 GHz`) well below conformal FEM-TD
   (`3.729 GHz`). Refining FDM to `5 nm` and `2.5 nm` raises `M1` monotonically (`3.050 → 3.541 → 3.961 GHz`),
   while refining FEM-TD from `h_edge = 30 nm` to `10 nm` raises `M1` to `4.257 GHz` and shifts `M4`
   from `10.059` to `10.250 GHz`, leaving only the `~225 MHz` (`~2.1%`) periodic $P_1$ potential
   offset relative to converged FDM (`10.475 GHz`).
3. **Mass-matrix effects on localized modes:** The FEM eigensolver places the localized edge
   doublet (`M1`, $V_{\mathrm{eff}}/V = 0.0076$, spatial width
   $\sim 25\ \mathrm{nm} \approx 1$ coarse element along the rim) at `5.263 / 5.272 GHz`; FEM-TD
   gives `3.729 GHz` on the same coarse mesh. In linear $P_1$ finite elements,
   explicit time-domain integration uses a **row-sum mass-lumped** nodal matrix (which softens
   short-wavelength modes at $k h \sim 1$), whereas the linearized eigensolver uses the **consistent
   $P_1$ mass matrix** (which stiffens $k h \sim 1$ modes by the classical Strang–Fix factor up to
   $\sqrt{2}$). A smaller secondary contribution (`~76–82 MHz` at `h_edge = 30 nm`, `~43 MHz` at
   `h_edge = 10 nm`) arises from static-exchange mass consistency and is eliminated directly by
   FullMag's exact discrete static-exchange restoring term (`CONSISTENT_STATIC_EXCHANGE`, R-2).
   The extended modes in this comparison show smaller frequency differences than the localized
   rim mode. The reported mesh refinements in Section 5.3 illustrate the remaining sensitivity.

### 5.3 Mesh, periodic-image, and operator convergence audit

The table below compares the baseline `M1` frequencies (`3.050`, `3.729`, and `5.272 GHz`) across
mesh sizes and solver settings. The runs use the same Permalloy antidot geometry and vary cell size,
periodic image count, hole-rim triangulation, airbox height, layer count, and the R-2 static-exchange
operator (`RTX 4080 SUPER` + `SLEPc/MUMPS`, `f64`):

| Run configuration | $h_{\mathrm{rim}} / l_{\mathrm{ex}}$ | $E_{\mathrm{ex}}$ ($\mathrm{J}$) | $E_{\mathrm{demag}}$ ($\mathrm{J}$) | $\langle m_x \rangle$ | M1 edge ($\mathrm{GHz}$) | M2 hybrid ($\mathrm{GHz}$) | M3 bulk ($\mathrm{GHz}$) | M4 H-ch ($\mathrm{GHz}$) | M7 $\pm Y$ ($\mathrm{GHz}$) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| FDM `10 nm`, `1L`, `img=(8,8)` *(baseline)* | `1.76` | `1.256e-18` | `4.191e-17` | `0.993920` | `3.050` | `8.427` | `8.885` | `10.424` | `13.296` |
| FDM `5 nm`, `1L`, `img=(8,8)` | `0.88` | `1.278e-18` | `3.893e-17` | `0.993604` | `3.531` | `8.484` | — | `10.493` | `13.294` |
| FDM `5 nm`, `1L`, `img=(32,32)` | `0.88` | `1.275e-18` | `3.659e-17` | `0.993628` | `3.541` | `8.308` (coh) | `8.856 / 8.933` | `10.459` | `13.364` |
| FDM `2.5 nm`, `1L`, `img=(32,32)` (`400×400×1`) | `0.44` | `1.341e-18` | `3.511e-17` | `0.993444` | **`3.961`** | — | **`8.833 / 8.893`** | **`10.475`** | **`13.372`** |
| FEM-TD `h_edge = 30 nm`, `1L`, `Z = 600 nm` | `5.27` | `7.447e-19` | `3.051e-17` | `0.995075` | `3.871` | `7.937` | `8.826` | `10.059` | *(unresolved)* |
| FEM-TD `h_edge = 10 nm`, `1L`, `Z = 600 nm` | `1.76` | `1.059e-18` | `3.167e-17` | `0.994273` | **`4.257`** | `7.943` | **`8.826`** | **`10.250`** | **`13.370`** |
| FEM Eigen `h_edge = 30 nm`, `1L`, `Z = 600 nm` *(R-2)* | `5.27` | `7.447e-19` | `3.051e-17` | `0.995075` | `5.331 / 5.360` | `7.943 / 7.953` | `8.855` | — | — |
| FEM Eigen `h_edge = 10 nm`, `1L`, `Z = 600 nm` *(R-2)* | `1.76` | `1.059e-18` | `3.167e-17` | `0.994273` | **`4.663 / 4.695`** | `8.344 / 8.355` (`8.484`) | **`8.846–8.909`** | — | — |
| FEM Eigen `h_edge = 6 nm`, `1L`, `Z = 600 nm` *(pre-R-2)* | `1.05` | `1.160e-18` | `3.183e-17` | `0.994071` | **`4.509 / 4.526`** | **`8.457 / 8.485`** | **`8.862 / 8.910`** | — | — |

The sweep shows:

- **Sensitivity of the localized mode:** As the rim mesh and periodic images are refined,
  the reported FDM frequency rises for `M1` (`3.050 → 3.541 → 3.961 GHz`), FEM-TD
  climbs from `3.871 → 4.257 GHz` (while eliminating the coarse-mesh spurious rim band in
  `5.5–7.5 GHz`, which drops from `-13.06 dB` inc / `-25.57 dB` coh down to `-17.75 dB` inc /
  `-35.26 dB` coh), and FEM $k = 0$ Eigensolve descends from `5.414 / 5.436` → `4.663 / 4.695` →
  `4.509 / 4.526 GHz`.
  These runs show sensitivity to discretization and operator choice. They do not establish a
  continuum frequency for the localized mode.
  Meanwhile, `M2` converges to **`8.484–8.485 GHz`** (1 MHz agreement), `M3` stays locked at
  **`8.83–8.91 GHz`**. The high-frequency $\pm Y$ constriction mode `M7` appears in rim-refined
  FEM-TD at **`13.370 GHz`**, close to `2.5 nm` FDM (**`13.372 GHz`**) by **`2 MHz` (`0.015%`)**.
- **Consistent static exchange (R-2) A/B verification:** Enabling exact discrete static-exchange
  consistency (`FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE`) shifts the curved
  hole-edge doublet `M1` downward toward FEM-TD by **`-82.2 / -76.4 MHz` (`-1.5%`)** at
  `h_edge = 30 nm` (`5.414 / 5.436 → 5.331 / 5.360 GHz`) and **`-43.2 / -43.7 MHz` (`-0.92%`)** at
  `h_edge = 10 nm` (`4.706 / 4.738 → 4.663 / 4.695 GHz`), while shifting bulk `M3` by `< 4 MHz`
  (`0.04%`) and maintaining coupled residuals $\varepsilon_{\mathrm{full}} \le 3.36 \times 10^{-15}$
  (`h_edge = 10 nm`). Static-demag handoff consistency between Relax and Eigensolve satisfies
  `max_abs_parallel_shift <= 6.3e-8 A/m` across all meshes.
- **Airbox height and thickness-layer invariance:** Expanding the periodic airbox height from
  `Z = 600 nm` to `1600 nm` shifts all modes by `< 5 MHz` (`M1: 5.414/5.436 → 5.409/5.438 GHz`,
  `M2: 7.958/7.966 → 7.964/7.965 GHz`), confirming `Z = 600 nm` is already converged. Doubling
  through-thickness resolution from `1` to `2` layers shifts FDM (`5 nm`) by only `+27 MHz` on `M1`
  (`3.531 → 3.558 GHz`) and `-29 MHz` on `M4` (`10.493 → 10.464 GHz`).
- **Starting points for convergence studies:** For cross-solver FMR benchmarking of
  curved antidot magnonic crystals, use **FDM $\Delta x = \Delta y \le 5\ \mathrm{nm}$ ($\le 2.5\ \mathrm{nm}$
  for localized rim modes) with `images >= (32, 32, 0)`** and **FEM `edge_maximum_element_size <= 8–10 nm`
  (test finer meshes for localized rim modes). Check the frequency and mode profile under
  further refinement before interpreting agreement between lumped and consistent mass formulations.

### 5.4 Discretization, DOF, and wall-clock performance comparison

| Solver workflow | Hardware & precision | Spatial discretization | Active DOFs | Relax wall time | Main solve wall time | Total study wall time | Spectral postprocessing |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| **Part 1: FDM Time-Domain** | `RTX 4080 SUPER` · `f64` (`fdm_cuda`) | `100 × 100 × 1` (`10×10×20 nm`, `8,736` active cells) | `26,208` ($3 N_{\mathrm{mag}}$) | `20.58 s` (`3,959` LLG steps) | `~141.0 s` (`24,000` RK4 steps) | **`193.42 s`** | `0.35 s` (`cuda_cufft_full`) |
| **Part 2: FEM Time-Domain** | `RTX 4080 SUPER` · `f64` (`fem_native_gpu`) | `15,456` local / `13,952` periodic nodes, `81,580` tets (`2,160` mag nodes) | `46,368` field / `6,480` mag | `56.57 s` (`29` BB steps) | `~456.8 s` (`30,323` RK4 steps) | **`513.38 s`** | `0.46 s` (`cuda_cufft_full`) |
| **Part 3: FEM $k = 0$ Eigensolve** | Multi-core CPU · `f64` (`SLEPc/MUMPS`) | **Identical 1-layer FEM mesh** (`15,456` local / `13,952` periodic nodes) | `4,044` $q$ + `13,952` $\phi$ = **`17,996`** | **`18.64 s`** (`28` BB steps) | **`97.99 s`** (`28` modes, `~1e-15` res) | **`233.29 s`** | Native (`0 s`, exact modes) |

### 5.5 Practical guidance: choosing the right solver

- **Choose FDM Time-Domain GPU (Part 1)** for broadband sweeps (up to the sampling limit),
  nonlinear dynamics, and rectilinear geometries. This example took `193 s` and supports 2D/3D
  spatial FFT analysis. Refine the cell size below $l_{\mathrm{ex}}$ when resolving modes near curved
  boundaries.
- **Choose FEM Time-Domain GPU (Part 2)** when you need **curved, boundary-conforming geometries**
  (circular antidots, rings, cones, STL structures) combined with **nonlinear time-domain excitation**,
  arbitrary broadband pulses, or direct time-resolved transients without staircasing artifacts.
- **Choose FEM $k = 0$ Eigensolve (Part 3)** for linear eigenfrequencies and mode profiles in a
  selected frequency window. It returns dark and antisymmetric modes, with residuals near
  $10^{-15}$ and no FFT window broadening or finite-time spectral leakage. You can also inspect
  modal overlap, ellipticity, effective volume, and smooth 2D/3D `fem-surface` profiles. For these
  28 modes, the eigensolve took `233 s` on CPU; the FEM time-domain run took `513 s` on GPU.

---

## 6. Reproducible Stage-First Python Scripts

The scripts below reproduce the three Control Room workflows with FullMag's stage-first Python API.

### 6.1 Workflow A — FDM Time-Domain FMR (`fdm/gpu/double`)

```python
import fullmag as fm

nm, ps, ns, GHz, mT = 1e-9, 1e-12, 1e-9, 1e9, 1e-3

study = fm.study("py_mc_fmr_fdm")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.cell(10.0 * nm, 10.0 * nm, 20.0 * nm)
study.pbc(x=True, y=True, demag="truncated_images", images=(8, 8, 0))

film = fm.Box(size=(1000.0 * nm, 1000.0 * nm, 20.0 * nm), name="Py_Antidot")
hole = fm.Cylinder(radius=200.0 * nm, height=20.0 * nm, name="Hole")
body = study.geometry(film - hole, name="Py_Antidot")
body.Ms = 800.0e3
body.Aex = 13.0e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1.0, 0.0, 0.0)

study.exchange()
study.demag()
study.b_ext(100.0 * mT, 0.0, 0.0)

study.field_drives.add(
    fm.RegionalFieldDrive(
        id="rf-sinc",
        name="Uniform sinc pulse",
        target=fm.FieldTarget.global_domain(),
        amplitude_B_T=1.0 * mT,
        direction=(0.0, 0.0, 1.0),
        spatial_profile=fm.UniformFieldProfile(),
        waveform=fm.SincPulse(cutoff_hz=20.0 * GHz, t0=0.25 * ns),
        time_origin="stage_local",
        activation=fm.DriveActivation.stage_ids(["excite"]),
    )
)

study.solver(dt=0.25 * ps)
study.stages.add_relax(stage_id="relax", algorithm="llg_overdamped", dt=0.25 * ps, max_steps=10000, tolT=1.0e-6)
study.stages.add_run(stage_id="excite", until=6.0 * ns).autosave(
    fm.StageAutosave(
        target="py_mc_fmr_fdm",
        format="hdf5",
        layout="continuous",
        table=fm.TableAutosave(
            t_sampl=5.0 * ps,
            quantities=["step", "mx", "my", "mz", "e_ex", "e_demag", "e_total", "max_torque_T"],
        ),
        fields=[fm.FieldAutosave("m", every=12.5 * ps)],
    )
)
```

### 6.2 Workflow B — FEM Time-Domain FMR (`fem/gpu/double`, 1-layer periodic mesh)

```python
import fullmag as fm

nm, ps, ns, GHz, mT = 1e-9, 1e-12, 1e-9, 1e9, 1e-3

study = fm.study("py_mc_fmr_fem_td")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(1000.0 * nm, 1000.0 * nm, 600.0 * nm), center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.universe.mesh(minimum_element_size=40.0 * nm, maximum_element_size=150.0 * nm, growth_rate=1.6)
study.pbc(x=True, y=True, demag="periodic_airbox_k0")

film = fm.Box(size=(1000.0 * nm, 1000.0 * nm, 20.0 * nm), name="Py_Antidot")
hole = fm.Cylinder(radius=200.0 * nm, height=20.0 * nm, name="Hole")
body = study.geometry(film - hole, name="Py_Antidot")
body.Ms = 800.0e3
body.Aex = 13.0e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
body.mesh.thin_film(
    minimum_element_size=12.0 * nm,
    maximum_element_size=40.0 * nm,
    edge_maximum_element_size=30.0 * nm,
    corner_maximum_element_size=30.0 * nm,
    layers=1,
    order=1,
)

study.exchange()
study.demag(realization="poisson_robin")
study.b_ext(100.0 * mT, 0.0, 0.0)

study.field_drives.add(
    fm.RegionalFieldDrive(
        id="rf-sinc",
        name="Broadband FMR sinc Pulse",
        target=fm.FieldTarget.global_domain(),
        amplitude_B_T=1.0 * mT,
        direction=(0.0, 0.0, 1.0),
        spatial_profile=fm.UniformFieldProfile(),
        waveform=fm.SincPulse(cutoff_hz=20.0 * GHz, t0=0.25 * ns),
        time_origin="stage_local",
        activation=fm.DriveActivation.stage_ids(["excite"]),
    )
)

study.solver(dt=0.2 * ps)
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=500, tolA=1.0)
study.stages.add_run(stage_id="excite", until=6.0 * ns).autosave(
    fm.StageAutosave(
        target="py_mc_fmr_fem",
        format="hdf5",
        layout="continuous",
        table=fm.TableAutosave(
            t_sampl=5.0 * ps,
            quantities=["t", "mx", "my", "mz", "e_ex", "e_demag", "e_total"],
        ),
        fields=[fm.FieldAutosave("m", every=12.5 * ps)],
    )
)
```

### 6.3 Workflow C — FEM $k = 0$ Eigensolve (`fem/cpu/double`, identical 1-layer mesh)

```python
import fullmag as fm

nm, GHz, mT = 1e-9, 1e9, 1e-3

study = fm.study("py_mc_fmr_fem_eigen_k0")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(1000.0 * nm, 1000.0 * nm, 600.0 * nm), center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.universe.mesh(minimum_element_size=40.0 * nm, maximum_element_size=150.0 * nm, growth_rate=1.6)
study.pbc(x=True, y=True, demag="periodic_airbox_k0")

film = fm.Box(size=(1000.0 * nm, 1000.0 * nm, 20.0 * nm), name="Py_Antidot")
hole = fm.Cylinder(radius=200.0 * nm, height=20.0 * nm, name="Hole")
body = study.geometry(film - hole, name="Py_Antidot")
body.Ms = 800.0e3
body.Aex = 13.0e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
body.mesh.thin_film(
    minimum_element_size=12.0 * nm,
    maximum_element_size=40.0 * nm,
    edge_maximum_element_size=30.0 * nm,
    corner_maximum_element_size=30.0 * nm,
    layers=1,
    order=1,
)

study.exchange()
study.demag(realization="poisson_robin")
study.b_ext(100.0 * mT, 0.0, 0.0)

study.save("spectrum")
study.save("mode", all_modes=True)

study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=500, tolA=1.0)
study.stages.add_eigenmodes(
    stage_id="eigen_gamma",
    count=28,
    target="frequency_window",
    frequency_min=2.5 * GHz,
    frequency_max=11.5 * GHz,
    operator="full_2x2",
    include_demag=True,
    damping_policy="ignore",
    normalization="unit_l2",
    equilibrium_source="relax",
    magnetostatic_bc="periodic_airbox_k0",
    bc={"kind": "periodic", "pair_ids": ["x_faces", "y_faces"]},
    k_vector=(0.0, 0.0, 0.0),
)
```

---

## 7. References and Further Reading

1. S. Neusser and D. Grundler, *Magnonics: Spin Waves on the Nanoscale*, Adv. Mater. **21**, 2927–2932 (2009).
2. S. Neusser, B. Botters, and D. Grundler, *Localization, confinement, and field-controlled propagation of spin waves in $\mathrm{Ni}_{80}\mathrm{Fe}_{20}$ antidot lattices*, Phys. Rev. B **78**, 054406 (2008).
3. S. Tacchi, M. Madami, G. Gubbiotti, G. Carlotti, A. O. Adeyeye, S. Neusser, B. Botters, and D. Grundler, *Angular dependence of magnetic normal modes in $\mathrm{NiFe}$ antidot lattices with different lattice symmetry*, IEEE Trans. Magn. **46**, 172–178 (2010).
4. M. Krawczyk and D. Grundler, *Review and prospects of magnonic crystals and devices with reprogrammable band structure*, J. Phys.: Condens. Matter **26**, 123202 (2014).
5. M. d'Aquino, C. Serpico, G. Miano, and C. Forestiere, *A novel formulation for the numerical computation of magnetization modes in complex micromagnetic systems*, J. Comput. Phys. **228**, 6130–6149 (2009).
6. G. Strang and G. Fix, *An Analysis of the Finite Element Method*, 2nd ed., Wellesley–Cambridge Press (2008) — consistent vs. lumped linear mass-matrix dispersion analysis.

For the finite-element magnetostatic approach, see C. Abert et al.,
*magnum.fe: A micromagnetic finite-element simulation code based on FEniCS*,
J. Magn. Magn. Mater. **345**, 29–35 (2013),
[DOI](https://doi.org/10.1016/j.jmmm.2013.05.051). P. Pirro et al. discuss the broader
context in *Advances in coherent magnonics*
([DOI](https://doi.org/10.1038/s41578-021-00332-w)).

**Related FullMag documentation:**

- {doc}`control-room-spin-wave-dispersion` — end-to-end GPU FDM Damon–Eshbach spin-wave dispersion tutorial with interactive 2D/3D plots.
- {doc}`control-room-perforated-film` — introductory Boolean subtraction workflow in Control Room.
- {doc}`/numerical-methods/demag-solvers/periodic-demag` — FDM finite-image Newell convolution vs. FEM reduced periodic Poisson-airbox formulation.
- {doc}`/numerical-methods/eigensolvers/linearized-llg` — coupled $(q, \phi)$ linearized LLG descriptor pencil, Schur complement, and residual certification.
- {doc}`/numerical-methods/meshing/fem/ferromagnet/thin-film-tetrahedral` — single- and multi-layer thin-film tetrahedral FEM meshing.
- {doc}`/python-api/studies/eigenmodes` — complete `fm.Eigenmodes` and `study.stages.add_eigenmodes(...)` reference.
- {doc}`/frontend/inspectors/analysis-and-frequency-domain` — Control Room spectral, FMR, and 3D modal visualization controls.
