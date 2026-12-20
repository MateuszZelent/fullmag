---
title: Spin-Wave Dispersion in a Permalloy Waveguide (FDM GPU)
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-control-room-spin-wave-dispersion)=
# Spin-Wave Dispersion in a Permalloy Waveguide (FDM GPU)

A spin wave is a travelling disturbance of the magnetization. This tutorial shows how to
measure its frequency at each wavevector in a Permalloy ($\mathrm{Ni}_{80}\mathrm{Fe}_{20}$) strip.
The strip is magnetized across its width, so waves travelling along its length have
Damon–Eshbach geometry. A broadband pulse excites many wavelengths and frequencies in one run.
The `Relax` → `Run` study saves the magnetization to `py_sw_de.h5`. GPU `cuFFT`
postprocessing turns that trajectory into a dispersion map, which can be compared with a
finite-width model based on Kalinikos–Slavin theory.

This example derives $S(k,f)$ from a time-domain run. For dispersion calculated directly from
linear eigenmodes at sampled wavevectors, see {doc}`eigensolve`.

The embedded figures use data from the `py_sw_de.h5` run described here. This run used an NVIDIA
RTX 4080 SUPER with FDM, CUDA, and double precision. An explicit GPU request does not switch to
CPU if CUDA is unavailable. If CUDA is unavailable, the requested GPU run stops. To run on CPU,
choose CPU when creating the simulation; the reported GPU timings and results will not apply.
See {doc}`/getting-started/installation` and
{doc}`/getting-started/choosing-a-solver` for setup and device selection.

| Study parameter | Value | Physical / numerical role |
| --- | --- | --- |
| Solver & precision | **FDM · GPU (CUDA) · Double (`f64`)** | FFT-accelerated demag + low-noise spectral floor |
| Waveguide geometry | $L_x \times w \times d = 2000 \times 200 \times 5\ \mathrm{nm}^3$ | Thin-film Permalloy magnonic strip |
| Structured grid | $400 \times 40 \times 1$ cells ($\Delta x = \Delta y = \Delta z = 5\ \mathrm{nm}$) | Cell size $< l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$ ($\Delta / l_{\mathrm{ex}} = 0.88$) |
| Material (Permalloy) | $M_s = 800\ \mathrm{kA/m}$, $A_{\mathrm{ex}} = 13\ \mathrm{pJ/m}$, $\alpha = 0.008$ | Standard low-damping metallic ferromagnet |
| External bias field | $\mathbf{B}_{\mathrm{ext}} = (0,\, 100,\, 0)\ \mathrm{mT}$ along $+\hat{\mathbf{y}}$ | Transverse magnetization ($\mathbf{k} \parallel \hat{\mathbf{x}} \perp \mathbf{B}_{\mathrm{ext}}$, DE) |
| Absorbing boundaries | $X\pm$ faces, $w_{\mathrm{tot}} = w_{\mathrm{ramp}} = 200\ \mathrm{nm}$, quadratic $\Delta\alpha_{\max} = 0.5$ | Suppresses Fabry–Pérot end reflections |
| Broadband antenna | Spatial $\operatorname{sinc}$ ($\lambda = 25\ \mathrm{nm}$, $\hat{\mathbf{e}}_k = \hat{\mathbf{x}}$), $\operatorname{sinc}$ pulse ($f_c = 30\ \mathrm{GHz}$, $t_0 = 0.3\ \mathrm{ns}$, $B_0 = 2\ \mathrm{mT}\,\hat{\mathbf{z}}$) | Uniform excitation up to $k_{\max} = 251\ \mathrm{rad/\mu m}$, $30\ \mathrm{GHz}$ |
| Dynamics & streaming | $T = 10\ \mathrm{ns}$, $\Delta t_{\mathrm{fix}} = 0.1\ \mathrm{ps}$, continuous HDF5 every $\Delta t_s = 12.5\ \mathrm{ps}$ | $801$ frames, $f_{\mathrm{Nyq}} = 40\ \mathrm{GHz}$, $\Delta f = 0.1\ \mathrm{GHz}$ |

---

## 1. Physical Model and Spectral Experiment Design

These equations and reference models are used to interpret the simulated dispersion map.

### 1.1 Micromagnetic equation of motion and discretization scale

The unit magnetization field $\mathbf{m}(\mathbf{r}, t) = \mathbf{M}(\mathbf{r}, t) / M_s$
evolves according to the Landau–Lifshitz–Gilbert (LLG) equation:

$$\frac{\partial \mathbf{m}}{\partial t} = -\frac{\gamma_0}{1 + \alpha^2} \left( \mathbf{m} \times \mathbf{H}_{\mathrm{eff}} + \alpha\, \mathbf{m} \times (\mathbf{m} \times \mathbf{H}_{\mathrm{eff}}) \right),$$

where $\gamma_0 = \mu_0 \gamma \approx 2.2128 \times 10^5\ \mathrm{m\,A^{-1}\,s^{-1}}$
($\gamma / 2\pi = 28.025\ \mathrm{GHz/T}$), $\alpha(\mathbf{r})$ is the spatially varying
Gilbert damping parameter, and the total effective field combines exchange, magnetostatic
demagnetization, static Zeeman bias, and the space–time microwave excitation:

$$\mathbf{H}_{\mathrm{eff}}(\mathbf{r}, t) = \frac{2 A_{\mathrm{ex}}}{\mu_0 M_s} \nabla^2 \mathbf{m} + \mathbf{H}_{\mathrm{demag}}[\mathbf{m}] + \frac{\mathbf{B}_0}{\mu_0} + \frac{\mathbf{B}_{\mathrm{rf}}(\mathbf{r}, t)}{\mu_0}.$$

