---
title: Isolated phonons (elastic_only)
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-examples-magnetoelastic-isolated-phonons)=
# Isolated phonons (`elastic_only`)

FullMag's elastic and elastodynamic solvers are not restricted to magnetic heterostructures. In
**pure-phonon (`elastic_only`) mode**, a study contains **zero `Ferromagnet` objects** and defines
one or more non-magnetic elastic solids (`study.solid(...)` with `ObjectElasticity`), solving the
pure continuum elastodynamics, static elasticity, modal dispersion $(k, \omega)$, and forced
harmonic response equations across **all four execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`,
`FEM GPU`)**.

This worked example benchmarks FullMag's `elastic_only` mode against closed-form analytical
dispersion theory across five canonical acoustic wave families:

1. **Bulk longitudinal and transverse acoustic (LA / TA) waves** across all four lanes and all
   four solver modes (`Eigenmodes`, `FrequencyResponse`, `Quasistatic`, and time-domain
   `Verlet`, `IMEX-z`, `Generalized-α`, `Central Difference`),
2. **Lamb plate waves ($S_0, A_0, S_1, A_1$)** in a free-standing $\mathrm{SiO}_2$ plate against
   exact Rayleigh–Lamb secular equations (FDM and FEM P1),
3. **Rayleigh surface acoustic waves (SAW)** on isotropic $\mathrm{SiO}_2$ and trigonal $3m$
   $\mathrm{YZ\text{-}LiNbO}_3$ half-spaces against exact Rayleigh and Stroh velocities,
4. **SH-polarized Love modes ($L_0, L_1$)** in a slow-on-fast $\mathrm{SiO}_2/\mathrm{Si}$ bilayer,
5. **Sagittal $P$–$SV$ Sezawa modes ($M_{11}, M_{21}$)** in the same $\mathrm{SiO}_2/\mathrm{Si}$
   bilayer against the exact $6\times 6$ Farnell–Adler secular determinant.

All numerical results below were executed on the compiled native FullMag stack (RTX 4080 SUPER,
`sm_89`, double precision `Float64`, `libgomp.so.1`-only `oneMKL`) via
`examples/validation/test_task15b_pure_phonon_elastic_only.py`. For the continuum elastodynamics
formulation, boundary conditions, and solver architecture, see
{doc}`../../../physics/interactions/magnetoelastic/index`,
{doc}`../../../physics/interactions/magnetoelastic/boundary-conditions-and-meshing`, and
{doc}`../../../physics/interactions/magnetoelastic/numerical-methods-and-libraries`.

---

## 1. Overview of `elastic_only` mode (0 magnets)

When a study defines zero magnetic objects and at least one `NonMagneticSolid` carrying an
`ObjectElasticity` module (`solid.elasticity = fm.Elasticity(...)`), FullMag automatically enters
**`elastic_only` mode**:

- **Zero magnetic DOFs:** The modal and harmonic pencils assemble purely mechanical operators
  $(\mathbf{K}_{uu}(\mathbf{k}), \mathbf{M}_{uu}, \mathbf{D}_{uu})$ with $N_{\mathrm{FM}} = 0$
  and $N_\phi = 0$, yielding exact phonon participation $\chi_{\mathrm{ph}} = 1.0$, per-mode
  polarization fractions `{ux, uy, uz}`, and unscaled block residuals $\le 10^{-10}$.
- **All four lanes supported:** `FDM CPU` (`fdm_cpu_reference`, `oneMKL LAPACK zgeev`,
  `oneMKL PARDISO`), `FDM GPU` (`cuda_fdm`, CUDA 12.6 `cusolverDnXgeev`, complex `cuDSS`),
  `FEM CPU` (`fem_cpu_native`, `MFEM` `SubMesh`, `SLEPc EPS_GNHEP`, `oneMKL PARDISO`), and
  `FEM GPU` (`fem_native_gpu`, `GpuElasticCudssSolver`, complex `cuDSS` `CUDSS_C_64F`).
- **Strict fail-closed magnetic exclusion:** Requesting any magnetic term (`Exchange`, `Demag`,
  `Zeeman`, `Anisotropy`, `DMI`, `MagnetoelasticCoupling`), magnetic/antenna drive, hysteresis
  stage, bias-field sweep, or magnetic observable (`m`, `H_demag`, `E_ex`) with zero magnets is
  rejected fail-closed across Python DSL, Rust `ProblemIR`, authoring validation, and REST API v2.
- **Canonical artifacts without magnetization vectors:** Zarr output records
  `carrier_domain="mechanical_domain"` and `strain_storage="tensor"` in `.zattrs` without emitting
  `m_initial.json` or `m_final.json`, and `FMVP v5` renders `u`, `u_dot`, `eps`, and
  `sigma:von_mises` directly on `MechanicalDomain`.

### Reference material parameters (SI)

| Material | Symmetry | $\rho$ [$\mathrm{kg\,m^{-3}}$] | Elastic constants | Acoustic wave speeds [$\mathrm{m\,s^{-1}}$] |
|---|---|---:|---|---|
| **$\mathrm{SiO}_2$** (fused silica) | `isotropic` | `2200` | $E = 73.0\,\mathrm{GPa}$, $\nu = 0.17$ ($\lambda = 16.07\,\mathrm{GPa}$, $\mu = 31.20\,\mathrm{GPa}$) | $c_T = 3765.669$, $c_L = 5972.061$, $v_R = 3410.840$ |
| **$\mathrm{Si}$** (substrate) | `isotropic` | `2329` | $\lambda = 52.0\,\mathrm{GPa}$, $\mu = 68.0\,\mathrm{GPa}$ ($E \approx 165.47\,\mathrm{GPa}$, $\nu \approx 0.2167$) | $c_T = 5403.432$, $c_L = 8984.506$ |
| **$\mathrm{YZ\text{-}LiNbO}_3$** | `trigonal_3m` | `4647` | $C_{11}=203$, $C_{12}=53$, $C_{13}=75$, $C_{14}=9$, $C_{33}=245$, $C_{44}=60\,\mathrm{GPa}$ | Stroh $v_R = 3389.879$ (`+Y` normal, `+Z` propagation) |

---

## 2. Bulk LA / TA waves across all four lanes

In an unbounded isotropic elastic solid, plane waves $\mathbf{u}(\mathbf{r}, t) = \mathbf{U}\exp[i(\omega t - \mathbf{k}\cdot\mathbf{r})]$
split into one longitudinal acoustic (LA) singlet with $\omega_L = c_L k$ and a doubly degenerate
transverse acoustic (TA) doublet with $\omega_T = c_T k$.

### Stage-first Python script (Bulk LA / TA eigenmodes, quasistatics & time-domain)

The script below runs on any lane by toggling `study.engine("fdm" | "fem")` and
`study.device("cpu" | "gpu", precision="double")` with zero `Ferromagnet` objects (note that
`study.cell(...)` applies to FDM grids; for FEM lanes, omit `study.cell(...)` and configure a
periodic `Tet4` mesh via `study.objects.mesh.defaults(...)` or an attached mesh asset):

```python
import fullmag as fm

