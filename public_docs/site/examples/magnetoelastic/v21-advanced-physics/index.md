---
title: Advanced v2.1 magnetoelastic physics (G9–G11)
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-examples-magnetoelastic-v21-advanced-physics)=
# Advanced v2.1 magnetoelastic physics (`G9`–`G11`)

FullMag v2.1 lifts three high-precision magnetoelastic and continuum-mechanics capabilities across
**all four execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`)** in double precision
(`Float64`):

1. **Barnett gyromagnetic & reciprocal Einstein–de Haas coupling (`G9`):** rotationally invariant
   inertial-frame Gilbert dissipation, exact $\alpha = 0$ invariance, angular momentum conservation
   $\Delta L_z / (-\Delta S_z) = 1$, native `"omega_lat_dot"` and `"sigma_edh"` exports, frequency-domain
   cross-susceptibility $m_+(\omega)/\theta_+(\omega)$, and 1D-$z$ Floquet chiral dichroism.
2. **Nanson surface-tilt shape-anisotropy rotation & Xu *et al.* chiral SAW (`G10`):** strictly
   variational $\mathcal{O}(\lVert\mathbf{s}\rVert^2)$ thin-film surface-tilt coupling for arbitrary
   unit `shape_normal`, exact flexural $A_0$ Goldstone zero-mode restoration ($23{,}328\times$ error
   suppression), and $32.0\,\mathrm{dB}$ nonreciprocal Rayleigh SAW rectification.
3. **Near-incompressible mixed $u$–$p$ elasticity & FEM Taylor–Hood `P2/P1` (`G11`):** automatic
   Reuss volumetric–deviatoric split for $\nu_{\mathrm{eff}} \ge 0.499$ with locking-free 3D
   cantilever bending, exact quadratic patch recovery, and native `"pressure"` snapshots across
   $\nu \in \{0.499, 0.4999, 0.49999\}$.

Every numerical result and figure below is taken verbatim from the native RTX 4080 SUPER (`sm_89`,
`Float64`, single-OpenMP `libgomp.so.1`) qualification runs of
`examples/validation/magnetoelastic_g9_barnett_edh.py` (`20/20` PASS),
`examples/validation/magnetoelastic_g10_shape_rotation.py` (`24/24` PASS), and
`examples/validation/magnetoelastic_g11_taylor_hood.py` (`30/30` PASS). For continuum derivations
and solver details, see {doc}`../../../physics/interactions/magnetoelastic/index` and
{doc}`../../../physics/interactions/magnetoelastic/numerical-methods-and-libraries`.

---

## 1. Barnett gyromagnetic effect & Einstein–de Haas conservation (`G9`)

In the laboratory inertial frame, local lattice angular velocity
$\boldsymbol{\Omega} = \frac{1}{2}\nabla\times\dot{\mathbf{u}}$ ($\mathrm{rad\,s^{-1}}$) enters
Gilbert damping through the rotationally invariant Rayleigh dissipation functional
$\mathcal{R}_{\mathrm{Gilbert}}^{\mathrm{rot}} = \frac{1}{2}\int \frac{\alpha\,\mu_0 M_s}{\gamma_0}\lVert\partial_t\mathbf{m} - \boldsymbol{\Omega}\times\mathbf{m}\rVert^2\,dV \ge 0$
(see {eq}`eq-mel-barnett-edh-v21`). Variation with respect to $\dot{\mathbf{m}}$ yields the
gyromagnetic Barnett torque—which vanishes identically at $\alpha = 0$—while variation with respect
to $\boldsymbol{\Omega}$ supplies the reciprocal antisymmetric **Einstein–de Haas stress**
$\sigma_{ij}^{\mathrm{EdH,diss}} = +\frac{\alpha\,\mu_0 M_s}{2\gamma_0}\epsilon_{ijk}[\mathbf{m}\times(\partial_t\mathbf{m} - \boldsymbol{\Omega}\times\mathbf{m})]_k$
that transfers spin angular momentum $\Delta \mathbf{S}_{\mathrm{spin}}$ directly into mechanical
lattice angular momentum $\Delta \mathbf{L}_{\mathrm{lat}}$.

### Stage-first Python script (`G9b` free-cube Einstein–de Haas transfer & native exports)

Setting `include_barnett_gyromagnetic=True` (alias `include_barnett_field=True`) on
`fm.MagnetoelasticCoupling` activates both the Barnett torque and reciprocal Einstein–de Haas
stress, and enables native `"omega_lat_dot"` ($\boldsymbol{\Omega}$) and `"sigma_edh"`
($\boldsymbol{\sigma}^{\mathrm{EdH,diss}}$) Zarr snapshots:

```python
import math
import fullmag as fm