Here $A_{\mathrm{ex}}$ is the exchange stiffness and $\mu_0$ is the permeability of free
space. Exchange penalizes rapid changes in $\mathbf{m}$, the demagnetizing field comes from
magnetic poles within and at the surface of the strip, and the two $\mathbf{B}/\mu_0$ terms
represent the static bias and microwave drive. The first cross product causes precession
around the effective field. The term multiplied by $\alpha$ damps that motion toward the field.


The exchange length compares the energy cost of twisting neighbouring magnetization with
the magnetostatic energy. It provides a useful scale for choosing the cell size:

$$l_{\mathrm{ex}} = \sqrt{\frac{2 A_{\mathrm{ex}}}{\mu_0 M_s^2}} = \sqrt{\frac{2 \times 13\ \mathrm{pJ/m}}{4\pi \times 10^{-7} \times (800\ \mathrm{kA/m})^2}} \approx 5.69\ \mathrm{nm}.$$

The $5\ \mathrm{nm}$ cells are slightly smaller than $l_{\mathrm{ex}}$, with
$\Delta/l_{\mathrm{ex}}=0.88$. This is a starting point for resolving exchange and the
fields near the strip edges. One cell spans the film thickness ($N_z=1$), so the calculation
assumes a uniform magnetization through the thickness. Thickness-dependent modes require
additional layers and a convergence check.

### 1.2 Infinite-film Kalinikos–Slavin vs. finite-width waveguide theory

In an **infinitely extended** thin ferromagnetic film of thickness $d$ magnetized in-plane by an
internal field $B_{\mathrm{int}}$, the fundamental ($p = 0$) dipole–exchange spin-wave dispersion
is given by the Kalinikos–Slavin relation:

$$f_{\mathrm{KS}}(k, \varphi_k) = \frac{\gamma}{2\pi} \sqrt{\left(B_{\mathrm{int}} + \mu_0 M_s l_{\mathrm{ex}}^2 k^2 + \mu_0 M_s \left[1 - P(kd)\right]\right)\left(B_{\mathrm{int}} + \mu_0 M_s l_{\mathrm{ex}}^2 k^2 + \mu_0 M_s P(kd)\sin^2\varphi_k\right)},$$

Here $k=|\mathbf{k}|$ is the wavevector magnitude in $\mathrm{rad/m}$, $d$ is the film
thickness, and $B_{\mathrm{int}}$ is the static internal field in tesla. The dimensionless
factor $P(kd)=1-\frac{1-e^{-kd}}{kd}$ describes the dipolar field averaged through the
film. Its limit at $k=0$ is zero. The angle $\varphi_k$ is measured between $\mathbf{k}$
and the static magnetization $\mathbf{M}_0$. This fundamental-thickness-mode approximation
gives three useful limits:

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

   Here $\tilde{k}_x^2$ replaces $k_x^2$ for a sinusoidal wave along $x$. At
   $k_x = 120\ \mathrm{rad/\mu m}$ and $\Delta x = 5\ \mathrm{nm}$, the coefficient is
   about $3\%$ smaller than its continuum value. The discrepancy grows as the wavelength
   approaches the cell spacing.

### 1.3 Broadband $\operatorname{sinc}$ excitation, Nyquist budget, and ABL design

To map the entire dispersion branch in a **single** time-domain simulation rather than sweeping
dozens of monochromatic frequencies, we inject a separable space–time $\operatorname{sinc}$
microwave field polarized along $+\hat{\mathbf{z}}$ (orthogonal to $\mathbf{M}_0 \parallel +\hat{\mathbf{y}}$):

$$\mathbf{B}_{\mathrm{rf}}(x, t) = B_0^{\mathrm{rf}}\, \operatorname{sinc}\!\left(\frac{2\pi x}{\Lambda_x}\right) \operatorname{sinc}\!\left(2\pi f_c (t - t_0)\right)\hat{\mathbf{e}}_z, \qquad \operatorname{sinc}(u) \equiv \frac{\sin u}{u}.$$

The ideal, unbounded pulse has a flat Fourier amplitude for $|k_x|\le 2\pi/\Lambda_x$
and $|f|\le f_c$. The negative frequencies mirror the positive ones for a real field.
A finite strip and a finite time record broaden the sharp cutoffs:

- Setting $\Lambda_x = 25\ \mathrm{nm}$ gives $k_{\max} = 251.3\ \mathrm{rad/\mu m}$ (well below the grid Nyquist limit $\pi / \Delta x = 628.3\ \mathrm{rad/\mu m}$).
- Setting $f_c=30\ \mathrm{GHz}$ and $t_0=0.3\ \mathrm{ns}$ puts the peak at
   $300\ \mathrm{ps}$. The ideal sinc has tails at all times. Starting the run at $t=0$ truncates
   the earlier tail.
- The drive amplitude is $B_0^{\mathrm{rf}}=2\ \mathrm{mT}$. To check the linear
   approximation, repeat the run at a lower amplitude and compare the normalized spectra.
- Sampling the magnetization every $\Delta t_s = 12.5\ \mathrm{ps}$ gives a temporal Nyquist frequency $f_{\mathrm{Nyq}} = \frac{1}{2\Delta t_s} = 40\ \mathrm{GHz} > f_c$, leaving a $10\ \mathrm{GHz}$ anti-aliasing guard band.
- Integrating for $T = 10\ \mathrm{ns}$ produces $N_t = 801$ frames with raw frequency resolution $\Delta f = 1 / T = 0.10\ \mathrm{GHz}$ ($0.05\ \mathrm{GHz}$ bin spacing after $2\times$ zero-padding, with no increase in
   physical frequency resolution).