study = fm.study("bulk_sio2_la_ta_elastic_only")
study.engine("fdm")                      # or "fem" (replace study.cell with FEM mesh settings)
study.device("gpu", precision="double")  # or "cpu"
study.mode("strict")

# Pure non-magnetic elastic solid (0 Ferromagnet objects => elastic_only mode)
bulk = study.solid(fm.Box(20e-9, 20e-9, 20e-9), name="SiO2_bulk", object_id="sio2")
bulk.elasticity = fm.Elasticity(symmetry="isotropic", rho=2200.0, E=73.0e9, nu=0.17)
study.pbc(x=1, y=1, z=1)
study.cell(10e-9, 10e-9, 10e-9)          # FDM grid spacing; omit for FEM and attach a Tet4 mesh

# 1. Modal dispersion at k = (2e7, 0, 0) rad/m
study.stages.add_eigenmodes(
    count=3,
    k_sampling=fm.KPoint("KX", (2.0e7, 0.0, 0.0)),
    target="lowest",
    include_demag=False,
    include_mechanics=True,
    damping_policy="ignore",
    bc=fm.FloquetBC(["x_faces", "y_faces", "z_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
)
```

### 2.1 `Eigenmodes` ($k = 2.0\times 10^7\,\mathrm{rad\,m^{-1}}$, $\chi_{\mathrm{ph}} = 1.0$)

Analytical frequencies for $\mathrm{SiO}_2$ at $k = 2.0\times 10^7\,\mathrm{rad\,m^{-1}}$ are
$f_T^{\mathrm{exact}} = \frac{c_T k}{2\pi} = 11.986497199\,\mathrm{GHz}$ and
$f_L^{\mathrm{exact}} = \frac{c_L k}{2\pi} = 19.009660665\,\mathrm{GHz}$:

| Lane | $f_T$ [GHz] | Rel. error ($f_T$) | $f_L$ [GHz] | Rel. error ($f_L$) | Max block residual |
|---|---:|---:|---:|---:|---:|
| `FDM CPU` | `11.966529690` | `0.1666%` | `18.977993735` | `0.1666%` | `3.69e-14` |
| `FDM GPU` | `11.966529690` | `0.1666%` | `18.977993735` | `0.1666%` | `3.75e-14` |
| `FEM CPU` | `11.986497199` | `3.93e-14` | `19.009660665` | `9.77e-14` | `1.09e-13` |
| `FEM GPU` | `11.986497199` | `3.63e-14` | `19.009660665` | `8.19e-14` | `3.08e-10` |

:::{note}
`FDM CPU` and `FDM GPU` agree to $< 10^{-14}$ relative difference. The exact `0.1666%` offset
relative to the continuum line in FDM is the analytical second-order central-stencil dispersion
factor $1 - \operatorname{sinc}(k\Delta x / 2) = 1 - \frac{\sin(0.1)}{0.1} = 1.6658\times 10^{-3}$
for $k\Delta x = 0.2$, while Bloch-periodic FEM captures the plane wave to machine precision
($10^{-14}$).
:::

### 2.2 `FrequencyResponse` (quarter-wave shear slab resonance)

A clamped-free $\mathrm{SiO}_2$ slab of thickness $L = 100\,\mathrm{nm}$ driven by a harmonic
shear traction on $z = +L$ exhibits its fundamental quarter-wave shear resonance at
$f_1 = \frac{c_T}{4L} = 9.414173\,\mathrm{GHz}$:

| Lane | $\lvert u \rvert(0.75 f_1)$ [m] | $\lvert u \rvert(1.00 f_1)$ [m] (resonance) | $\lvert u \rvert(1.25 f_1)$ [m] | $P_{\mathrm{abs}}(f_1)$ [W] |
|---|---:|---:|---:|---:|
| `FDM CPU` | `6.488894e-13` | `7.584667e-11` | `4.252791e-13` | `8.871924e-11` |
| `FDM GPU` | `6.488894e-13` | `7.584667e-11` | `4.252791e-13` | `8.871924e-11` |
| `FEM CPU` | `6.565259e-13` | `7.489837e-11` | `4.280115e-13` | `8.618862e-11` |
| `FEM GPU` | `6.565259e-13` | `7.489837e-11` | `4.280115e-13` | `8.618862e-11` |

### 2.3 `Quasistatic` elasticity (1D uniaxial stretch)

Clamping $z = 0$, constraining lateral faces with roller symmetry (or lateral PBC), and applying
uniform axial traction $T_z = 10\,\mathrm{MPa}$ on $z = L = 100\,\mathrm{nm}$ yields the exact
uniaxial displacement $u_z(z) = \frac{T_z}{\lambda + 2\mu}\,z$, giving
$u_z(L) = 1.27446773395\times 10^{-11}\,\mathrm{m}$ (and $0.95\,u_z(L) = 1.21074434725\times 10^{-11}\,\mathrm{m}$
at the top cell center of a 10-cell FDM stack):

| Lane | $u_z^{\max}$ [m] | Analytical reference [m] | Relative error |
|---|---:|---:|---:|
| `FDM CPU` | `1.210744347252e-11` | `1.210744347252e-11` | `7.74e-15` |
| `FDM GPU` | `1.210744347252e-11` | `1.210744347252e-11` | `0.00e+00` |
| `FEM CPU` | `1.274467733949e-11` | `1.274467733950e-11` | `3.30e-15` |
| `FEM GPU` | `1.274467733950e-11` | `1.274467733950e-11` | `1.27e-16` |

### 2.4 Time-domain elastodynamics across all 4 integrators

Applying a step axial traction $T_z(t) = 5\,\mathrm{MPa}\,H(t)$ at $z = L$ launches a 1D
longitudinal wavefront traveling downward at $c_L = 5972.061\,\mathrm{m\,s^{-1}}$. Before the
wave reflects off the clamped bottom ($t = 14\,\mathrm{ps} < L/c_L = 16.74\,\mathrm{ps}$), the
exact free-end displacement is $u_z(L, t) = \frac{T_0}{\lambda + 2\mu}\,c_L t = 5.327839361\times 10^{-12}\,\mathrm{m}$:

```python
import fullmag as fm

study = fm.study("td_sio2_la_wavefront")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(hmax=5e-9, order=1)  # or attach a structured Tet4 mesh asset

bar = study.solid(fm.Box(20e-9, 20e-9, 100e-9), name="SiO2_bar", object_id="sio2")
bar.elasticity = fm.Elasticity(symmetry="isotropic", rho=2200.0, E=73.0e9, nu=0.17)
bar.mechanical_bc.clamped(faces=("z-",))
bar.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 5.0e6))
bar.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))

