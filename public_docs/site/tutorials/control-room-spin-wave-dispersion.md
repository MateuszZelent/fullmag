---
title: Spin-Wave Dispersion in a Permalloy Waveguide (FDM GPU)
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-control-room-spin-wave-dispersion)=
# Spin-Wave Dispersion in a Permalloy Waveguide (FDM GPU)

Compute, stream, postprocess, and quantitatively validate the full dipole–exchange
Damon–Eshbach spin-wave dispersion $S(k_x, f)$ of a nanoscale Permalloy
($\mathrm{Ni}_{80}\mathrm{Fe}_{20}$) strip waveguide from start to finish in the FullMag
Control Room. Starting from an empty workspace, this tutorial walks through every choice—from
selecting the **FDM · GPU CUDA · Double (f64)** solver engine and authoring absorbing boundary
layers and a broadband space–time $\operatorname{sinc}$ microwave antenna, to streaming
continuous HDF5 magnetization trajectories, computing the 2D space–time Fourier transform on
GPU (`cuFFT`), fitting the finite-width Kalinikos–Slavin waveguide theory, and exporting
presentation-ready 3D dispersion surfaces with embedded scientific axes.

All three interactive figures embedded on this page are driven directly by real simulation
output from the `py_sw_de.h5` run documented below. You need a running Control Room with CUDA
GPU support (or CPU fallback for shorter runs); see {doc}`/getting-started/installation` to launch
it and {doc}`/getting-started/choosing-a-solver` for solver selection guidance.

| Study parameter | Value | Physical / numerical role |
| --- | --- | --- |
| Solver & precision | **FDM · GPU (CUDA) · Double (`f64`)** | FFT-accelerated demag + low-noise spectral floor |
| Waveguide geometry | $L_x \times w \times d = 2000 \times 200 \times 5\ \mathrm{nm}^3$ | Thin-film Permalloy magnonic strip |
| Structured grid | $400 \times 40 \times 1$ cells ($\Delta x = \Delta y = \Delta z = 5\ \mathrm{nm}$) | Cell size $< l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$ |
| Material (Permalloy) | $M_s = 800\ \mathrm{kA/m}$, $A_{\mathrm{ex}} = 13\ \mathrm{pJ/m}$, $\alpha = 0.008$ | Standard low-damping metallic ferromagnet |
| External bias field | $\mathbf{B}_0 = (0,\, 0.100,\, 0)\ \mathrm{T}$ along $+\hat{\mathbf{y}}$ | Transverse magnetization ($\mathbf{k} \parallel \hat{\mathbf{x}} \perp \mathbf{B}_0$, DE) |
| Absorbing boundaries | $X\pm$ ends, width $W = 200\ \mathrm{nm}$, quadratic $\Delta\alpha_{\max} = 0.5$ | Suppresses Fabry–Pérot end reflections |
| Broadband antenna | Space–time $\operatorname{sinc}$: $\Lambda_x = 25\ \mathrm{nm}$, $f_c = 30\ \mathrm{GHz}$, $t_0 = 300\ \mathrm{ps}$, $B_0^{\mathrm{rf}} = 2\ \mathrm{mT}\,\hat{\mathbf{z}}$ | Uniform excitation up to $k_{\max} = 251\ \mathrm{rad/\mu m}$, $30\ \mathrm{GHz}$ |
| Dynamics & streaming | $T = 10\ \mathrm{ns}$, $\Delta t_{\mathrm{RK4}} = 0.1\ \mathrm{ps}$, continuous HDF5 every $\Delta t_s = 12.5\ \mathrm{ps}$ | $801$ frames, $f_{\mathrm{Nyq}} = 40\ \mathrm{GHz}$, $\Delta f = 0.1\ \mathrm{GHz}$ |

---

## 1. Physical Model and Spectral Experiment Design

Before opening the Control Room, it is helpful to establish the governing micromagnetic
equations and the analytical reference models that will later validate every feature of the
simulated dispersion map.

### 1.1 Micromagnetic equation of motion and discretization scale

The unit magnetization field $\mathbf{m}(\mathbf{r}, t) = \mathbf{M}(\mathbf{r}, t) / M_s$
evolves according to the Landau–Lifshitz–Gilbert (LLG) equation:

$$\frac{\partial \mathbf{m}}{\partial t} = -\frac{\gamma_0}{1 + \alpha^2} \left( \mathbf{m} \times \mathbf{H}_{\mathrm{eff}} + \alpha\, \mathbf{m} \times (\mathbf{m} \times \mathbf{H}_{\mathrm{eff}}) \right),$$

where $\gamma_0 = \mu_0 \gamma \approx 2.2128 \times 10^5\ \mathrm{m\,A^{-1}\,s^{-1}}$
($\gamma / 2\pi = 28.025\ \mathrm{GHz/T}$), $\alpha(\mathbf{r})$ is the spatially varying
Gilbert damping parameter, and the total effective field combines exchange, magnetostatic
demagnetization, static Zeeman bias, and the space–time microwave excitation:

$$\mathbf{H}_{\mathrm{eff}}(\mathbf{r}, t) = \frac{2 A_{\mathrm{ex}}}{\mu_0 M_s} \nabla^2 \mathbf{m} + \mathbf{H}_{\mathrm{demag}}[\mathbf{m}] + \frac{\mathbf{B}_0}{\mu_0} + \frac{\mathbf{B}_{\mathrm{rf}}(\mathbf{r}, t)}{\mu_0}.$$

The magnetostatic exchange length of Permalloy sets the upper limit on spatial discretization:

$$l_{\mathrm{ex}} = \sqrt{\frac{2 A_{\mathrm{ex}}}{\mu_0 M_s^2}} = \sqrt{\frac{2 \times 13\ \mathrm{pJ/m}}{4\pi \times 10^{-7} \times (800\ \mathrm{kA/m})^2}} \approx 5.69\ \mathrm{nm}.$$

Choosing an isotropic cell size $\Delta x = \Delta y = \Delta z = 5\ \mathrm{nm} < l_{\mathrm{ex}}$
resolves both short-wavelength exchange spin waves and the transverse demagnetizing edge wells
while keeping the $5\ \mathrm{nm}$ film thickness to a single vertical layer ($N_z = 1$), since the
first perpendicular standing spin-wave (PSSW, $p = 1$) mode lies above $100\ \mathrm{GHz}$ for
$d = 5\ \mathrm{nm}$.

### 1.2 Infinite-film Kalinikos–Slavin vs. finite-width waveguide theory

In an **infinitely extended** thin ferromagnetic film of thickness $d$ magnetized in-plane by an
internal field $B_{\mathrm{int}}$, the fundamental ($p = 0$) dipole–exchange spin-wave dispersion
is given by the Kalinikos–Slavin relation:

$$f_{\mathrm{KS}}(k, \varphi_k) = \frac{\gamma}{2\pi} \sqrt{\left(B_{\mathrm{int}} + \mu_0 M_s l_{\mathrm{ex}}^2 k^2 + \mu_0 M_s \left[1 - P(kd)\right]\right)\left(B_{\mathrm{int}} + \mu_0 M_s l_{\mathrm{ex}}^2 k^2 + \mu_0 M_s P(kd)\sin^2\varphi_k\right)},$$

where $P(kd) = 1 - \frac{1 - e^{-kd}}{kd}$ is the thin-film dipolar matrix element and
$\varphi_k$ is the angle between the wavevector $\mathbf{k}$ and the static magnetization
$\mathbf{M}_0$:

- **Damon–Eshbach (DE, magnetostatic surface wave)** geometry: $\varphi_k = \pi/2$ ($\mathbf{k} \perp \mathbf{M}_0$), where the dipolar term increases $f(k)$ monotonically with positive group velocity $v_g = 2\pi\,\partial f / \partial k > 0$.
- **Backward Volume (BV)** geometry: $\varphi_k = 0$ ($\mathbf{k} \parallel \mathbf{M}_0$), where $1 - P(kd)$ initially decreases the frequency, producing negative group velocity $v_g < 0$ at small $k$ before the quadratic exchange term overtakes it.
- **Kittel uniform ferromagnetic resonance (FMR)** limit ($k \to 0$): $P(0) = 0$, giving
  $f_0 = \frac{\gamma}{2\pi}\sqrt{B_{\mathrm{int}}(B_{\mathrm{int}} + \mu_0 M_s)}$.

In a **finite-width** transversely magnetized strip ($w = 200\ \mathrm{nm}$, $d = 5\ \mathrm{nm}$),
three finite-size and discretization effects produce a measurable, physically meaningful shift
relative to the 1D infinite-film curve evaluated at $B_{\mathrm{int}} = B_0 = 100\ \mathrm{mT}$:

1. **Static transverse shape demagnetization:** Magnetic surface charges along the long edges
   ($y = \pm w/2$) create a static demagnetizing field opposing $\mathbf{B}_0$. At the strip
   center ($y = 0$), the analytical slab formula yields

   $$B_{\mathrm{demag},y}(0) = -\frac{2 \mu_0 M_s}{\pi} \arctan\!\left(\frac{d}{w}\right) = -\frac{2 \times 1005.3\ \mathrm{mT}}{\pi} \arctan\!\left(\frac{5}{200}\right) = -16.00\ \mathrm{mT},$$

   lowering the central internal field from $100.0\ \mathrm{mT}$ to
   $B_{\mathrm{int},y}(0) \approx 84.0\ \mathrm{mT}$ (our relaxed GPU simulation gives
   $B_{\mathrm{demag},y}(0) = -15.92\ \mathrm{mT}$ and $B_{\mathrm{int},y}(0) = 84.08\ \mathrm{mT}$).
   Closer to the edges, $B_{\mathrm{int},y}(y)$ drops below zero down to $-155.3\ \mathrm{mT}$,
   forming two localized edge potential wells.
2. **Transverse waveguide quantization and dipolar pinning:** Confinement across the width $w$
   quantizes the transverse wavevector into discrete waveguide subbands
   $k_{\perp, n_y} = (n_y + 1)\pi / w_{\mathrm{eff}}$ ($n_y = 0, 1, 2, \dots$), where the
   Guslienko dipolar pinning parameter $d_{\mathrm{pin}} = \frac{2\pi}{p_{\mathrm{asp}} [1 - 2\ln(p_{\mathrm{asp}})]}$
   with aspect ratio $p_{\mathrm{asp}} = d/w = 0.025$ yields $d_{\mathrm{pin}} \approx 30.0$ and
   an effective width $w_{\mathrm{eff}} = w \frac{d_{\mathrm{pin}}}{d_{\mathrm{pin}} - 2} \approx 213.3\ \mathrm{nm}$.
   Because the RF excitation is uniform across $y$ (even symmetry), only **symmetric** waveguide
   subbands ($n_y = 0, 2, 4, \dots$) couple strongly to the antenna. The total in-plane wavevector
   is therefore $k_{\mathrm{eff}} = \sqrt{k_x^2 + k_{\perp, n_y}^2}$ with oblique propagation angle
   $\sin^2\varphi_{\mathrm{eff}} = k_x^2 / k_{\mathrm{eff}}^2$.