L = 40.0e-9
theta0 = math.radians(60.0)
dt = 2.5e-13

study = fm.study("g9b_einstein_de_haas_free_cube")
study.engine("fdm")                      # switch to "fem" + study.objects.mesh.defaults(hmax=20e-9, order=1)
study.device("gpu", precision="double")  # or "cpu"
study.mode("strict")
study.cell(10.0e-9, 10.0e-9, 10.0e-9)

cube = study.geometry(fm.Box(L, L, L), name="free_fm_cube", object_id="cube")
cube.Ms = 1.0e6
cube.Aex = 3.7e-12
cube.alpha = 0.2
cube.m = fm.texture.uniform(math.sin(theta0), 0.0, math.cos(theta0))
cube.elasticity = fm.Elasticity(
    symmetry="cubic",
    rho=5170.0,
    C11=269.0e9,
    C12=107.7e9,
    C44=76.4e9,
)
cube.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic",
    B1=0.0,
    B2=0.0,
    include_rotation=False,
    include_shape_rotation=False,
    include_barnett_gyromagnetic=True,
    anisotropy_reference="clamped",
)
cube.mechanical_bc.traction_free(faces=("x-", "x+", "y-", "y+", "z-", "z+"))

study.exchange()
study.disable_demag()
study.b_ext(0.0, 0.0, 0.5)  # 0.5 T bias along +z
study.solver(integrator="rk4", fix_dt=dt, gamma=2.2127615e5)
study.save("m", every=5.0e-13)
study.save("u_dot", every=5.0e-13)
study.save("omega_lat_dot", every=5.0e-13)
study.save("sigma_edh", every=5.0e-13)
study.stages.add_run(
    5.0e-11,  # 50 ps relaxation transferring Delta S_z -> Delta L_z
    mechanics="elastodynamics",
    mechanical_scheme="verlet",          # use "generalized_alpha" on FEM
    mechanical_dt=dt,
)
```

### Stage-first Python script (`G9c` frequency-domain Barnett cross-susceptibility)

Driving a clamped-free slab with a circularly polarized harmonic shear traction at $\omega = \omega_0$
and $1.3\,\omega_0$ directly measures the analytical Barnett cross-susceptibility
$m_+(\omega) / \theta_+(\omega) = \alpha\omega / (\omega_0 - \omega + \mathrm{i}\alpha\omega)$
(equal to $-\mathrm{i}$ at FMR $\omega = \omega_0$) with strictly passive absorbed power
$P_{\mathrm{abs}} > 0$:

```python
import math
import fullmag as fm

MU0 = 4.0 * math.pi * 1.0e-7
GAMMA0 = 2.2127615e5
H0 = 1.0e5
f0 = GAMMA0 * H0 / (2.0 * math.pi)  # bare FMR frequency

study = fm.study("g9c_barnett_cross_susceptibility")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(hmax=10.0e-9, order=1)