study.solver(fix_dt=2.0e-13)
study.save("u", every=2.0e-12)
study.save("E_el", every=2.0e-12)
study.save("E_kin_el", every=2.0e-12)
study.stages.add_run(
    1.4e-11,
    mechanics="elastodynamics",
    mechanical_scheme="generalized_alpha",  # or "central_difference" (use mechanical_dt=5.0e-14 for CFL)
    mechanical_dt=2.0e-13,                  # FDM "verlet"/"imex_z" replaces mesh defaults with study.cell(...)
)
```

| Lane & integrator | `execution_engine` | $u_z(L, 14\,\mathrm{ps})$ [m] | $u_{\mathrm{rms}}$ [m] | Rel. error vs. analytical | CPU$\leftrightarrow$GPU parity |
|---|---|---:|---:|---:|---:|
| `FDM CPU` (`verlet`) | `fdm_cpu_reference` | `5.167907210102e-12` | `1.622818602553e-12` | `3.00%` (half-cell $\Delta z / 2c_L t = 2.99\%$) | — |
| `FDM GPU` (`verlet`) | `cuda_fdm` | `5.167907210102e-12` | `1.622818602553e-12` | `3.00%` | `< 1e-14` |
| `FDM CPU` (`imex_z`) | `fdm_cpu_reference` | `5.168777410445e-12` | `1.622694850181e-12` | `2.99%` | — |
| `FDM GPU` (`imex_z`) | `cuda_fdm` | `5.168777410445e-12` | `1.622694850181e-12` | `2.99%` | `< 1e-14` |
| `FEM CPU` (`generalized_alpha`) | `fem_cpu_native` | `5.373504404192e-12` | `1.656010602854e-12` | `0.857%` | — |
| `FEM GPU` (`generalized_alpha`) | `fem_native_gpu` | `5.373504404192e-12` | `1.656010602854e-12` | `0.857%` | `< 1e-14` |
| `FEM CPU` (`central_difference`) | `fem_cpu_native` | `5.347697487518e-12` | `1.654776225678e-12` | `0.373%` | — |
| `FEM GPU` (`central_difference`) | `fem_native_gpu` | `5.347697487518e-12` | `1.654776225678e-12` | `0.373%` | `< 1e-14` |

---

## 3. Lamb waves ($S_0, A_0, S_1, A_1$) in a free-standing $\mathrm{SiO}_2$ plate

In a free-standing isotropic plate of thickness $d = 2h$ with traction-free surfaces at $z = \pm h$,
sagittal $P$–$SV$ waves $(u_x, u_z)$ decouple from shear-horizontal (SH, $u_y$) plate modes and
obey the exact **Rayleigh–Lamb secular equations**:

```{math}
:label: eq-isolated-lamb-secular
\begin{aligned}
\frac{\tan(q h)}{\tan(p h)} &= -\frac{4 k^2 p q}{(q^2 - k^2)^2} \qquad \text{(symmetric modes } S_0, S_1, \dots\text{)}, \\
\frac{\tan(q h)}{\tan(p h)} &= -\frac{(q^2 - k^2)^2}{4 k^2 p q} \qquad \text{(antisymmetric modes } A_0, A_1, \dots\text{)},
\end{aligned}
```

where $p = \sqrt{\omega^2/c_L^2 - k^2}$ and $q = \sqrt{\omega^2/c_T^2 - k^2}$. As $kd \to \infty$,
both fundamental branches $S_0$ and $A_0$ approach the Rayleigh surface wave velocity
$v_R = 3410.840\,\mathrm{m\,s^{-1}}$ from opposite sides.

### Stage-first Python script (Lamb dispersion sweep)

```python
import fullmag as fm