3. **Discrete FDM exchange stiffness at high $k_x$:** A 6-point central finite-difference
   Laplacian on cell spacing $\Delta x$ replaces the continuum exchange wavenumber $k_x^2$ by

   $$\tilde{k}_x^2 = \left[\frac{2}{\Delta x}\sin\!\left(\frac{k_x \Delta x}{2}\right)\right]^2.$$

   At $k_x = 120\ \mathrm{rad/\mu m}$ ($\Delta x = 5\ \mathrm{nm}$), $k_x\Delta x / 2 = 0.30\ \mathrm{rad}$,
   producing a $-3\%$ lattice softening of the exchange stiffness—exact and predictable.

### 1.3 Broadband $\operatorname{sinc}$ excitation, Nyquist budget, and ABL design

To map the entire dispersion branch in a **single** time-domain simulation rather than sweeping
dozens of monochromatic frequencies, we inject a separable space–time $\operatorname{sinc}$
microwave field polarized along $+\hat{\mathbf{z}}$ (orthogonal to $\mathbf{M}_0 \parallel +\hat{\mathbf{y}}$):

$$\mathbf{B}_{\mathrm{rf}}(x, t) = B_0^{\mathrm{rf}}\, \operatorname{sinc}\!\left(\frac{2\pi x}{\Lambda_x}\right) \operatorname{sinc}\!\left(2\pi f_c (t - t_0)\right)\hat{\mathbf{e}}_z, \qquad \operatorname{sinc}(u) \equiv \frac{\sin u}{u}.$$

Its 2D Fourier transform is a clean rectangular box in $(k_x, f)$ space with uniform spectral
weight across $|k_x| \le k_{\max} = 2\pi / \Lambda_x$ and $0 \le f \le f_c$:

- Setting $\Lambda_x = 25\ \mathrm{nm}$ gives $k_{\max} = 251.3\ \mathrm{rad/\mu m}$ (well below the grid Nyquist limit $\pi / \Delta x = 628.3\ \mathrm{rad/\mu m}$).
- Setting $f_c = 30\ \mathrm{GHz}$ and pulse center $t_0 = 300\ \mathrm{ps}$ (nine full oscillation cycles before the peak) preserves causal pulse symmetry.
- Choosing a small linear-regime amplitude $B_0^{\mathrm{rf}} = 2\ \mathrm{mT}$ prevents nonlinear four-magnon scattering and harmonic generation.
- Sampling the magnetization every $\Delta t_s = 12.5\ \mathrm{ps}$ gives a temporal Nyquist frequency $f_{\mathrm{Nyq}} = \frac{1}{2\Delta t_s} = 40\ \mathrm{GHz} > f_c$, leaving a $10\ \mathrm{GHz}$ anti-aliasing guard band.
- Integrating for $T = 10\ \mathrm{ns}$ produces $N_t = 801$ frames with raw frequency resolution $\Delta f = 1 / T = 0.10\ \mathrm{GHz}$ ($0.05\ \mathrm{GHz}$ after $2\times$ zero-padding).
- Adding $200\ \mathrm{nm}$ quadratic absorbing boundary layers at $x = \pm 1000\ \mathrm{nm}$ ($\alpha_{\mathrm{eff}}(u) = 0.008 + 0.5 u^2$) eliminates reflected standing waves while preserving a $1600\ \mathrm{nm}$ reflection-free central analysis region ($\Delta k_x = 2\pi / 1.6\ \mathrm{\mu m} = 3.93\ \mathrm{rad/\mu m}$, or $1.96\ \mathrm{rad/\mu m}$ after $2\times$ zero-padding).

---

## 2. Choose the Solver Engine, GPU Device, and Precision

1. Open the Control Room **Start Screen** and click **New FDM Simulation** (or choose
   **File → New Simulation** from the top bar).
2. Enter the study name `py_sw_de`.
3. Configure the execution lane:
   - **Solver engine:** **FDM** (Structured finite-difference grid—ideal for planar waveguides because the demagnetizing convolution runs in $O(N \log N)$ via FFT).
   - **Compute device:** **GPU (CUDA)**. A $100{,}000$-step dynamic trajectory with full 3D dipole–dipole demagnetization runs orders of magnitude faster on GPU via device-resident RK4 integration and `cuFFT`.
   - **Floating-point precision:** **Double (`f64`)**. Double precision keeps numerical round-off well below the $-40\ \mathrm{dB}$ spectral floor needed to resolve weak higher-order transverse waveguide modes ($n_y = 2, 4, 6$).
4. Click **Create Simulation**. The Control Room opens with an empty **Model** tree and an
   interactive 3D WebGL viewport.

---

## 3. Create the Waveguide Geometry

1. Press **Ctrl+Shift+P** to open **Command Search** (or use the **Geometry** ribbon tab) and
   select **Add Box**.
2. In the **Geometry Inspector**, enter the strip waveguide dimensions:

   | Inspector field | Value |
   | --- | ---: |
   | New object name | `Py_Waveguide` |
   | Region | `Waveguide` |
   | Center $(x, y, z)$ | `(0, 0, 0) nm` |
   | Size $L_x$ (propagation axis) | `2000 nm` |
   | Size $L_y$ (strip width $w$) | `200 nm` |
   | Size $L_z$ (thickness $d$) | `5 nm` |

3. Click **Apply**. The $2\ \mathrm{\mu m}$ Permalloy strip appears centered at the origin in the
   3D viewport, spanning $x \in [-1000, +1000]\ \mathrm{nm}$ and $y \in [-100, +100]\ \mathrm{nm}$.

---

## 4. Assign Permalloy Material Parameters and Initial Texture