slab = study.geometry(fm.Box(20.0e-9, 20.0e-9, 40.0e-9), name="fm_slab", object_id="slab")
slab.Ms = 1.0e6
slab.Aex = 3.7e-12
slab.alpha = 0.2
slab.m = fm.texture.uniform(0.0, 0.0, 1.0)
slab.elasticity = fm.Elasticity(symmetry="cubic", rho=5170.0, C11=269.0e9, C12=107.7e9, C44=76.4e9)
slab.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic",
    B1=0.0,
    B2=0.0,
    include_rotation=False,
    include_barnett_gyromagnetic=True,
    anisotropy_reference="clamped",
)
slab.mechanical_bc.clamped(faces=("z-",))
study.acoustic_drives.add_harmonic_traction(
    drive_id="circular_shear_ta",
    target=slab,
    surface="z+",
    traction_phasor_pa=[[1.0e5, 0.0], [0.0, -1.0e5], [0.0, 0.0]],
)
study.disable_demag()
study.b_ext(0.0, 0.0, MU0 * H0)
study.solver(gamma=GAMMA0)
study.stages.add_frequency_response(
    frequencies_hz=[f0, 1.3 * f0],
    excitation_field_au_per_m=(0.0, 0.0, 1.0),  # longitudinal => zero magnetic torque
    damping_policy="include",
    include_demag=False,
    include_mechanics=True,
    observable="u_complex",
)
```

```{figure} figures/g9_barnett_edh_qualification.png
:alt: Two-panel Gate G9 qualification figure showing the Barnett alignment ODE trajectory m_x(Theta_x) and alpha=0 invariance across all 4 lanes on the left, and log-scale relative errors for Einstein-de Haas angular momentum conservation, rotational Gilbert power balance, native sigma_edh export, frequency-domain cross-susceptibility, and 1D Floquet chiral dichroism on the right.
:width: 100%
:name: fig-v21-g9-barnett-edh