d_plate = 200e-9
dz = d_plate / 40  # Nz = 40 cells across thickness
kd_values = [0.6, 1.2, 2.0, 3.0, 4.2, 5.5]

study = fm.study("lamb_sio2_plate_fdm")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")

plate = study.solid(fm.Box(20e-9, 20e-9, d_plate), name="SiO2_plate", object_id="sio2")
plate.elasticity = fm.Elasticity(symmetry="isotropic", rho=2200.0, E=73.0e9, nu=0.17)
plate.mechanical_bc.traction_free(faces=("z-", "z+"))
study.pbc(x=1, y=1, z=0)
study.cell(10e-9, 10e-9, dz)

study.stages.add_eigenmodes(
    count=10,
    k_sampling=fm.KPath(
        points=[fm.KPoint(f"K{i}", (kd / d_plate, 0.0, 0.0)) for i, kd in enumerate(kd_values)],
        samples_per_segment=[1] * (len(kd_values) - 1),
    ),
    target="lowest",
    include_demag=False,
    include_mechanics=True,
    damping_policy="ignore",
    bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
)
```

```{figure} figures/lamb_dispersion_sio2.png
:alt: Phase velocity dispersion curves and relative error for Lamb waves S0, A0, S1, A1 in a 200 nm free-standing SiO2 plate comparing exact Rayleigh-Lamb roots with FullMag FDM (Nz=40) and FEM P1 cross-checks.
:width: 100%
:name: fig-isolated-phonons-lamb