1. In the **Model** tree, expand `Py_Waveguide` and select its **Material** node.
2. Set **Material ID** to `material:permalloy` and **Display name** to `Permalloy`.
3. Enable saturation magnetization, exchange stiffness, and Gilbert damping, enter the values
   below, and click **Apply**:

   | Material parameter | Value |
   | --- | ---: |
   | Saturation magnetization, $M_s$ | `800 kA/m` (`800e3 A/m`) |
   | Exchange stiffness, $A_{\mathrm{ex}}$ | `13 pJ/m` (`13e-12 J/m`) |
   | Gilbert damping, $\alpha$ | `0.008` |

4. Select `Py_Waveguide → Magnetic Texture`. Choose **Uniform**, set **Direction** to
   **(0, 1, 0)** ($+\hat{\mathbf{y}}$, transverse to the long waveguide axis), and click
   **Apply Texture**.

---

## 5. Enable Physics, Absorbing Boundaries, and the Broadband `sinc` Antenna

Each physical term is authored explicitly in the **Model** tree or **Physics** ribbon so the
Hamiltonian stays transparent and reproducible (see
{doc}`/frontend/inspectors/physics-antennas-and-transport` and
{doc}`/frontend/inspectors/absorbing-boundaries`).

### 5.1 Exchange, demagnetization, and static Zeeman bias

1. Under `Py_Waveguide → Physics`, open **Exchange**, toggle **Enable Hamiltonian term**, and
   click **Apply**.
2. Open **Demagnetization** (stray field), verify it is **Enabled** (using GPU FFT demag), and
   click **Apply**.
3. Open **Global Physics → Zeeman** (or **Physics → External Field**), set a uniform static bias
   field **$\mathbf{B}_{\mathrm{ext}} = (0,\, 0.1,\, 0)\ \mathrm{T}$** (`100 mT` along $+\hat{\mathbf{y}}$),
   and click **Apply**.

### 5.2 Absorbing boundary layers (ABL) on $x\pm$ ends

1. Select `Py_Waveguide` in the **Model** tree, open the **Physics** ribbon, and click **Add ABL**.
2. In the **Absorbing Boundary** inspector, configure a symmetric end-absorber layer and click
   **Apply**:

   | ABL inspector field | Value |
   | --- | ---: |
   | Layer name | `X-End Absorbers` |
   | Geometry | **Object faces** → select both **`x-`** and **`x+`** |
   | Frame | **Object coordinates** |
   | Total width $W$ | `200 nm` (`2e-7 m`) |
   | Ramp width $L$ | `200 nm` (`2e-7 m`, pure ramp from interior edge) |
   | Maximum added damping $\Delta\alpha_{\max}$ | `0.5` ($\alpha_{\mathrm{eff}}$ rises from `0.008` to `0.508`) |
   | Profile | **`quadratic`** ($p(u) = u^2$) |

### 5.3 Broadband space–time `sinc` microwave antenna

1. Open **Physics → Add Field Drive** (or **Command Search → Add Regional Field Drive**).
2. Configure the localized excitation so it activates **only** during the dynamic stage (never
   during relaxation) and click **Apply**:

   | Field-drive inspector field | Value |
   | --- | ---: |
   | Drive ID / Name | `sinc_de_antenna` / `Broadband DE sinc Antenna` |
   | Target | Object `Py_Waveguide` |
   | Spatial profile | **Sinc** along axis `(1, 0, 0)`, **Period** `25 nm`, **Center** `0 nm`, **Window** `None` |
   | Temporal waveform | **Sinc pulse**, **Cutoff frequency $f_c$** `30 GHz`, **Delay $t_0$** `300 ps` |
   | Amplitude $B_0^{\mathrm{rf}}$ | `2 mT` (`0.002 T`) |
   | Polarization direction | `(0, 0, 1)` ($+\hat{\mathbf{z}}$, perpendicular to $\mathbf{M}_0 \parallel +\hat{\mathbf{y}}$) |
   | Time origin & Activation | `stage_local` · **Dynamics stage only** (`run_de_dynamics`) |

```{tip}
Use the live **Sinc Pulse Preview** inside the Field Drive inspector to confirm that the temporal
envelope starts near zero at $t = 0$, peaks cleanly at $t_0 = 300\ \mathrm{ps}$, and delivers flat
spectral excitation up to $f_c = 30\ \mathrm{GHz}$.
```

---

## 6. Build the Structured FDM Grid and Inspect $\alpha(x)$

1. Select **Mesh** in the **Model** tree (see {doc}`/frontend/meshing/fdm-grid-view`).
2. Choose **Cell size** mode and enter **`5 nm`** for **X**, **Y**, and **Z**.
3. Click **Save & Build Grid**, review the summary confirming **$400 \times 40 \times 1 = 16{,}000$**
   active magnetic cells, and click **Build Grid & Materialize Masks**.
4. Wait for **FDM Grid Build Complete**.
5. *Optional pre-flight verification:* Open `Py_Waveguide → Visualization`, switch to **Shaded**,
   and set **Quantity source** to **Material $\alpha$**. Confirm that the central $1600\ \mathrm{nm}$
   shows uniform $\alpha = 0.008$ while both $200\ \mathrm{nm}$ ends smoothly ramp to
   $\alpha = 0.508$.

---

## 7. Author the Two-Stage Study and Continuous HDF5 Streaming

A clean spin-wave dispersion measurement requires two strictly separated stages (see
{doc}`/frontend/inspectors/studies-and-stages` and {doc}`/python-api/outputs/autosave`):