- Adding $200\ \mathrm{nm}$ quadratic absorbing boundary layers at $x = \pm 1000\ \mathrm{nm}$ ($\alpha_{\mathrm{eff}}(u) = 0.008 + 0.5 u^2$) reduces end reflections while preserving a $1600\ \mathrm{nm}$ central analysis region ($\Delta k_x = 2\pi / 1.6\ \mathrm{\mu m} = 3.93\ \mathrm{rad/\mu m}$, or $1.96\ \mathrm{rad/\mu m}$ after $2\times$ zero-padding).

---

## 2. Create an FDM simulation on the GPU

Create a simulation from **Home → FDM simulation**, then set:
 - **Simulation name:** `Py Spin-Wave Dispersion`
 - **Discretization:** **FDM** (structured finite-difference grid with $O(N \log N)$ FFT demag).
 - **Floating-point precision:** **Double (`f64`)** to keep numerical round-off below the $-40\ \mathrm{dB}$ spectral floor used to resolve weak higher-order transverse modes.
 - **Execution device:** **GPU (CUDA)** for GPU-resident RK4 integration and `cuFFT` demagnetization.
 - **CUDA GPU selection:** **Auto (Smart)** to select an available CUDA device (the recorded run used an `NVIDIA GeForce RTX 4080 SUPER`).

Confirm the summary reads **FDM · GPU · Double precision**, then create the simulation. If you
want CPU execution, select CPU before creating the simulation. If the selected CUDA device is
unavailable, the GPU run stops.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/01-new-simulation.png
:alt: Control Room New simulation dialog with Py Spin-Wave Dispersion, FDM discretization, Double (f64) precision, and GPU (CUDA) device selected
:class: fm-ui-figure
:width: 100%

**New simulation** dialog configured for **FDM**, **Double (`f64`)**, and **GPU (CUDA)**.
```

---

## 3. Create the Waveguide Geometry (`Box`)

1. Open the **Geometry** ribbon tab and click **Box** (or press **Ctrl+Shift+P** for **Command
   search** and choose **Add Box**).
2. In the right-hand **Box Geometry** inspector, enter the strip dimensions and click **Apply**:

   | Inspector field | Value |
   | --- | ---: |
   | New object name | `Py_Waveguide` |
   | Region | `Waveguide` |
   | Extent X ($L_x$, propagation axis) | `2000 nm` |
   | Extent Y ($L_y$, strip width $w$) | `200 nm` |
   | Thickness Z ($L_z$, film thickness $d$) | `5 nm` |

3. Click **Fit view** in the 3D viewport toolbar to frame the $2 \times 0.2 \times 0.005\ \mathrm{\mu m}^3$
   Permalloy strip centered at the origin ($x \in [-1, +1]\ \mathrm{\mu m}$).

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/02-geometry-box.png
:alt: Control Room Geometry ribbon and Box Geometry inspector showing Py_Waveguide with 2000 x 200 x 5 nm dimensions in the 3D viewport
:class: fm-ui-figure
:width: 100%

`Py_Waveguide` created from **Geometry → Box** with dimensions
`2 × 0.2 × 0.005 µm` (`2000 × 200 × 5 nm`, volume `2000000 nm³`).
```

---

## 4. Assign Permalloy Material Parameters and Initial Texture

### 4.1 Assign Permalloy (`Ni80Fe20`) from the Material Library

1. In the **Model** tree on the left, expand **Objects → Py_Waveguide** and select **Material**.
2. Click **Assign from Library**, choose **`Permalloy Ni80Fe20`**, and click **Use in model**.
3. Under **Intrinsic magnetization, exchange & damping**, verify the saturation magnetization
   and exchange stiffness, and override the library default Gilbert damping from `0.01` to
   `0.008`, then click **Apply**:

   | Material inspector field | Value |
   | --- | ---: |
   | Saturation magnetization, $M_s$ | `800 kA/m` (`1.0053 T`) |
   | Exchange stiffness, $A_{\mathrm{ex}}$ | `13 pJ/m` ($l_{\mathrm{ex}} = 5.69\ \mathrm{nm}$) |
   | Gilbert damping, $\alpha$ | `0.008` *(edited from library preset `0.01`)* |

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/03-material-permalloy.png
:alt: Material inspector with Permalloy Ni80Fe20 assigned to Py_Waveguide, showing alpha changed from 0.01 to 0.008 and Ms = 800 kA/m
:class: fm-ui-figure
:width: 100%

`Permalloy Ni80Fe20` assigned to `Py_Waveguide` with $M_s = 800\ \mathrm{kA/m}$,
$A_{\mathrm{ex}} = 13\ \mathrm{pJ/m}$, and Gilbert damping overridden to $\alpha = 0.008$.
```

### 4.2 Set Uniform Transverse Initial Magnetization (`+Y`)

1. Select **Py_Waveguide → Magnetic Texture** (**Initial magnetization ($m_0$)**).
2. Keep **Analytical preset** active and select **Uniform**.
3. Under **Preset parameters → Direction $\hat{\mathbf{m}}$**, set `y = 1`, `x = 0`, `z = 0`
   (set `y = 1` before zeroing `x` to avoid an intermediate zero vector) and click **Apply Texture**.
   The strip turns bright lime-green in the 3D viewport, matching $+\hat{\mathbf{y}}$ on the
   orientation color sphere.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/04-initial-texture.png
:alt: Magnetic Texture inspector showing Uniform initial magnetization with Direction (0, 1, 0) applied to Py_Waveguide
:class: fm-ui-figure
:width: 100%

Uniform initial magnetization along $+\hat{\mathbf{y}}$ (`Direction m̂ = (0, 1, 0)`),
perpendicular to the waveguide propagation axis $\hat{\mathbf{x}}$ for Damon–Eshbach spin waves.
```

---

## 5. Enable Physics, Absorbing Boundaries, and the Broadband `sinc` Antenna

Each physical interaction is enabled explicitly in the **Model** tree and **Physics** ribbon so
the Hamiltonian remains transparent and reproducible (see
{doc}`/frontend/inspectors/physics-antennas-and-transport` and
{doc}`/frontend/inspectors/absorbing-boundaries`).