Exact Rayleigh–Lamb dispersion curves ($S_0, A_0, S_1, A_1$) in a $d = 200\,\mathrm{nm}$
free-standing $\mathrm{SiO}_2$ plate compared with FullMag `FDM` ($N_z = 40$, circles, sagittal
filter $\mathrm{pol}_{u_y} < 10^{-4}$) and `FEM P1` cross-check at $kd = 2.0$ (black stars).
All 21 FDM points agree within `0.0038%–0.4339%`, and FEM P1 agrees within `0.0062%` ($S_0$) and
`0.0671%` ($A_0$).
```

### Verified Lamb dispersion table ($d = 200\,\mathrm{nm}$, $N_z = 40$, sagittal filter `pol_uy < 1e-4`)

| $kd$ | Branch | $v_{\mathrm{ph}}^{\mathrm{exact}}$ [$\mathrm{m\,s^{-1}}$] | $v_{\mathrm{ph}}^{\mathrm{FDM}}$ [$\mathrm{m\,s^{-1}}$] | Relative error |
|---:|---|---:|---:|---:|
| `0.6` | $A_0$ | `960.145` | `959.768` | `0.0393%` |
| `0.6` | $S_0$ | `5841.637` | `5841.413` | `0.0038%` |
| `1.2` | $A_0$ | `1694.505` | `1693.487` | `0.0601%` |
| `1.2` | $S_0$ | `5828.272` | `5827.383` | `0.0153%` |
| `1.2` | $A_1$ | `11756.128` | `11752.740` | `0.0288%` |
| `2.0` | $A_0$ | `2318.641` | `2316.291` | `0.1013%` |
| `2.0` | $S_0$ | `5778.058` | `5775.654` | `0.0416%` |
| `2.0` | $A_1$ | `8556.153` | `8552.378` | `0.0441%` |
| `2.0` | $S_1$ | `8972.995` | `8971.084` | `0.0213%` |
| `3.0` | $A_0$ | `2754.228` | `2749.513` | `0.1712%` |
| `3.0` | $S_0$ | `5438.509` | `5434.914` | `0.0661%` |
| `3.0` | $A_1$ | `7132.167` | `7126.214` | `0.0835%` |
| `3.0` | $S_1$ | `6432.893` | `6429.268` | `0.0564%` |
| `4.2` | $A_0$ | `3030.850` | `3022.326` | `0.2812%` |
| `4.2` | $S_0$ | `4467.586` | `4463.151` | `0.0993%` |
| `4.2` | $A_1$ | `6322.203` | `6312.598` | `0.1519%` |
| `4.2` | $S_1$ | `6021.354` | `6010.847` | `0.1745%` |
| `5.5` | $A_0$ | `3190.199` | `3176.358` | `0.4339%` |
| `5.5` | $S_0$ | `3906.258` | `3896.966` | `0.2379%` |
| `5.5` | $A_1$ | `5678.953` | `5666.563` | `0.2182%` |
| `5.5` | $S_1$ | `5958.688` | `5940.216` | `0.3100%` |

**FEM P1 cross-check at $kd = 2.0$ (0 magnets, 16-layer structured `Tet4` periodic plate):**
- $A_0$: $v_{\mathrm{ph}}^{\mathrm{FEM}} = 2320.197\,\mathrm{m\,s^{-1}}$ vs. exact $2318.641\,\mathrm{m\,s^{-1}}$ (relative error **`0.0671%`**),
- $S_0$: $v_{\mathrm{ph}}^{\mathrm{FEM}} = 5778.416\,\mathrm{m\,s^{-1}}$ vs. exact $5778.058\,\mathrm{m\,s^{-1}}$ (relative error **`0.0062%`**).

---

## 4. Rayleigh SAW: isotropic $\mathrm{SiO}_2$ and trigonal $3m$ $\mathrm{YZ\text{-}LiNbO}_3$

On a homogeneous elastic half-space with a traction-free surface at $z = +H$, a Rayleigh surface
acoustic wave decays exponentially with depth ($kH \gg 1$). For an isotropic solid, $\xi = (v_R/c_T)^2$
is the unique root in $(0, 1)$ of Rayleigh's cubic polynomial:

```{math}
:label: eq-isolated-rayleigh-cubic
\xi^3 - 8\xi^2 + 8\!\left(3 - 2\frac{c_T^2}{c_L^2}\right)\xi - 16\!\left(1 - \frac{c_T^2}{c_L^2}\right) = 0.
```

For anisotropic crystals such as trigonal $3m$ $\mathrm{YZ\text{-}LiNbO}_3$ (surface normal along
crystal $+Y$, propagation along crystal $+Z$), FullMag rotates the stiffness tensor via the exact
$6\times 6$ Bond matrix $\mathbf{C}_V^{\mathrm{lab}} = \mathbf{M}_\sigma \mathbf{C}_V^{\mathrm{cryst}} \mathbf{M}_\sigma^\top$
specified by `CrystalOrientation.miller(x=(0, 0, 1), z=(0, 1, 0))`, and the analytical reference
is obtained from the exact $6\times 6$ Stroh surface-impedance determinant $\det\mathbf{B}(v_R) = 0$.

### Stage-first Python script (anisotropic trigonal $3m$ $\mathrm{YZ\text{-}LiNbO}_3$ Rayleigh SAW)

```python
import fullmag as fm
from fullmag.model.mechanics import CrystalOrientation