Gate `G9` verification across all four execution lanes (`20/20` PASS). **(a)** Analytical Barnett
alignment ODE $m_x(\Theta_x) = -\tanh(\frac{\alpha}{1+\alpha^2}\Theta_x)$ at $\alpha = 0.2$ and
exact $\alpha = 0$ lab-frame invariance ($\max\lVert\mathbf{m}-\hat{\mathbf{z}}\rVert = 0.0$)
matched by all four lanes at $\Theta_x = 2.0\,\mathrm{rad}$. **(b)** Verified FP64 relative error
norms for `G9b` Einstein–de Haas conservation ($\Delta L_z/(-\Delta S_z) = 1.0000014$–$1.0000016$ vs.
`0.000` when disabled), rotational Gilbert power balance, native `"sigma_edh"` export, `G9c`
frequency-domain $m_+/\theta_+(\omega_0)$, and 1D-$z$ Floquet chiral dichroism (`ratio = 1.73017601`).
```

### Verified `G9` results across all four lanes (`20/20` PASS)

| Lane | `G9a` $\alpha=0$ dev | `G9a` $m_x$ ODE err ($\Delta t = 100\,\mathrm{fs}$) | `G9b` $\Delta L_z / (-\Delta S_z)$ | `G9b` Power err | `G9b` `omega_lat_dot` / `sigma_edh` err | `G9c` FR $m_+/\theta_+(\omega_0)$ err |
|---|---:|---:|---:|---:|---:|---:|
| `FDM CPU` | `0.0` | `4.06e-14` | `1.00000157` (`1.57e-6`) | `5.67e-6` | `3.42e-3` / `5.11e-7` | `2.64e-9` |
| `FDM GPU` | `0.0` | `1.72e-14` | `1.00000157` (`1.57e-6`) | `5.68e-6` | `3.42e-3` / `5.11e-7` | `2.64e-9` |
| `FEM CPU` | `0.0` | `7.29e-10` | `1.00000142` (`1.42e-6`) | `5.67e-6` | `1.48e-16` / `5.33e-16` | `8.61e-16` |
| `FEM GPU` | `0.0` | `7.29e-10` | `1.00000142` (`1.42e-6`) | `5.67e-6` | `2.73e-16` / `5.79e-16` | `6.60e-16` |

- **1D-$z$ Floquet chiral Barnett circular dichroism (`G9c`, `FDM CPU` & `FDM GPU`):**
  $\operatorname{Im}\omega_{\mathrm{TA}_+} = 875.918\,\mathrm{rad\,s^{-1}}$,
  $\operatorname{Im}\omega_{\mathrm{TA}_-} = 1515.492\,\mathrm{rad\,s^{-1}}$, measured chiral ratio
  $\operatorname{Im}\omega_{\mathrm{TA}_-}/\operatorname{Im}\omega_{\mathrm{TA}_+} = \mathbf{1.73017601}$
  vs. exact analytical `1.73017596` (relative error **`2.63e-8`**, bound `< 1e-4`).
- **Ablation & quasistatic null:** Disabling `include_barnett_gyromagnetic=False` yields exact
  $\Delta L_z / (-\Delta S_z) = 0.0$ and zero cross-susceptibility (`0.0`); quasistatic runs
  ($\dot{\mathbf{u}} = \mathbf{0}$) give identical results with Barnett on vs. off
  (`<= 2.88e-16`). CPU$\leftrightarrow$GPU parity across `G9a`/`G9b`/`G9c` is `3.79e-16`–`2.99e-12`.

---

## 2. Nanson surface-tilt shape rotation & Xu *et al.* chiral SAW (`G10`)

For a thin ferromagnetic film with reference unit surface normal $\hat{\mathbf{n}}_0$ (`shape_normal`,
default `(0, 0, 1)`), bending or Rayleigh-SAW surface ripples tilt the normal by the linearized
**Nanson surface-tilt vector** $\mathbf{s} = -\mathbf{P}_\perp(\mathbf{G}^\top\hat{\mathbf{n}}_0)$
with $\mathbf{P}_\perp = \mathbf{I} - \hat{\mathbf{n}}_0\otimes\hat{\mathbf{n}}_0$
(see {eq}`eq-mel-shape-rotation-v21`). Retaining terms through $\mathcal{O}(\lVert\mathbf{s}\rVert^2)$
in the thin-film demagnetizing energy density yields:

- **Exact variational adjoint consistency (`G10a`):** both $\mathbf{H}_{\mathrm{mel}}^{\mathrm{shape}}$
  and $\sigma_{ij}^{\mathrm{shape}} = -n_{0,i} p_{\mathrm{shape},j}$ match central finite differences
  of total energy to `< 5.57e-10` ($\partial E/\partial\mathbf{m}$) and `< 6.56e-13` ($\partial E/\partial\mathbf{u}$)
  for both canonical $\hat{\mathbf{n}}_0 = \hat{\mathbf{z}}$ and oblique $\hat{\mathbf{n}}_0 = (1, 2, 3)/\sqrt{14}$.
- **Exact HBAR null & Goldstone zero-mode restoration (`G10b`):** flat HBAR thickness shear
  $\mathbf{u} = (\gamma z, 0, 0)$ gives $\mathbf{s} \equiv \mathbf{0}$ (`<= 1.72e-14`), whereas
  a $2\,\mathrm{nm}$ flexural $A_0$ plate mode ($k_x d = 0.020$, $K_{u1} = \frac{1}{2}\mu_0 M_s^2$)
  recovers the pure elastic flexural frequency to `0.00301%`—a **`23,328×`** (`FDM CPU`) / **`23,331×`**
  (`FDM GPU`) error suppression compared to the `+70.18%` spurious frequency shift when shape
  rotation is omitted.
- **Xu *et al.* chiral SAW rectification (`G10c`):** in-plane magnetization at $\varphi = 45^\circ$
  interferes the longitudinal strain field ($\propto B_1 \varepsilon_{xx}$) with the $\pm\mathrm{i}$
  quadrature surface-tilt field ($\propto M_s s_x$), producing **`31.99–32.02 dB`** nonreciprocal
  power rectification $10\log_{10}(P(-k)/P(+k))$ across all four lanes.

### Stage-first Python script (`G10c` chiral SAW nonreciprocal `FrequencyResponse`)

```python
import math
import fullmag as fm