1. **Stage 1 — Equilibrium Relaxation (`Relax`):**
   - Select **Study → Stages** and run **Add Relax Stage** (`stage_id = relax_eq`).
   - Choose the **Projected Gradient (Barzilai–Borwein)** minimizer (or damped LLG relaxation)
     with torque tolerance `tolT = 1e-8 T` and `max_steps = 2000`.
   - Confirm that the `sinc` antenna is **inactive** in this stage and click **Apply**.
   - This relaxes the strip from uniform $(0, 1, 0)$ into the exact finite-width ground state,
     establishing the static demagnetizing field $B_{\mathrm{demag},y}(y)$ before excitation begins.
2. **Stage 2 — Broadband Spin-Wave Dynamics (`Run`) with Continuous HDF5 Streaming:**
   - Choose **Add Run Stage** (`stage_id = run_de_dynamics`).
   - Set **Duration (`until`)** to **`10 ns`** (`1e-8 s`), integrator **RK4** with fixed time step
     **`fix_dt = 0.1 ps`** (`1e-13 s`, $100{,}000$ total integration steps), and bind the
     `sinc_de_antenna` field drive to this stage.
   - Under **Stage Autosave / Continuous Output**, configure the time-series archive:

     | Autosave setting | Value | Why it matters |
     | --- | --- | --- |
     | Format | **HDF5 (`py_sw_de.h5`)** | Single self-describing archive readable by GPU postprocessing and Python `h5py` |
     | Layout | **`continuous`** | Streams frames sequentially into extensible chunked HDF5 datasets as time advances |
     | Field quantity | **`m`** (3-component unit magnetization) | Stores full 3D $(m_x, m_y, m_z)$ grid per frame |
     | Sampling period $\Delta t_s$ | **`12.5 ps`** (`1.25e-11 s`) | $f_{\mathrm{Nyq}} = 40\ \mathrm{GHz} > f_c = 30\ \mathrm{GHz}$, yielding $801$ frames ($t = 0\dots 10\ \mathrm{ns}$) |
     | Scalar table | `t, step, mx, my, mz, E_total` every `12.5 ps` | Drives live Control Room telemetry charts during the run |

   - Click **Apply**.

```{note}
**How continuous HDF5 streaming works under the hood:** Instead of accumulating all $801$
three-component magnetization snapshots in GPU VRAM or writing $801$ separate files, the runtime
creates an extensible chunked HDF5 dataset once at stage start and streams each sampled GPU
frame to disk asynchronously on the $12.5\ \mathrm{ps}$ cadence. Memory usage remains constant
regardless of trajectory length, and if a long run is monitored live, completed frames are
immediately inspectable.
```

---

## 8. Run on GPU and Explore Real-Time Waveguide Dynamics

1. Click **Compute** in the top bar (or press **F5**).
2. Open the **Operations** and **Telemetry** footer panels to monitor execution:
   - **Stage 1 (`relax_eq`)** converges within seconds to the finite-width equilibrium state.
   - **Stage 2 (`run_de_dynamics`)** integrates $100{,}000$ RK4 steps on CUDA GPU while
     continuously streaming `801` magnetization frames into `py_sw_de.h5`.
3. When the run status reaches **Completed**, switch the 3D viewport or playback scrubber to
   inspect $\Delta m_z(x, y, t)$ propagating outward from $x = 0$ and vanishing smoothly inside the
   left and right $200\ \mathrm{nm}$ ABL regions.

Use **Interactive Figure 1** below to explore the actual `py_sw_de.h5` simulation output directly
in your browser: scrub or play the real 2D spin-wave snapshots $\Delta m_z(x, y, t)$, switch to
**Internal Field $B_{\mathrm{int}}(y)$** to examine the static transverse demagnetization profile
and negative-field edge wells, or inspect the **$\operatorname{sinc}$ Antenna & $30\ \mathrm{GHz}$ Band**.

<div
  class="fm-doc-fig"
  data-fm-interactive="waveguide-dynamics"
  data-src="_static/data/py-sw-de-tutorial-data.json"
></div>

---

## 9. Compute 2D Space–Time Dispersion $S(k_x, f)$ on GPU (`cuFFT`)

With `py_sw_de.h5` stored in the session results, transform the real-space time series
$\mathbf{m}(x, y, t)$ into reciprocal space without leaving Control Room:

1. Switch to the **Analyze** workspace (or open **Results → Postprocessing** from the ribbon)
   and select the completed `py_sw_de.h5` trajectory.
2. Create a **2D Space–Time Dispersion $S(k, f)$** postprocessing job with the following settings:

   | Postprocessing parameter | Value | Physical effect |
   | --- | --- | --- |
   | Component | **`m_z`** | Captures dynamic out-of-plane spin-wave precession cleanly without DC bias |
   | Equilibrium subtraction | **`Initial`** ($\Delta m_z = m_z(t) - m_z(0)$) | Removes static ground-state magnetization before FFT |
   | Propagation axis | **`X`** ($k_x$, Damon–Eshbach $\mathbf{k} \perp \mathbf{B}_0$) | Resolves bidirectional $+k_x$ and $-k_x$ propagation |
   | Spatial ROI crop | **Exclude ABL** ($x \in [-800, +800]\ \mathrm{nm}$, $320$ cells) | Eliminates heavily damped end zones from the spatial FFT |
   | Windowing (space & time) | **`Hann`** | Suppresses spectral leakage sidelobes across $40\ \mathrm{dB}$ dynamic range |
   | Zero-padding | **`2×`** in $x$ and $t$ | Smooths discrete bin interpolation ($\Delta k_x \approx 1.96\ \mathrm{rad/\mu m}$, $\Delta f = 0.05\ \mathrm{GHz}$) |
   | Transverse $y$-reduction | **Incoherent power average** $\frac{1}{N_y}\sum_y \|\tilde{m}_z(k_x, y, f)\|^2$ | Preserves both $n_y = 0$ fundamental and higher transverse subbands ($n_y = 2, 4, \dots$) |