h_sub = 1.2e-6
nz = 64
k_saw = 12.0 / h_sub  # deep half-space kH = 12 (H ~ 1.91 * lambda_R)

study = fm.study("rayleigh_yz_linbo3_fdm_gpu")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")

sub = study.solid(fm.Box(20e-9, 20e-9, h_sub), name="YZ_LiNbO3", object_id="linbo3")
sub.elasticity = fm.Elasticity(
    symmetry="trigonal_3m",
    rho=4647.0,
    C11=203.0e9,
    C12=53.0e9,
    C13=75.0e9,
    C14=9.0e9,
    C33=245.0e9,
    C44=60.0e9,
    crystal_axes=CrystalOrientation.miller(x=(0, 0, 1), z=(0, 1, 0)),
)
sub.mechanical_bc.clamped(faces=("z-",))
sub.mechanical_bc.traction_free(faces=("z+",))
study.pbc(x=1, y=1, z=0)
study.cell(10e-9, 10e-9, h_sub / nz)

study.stages.add_eigenmodes(
    count=4,
    k_sampling=fm.KPoint("KSAW", (k_saw, 0.0, 0.0)),
    target="lowest",
    include_demag=False,
    include_mechanics=True,
    damping_policy="ignore",
    bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
)
```

### Verified Rayleigh SAW velocities ($kH = 12$, $N_z = 64$)

| Material | $v_R^{\mathrm{exact}}$ [$\mathrm{m\,s^{-1}}$] | `FDM CPU` [$\mathrm{m\,s^{-1}}$] | Rel. error (CPU) | `FDM GPU` [$\mathrm{m\,s^{-1}}$] | Rel. error (GPU) |
|---|---:|---:|---:|---:|---:|
| Isotropic $\mathrm{SiO}_2$ | `3410.840` | `3406.381` | `0.1307%` | `3406.381` | `0.1307%` |
| Trigonal $3m$ $\mathrm{YZ\text{-}LiNbO}_3$ | `3389.879` | `3389.455` | `0.0125%` | `3389.455` | `0.0125%` |

`FDM CPU` and `FDM GPU` match to 15 significant digits ($< 10^{-14}$ relative difference).

```{figure} figures/rayleigh_and_four_lane_summary.png
:alt: Left panel compares analytical Rayleigh SAW velocities against FullMag FDM CPU and GPU for isotropic SiO2 and trigonal 3m YZ-LiNbO3; right panel compares free-end longitudinal wavefront displacement across all 4 execution lanes and all 4 time-domain integrators.
:width: 100%
:name: fig-isolated-phonons-rayleigh-lanes

Left: Rayleigh SAW phase velocity on isotropic $\mathrm{SiO}_2$ (`0.1307%`) and trigonal $3m$
$\mathrm{YZ\text{-}LiNbO}_3$ (`0.0125%`) with 15-digit CPU/GPU parity. Right: Time-domain LA
wavefront free-end displacement $u_z(L, 14\,\mathrm{ps})$ across all four execution lanes and all
four time integrators (`Verlet`, `IMEX-z`, `Generalized-α`, `Central Difference`) with CPU/GPU
parity $< 10^{-14}$.
```

---

## 5. Love modes ($L_0, L_1$) — SH-polarized guided waves in $\mathrm{SiO}_2/\mathrm{Si}$

Guided shear-horizontal (SH, pure $u_y$) surface modes — **Love waves** — exist in a thin film
(thickness $d$, shear modulus $\mu_1$, shear speed $c_{T,1}$) bonded onto a semi-infinite substrate
($\mu_2, c_{T,2}$) **if and only if the film is acoustically slower than the substrate**
($c_{T,1} < c_{T,2}$). Under this *slow-on-fast* condition, SH waves are oscillatory in the film
($v_{\mathrm{ph}} > c_{T,1}$) and evanescent in the substrate ($v_{\mathrm{ph}} < c_{T,2}$), obeying
the exact closed-form Love secular equation:

```{math}
:label: eq-isolated-love-secular
\tan\!\left(kd\sqrt{\frac{c^2}{c_{T,1}^2} - 1}\right)
=
\frac{\mu_2}{\mu_1}\,\frac{\sqrt{1 - c^2/c_{T,2}^2}}{\sqrt{c^2/c_{T,1}^2 - 1}},
\qquad c_{T,1} < c < c_{T,2}.
```

:::{important}
**Why fast-on-slow heterostructures (such as $\mathrm{YIG}/\mathrm{GGG}$) do NOT support Love modes.**
In epitaxial $\mathrm{YIG}/\mathrm{GGG}$, the shear speed of YIG ($c_{T,\mathrm{YIG}} \approx 3843\,\mathrm{m\,s^{-1}}$)
is **higher** than that of the GGG substrate ($c_{T,\mathrm{GGG}} \approx 3530\,\mathrm{m\,s^{-1}}$).
Because $c_{T,1} > c_{T,2}$, any SH wave with $c > c_{T,1}$ automatically satisfies $c > c_{T,2}$
and radiates freely into the bulk GGG substrate instead of decaying evanescently. By contrast,
the **slow-on-fast** $\mathrm{SiO}_2/\mathrm{Si}$ stack ($c_{T,1} = 3765.67 < c_{T,2} = 5403.43\,\mathrm{m\,s^{-1}}$)
forms a clean shear waveguide supporting the discrete hierarchy of guided Love modes $L_0, L_1, \dots$
as well as sagittal Sezawa modes $M_{11}, M_{21}, \dots$.
:::

### Stage-first Python script (shared $\mathrm{SiO}_2/\mathrm{Si}$ bilayer for Love & Sezawa)

A single bilayer study simultaneously captures both SH Love modes (`pol_uy == 1.0`) and sagittal
$P$–$SV$ Sezawa modes (`pol_uy == 0.0`):

```python
import fullmag as fm