MU0 = 4.0 * math.pi * 1.0e-7
GAMMA0 = 2.2127615e5
phi = math.radians(45.0)
H0 = 1.0e5
Ms = 1.0e6
f_fmr = GAMMA0 * math.sqrt(H0 * (H0 + Ms)) / (2.0 * math.pi)

study = fm.study("g10c_xu_chiral_saw_nonreciprocity")
study.engine("fdm")                      # switch to "fem" + study.objects.mesh.defaults(hmax=4e-9, order=1)
study.device("gpu", precision="double")  # or "cpu"
study.mode("strict")
study.cell(10.0e-9, 10.0e-9, 10.0e-9)
study.pbc(x=0, y=1, z=1)

film = study.geometry(fm.Box(40.0e-9, 20.0e-9, 20.0e-9), name="thin_film", object_id="film")
film.Ms = Ms
film.Aex = 3.7e-12
film.alpha = 0.05
film.m = fm.texture.uniform(math.cos(phi), math.sin(phi), 0.0)
film.elasticity = fm.Elasticity(symmetry="cubic", rho=5170.0, C11=269.0e9, C12=107.7e9, C44=76.4e9)
film.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic",
    B1=1.256637e6,  # tuned near chiral impedance match |kappa_1| == |kappa_2|
    B2=0.0,
    include_rotation=False,
    include_shape_rotation=True,
    shape_normal=(0.0, 0.0, 1.0),  # auto-normalized; arbitrary oblique vectors e.g. (1, 2, 3) supported
    anisotropy_reference="clamped",
)
film.mechanical_bc.clamped(faces=("x-",))

# Quadrature Rayleigh-SAW drive (+k: real t_x with +i t_z; flip sign of Im(t_z) for -k)
study.acoustic_drives.add_harmonic_traction(
    drive_id="chiral_saw_plus_k",
    target=film,
    surface="x+",
    traction_phasor_pa=[[1.0e5, 0.0], [0.0, 0.0], [0.0, 1.0e5]],
)
study.disable_demag()
study.b_ext(MU0 * H0 * math.cos(phi), MU0 * H0 * math.sin(phi), 0.0)
study.solver(gamma=GAMMA0)
study.stages.add_frequency_response(
    frequencies_hz=[f_fmr],
    excitation_field_au_per_m=(math.cos(phi), math.sin(phi), 0.0),  # parallel to m0 => pure acoustic drive
    damping_policy="include",
    include_demag=False,
    include_mechanics=True,
    observable="u_complex",
)
```

:::{note}
On FDM grids, `include_shape_rotation=True` with any non-in-plane `shape_normal`
($\lvert n_{0,z}\rvert > 10^{-12}$) requires at least $N_z \ge 2$ cells across thickness;
2D plane-stress runs ($N_z = 1$) fail closed at planning time because through-thickness bending
gradients cannot be represented on a single cell layer.
:::

```{figure} figures/g10_shape_rotation_chiral_saw.png
:alt: Two-panel Gate G10 qualification figure showing flexural A0 Goldstone zero-mode restoration with 23,328x error suppression on the left, and Xu et al. chiral SAW nonreciprocal power rectification of 31.99 to 32.02 dB across all four execution lanes on the right.
:width: 100%
:name: fig-v21-g10-shape-rotation