### 5.1 Exchange, demagnetization, and static Zeeman bias (`100 mT`)

1. In the **Model** tree, select **Py_Waveguide → Physics**, turn on **Symmetric exchange**,
   and click **Apply**.
2. Click **Open Global Physics** (or select **Global Physics** in the Model tree), turn on both
   **Demagnetization (stray field)** and **External magnetic field (Zeeman)**, and click
   **Configure External magnetic field (Zeeman)**.
3. In the **External Zeeman Field** inspector, verify **Enable Hamiltonian term** is **ON**,
   choose **Cartesian** with unit **`mT`**, enter **`x = 0`**, **`y = 100`**, **`z = 0`**, and
   click **Apply**.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/05-physics-zeeman.png
:alt: External Zeeman Field inspector showing active global Zeeman term set to Cartesian (0, 100, 0) mT with Exchange and Demagnetization enabled in the Model tree
:class: fm-ui-figure
:width: 100%

**External Zeeman Field** configured to $\mathbf{B}_{\mathrm{ext}} = (0,\, 100,\, 0)\ \mathrm{mT}$
along $+\hat{\mathbf{y}}$ alongside **Exchange** and **Demagnetization** in the Model tree.
```

### 5.2 Quadratic absorbing boundary layers (ABL) on $X\pm$ ends

1. Select `Py_Waveguide` in the **Model** tree, open the **Physics** ribbon tab, and click
   **Add ABL**. This opens the **Absorbing Boundary (SAL)** inspector.
2. Configure the symmetric end-absorber layer and click **Apply**:

   | Absorbing Boundary (SAL) field | Value |
   | --- | ---: |
   | Layer name | `X-End Absorbers` |
   | Geometry | **Bounding-box faces** |
   | Frame | **Object local** |
   | Absorbing boundary faces | Toggle **both `X+` and `X-`** active |
   | Total absorbing width ($w_{\mathrm{tot}}$) | `200 nm` |
   | Ramp rise width ($w_{\mathrm{ramp}}$) | `200 nm` |
   | Maximum damping increment ($\Delta\alpha_{\max}$) | `0.5` ($\alpha_{\mathrm{eff}}: 0.0080 \to 0.508$) |
   | Ramp profile shape | **`Quadratic`** ($p(u) = u^2$) |

3. Inspect the live **Effective damping profile $\alpha_{\mathrm{eff}}(d)$** plot at the bottom of
   the inspector to verify the smooth quadratic rise from `0.0080` to `0.508` over `200 nm`.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/06-absorbing-boundary.png
:alt: Absorbing Boundary (SAL) inspector showing Quadratic ramp profile with 200 nm width, 0.5 maximum damping increment, and live Effective damping profile chart from 0.0080 to 0.508
:class: fm-ui-figure
:width: 100%

**Absorbing Boundary (SAL)** inspector showing the symmetric `X+`/`X-` quadratic
damping ramp ($w_{\mathrm{tot}} = w_{\mathrm{ramp}} = 200\ \mathrm{nm}$, $\Delta\alpha_{\max} = 0.5$)
and the live $\alpha_{\mathrm{eff}}(d)$ preview curve (`0.0080 → 0.508`).
```

### 5.3 Broadband space–time `sinc` microwave antenna

1. Press **Ctrl+Shift+P** (**Command search**) and choose **Create Global Field Drive** (this
   adds a **Regional external field drive** under **Global Physics**).
2. Configure the broadband Damon–Eshbach `sinc` excitation and click **Apply**:

   | Regional external field drive field | Value |
   | --- | ---: |
   | Name | `Broadband DE sinc Antenna` |
   | Target | **Global** *(applies across the single waveguide domain)* |
   | Spatial profile | **Spatial sinc** |
   | Wavevector axis ($\hat{\mathbf{e}}_k$) | `(1, 0, 0)` |
   | Spatial period ($\lambda$) / Center ($x_0$) | `25 nm` / `0 nm` |
   | Amplitude ($B_0$) | `2 mT` |
   | Direction ($\hat{\mathbf{e}}_B$) | `(0, 0, 1)` ($+\hat{\mathbf{z}}$, perpendicular to $\mathbf{M}_0 \parallel +\hat{\mathbf{y}}$) |
   | Time origin | **Stage local** |
   | Waveform | **Sinc pulse** |
   | Cutoff frequency ($f_c$) | `30 GHz` |
   | Center time ($t_0$) | `0.3 ns` (`300 ps`) |

3. Verify the **Interactive excitation preview** chart inside the inspector: the blue
   $\operatorname{sinc}(t)$ pulse starts near zero at $t = 0$ and peaks at $t_0 = 0.3\ \mathrm{ns}$
   at `2 mT`, and delivers uniform excitation bandwidth up to `30 GHz`.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/07-sinc-antenna.png
:alt: Regional external field drive inspector for Broadband DE sinc Antenna showing the interactive sinc(t) pulse preview peaking at 0.3 ns, Amplitude 2 mT, Direction (0, 0, 1), Sinc pulse waveform, and 30 GHz cutoff
:class: fm-ui-figure
:width: 100%