d_film = 160e-9
h_sub = 1280e-9  # 8 * d_film deep substrate
dz = 8e-9        # 20 cells in SiO2 film + 160 cells in Si substrate (Nz = 180)
kd_values = [1.2, 2.0, 3.6, 4.8, 6.0]

study = fm.study("sio2_on_si_love_and_sezawa")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")

si_lam, si_mu = 52.0e9, 68.0e9
si_E = si_mu * (3.0 * si_lam + 2.0 * si_mu) / (si_lam + si_mu)
si_nu = si_lam / (2.0 * (si_lam + si_mu))

sub = study.solid(
    fm.Box(20e-9, 20e-9, h_sub).translate((0.0, 0.0, -0.5 * h_sub)),
    name="Si_substrate",
    object_id="si_sub",
)
sub.elasticity = fm.Elasticity(symmetry="isotropic", rho=2329.0, E=si_E, nu=si_nu)
sub.mechanical_bc.clamped(faces=("z-",))

film = study.solid(
    fm.Box(20e-9, 20e-9, d_film).translate((0.0, 0.0, 0.5 * d_film)),
    name="SiO2_film",
    object_id="sio2_film",
)
film.elasticity = fm.Elasticity(symmetry="isotropic", rho=2200.0, E=73.0e9, nu=0.17)
film.mechanical_bc.traction_free(faces=("z+",))

study.pbc(x=1, y=1, z=0)
study.cell(10e-9, 10e-9, dz)