Gate `G10` verification across all four execution lanes (`24/24` PASS). **(a)** Flexural $A_0$
eigenfrequency at $k_x d = 0.020$: omitting Nanson surface-tilt shifts $\omega_{A_0}/(2\pi)$ by
`+70.18%` (`41.098 MHz` vs. `24.150 MHz`), while `include_shape_rotation=True` restores the exact
elastic Goldstone mode to `0.0030%` (**`23,328×`** CPU / **`23,331×`** GPU error suppression).
**(b)** Xu *et al.* chiral SAW rectification across all four lanes (`31.99 dB` FDM / `32.02 dB`
FEM, matching the analytical chiral power ratio within `2.57e-5` / `1.58e-3`).
```

### Verified `G10` results across all four lanes (`24/24` PASS)

| Lane | `G10a` FD $\partial E/\partial\mathbf{m}$ ($\hat{\mathbf{z}}$ / oblique) | `G10a` FD $\partial E/\partial\mathbf{u}$ ($\hat{\mathbf{z}}$ / oblique) | `G10b` HBAR null / Pure tilt err | `G10b` Goldstone defect | `G10c` Chiral SAW $10\log_{10}(P(-k)/P(+k))$ (rel. err) |
|---|---:|---:|---:|---:|---:|
| `FDM CPU` | `3.62e-10` / `5.57e-10` | `6.52e-13` / `6.56e-13` | `1.95e-16` / `2.78e-16` | `4.60e-8` (spec `3.01e-5`, `23,328×`) | `31.99 dB` (`2.57e-5`) |
| `FDM GPU` | `3.53e-11` / `2.84e-11` | `1.48e-14` / `8.42e-14` | `2.87e-15` / `2.21e-12` | `1.53e-8` (spec `3.01e-5`, `23,331×`) | `31.99 dB` (`2.57e-5`) |
| `FEM CPU` | `3.72e-10` / `8.60e-11` | `3.13e-13` / `2.47e-13` | `9.00e-15` / `2.90e-12` | `3.07e-8` | `32.02 dB` (`1.58e-3`) |
| `FEM GPU` | `8.14e-11` / `7.42e-11` | `2.35e-13` / `2.47e-13` | `1.72e-14` / `2.21e-12` | `1.53e-8` | `32.02 dB` (`1.58e-3`) |

CPU$\leftrightarrow$GPU parity is `4.29e-15`–`3.46e-13` on `G10a` and `2.85e-10` (FDM) /
`1.04e-10` (FEM) on `G10c`.

---

## 3. Near-incompressible Taylor–Hood `P2/P1` & mixed $u$–$p$ elasticity (`G11`)

Standard displacement-only low-order elements (`Tet4`) and collocated FDM suffer catastrophic
volumetric locking as $\nu \to 0.5$ ($\lambda/\mu = 2\nu/(1-2\nu) \to \infty$). In FullMag v2.1,
whenever any body reaches effective Poisson ratio $\nu_{\mathrm{eff}} \ge 0.499$, the planner
automatically activates the **Reuss volumetric–deviatoric mixed $u$–$p$ formulation**:

- **FEM (`Tet10/P1` Taylor–Hood):** inf–sup stable $[H^1(P_2)]^3 \times H^1(P_1^{\mathrm{cont}})$
  saddle-point system solved directly via `oneMKL PARDISO` (`mtype = -2`, symmetric indefinite),
  parallel `MUMPS` (`SYM = 2`), or GPU `cuDSS` (`CUDSS_MTYPE_SYMMETRIC` with 2-step iterative
  refinement), exporting exact nodal `P1` `"pressure"` fields.
- **FDM (staggered mixed $u$–$p$):** cell-centered pressure $p = -\lambda_{\mathrm{split}}\nabla\cdot\mathbf{u}$
  solved via `AL-Uzawa` / `oneMKL PARDISO mtype = -2` (CPU) or `cuDSS` (GPU), delivering uniform
  $\mathcal{O}(h^{2.002})$ displacement convergence and exact cell-centered `"pressure"` exports
  across $\nu \in \{0.499, 0.4999, 0.49999\}$.

### Stage-first Python script (`G11b` locking-free 3D elastomer cantilever at $\nu = 0.49999$)

This `elastic_only` (`0` magnets) study triggers automatic mixed $u$–$p$ / Taylor–Hood `P2/P1`
execution without manual solver switches and exports the native `"pressure"` field:

```python
import fullmag as fm

mu = 10.0e9
nu = 0.49999  # lambda / mu = 49,999 -> automatic Taylor-Hood P2/P1 (FEM) / mixed u-p (FDM)
E = 2.0 * mu * (1.0 + nu)
lx, ly, lz = 4.0e-6, 1.0e-6, 1.0e-6