3. Click **Run Postprocessing**. The GPU `cuFFT` pipeline computes the full $640 \times 795$
   spectral density matrix $S(k_x, f)$ in a fraction of a second and opens it directly in
   **Analyze → Dispersion** (see {doc}`/frontend/inspectors/analysis-and-frequency-domain`).

---

## 10. Analyze Dispersion, Fit Waveguide Theory, and Export 3D Figures

### 10.1 Interactive 2D $S(k_x, f)$ map and finite-width waveguide overlays

When you first open **Analyze → Dispersion**, the default analytical reference is the 1D
infinite-film Kalinikos–Slavin curve evaluated at the full applied field $\mu_0 H_0 = 100\ \mathrm{mT}$
(Figure 1 below). Immediately, you will observe that the simulated Permalloy waveguide branch sits
slightly below the infinite-film curve (by $-0.3$ to $-0.9\ \mathrm{GHz}$) and displays faint
parallel branches above the main parabolic valley.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/01-dispersion-skf-infinite-vs-sim.png
:alt: Control Room Analyze Dispersion view showing the zoomed GPU S(k, f) heatmap and analytical comparison
:class: fm-ui-figure
:width: 100%

Control Room **Analyze → Dispersion** tab showing the real GPU-computed $S(k_x, f)$ map of
`py_sw_de.h5` zoomed onto the active wavevector band alongside the live analytical inspector.
```

To interpret both features quantitatively in Control Room:

1. **Zoom & inspect the $S(k_x, f)$ heatmap:** Scroll with the mouse wheel (or click **`+` / `−` / Reset**)
   and drag to pan into $k_x \in [-160, +160]\ \mathrm{rad/\mu m}$, $f \in [0, 34]\ \mathrm{GHz}$
   in **Log dB** scale.
2. **Enable Finite-Width Waveguide Confinement** in the right-hand **Spin-Wave Model** panel:
   - Set **Waveguide Width $w$** to **`200 nm`**.
   - Keep **Internal Field** on **Auto Demag** (which automatically computes
     $B_{\mathrm{demag},y}(0) = -16.0\ \mathrm{mT} \Rightarrow B_{\mathrm{int}} = 84.0\ \mathrm{mT}$
     and Guslienko effective width $w_{\mathrm{eff}} = 213.3\ \mathrm{nm}$).
   - Enable **Transverse Subbands ($n_y = 2, 4$)**, **Kittel $f_0$**, and **FDM Lattice Exchange
     ($\Delta x = 5\ \mathrm{nm}$)**.
3. **Inspect the 1D Cut chart:** The lower 1D dispersion cut overlays the analytical waveguide
   curve $f(k_x)$, the group velocity $v_g(k_x)$ (in $\mathrm{km/s}$), and the **SNR-filtered
   `S(k, f) Sim Ridge`** markers. The ridge extractor automatically rejects bins below the
   $-30\ \mathrm{dB}$ noise floor and masks broadband horizontal sidelobe artifacts right at the
   $f_c = 30\ \mathrm{GHz}$ $\operatorname{sinc}$ cutoff, leaving a clean experimental dispersion
   trace ready for quantitative comparison (Figure 2 below).

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/02-dispersion-waveguide-1d-cut.png
:alt: Control Room 1D Dispersion Cut with 200 nm waveguide confinement, subbands, Kittel FMR, group velocity, and clean SNR-filtered Sim Ridge
:class: fm-ui-figure
:width: 100%

Control Room **1D Cut** view after enabling **200 nm Waveguide Confinement** and **Auto Demag**:
the analytical Kalinikos–Slavin waveguide curve (purple) locks cleanly onto the SNR-filtered
`py_sw_de.h5` ridge markers (orange) across the entire $0\text{–}30\ \mathrm{GHz}$ excitation band,
while the secondary curves track the quantized $n_y = 2, 4$ waveguide subbands and group velocity
$v_g(k_x)$.
```

Explore this exact comparison live in **Interactive Figure 2** below. Scroll to zoom, drag to pan,
hover any $(k_x, f)$ point for exact dB intensity and group velocity $v_g$, and slide the
**Waveguide width $w$** (`80–500 nm`) or **Bias field $\mu_0 H_0$** (`50–200 mT`) to see why
narrowing the strip shifts the entire branch downward via transverse shape demagnetization while
pushing the quantized $n_y = 2, 4$ subbands further apart.

<div
  class="fm-doc-fig"
  data-fm-interactive="skf-2d"
  data-src="_static/data/py-sw-de-tutorial-data.json"
></div>

### 10.2 Quantitative validation against analytical theory

Extracting the fundamental mode peak $f_{\mathrm{sim}}(k_x)$ from `py_sw_de.h5` and comparing it
against both the naive 1D infinite-film formula ($B_{\mathrm{int}} = 100\ \mathrm{mT}$) and the
2D finite-width waveguide model ($B_{\mathrm{int}} = 84.08\ \mathrm{mT}$, $w_{\mathrm{eff}} = 213.3\ \mathrm{nm}$,
discrete FDM exchange $\Delta x = 5\ \mathrm{nm}$) confirms quantitative agreement better than
$0.18\ \mathrm{GHz}$ ($< 1.5\%$ relative deviation) across the entire measured wavevector range:

| $k_x$ ($\mathrm{rad/\mu m}$) | $f_{\mathrm{sim}}$ ($\mathrm{GHz}$) | 1D $\infty$-Film KS ($100\ \mathrm{mT}$) | $\Delta f_{\mathrm{1D}}$ ($\mathrm{GHz}$) | 2D Waveguide KS + FDM ($84.1\ \mathrm{mT}$) | $\Delta f_{\mathrm{2D}}$ ($\mathrm{GHz}$) |
| ---: | ---: | ---: | ---: | ---: | ---: |
| `0.0` | `8.89` | `9.32` | `-0.43` | `8.71` | `+0.18` |
| `9.8` | `9.49` | `10.42` | `-0.93` | `9.45` | `+0.04` |
| `19.6` | `10.89` | `11.61` | `-0.72` | `10.80` | `+0.08` |
| `39.3` | `13.53` | `14.23` | `-0.70` | `13.68` | `-0.15` |
| `60.9` | `17.18` | `17.51` | `-0.33` | `17.06` | `+0.12` |
| `80.5` | `20.57` | `20.89` | `-0.32` | `20.44` | `+0.13` |
| `100.1` | `24.37` | `24.74` | `-0.37` | `24.21` | `+0.16` |
| `115.8` | `27.57` | `28.18` | `-0.62` | `27.52` | `+0.05` |

The faint higher-frequency parabolic branches visible inside the main valley of $S(k_x, f)$ at
$k_x = 0$ correspond quantitatively to the **symmetric quantized transverse waveguide modes**
confined inside the central positive-internal-field bulk channel ($w_{\mathrm{bulk}} \approx 172\ \mathrm{nm}$,
bounded on each side by the negative-field edge wells shown in Interactive Figure 1):

| Transverse mode index $n_y$ | Symmetry across $y$ | Simulated $f(k_x = 0)$ ($\mathrm{GHz}$) | Bulk-channel waveguide prediction ($\mathrm{GHz}$) |
| :---: | :---: | ---: | ---: |
| $n_y = 0$ (fundamental) | Even | `8.94` | `8.87` |
| $n_y = 2$ | Even | `12.18` | `12.28` |
| $n_y = 4$ | Even | `17.23` | `17.85` |
| $n_y = 6$ | Even | `~24.0` | `25.1` |

Odd transverse modes ($n_y = 1, 3, 5$) have zero spatial overlap with a $y$-uniform antenna and
are therefore cleanly absent from the spectrum.

### 10.3 Interactive 3D dispersion surface $f(k_z, k_y)$, scientific HUD, and PPTX export

To inspect full in-plane anisotropy—comparing Damon–Eshbach propagation ($\mathbf{k} \perp \mathbf{H}_0$)
against Backward Volume propagation ($\mathbf{k} \parallel \mathbf{H}_0$) and iso-frequency
contours (IFCs) that govern spin-wave caustics and beam steering—switch the Analyze Dispersion
viewport to **3D Dispersion $f(k_z, k_y)$** (Figure 3 below):

1. **Choose the wavevector regime:**
   - **Exchange** (`Wide`, $k \in [-240, +240]\ \mathrm{rad/\mu m}$): shows the full paraboloid
     together with the overlaid 1D Damon–Eshbach ridge from `py_sw_de.h5`.
   - **Dipolar DE/BV** ($k_z \in [-30, +30]$, $k_y \in [-4.5, +4.5]\ \mathrm{rad/\mu m}$): zooms
     into the strongly anisotropic dipolar saddle where Backward Volume modes dip below the Kittel
     frequency and hyperbolic IFC caustics form.
   - **OOP FVMSW** ($\mu_0 H_0 = 1200\ \mathrm{mT} > \mu_0 M_s$): visualizes isotropic forward
     volume magnetostatic spin waves in a perpendicularly magnetized film.
2. **Slice iso-frequency contours ($f_0$):** Drag the **$f_0$** slider to sweep the translucent
   horizontal cutting plane vertically through $f(k_z, k_y)$ and project the resulting IFC curve
   both onto the 3D surface and onto the base $(k_z, k_y)$ plane.
3. **Verify the scientific 3D HUD:** Like the main 3D micromagnetic viewport, the 3D Dispersion
   canvas renders front-bottom color-coded coordinate axes (**$k_z$ (BV)** in red, **$k_y$ (DE)**
   in teal, and **$f$ (GHz)** in blue) with automatic numeric ticks, a back-wall dashed grid, a
   telemetry header card, an $H_0$ slab orientation gizmo, an orientation triad, and a calibrated
   frequency colorbar with live $f_0$ marker.
4. **Export for publications and slides (`Export` menu):**
   - **High-Resolution PNG:** captures the exact camera viewpoint, scientific axes, HUD cards,
     and colorbar in either dark or light theme.
   - **3D Scene (`.glb` / `.gltf`):** exports a self-contained 3D mesh containing the colored
     dispersion surface, IFC curves, simulated 1D ridge spheres, **and** solid triangulated 3D
     axes, forward-reading double-sided numeric tick/title plaques, frequency colorbar plaque,
     and title header—ready to drag directly into **Microsoft PowerPoint** (`Insert → 3D Models`),
     Keynote, or Blender for live interactive rotation during scientific talks.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/03-dispersion-3d-hud-exchange.png
:alt: Control Room 3D Dispersion surface f(k_z, k_y) with scientific HUD, front-bottom color-coded axes, orientation triad, colorbar, and overlaid py_sw_de.h5 1D ridge
:class: fm-ui-figure
:width: 100%