**Broadband DE sinc Antenna** configured under **Global Physics → Regional field drive**
with the live temporal $\operatorname{sinc}$ waveform preview peaking at $t_0 = 0.3\ \mathrm{ns}$
($f_c = 30\ \mathrm{GHz}$, $B_0 = 2\ \mathrm{mT}\,\hat{\mathbf{z}}$).
```

---

## 6. Build the Structured FDM Grid and Visually Verify $\alpha(x)$

### 6.1 Voxelize the $400 \times 40 \times 1$ grid (`5 nm` cells)

1. In the **Model** tree, select **Mesh** (**Discretization & Mesh**; see
   {doc}`/frontend/meshing/fdm-grid-view`).
2. Under **Global FDM grid sizing**, set **Cell size $\Delta$** to **`5 nm`** on **X**, **Y**,
   and **Z**, and click **Apply Grid Sizing**.
3. Follow the **FDM grid workflow** checklist in the inspector:
   - Step 3 prompts for at least one Study stage before building—click **Add Relax Stage** (which
     creates `Relax 1` under **Study → Stages**, configured in Section 7.1 below).
   - Step 4: click **Build Structured Grid** and confirm **Build Grid & Materialize Masks**.
4. Wait for **4/4 complete** (`Ready`). Confirm the header cards show **Grid `400 × 40 × 1`**,
   **Cell `5 × 5 × 5 nm`**, **`16,000 voxels`**, and **`Max Δ / l_ex = 0.88 (l_ex = 5.69 nm)`**.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/08-fdm-grid.png
:alt: Discretization & Mesh inspector showing FDM grid workflow 4/4 complete with 400 x 40 x 1 grid, 5 x 5 x 5 nm cells, 16,000 materialized voxels, and Max Delta / l_ex = 0.88
:class: fm-ui-figure
:width: 100%

**Discretization & Mesh** after building the structured grid—`400 × 40 × 1`
(`16,000` materialized magnetic voxels) with $\Delta / l_{\mathrm{ex}} = 0.88 < 1$.
```

### 6.2 Pre-flight visual check of the ABL damping ramps (`Material alpha`)

1. Expand **Py_Waveguide → Visualization** in the **Model** tree.
2. Select **Render Mode → Shaded** and switch **Quantity source** to **`Material alpha`**.
3. Confirm directly in the 3D viewport—before pressing **Compute**—that the central
   $1600\ \mathrm{nm}$ strip has uniform low damping ($\alpha = 0.008$, deep violet) while both
   $200\ \mathrm{nm}$ ends ($x = -1\ \mathrm{\mu m}$ and $x = +1\ \mathrm{\mu m}$) show symmetric
   quadratic ramps rising to $\alpha = 0.508$ (cyan → green → yellow).

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/09-abl-alpha-preview.png
:alt: Py_Waveguide Visualization inspector with Render Mode Shaded and Quantity source Material alpha showing symmetric quadratic damping ramps at both ends of the 3D strip
:class: fm-ui-figure
:width: 100%

Live pre-flight verification of **Material alpha** on the materialized `16,000`-cell
FDM grid, confirming symmetric `200 nm` quadratic ABL ramps at $x = \pm 1\ \mathrm{\mu m}$.
```

---

## 7. Author the Two-Stage Study and Continuous HDF5 Streaming

A spin-wave dispersion measurement separates static equilibrium relaxation from broadband
time-domain excitation (see {doc}`/frontend/inspectors/studies-and-stages` and
{doc}`/python-api/outputs/autosave`).

### 7.1 Stage 1 — Equilibrium relaxation (`Relax 1`)

1. Expand **Study → Stages** in the **Model** tree and select **`Relax 1`**.
2. Under **Method & Stop Criteria**, configure the minimizer and click **Apply**:
   - **Method:** **`LLG Projected Gradient (BB)`**
   - **Max torque $|\mathbf{m} \times \mathbf{B}|$ ($\tau_{\mathrm{tol}}$):** **`1e-5 mT`** ($= 10^{-8}\ \mathrm{T}$)
   - **Step limit ($N_{\max}$):** **`2000`**
3. Confirm that the state handoff reads **In-place equilibrium state passed to next stage** and
   that no RF field drive is active during relaxation.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/10-stage-relax.png
:alt: Relax 1 stage inspector configured with LLG Projected Gradient (BB), Max torque 1e-5 mT, and Step limit 2000
:class: fm-ui-figure
:width: 100%

**Relax 1** stage configured with **LLG Projected Gradient (BB)**,
$\tau_{\mathrm{tol}} = 10^{-5}\ \mathrm{mT}$ ($10^{-8}\ \mathrm{T}$), and $N_{\max} = 2000$
to establish the finite-width demagnetized equilibrium state before excitation.
```

### 7.2 Stage 2 — Broadband dynamics (`Run`) with continuous HDF5 streaming

1. Press **Ctrl+Shift+P** (**Command search**) and choose **Add Run Stage** (or use the
   **Study** ribbon).
2. In **Study → Execution → Default Time & Relax Solver**, verify **Fixed dt** is set to
   **`0.1 ps`** (`1e-13 s`).
3. Select the new **Run** stage under **Study → Stages**, set **Duration** to **`10 ns`**
   ($100{,}000$ fixed integration steps), and expand **Stage Autosave** to configure continuous
   HDF5 streaming:

   | Stage Autosave field | Value | Why it matters |
   | --- | --- | --- |
   | Enable stage autosave | **ON** | Streams trajectories directly to disk during GPU time-stepping |
   | Autosave target | **`py_sw_de`** | Writes `py_sw_de.h5` into the stage output folder |
   | Series layout | **`Continuous`** | Appends frames into extensible chunked HDF5 datasets as time advances |
   | Storage format | **`HDF5`** | Single self-describing archive readable by GPU postprocessing and Python `h5py` |
   | Scalar table | **ON** (`step, mx, my, mz, e_ex, e_total`) | Drives live Control Room telemetry charts |
   | Field snapshots (`+ Add field`) | **`m`** every **`1.25e-11 s`** (`12.5 ps`) | $f_{\mathrm{Nyq}} = 40\ \mathrm{GHz} > f_c = 30\ \mathrm{GHz}$, yielding $801$ frames ($t = 0\dots 10\ \mathrm{ns}$) |