study = fm.study("g11b_elastomer_cantilever_nu0p49999")
study.engine("fem")                      # or "fdm" with study.cell(250e-9, 250e-9, 250e-9)
study.device("gpu", precision="double")  # or "cpu"
study.mode("strict")
study.objects.mesh.defaults(hmax=500.0e-9, order=1)  # planner auto-promotes mechanics to P2/P1

beam = study.solid(
    fm.Box(lx, ly, lz).translate((0.5 * lx, 0.5 * ly, 0.5 * lz)),
    name="elastomer_cantilever",
    object_id="cantilever",
)
beam.elasticity = fm.Elasticity(symmetry="isotropic", rho=5170.0, E=E, nu=nu)
beam.mechanical_bc.clamped(faces=("x-",))
beam.mechanical_bc.prescribed_traction(faces=("x+",), t=(0.0, 0.0, 1.0e6))
beam.mechanical_bc.traction_free(faces=("y-", "y+", "z-", "z+"))

study.save("u", every=1.0e-12)
study.save("pressure", every=1.0e-12)
study.stages.add_relax(
    mechanics="quasistatic",
    mechanical_solver="auto",
    elastic_rtol=1.0e-10,
)
```

### Stage-first Python script (`G11c` coupled near-incompressible magnetoelastic elastomer cube)

Magnetoelastic elastomers ($\nu = 0.4999$, $\lambda_s = 100\,\mathrm{ppm}$, all 6 faces traction-free
with 6 active RBMs) relax to exact isochoric magnetostriction
($\varepsilon_{zz} = +100\,\mathrm{ppm}$, $\varepsilon_{xx} = \varepsilon_{yy} = -50\,\mathrm{ppm}$,
$p \equiv 0$) and evolve energy-conservatively under FEM Taylor–Hood Generalized-$\alpha$:

```python
import fullmag as fm

mu = 10.0e9
nu = 0.4999
E = 2.0 * mu * (1.0 + nu)
L = 40.0e-9

study = fm.study("g11c_coupled_elastomer_cube")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(hmax=20.0e-9, order=1)

cube = study.geometry(fm.Box(L, L, L), name="elastomer_cube", object_id="elastomer")
cube.Ms = 140.0e3
cube.Aex = 3.7e-12
cube.alpha = 0.05
cube.m = fm.texture.uniform(0.0, 0.0, 1.0)
cube.elasticity = fm.Elasticity(symmetry="isotropic", rho=5170.0, E=E, nu=nu)
cube.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="isotropic",
    lambda_s=100.0e-6,
    include_rotation=False,
    anisotropy_reference="clamped",
)
cube.mechanical_bc.traction_free(faces=("x-", "x+", "y-", "y+", "z-", "z+"))

study.exchange()
study.disable_demag()
study.save("u", every=1.0e-12)
study.save("eps", every=1.0e-12)
study.save("pressure", every=1.0e-12)
study.stages.add_relax(
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    mechanical_solver="auto",
    elastic_rtol=1.0e-13,
)
```

```{figure} figures/g11_taylor_hood_incompressible.png
:alt: Two-panel Gate G11 qualification figure showing locking-free 3D cantilever tip deflection across nu in {0.499, 0.4999, 0.49999} on the left, and log-scale displacement, native pressure, and saddle-point residual errors on the exact quadratic patch test on the right.
:width: 100%
:name: fig-v21-g11-taylor-hood