Control Room **3D Dispersion $f(k_z, k_y)$** view in the **Exchange** regime displaying the
scientific 3D axes HUD, back-wall grid, $H_0$ orientation gizmo, triad, frequency colorbar,
$f_0$ iso-frequency slicing plane, and the overlaid `py_sw_de.h5` 1D simulation ridge.
```

Rotate, zoom, and slice the live 3D dispersion surface yourself in **Interactive Figure 3** below
(drag to orbit $360^\circ$, scroll to zoom, switch between **Exchange Wide**, **Dipolar DE/BV**,
and **OOP FVMSW**, or jump to the **DE View**, **BV View**, and **Top IFC** camera presets):

<div
  class="fm-doc-fig"
  data-fm-interactive="dispersion-3d"
  data-src="_static/data/py-sw-de-tutorial-data.json"
></div>

---

## 11. Reproducible Python Script Equivalent

Every click in Sections 2–8 maps one-to-one to FullMag's stage-first Python DSL. Running the
script below reproduces the exact same `py_sw_de.h5` continuous HDF5 archive on GPU, ready for
either Control Room Analyze inspection or scripted `h5py`/NumPy postprocessing:

```python
import fullmag as fm

nm = 1.0e-9
ps = 1.0e-12
ns = 1.0e-9
GHz = 1.0e9
mT = 1.0e-3

# 1. Solver engine, CUDA GPU device, double precision, and 5 nm FDM grid
study = fm.study("py_sw_de")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.cell(5.0 * nm, 5.0 * nm, 5.0 * nm)

# 2. Permalloy waveguide (2000 x 200 x 5 nm) magnetized transversely along +Y
strip = study.geometry(fm.Box(2000.0 * nm, 200.0 * nm, 5.0 * nm), name="Py_Waveguide")
strip.Ms = 800.0e3
strip.Aex = 13.0e-12
strip.alpha = 0.008
strip.m = fm.texture.uniform(0.0, 1.0, 0.0)

# 3. Quadratic 200 nm absorbing boundary layers on both propagation ends (x-, x+)
strip.alpha.absorbing_boundary(
    layers=[
        fm.SpatialAbsorbingLayer(
            layer_id="abl_x_ends",
            name="X-End Absorbers",
            geometry=fm.AbsorbingGeometry.faces(("x-", "x+")),
            total_width_m=200.0 * nm,
            ramp_width_m=200.0 * nm,
            max_damping=0.5,
            profile="quadratic",
        ),
    ]
)

# 4. Micromagnetic Hamiltonian: exchange + GPU FFT demag + 100 mT transverse bias
study.exchange()
study.demag()
study.b_ext(0.0, 100.0 * mT, 0.0)

# 5. Broadband space-time sinc antenna active only in the dynamics stage
antenna = fm.RegionalFieldDrive(
    id="sinc_de_antenna",
    name="Broadband DE sinc Antenna",
    target=fm.FieldTarget.object("Py_Waveguide"),
    amplitude_B_T=2.0 * mT,
    direction=(0.0, 0.0, 1.0),
    spatial_profile=fm.SincFieldProfile(
        axis=(1.0, 0.0, 0.0),
        period_m=25.0 * nm,
        center_m=0.0,
        window="none",
    ),
    waveform=fm.SincPulse(cutoff_hz=30.0 * GHz, t0=300.0 * ps),
    time_origin="stage_local",
    activation=fm.DriveActivation.stage_ids(["run_de_dynamics"]),
)
study.field_drives.add(antenna)

# 6. Two-stage study: equilibrium relaxation -> 10 ns dynamics with continuous HDF5 streaming
study.stages.add_relax(
    stage_id="relax_eq",
    algorithm="projected_gradient_bb",
    max_steps=2000,
    tolT=1.0e-8,
)

study.solver(dt=0.1 * ps)
study.stages.add_run(stage_id="run_de_dynamics", until=10.0 * ns).autosave(
    fm.StageAutosave(
        target="py_sw_de",
        format="hdf5",
        layout="continuous",
        table=fm.TableAutosave(
            t_sampl=12.5 * ps,
            quantities=["step", "t", "mx", "my", "mz", "e_total"],
        ),
        fields=[fm.FieldAutosave("m", every=12.5 * ps)],
    )
)
```

---

## 12. References and Further Reading

1. C. Kittel, *On the Theory of Ferromagnetic Resonance Absorption*, Phys. Rev. **73**, 155–161 (1948).
2. B. A. Kalinikos and A. N. Slavin, *Theory of dipole-exchange spin wave spectrum for ferromagnetic films with mixed exchange boundary conditions*, J. Phys. C: Solid State Phys. **19**, 7013–7033 (1986).
3. K. Y. Guslienko, S. O. Demokritov, B. Hillebrands, and A. N. Slavin, *Effective dipolar boundary conditions for dynamic magnetization in thin magnetic stripes*, Phys. Rev. B **66**, 132402 (2002).
4. D. Kumar, O. Dmytriiev, S. Ponraj, and A. Barman, *Numerical calculation of spin wave dispersions in magnetic nanostructures*, J. Phys. D: Appl. Phys. **45**, 015001 (2012).
5. G. Venkat, D. Kumar, M. Franchin, O. Dmytriiev, M. Mruczkiewicz, H. Fangohr, A. Barman, M. Krawczyk, and A. Prabhakar, *Proposal for a Standard Micromagnetic Problem: Spin Wave Dispersion in a Magnonic Waveguide*, IEEE Trans. Magn. **49**, 524–529 (2013).

**Related FullMag documentation:**

- {doc}`control-room-fdm-relaxation` — introductory structured-grid relaxation walkthrough.
- {doc}`/frontend/inspectors/absorbing-boundaries` — detailed ABL profile formulas and geometry options.
- {doc}`/python-api/current-and-excitations/regional-field-drive` — `RegionalFieldDrive`, `SincFieldProfile`, and `MaskAntenna` reference.
- {doc}`/python-api/outputs/autosave` — `StageAutosave`, `FieldAutosave`, and continuous HDF5/Zarr storage contracts.
- {doc}`/frontend/inspectors/analysis-and-frequency-domain` — Control Room spectral and modal analysis panels.