study.stages.add_eigenmodes(
    count=8,
    k_sampling=fm.KPath(
        points=[fm.KPoint(f"K{i}", (kd / d_film, 0.0, 0.0)) for i, kd in enumerate(kd_values)],
        samples_per_segment=[1] * (len(kd_values) - 1),
    ),
    target="lowest",
    include_demag=False,
    include_mechanics=True,
    damping_policy="ignore",
    bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
)
```

### Verified Love mode dispersion ($d = 160\,\mathrm{nm}$, $H_{\mathrm{sub}} = 1280\,\mathrm{nm}$, $\Delta z = 8\,\mathrm{nm}$)

| $kd$ | Mode | $c^{\mathrm{exact}}$ [$\mathrm{m\,s^{-1}}$] | $c^{\mathrm{FDM}}$ [$\mathrm{m\,s^{-1}}$] | Relative error | `pol_uy` |
|---:|---|---:|---:|---:|---:|
| `1.2` | $L_0$ | `4759.799` | `4758.741` | `0.0222%` | `1.0000` |
| `2.0` | $L_0$ | `4345.938` | `4343.283` | `0.0611%` | `1.0000` |
| `3.6` | $L_0$ | `4012.275` | `4004.414` | `0.1959%` | `1.0000` |
| `3.6` | $L_1$ | `5294.057` | `5283.309` | `0.2030%` | `1.0000` |
| `4.8` | $L_0$ | `3918.501` | `3904.612` | `0.3544%` | `1.0000` |
| `4.8` | $L_1$ | `4892.520` | `4876.136` | `0.3349%` | `1.0000` |
| `6.0` | $L_0$ | `3869.234` | `3847.520` | `0.5612%` | `1.0000` |
| `6.0` | $L_1$ | `4585.776` | `4562.876` | `0.4994%` | `1.0000` |

---

## 6. Sezawa modes ($M_{11}, M_{21}$) — sagittal $P$–$SV$ guided waves in $\mathrm{SiO}_2/\mathrm{Si}$

In the same slow-on-fast $\mathrm{SiO}_2/\mathrm{Si}$ bilayer, sagittal $P$–$SV$ displacements
$(u_x, u_z)$ form the fundamental Rayleigh-like mode $M_{11}$ (approaching $v_R(\mathrm{SiO}_2) = 3410.840\,\mathrm{m\,s^{-1}}$
as $kd \to \infty$) together with higher-order **Sezawa guided modes** ($M_{21}, \dots$) that emerge
below the substrate shear cutoff $c_{T,2}(\mathrm{Si}) = 5403.432\,\mathrm{m\,s^{-1}}$. Enforcing
zero traction ($\sigma_{zz} = \sigma_{xz} = 0$) at the free top surface $z = +d$ and continuity
of $(u_x, u_z, \sigma_{zz}, \sigma_{xz})$ across the bonded interface $z = 0$ yields the exact
$6\times 6$ **Farnell–Adler secular determinant** $\det\mathbf{M}_{\mathrm{FA}}(kd, c) = 0$.

```{figure} figures/love_sezawa_sio2_on_si.png
:alt: Two-panel dispersion plot for slow-on-fast SiO2/Si showing SH-polarized Love modes L0 and L1 on the left and sagittal P-SV Sezawa modes M11 and M21 on the right compared with FullMag FDM eigenvalues.
:width: 100%
:name: fig-isolated-phonons-love-sezawa

Guided surface-wave dispersion in a slow-on-fast $\mathrm{SiO}_2(160\,\mathrm{nm})/\mathrm{Si}(1280\,\mathrm{nm})$
bilayer ($\Delta z = 8\,\mathrm{nm}$, 0 magnets). Left: SH-polarized Love modes ($L_0, L_1$,
$\mathrm{pol}_{u_y} = 1.0000$) bounded between $c_{T,1}(\mathrm{SiO}_2)$ and $c_{T,2}(\mathrm{Si})$.
Right: Sagittal $P$–$SV$ Rayleigh-like ($M_{11}$) and Sezawa ($M_{21}$) modes
($\mathrm{pol}_{u_y} \le 2.05\times 10^{-25}$) vs. the exact $6\times 6$ Farnell–Adler determinant.
```

### Verified Sezawa mode dispersion vs. exact $6\times 6$ Farnell–Adler determinant

| $kd$ | Mode | $c^{\mathrm{exact}}$ [$\mathrm{m\,s^{-1}}$] | $c^{\mathrm{FDM}}$ [$\mathrm{m\,s^{-1}}$] | Relative error | `pol_uy` |
|---:|---|---:|---:|---:|---:|
| `1.2` | $M_{11}$ | `4403.494` | `4402.349` | `0.0260%` | `3.42e-49` |
| `2.0` | $M_{11}$ | `4050.727` | `4047.436` | `0.0812%` | `5.67e-100` |
| `3.6` | $M_{11}$ | `3588.167` | `3578.165` | `0.2787%` | `1.22e-27` |
| `3.6` | $M_{21}$ | `5104.618` | `5093.614` | `0.2156%` | `2.31e-27` |
| `4.8` | $M_{11}$ | `3474.681` | `3456.764` | `0.5156%` | `6.92e-28` |
| `4.8` | $M_{21}$ | `4889.146` | `4872.067` | `0.3493%` | `2.05e-25` |
| `6.0` | $M_{11}$ | `3434.031` | `3405.903` | `0.8191%` | `1.29e-28` |
| `6.0` | $M_{21}$ | `4640.549` | `4617.604` | `0.4944%` | `3.63e-28` |

---

## 7. Reproducing the full validation suite

Every table and figure on this page is generated and verified automatically by the end-to-end
qualification script in the FullMag repository:

```bash
python3 examples/validation/test_task15b_pure_phonon_elastic_only.py --json-out /tmp/isolated_phonons.json
```

In addition to all five analytical wave benchmarks above, the script verifies:

- strict fail-closed rejection of magnetic interactions, drives, and outputs at 0 magnets in both
  Python DSL and Rust `ProblemIR`,
- bitwise `scene_document` / `script_builder` round-trip fidelity for `elastic_only` studies,
- live REST API v2 session `readiness` (`ready_to_run == True` at 0 magnets; magnetic terms
  rejected with HTTP `400`),
- Zarr `MechanicalDomain` `.zattrs` metadata and `FMVP v5` `u` / `sigma:von_mises` streaming
  without magnetization vectors.