4. Under **Active Drives, FFT & Initial State**, make sure `Broadband DE sinc Antenna` is enabled
   for the **Run** stage, then click **Apply**.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/11-stage-run-hdf5.png
:alt: Run stage inspector showing Stage Autosave configured with Autosave target py_sw_de, Continuous layout, HDF5 storage format, Scalar table ON, and Field snapshots m every 1.25e-11 s
:class: fm-ui-figure
:width: 100%

**Run** stage (`Duration = 10 ns`, `Fixed dt = 0.1 ps`) with **Stage Autosave**
streaming the full 3D magnetization `m` continuously into `py_sw_de.h5` every `12.5 ps`
(`1.25e-11 s`, `801` total frames).
```

```{note}
Continuous HDF5 output appends sampled magnetization frames to an extensible dataset in
one file. The sampling interval controls how much data the run writes and sets the highest
frequency that can be resolved without aliasing.
```

---

## 8. Run on GPU and inspect the waveguide dynamics

1. Verify the bottom status bar displays **`FDM GPU double`** and **`Model ready`**, then click
   **Compute** in the top bar (or press **F5**).
2. Open the **Operations** and **Telemetry** footer panels to follow execution:
   - **Stage 1 (`Relax 1`)** converges within seconds to the finite-width equilibrium state
     ($B_{\mathrm{demag},y}(0) = -15.92\ \mathrm{mT}$, $B_{\mathrm{int},y}(0) = 84.08\ \mathrm{mT}$).
   - **Stage 2 (`Run`)** integrates $100{,}000$ fixed steps on the CUDA GPU while continuously
     streaming `801` magnetization frames (`294.2 MiB`) into `py_sw_de.h5`.
3. When the run reaches **Completed**, inspect the `py_sw_de.h5` trajectory in
   **Interactive Figure 1** below. Press **Play** or drag the time scrubber to watch $\Delta m_z(x, y, t)$
   launch outward from $x = 0$ and decay smoothly inside the $200\ \mathrm{nm}$ ABL zones, switch to
   **Internal Field $B_{\mathrm{int}}(y)$** to inspect the static transverse demagnetization profile
   and negative-field edge wells, or view the **$\operatorname{sinc}$ Antenna & $30\ \mathrm{GHz}$ Band**.

<div
  class="fm-doc-fig"
  data-fm-interactive="waveguide-dynamics"
  data-src="_static/data/py-sw-de-tutorial-data.json"
></div>

---

## 9. Compute 2D Space–Time Dispersion $S(k_x, f)$ on GPU (`cuFFT`)

After the run completes, transform the time series $\mathbf{m}(x, y, t)$ into reciprocal space
in Control Room:

1. In an active simulation, choose **Results → Postprocess `.zarr` / `.h5`** to open the
   trajectory in **Analyze Studio → Postprocess**. For saved data, open **Analyze Studio** from
   **Home**, then choose **Postprocess**. The tool shows the **Trajectories** browser and
   **Pipeline & Window**.
2. Select **`py_sw_de.h5`** (`HDF5 (.h5) · 294.2 MiB`, `801` frames, `dt = 12.50 ps`,
   `f_Nyq = 40.00 GHz`, `400 × 40 × 1`) from the session trajectory list—or paste its path into
   **Open trajectory file path** and click **Open**.
3. Configure the dispersion pipeline in the center card and right-hand **Pipeline & Window** panel:

   | Postprocessing control | Value | Physical effect |
   | --- | --- | --- |
   | Component | **`m_z`** | Captures dynamic out-of-plane spin-wave precession without DC bias |
   | Baseline | **`Initial (m − m₀)`** | Subtracts static equilibrium magnetization before FFT |
   | Taper Window | **`Hann`** | Suppresses spectral leakage sidelobes across $40\ \mathrm{dB}$ dynamic range |
   | Zero-Pad | **`2×`** | Smooths discrete bin interpolation ($\Delta k_x \approx 1.96\ \mathrm{rad/\mu m}$, $\Delta f = 0.05\ \mathrm{GHz}$) |
   | Absorber ROI Crop | **ON** (`x: [40, 360]`, `y: [0, 40]`) | Excludes both `200 nm` ($40$-cell) ABL ends, leaving the `1600 nm` interior (`320` cells) |
   | Transform Operation | **`S(k, f)`** (`dispersion_1d`) | Computes 2D space–time power spectral density along $x$ and $t$ |
   | Compute Device | **`GPU (CUDA)`** | Executes batched 2D FFT directly via `cuFFT` on the NVIDIA GPU |

4. Choose **Run Pipeline → Add to Results**. The derived dataset
   **`py_sw_de.h5 · S(k, f) · dsf_1d`** appears under **Derived Results**; its recipe is listed under
   **Saved Recipes**. Choose **Open in Dispersion** to view it (see
   {doc}`/frontend/inspectors/analysis-and-frequency-domain`).

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/12-postprocess-cufft.png
:alt: Analyze Postprocess workspace showing py_sw_de.h5 loaded with m_z, Initial baseline, Hann taper window, 2x zero-pad, Absorber ROI Crop x=[40, 360], S(k, f) transform selected, and derived dataset py_sw_de.h5 S(k, f) dsf_1d created
:class: fm-ui-figure
:width: 100%

**Analyze Studio → Postprocess** with `py_sw_de.h5` (`294.2 MiB`), `m_z`, `Initial (m − m₀)`,
`Hann`, `2×` zero-pad, `Absorber ROI Crop` (`x: [40, 360]`), and **`S(k, f)`** computed on GPU
via **Run Pipeline → Add to Results**.
```

---

## 10. Analyze dispersion, fit waveguide theory, and export 3D figures

### 10.1 Interactive 2D $S(k_x, f)$ map, waveguide confinement, and 1D Cut ridge

Choose **Open in Dispersion** to view `py_sw_de.h5 · S(k, f) · dsf_1d` in **Analyze Studio →
Dispersion**, alongside the **Spin-Wave Model** inspector:

1. **Match the analytical material parameters** in the right-hand **Spin-Wave Model** panel (or
   click **Sync from Study** to populate them automatically from the active scene):
   - `M_s = 800 kA/m`, `A_ex = 13 pJ/m`, `μ₀H₀ = 100 mT`, `Thickness d = 5 nm`, `Gilbert α = 0.008`, `D_int = 0`, `D_bulk = 0`.
   - Toggle **Show ANALYTIC MODEL overlay** and **Show Kittel FMR ($f_0$) line** ON.
2. **Zoom onto the active dispersion branch** in **`Simulated S(k, f) Map (320×802)`**:
   - Click **Fit Signal** (or use the mouse wheel / **Box** zoom tool in **Log dB** mode) to zoom
     into the bright V-shaped Damon–Eshbach branch inside $k_x \in [-180, +180]\ \mathrm{rad/\mu m}$,
     $f \in [0, 35]\ \mathrm{GHz}$.
   - Enable the quick overlay chips above the heatmap: **`Kalinikos–Slavin f(k)`**,
     **`Kittel FMR (9.32 GHz)`**, and **`+ n_y=2,4`**.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/13-dispersion-skf-2d.png
:alt: Analyze Dispersion workspace showing zoomed Simulated S(k, f) Map in Log dB scale with Kalinikos-Slavin waveguide overlay, n_y=2 and 4 subbands, Kittel FMR 9.32 GHz line, and Spin-Wave Model material inputs on the right
:class: fm-ui-figure
:width: 100%

**Analyze Studio → Dispersion** showing `Simulated S(k, f) Map (320×802)` zoomed via
**Fit Signal** with **Spin-Wave Model** parameters (`Ms = 800 kA/m`, `Aex = 13 pJ/m`,
`μ₀H₀ = 100 mT`, `d = 5 nm`, `α = 0.008`) on the right.
```

3. **Enable Finite-Width Waveguide Confinement** by scrolling down in the right-hand
   **Spin-Wave Model** panel to the **Waveguide 2D Strip** card:
   - Enter **`Width w (nm) = 200`** and **`FDM Δx (nm) = 5`**.
   - Keep **Internal Field $\mu_0 H_{\mathrm{int}}$** on **`Auto Demag`**. It shows
     `B_demag = −16.0 mT · μ₀H_int = 84.0 mT`, `w_eff = 213.3 nm`, and
     `k_⊥0 = 14.7 rad/µm`.
   - Switch **Transverse modes $n_y = 2, 4$** ON.
4. **Inspect the 1D Cut & SNR-Filtered Ridge** directly beneath the heatmap:
   - Set **Sim Ridge SNR** to **`−30 dB`**. The ridge extractor rejects the noise floor below
     $-30\ \mathrm{dB}$ and automatically masks the horizontal `30.0 GHz` $\operatorname{sinc}$-cutoff
     sidelobe (`65 / 320 ridge pts · masked 30.0 GHz cutoff`).
   - The orange **`S(k, f) Sim Ridge`** markers follow the purple
     **`Kalinikos–Slavin (DE ⊥ H, w=200 nm)`** analytical waveguide branch across the full
     $0\text{–}30\ \mathrm{GHz}$ band, alongside the dashed teal group velocity $v_g(k)$ curve
     (in $\mathrm{km/s}$) and the quantized $n_y = 2, 4$ subbands.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/14-dispersion-1d-cut-ridge.png
:alt: Analyze Dispersion showing Waveguide 2D Strip panel (w = 200 nm, FDM dx = 5 nm, Auto Demag B_demag = -16.0 mT, mu0 H_int = 84.0 mT) alongside the zoomed S(k, f) heatmap and full 1D Cut chart with SNR-filtered Sim Ridge and group velocity v_g(k)
:class: fm-ui-figure
:width: 100%

**Waveguide 2D Strip** (`w = 200 nm`, `FDM Δx = 5 nm`, `Auto Demag` giving
$\mu_0 H_{\mathrm{int}} = 84.0\ \mathrm{mT}$ and $w_{\mathrm{eff}} = 213.3\ \mathrm{nm}$) aligned
with the zoomed $S(k, f)$ map and the full **1D Cut** chart (`Kalinikos–Slavin`, `v_g(k)`,
     `Waveguide n_y = 2, 4`, and `-30 dB` SNR-filtered `S(k, f) Sim Ridge`).
```

**Interactive Figure 2** shows the same comparison. Scroll to zoom,
drag to pan, hover any $(k_x, f)$ point for exact dB intensity and group velocity $v_g$, and slide
**Waveguide width $w$** (`80–500 nm`) or **Bias field $\mu_0 H_0$** (`50–200 mT`) to see how
narrowing the strip shifts the entire branch downward via transverse shape demagnetization while
separating the quantized $n_y = 2, 4$ subbands.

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
$0.18\ \mathrm{GHz}$ for the tabulated wavevectors. At $k_x=0$ this is about $2\%$ of
the simulated frequency. The table compares selected points from the recorded run:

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
do not appear in this spectrum.

### 10.3 3D dispersion surface $f(k_z, k_y)$ and export

At the top of **Analyze Studio → Dispersion**, compare the in-plane 2D/3D anisotropy of
Damon–Eshbach ($\mathbf{k} \perp \mathbf{H}_0$) and Backward Volume ($\mathbf{k} \parallel \mathbf{H}_0$)
propagation together with the **2D IFC & Caustics** map:

1. **Choose the wavevector regime** in the **`3D Dispersion f(k_z, k_y)`** card (or via **Regime
   Quick Switch** in the left panel):
   - **`Exchange`** ($k \in [-240, +240]\ \mathrm{rad/\mu m}$): shows the full paraboloid together
     with the overlaid orange 1D Damon–Eshbach ridge from `py_sw_de.h5`.
   - **`Dipolar DE/BV`** ($k_z \in [-30, +30]$, $k_y \in [-4.5, +4.5]\ \mathrm{rad/\mu m}$): zooms
     into the strongly anisotropic dipolar saddle where Backward Volume modes dip below the Kittel
     frequency and hyperbolic IFC caustics form.
   - **`OOP FVMSW`** ($\mu_0 H_0 = 1200\ \mathrm{mT} > \mu_0 M_s$): visualizes isotropic forward
     volume magnetostatic spin waves in a perpendicularly magnetized film.
2. **Slice iso-frequency contours ($f_0$):** Drag the **$f_0$** slider below the 3D surface to
   sweep the translucent horizontal slicing plane vertically and inspect the coupled **2D IFC &
   Caustics** arrows ($\mathbf{v}_g = \nabla_{\mathbf{k}}\omega$) on the right.
3. **Keep `Axes HUD` active and click `Export`:**
   - **High-Resolution PNG:** captures the exact camera viewpoint, front-bottom color-coded
     **$k_z$ (BV)** / **$k_y$ (DE)** / **$f$ (GHz)** axes, ticks, back-wall dashed grid,
     orientation triad, $H_0$ slab gizmo, and frequency colorbar in either Light or Dark theme.
   - **3D Scene (`.glb` / `.gltf`):** exports the colored dispersion surface, IFC curves, simulated
     1D ridge markers, axes, ticks, and frequency colorbar. Insert it into PowerPoint as a 3D model,
     or open it in Keynote or Blender.

```{figure} /_static/images/tutorials/control-room-spin-wave-dispersion/15-dispersion-3d-hud-export.png
:alt: Analyze Dispersion top workspace showing 3D Dispersion f(k_z, k_y) in Exchange regime with Axes HUD, color-coded axes, triad, H_0 gizmo, colorbar, Export button, overlaid py_sw_de.h5 ridge, and 2D IFC & Caustics card side-by-side
:class: fm-ui-figure
:width: 100%

**3D Dispersion $f(k_z, k_y)$** (**Exchange** regime, **`Axes HUD`** active,
**`Export`** button for PNG/`.glb` slides) alongside the coupled **2D IFC & Caustics** group-velocity
diagram and the overlaid `py_sw_de.h5` 1D Damon–Eshbach ridge.
```

Use **Interactive Figure 3** below to rotate, zoom, and slice the 3D dispersion surface
(drag to orbit $360^\circ$, scroll to zoom, switch between **Exchange Wide**, **Dipolar DE/BV**,
and **OOP FVMSW**, or jump to the **DE View**, **BV View**, and **Top IFC** camera presets):

<div
  class="fm-doc-fig"
  data-fm-interactive="dispersion-3d"
  data-src="_static/data/py-sw-de-tutorial-data.json"
></div>

---

## 11. Reproducible Python Script Equivalent

The Python DSL below defines the same model, stages, and HDF5 output as Sections 2–8. Run it on a
CUDA GPU to create `py_sw_de.h5`, then open the file in Analyze Studio or inspect it with
`h5py` and NumPy:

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
    target=fm.FieldTarget.global_domain(),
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

1. C. Kittel, *On the Theory of Ferromagnetic Resonance Absorption*, Phys. Rev. **73**, 155–161 (1948). [DOI](https://doi.org/10.1103/PhysRev.73.155)
2. B. A. Kalinikos and A. N. Slavin, *Theory of dipole-exchange spin wave spectrum for ferromagnetic films with mixed exchange boundary conditions*, J. Phys. C: Solid State Phys. **19**, 7013–7033 (1986). [DOI](https://doi.org/10.1088/0022-3719/19/35/014)
3. K. Y. Guslienko, S. O. Demokritov, B. Hillebrands, and A. N. Slavin, *Effective dipolar boundary conditions for dynamic magnetization in thin magnetic stripes*, Phys. Rev. B **66**, 132402 (2002). [DOI](https://doi.org/10.1103/PhysRevB.66.132402)
4. D. Kumar, O. Dmytriiev, S. Ponraj, and A. Barman, *Numerical calculation of spin wave dispersions in magnetic nanostructures*, J. Phys. D: Appl. Phys. **45**, 015001 (2012).
5. G. Venkat, D. Kumar, M. Franchin, O. Dmytriiev, M. Mruczkiewicz, H. Fangohr, A. Barman, M. Krawczyk, and A. Prabhakar, *Proposal for a Standard Micromagnetic Problem: Spin Wave Dispersion in a Magnonic Waveguide*, IEEE Trans. Magn. **49**, 524–529 (2013).

For an introduction to spin waves and their use in devices, see A. Mahmoud et al.,
*Introduction to spin wave computing*, J. Appl. Phys. **128**, 161101 (2020),
[DOI](https://doi.org/10.1063/5.0019328), and P. Pirro et al., *Advances in coherent
magnonics*, Nat. Rev. Mater. **6**, 1114–1135 (2021),
[DOI](https://doi.org/10.1038/s41578-021-00332-w).

**Related FullMag documentation:**

- {doc}`control-room-fdm-relaxation` — introductory structured-grid relaxation walkthrough.
- {doc}`/frontend/inspectors/absorbing-boundaries` — detailed ABL profile formulas and geometry options.
- {doc}`/python-api/current-and-excitations/regional-field-drive` — `RegionalFieldDrive`, `SincFieldProfile`, and `MaskAntenna` reference.
- {doc}`/python-api/outputs/autosave` — `StageAutosave`, `FieldAutosave`, and continuous HDF5/Zarr storage contracts.
- {doc}`/frontend/inspectors/analysis-and-frequency-domain` — Control Room spectral and modal analysis panels.