Gate `G11` verification across all four execution lanes (`30/30` PASS). **(a)** 3D clamped
elastomer cantilever ($4\times 1\times 1\,\mu\mathrm{m}^3$, $t_z = 1\,\mathrm{MPa}$): both staggered
FDM mixed $u$–$p$ (`0.0665%` drift) and FEM Taylor–Hood `P2/P1` (`0.1015%` drift) remain completely
locking-free across two decades of $\lambda/\mu \in [499, 49{,}999]$, staying well within the
`0.2%` drift bound and `±10%` 3D anticlastic Timoshenko band. **(b)** Exact 3D quadratic patch
errors (`G11a`): FEM `P2/P1` recovers $u$ to `1.8e-14`–`1.8e-12`, both FEM and FDM recover native
`"pressure"` to `5.2e-16`–`2.7e-12`, and saddle-point residuals remain `<= 6.1e-13`.
```

### Verified `G11` results across $\nu \in \{0.499, 0.4999, 0.49999\}$ (`30/30` PASS)

| Sub-gate & Poisson ratio | `FDM CPU` | `FDM GPU` | `FEM CPU` (`P2/P1`) | `FEM GPU` (`P2/P1`) | Oracle / bound |
|---|---|---|---|---|---|
| `G11a` $\nu = 0.499$ (`u` / `p` err) | $\mathcal{O}(h^{2.002})$ / `7.93e-13` | $\mathcal{O}(h^{2.002})$ / `3.27e-14` | `1.79e-14` / `5.19e-16` | `1.89e-14` / `5.34e-15` | FEM `u < 1e-11`, `p < 1e-10` |
| `G11a` $\nu = 0.4999$ (`u` / `p` err) | $\mathcal{O}(h^{2.002})$ / `1.11e-12` | $\mathcal{O}(h^{2.002})$ / `2.57e-13` | `1.78e-13` / `2.58e-13` | `1.74e-13` / `2.47e-13` | FEM `u < 1e-11`, `p < 1e-10` |
| `G11a` $\nu = 0.49999$ (`u` / `p` err) | $\mathcal{O}(h^{2.002})$ / `2.47e-12` | $\mathcal{O}(h^{2.002})$ / `2.61e-12` | `1.77e-12` / `2.61e-12` | `1.82e-12` / `2.68e-12` | FEM `u < 1e-11`, `p < 1e-10` |
| `G11b` Cantilever $w_{\mathrm{tip}}$ [nm] (`0.499` $\to$ `0.49999`) | `9.4243` $\to$ `9.4181` (`0.0665%` drift) | `9.4243` $\to$ `9.4181` (`0.0665%` drift) | `8.3250` $\to$ `8.3166` (`0.1015%` drift) | `8.3250` $\to$ `8.3166` (`0.1015%` drift) | Drift `< 0.2%`, Timoshenko `9.019` $\to$ `9.013 nm` |
| `G11c` Coupled cube ($\nu = 0.4999$): $\varepsilon$ err / $\lVert p\rVert_\infty / \lvert B_{\mathrm{iso}}\rvert$ | `1.06e-13` / `6.39e-15` | `1.04e-13` / `1.96e-16` | `1.08e-13` / `1.29e-15` | `1.09e-13` / `1.95e-15` | `< 1e-10`; 4-lane parity `2.18e-14` |
| `G11c` Lossless dynamics drift (100/300 steps) | `3.73e-7` (Verlet) | `3.73e-7` (Verlet) | `8.78e-15` (Gen-$\alpha$) | `1.25e-15` (Gen-$\alpha$) | `< 1e-6` (FDM) / `< 1e-11` (FEM) |

---

## 4. Reproducing the v2.1 qualification suite

Run all three v2.1 qualification gates directly from the repository root against a compiled native
FullMag build:

```bash
python3 examples/validation/magnetoelastic_g9_barnett_edh.py --json-out /tmp/g9_final.json
python3 examples/validation/magnetoelastic_g10_shape_rotation.py --json-out /tmp/g10_final.json
python3 examples/validation/magnetoelastic_g11_taylor_hood.py --json-out /tmp/g11_final.json
```

For pure-phonon (`elastic_only`) Bulk, Lamb, Rayleigh, Love, and Sezawa examples, see
{doc}`../isolated-phonons/index`; for `G4`–`G7` coupled magnon–polaron benchmarks, see
{doc}`../coupled-magnon-polarons/index`; and for v2.2 piezoelectricity (`G12`), FEM Taylor–Hood
spectral, Schoenberg linear-slip interfaces, and finite-strain Green–Lagrange elasticity (`G13`),
see {doc}`../v22-piezo-nonlinear/index`.
