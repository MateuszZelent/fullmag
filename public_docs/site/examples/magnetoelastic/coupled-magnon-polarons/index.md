---
title: Coupled magnon–polarons and magnetoelastic benchmarks
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-examples-magnetoelastic-coupled-magnon-polarons)=
# Coupled magnon–polarons and magnetoelastic benchmarks

This page walks through four coupled magnetoelastic benchmarks from FullMag's `G4`–`G7`
qualification suite:

1. **Turov–Shavrov frozen-lattice gap (`G4`):** comparing `anisotropy_reference="stress_free"` and
   `"clamped"` in cubic YIG across all four execution lanes.
2. **YIG magnon–polaron anticrossing at $5.0\,\mathrm{GHz}$ (`G5`):** distinguishing the single-TA
   gap ($79.6312\,\mathrm{MHz}$) from the full 3D doublet gap ($112.6155\,\mathrm{MHz}$) and the
   dark $\mathrm{TA}_-$ mode.
3. **YIG/GGG acoustic transmission and HBAR cavity (`G6`):** passive Fresnel reflection/transmission,
   directional wave decomposition $u_\pm(z)$, Mason overtone resonances, and coupled
   `FrequencyResponse`.
4. **Melcher rotational birefringence (`G7`):** exact cancellation at $B_2 = K_{u1}$, semi-discrete
   power balance, and total angular momentum conservation $\mathbf{L}_{\mathrm{lat}} + \mathbf{S}_{\mathrm{spin}}$.

Every numerical result below was executed in double precision (`Float64`) on the compiled native
FullMag stack (RTX 4080 SUPER `sm_89`, `libgomp.so.1`-only `oneMKL`) using
`examples/validation/magnetoelastic_g[4-7]_*.py`. For the underlying equations and solver options,
see {doc}`../../../physics/interactions/magnetoelastic/index` and
{doc}`../../../physics/interactions/magnetoelastic/numerical-methods-and-libraries`.

---

## 1. YIG Turov–Shavrov gap (`G4`: `stress_free` vs. `clamped`)

When a cubic ferromagnet relaxes without external clamping, its equilibrium magnetostrictive strain
shifts the effective cubic anisotropy by
$\Delta K_{c1}^{\mathrm{ms}} = \frac{B_2^2}{2 C_{44}} - \frac{B_1^2}{C_{11} - C_{12}}$.
For room-temperature YIG ($M_s = 140\,\mathrm{kA\,m^{-1}}$, $C_{11} = 269\,\mathrm{GPa}$,
$C_{12} = 107.7\,\mathrm{GPa}$, $C_{44} = 76.4\,\mathrm{GPa}$, $B_1 = 3.48\times 10^5\,\mathrm{Pa}$,
$B_2 = 6.96\times 10^5\,\mathrm{Pa}$), $\Delta K_{c1}^{\mathrm{ms}} = +2.419462\,\mathrm{J\,m^{-3}}$.

At high precession frequencies the lattice cannot follow the rapid spin motion, leaving a
frozen-lattice magnetoelastic gap field $H_{\mathrm{me}}^{\mathrm{TS}}$:

- `anisotropy_reference="stress_free"`: $36.040\,\mathrm{A\,m^{-1}}$ ($\Delta f = 1.268\,\mathrm{MHz}$)
  along $[001]$ and $17.704\,\mathrm{A\,m^{-1}}$ ($0.623\,\mathrm{MHz}$) along $[111]$.
- `anisotropy_reference="clamped"`: $8.535\,\mathrm{A\,m^{-1}}$ ($0.300\,\mathrm{MHz}$) along
  $[001]$ and $36.040\,\mathrm{A\,m^{-1}}$ ($1.268\,\mathrm{MHz}$) along $[111]$.

### Stage-first Python script (`G4` setup)

```python
# %% Stage-first YIG Turov-Shavrov frozen-lattice gap study
import fullmag as fm

study = fm.study("yig_turov_shavrov_gap")
study.engine("fdm")                      # switch to "fem" with study.objects.mesh.defaults(...)
study.device("gpu", precision="double")  # or "cpu"
study.mode("strict")
study.cell(10e-9, 10e-9, 10e-9)

cube = study.geometry(fm.Box(40e-9, 40e-9, 40e-9), name="YIG_cube", object_id="yig")
cube.Ms = 140.0e3
cube.Aex = 3.7e-12
cube.alpha = 1.0e-4
cube.Kc1 = -610.0
cube.m = fm.texture.uniform(0.0, 0.0, 1.0)
cube.elasticity = fm.Elasticity(
    symmetry="cubic",
    rho=5170.0,
    C11=269.0e9,
    C12=107.7e9,
    C44=76.4e9,
)
cube.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic",
    B1=3.48e5,
    B2=6.96e5,
    include_rotation=True,
    anisotropy_reference="stress_free",  # compare with "clamped"
)

study.exchange()
study.disable_demag()
study.b_ext(0.18, theta=0.0, phi=0.0)
study.stages.add_relax(
    stage_id="static_eq",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    elastic_rtol=1.0e-12,
)
```

### Verified `G4` results across all four lanes

| Lane | `stress_free` $[001]$ [$\mathrm{A\,m^{-1}}$] (rel. err) | `stress_free` $[111]$ [$\mathrm{A\,m^{-1}}$] (rel. err) | `clamped` $[001]$ [$\mathrm{A\,m^{-1}}$] (rel. err) | `clamped` $[111]$ [$\mathrm{A\,m^{-1}}$] (rel. err) |
|---|---|---|---|---|
| `FDM CPU` | `36.0402` (`1.18e-10`) | `17.7036` (`5.32e-11`) | `8.5352` (`1.67e-11`) | `36.0402` (`3.19e-11`) |
| `FDM GPU` | `36.0402` (`1.18e-10`) | `17.7036` (`3.46e-11`) | `8.5352` (`1.67e-11`) | `36.0402` (`2.35e-11`) |
| `FEM CPU` | `36.0402` (`1.19e-10`) | `17.7036` (`2.27e-08`) | `8.5352` (`1.80e-11`) | `36.0402` (`1.12e-08`) |
| `FEM GPU` | `36.0402` (`1.18e-10`) | `17.7036` (`3.35e-11`) | `8.5352` (`1.67e-11`) | `36.0402` (`1.44e-11`) |

A 50 ns time-domain FMR run on `FDM GPU` reproduces $\Delta f_{\mathrm{TS}}^{[001]} = 1.26822\,\mathrm{MHz}$
with relative error `1.99e-6`. Live bidirectional $1\times \Delta K_{c1}^{\mathrm{ms}}$ checks
across all five runtime paths (`fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`,
`fem_cpu_native`, `fem_native_gpu`) agree within `1.14e-12` (confirming zero double counting).

---

## 2. YIG magnon–polaron anticrossing at $5.0\,\mathrm{GHz}$ (`G5`)

For a bulk cubic YIG wave vector $\mathbf{k} \parallel \mathbf{m}_0 \parallel [001]$ tuned so the
bare magnon frequency crosses the transverse acoustic branch at $f^* = 5.000\,\mathrm{GHz}$
($c_T = \sqrt{C_{44}/\rho} = 3843.2\,\mathrm{m\,s^{-1}}$, $k^* = 2\pi f^* / c_T \approx 8.174\times 10^6\,\mathrm{rad\,m^{-1}}$):

- A single linear TA polarization splits by
  $\Delta f_{\mathrm{1-TA}} = 2g_{\mathrm{1-TA}}/(2\pi) = 79.6312\,\mathrm{MHz}$.
- In full 3D elasticity, both transverse polarizations $(u_x, u_y)$ combine into circularly
  polarized modes $\mathrm{TA}_\pm$; the co-rotating $\mathrm{TA}_+$ mode opens a
  $\sqrt{2}$-larger gap $\Delta f_{\mathrm{3D}} = 112.6155\,\mathrm{MHz}$ with 50/50
  magnon–phonon character ($\chi_{\mathrm{ph}} = 0.5$), while the counter-rotating $\mathrm{TA}_-$
  mode stays dark at $5.000\,\mathrm{GHz}$ ($\chi_{\mathrm{ph}} = 1.0$).

### Stage-first Python script (`G5` coupled `Eigenmodes`)

```python
# %% Stage-first YIG 5 GHz magnon-polaron anticrossing eigenmodes
import math
import fullmag as fm

c_t = math.sqrt(76.4e9 / 5170.0)
k_star = 2.0 * math.pi * 5.0e9 / c_t

study = fm.study("yig_magnon_polaron_5ghz")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.pbc(x=1, y=1, z=1)
study.cell(10e-9, 10e-9, 10e-9)

yig = study.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="YIG_bulk", object_id="yig")
yig.Ms = 140.0e3
yig.Aex = 3.7e-12
yig.alpha = 1.0e-4
yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
yig.elasticity = fm.Elasticity(
    symmetry="cubic",
    rho=5170.0,
    C11=269.0e9,
    C12=107.7e9,
    C44=76.4e9,
)
yig.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic",
    B1=3.48e5,
    B2=6.96e5,
    include_rotation=True,
)

study.exchange()
study.disable_demag()
study.b_ext(0.1782, theta=0.0, phi=0.0)
study.stages.add_eigenmodes(
    stage_id="mp_crossing",
    count=6,
    target="nearest",
    target_frequency=5.0e9,
    k_sampling=fm.KPoint("KSTAR", (0.0, 0.0, k_star)),
    include_demag=False,
    include_mechanics=True,
    damping_policy="ignore",
    bc=fm.FloquetBC(["x_faces", "y_faces", "z_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
)
```

### Verified `G5` results across all four lanes

| Lane / method | 1-TA gap [MHz] (err) | 3D doublet gap [MHz] (err) | Dark $\mathrm{TA}_-$ [GHz] ($\chi_{\mathrm{ph}}$) | Hybrid $\chi_{\mathrm{ph}}^{(\pm)}$ |
|---|---|---|---|---|
| `FDM CPU` (`Eigenmodes`) | `79.6308` (`0.001%`) | `112.6135` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` |
| `FDM GPU` (`Eigenmodes`) | `79.6308` (`0.001%`) | `112.6135` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` |
| `FEM CPU` (`Eigenmodes`) | `79.6337` (`0.003%`) | `112.6177` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` |
| `FEM GPU` (`Eigenmodes`) | `79.6337` (`0.003%`) | `112.6177` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` |
| `FDM GPU` (40 ns TD FFT) | — | `112.3327` (`0.251%`) | — | — |

In-plane angular selection rules are also verified on `fdm_cpu_native_hpc`: LA coupling follows
$|\sin(2\varphi)|$ (max error `6.93e-7`) and SH coupling follows $|\cos(2\varphi)|$ (max error
`3.50e-3`).

---

## 3. YIG/GGG interface pumping and HBAR resonator (`G6`)

In an epitaxial YIG film bonded onto a non-magnetic GGG substrate ($Z_{\mathrm{YIG}} = 19.874\,\mathrm{MRayl}$,
$Z_{\mathrm{GGG}} = 25.271\,\mathrm{MRayl}$), FMR inside YIG pumps shear waves across the bonded
interface into GGG. Because YIG is active ($\sigma_{xz}^{\mathrm{mel}} \neq 0$), directional wave
decomposition $u_\pm(z) = \frac{1}{2}[u_x(z) \mp (i\omega Z)^{-1}\sigma_{xz}^{\mathrm{el}}(z)]$
must use the purely elastic stress $\sigma_{xz}^{\mathrm{el}} = C_{44}\partial_z u_x$ rather than
the total stress $\sigma_{xz}^{\mathrm{tot}}$.

### Stage-first Python script (`G6` YIG/GGG HBAR `FrequencyResponse`)

```python
# %% Stage-first YIG/GGG HBAR coupled FrequencyResponse
import fullmag as fm

t_yig = 200e-9
t_ggg = 1500e-9

study = fm.study("yig_ggg_hbar_response")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.pbc(x=1, y=1, z=0)
study.cell(20e-9, 20e-9, 20e-9)

ggg = study.solid(
    fm.Box(40e-9, 40e-9, t_ggg).translate((0.0, 0.0, -0.5 * t_ggg)),
    name="GGG_substrate",
    object_id="ggg",
)
ggg.elasticity = fm.Elasticity(
    symmetry="cubic",
    rho=7080.0,
    C11=285.7e9,
    C12=114.9e9,
    C44=90.2e9,
    damping=fm.MassProportionalDamping(eta_m_per_s=2.0e7),
)
ggg.mechanical_bc.traction_free(faces=("z-",))

yig = study.geometry(
    fm.Box(40e-9, 40e-9, t_yig).translate((0.0, 0.0, 0.5 * t_yig)),
    name="YIG_film",
    object_id="yig",
)
yig.Ms = 140.0e3
yig.Aex = 3.7e-12
yig.alpha = 5.0e-4
yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
yig.elasticity = fm.Elasticity(
    symmetry="cubic",
    rho=5170.0,
    C11=269.0e9,
    C12=107.7e9,
    C44=76.4e9,
    damping=fm.MassProportionalDamping(eta_m_per_s=2.0e7),
)
yig.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
yig.mechanical_bc.traction_free(faces=("z+",))

study.exchange()
study.disable_demag()
study.b_ext(0.04, theta=0.0, phi=0.0)
study.stages.add_frequency_response(
    frequencies_hz=[1.10e9, 1.1343e9, 1.17e9],
    excitation_field_au_per_m=(1.0, 0.0, 0.0),
    include_demag=False,
    include_mechanics=True,
    damping_policy="include",
    bc="free",
)
```

### Verified `G6` summary

| Check | Measured result | Oracle / bound |
|---|---|---|
| Passive YIG/GGG Fresnel (`FDM GPU`) | $T_{u,v} = 0.88065$, $T_\sigma = 1.11922$, $T_P = 0.98565$, $R_P+T_P = 0.999996$ | `0.8805`, `1.1195`, `0.9857` (max err `0.028%`) |
| Active HBAR Mason roots ($t_{\mathrm{GGG}} = 1.5, 3.0\,\mu\mathrm{m}$) | First 4 overtones match Mason transfer matrix | Max relative error `0.161%` (`1.5 µm`) / `0.043%` (`3.0 µm`) |
| FEM GPU Sylvester inertia (`CUDSS_C_64F`) | `9/9` modes found, `0` missed, `NPIVOTS = 0` | Max diff vs. dense reference `4.45e-15` |
| Coupled `FrequencyResponse` (`PARDISO` vs. `cuDSS`) | `f_peak = 1.1343 GHz` (`34.7×` peak/off-peak), residual `3.82e-14` | `0.000%` vs. Mason; CPU$\leftrightarrow$GPU `m=1.02e-15`, `u=1.91e-12` |

---

## 4. Melcher rotational birefringence and conservation laws (`G7`)

In a uniaxial ferromagnet with $K_{u1} \neq 0$ magnetized along $\hat{\mathbf{z}} \parallel \hat{\mathbf{e}}_u$,
symmetric shear strain ($\propto B_2$) and antisymmetric lattice rotation ($\propto K_{u1}$)
interfere with opposite signs for $\mathbf{k} \parallel \hat{\mathbf{z}}$ versus
$\mathbf{k} \parallel \hat{\mathbf{x}}$. Setting `include_rotation=True` (the default on
`fm.MagnetoelasticCoupling`) captures this interference to $\mathcal{O}(\omega^2)$:

| Check (`G7`) | Measured result | Analytical oracle / bound |
|---|---|---|
| Coupling matrix-element ratio | `0.500000000000` | $\lvert B_2 - K_{u1}\rvert / \lvert B_2 + K_{u1}\rvert = 0.500000$ (`0.00`) |
| 3D spectral gap ratio (`FDM CPU` & `FDM GPU`) | $\Delta f(k_z)/\Delta f(k_x) = 41.8525/59.1884 = 0.707106$ | $\sqrt{2}\cdot 0.5 = 0.707107$ (`1.55e-6`) |
| Exact Melcher cancellation ($B_2 = K_{u1} = 2\times 10^5\,\mathrm{J\,m^{-3}}$) | $\Delta f(k_z) = 0.00978\,\mathrm{MHz}$, $\Delta f(k_x) = 29.594\,\mathrm{MHz}$ | $\Delta f(k_z) < 0.01\,\mathrm{MHz}$, $\Delta f(k_x) > 10\,\mathrm{MHz}$ |
| Semi-discrete power identity (active drive + Gilbert $\alpha = 0.05$) | $\Delta t$-halving ratios `4.13`, `4.04` (FEM `3.69`); adjoint `9.36e-10` | $\mathcal{O}(\Delta t^2)$ convergence (`ratio > 3.0`), adjoint `< 1e-9` |
| Total angular momentum $\mathbf{L}_{\mathrm{lat}} + \mathbf{S}_{\mathrm{spin}}$ | `include_rotation=True`: $\lvert\Delta J\rvert / \lvert\Delta S\rvert = 3.29\times 10^{-4}$ | `include_rotation=False` violates conservation by `100%` |

---

## 5. Reproducing the qualification scripts

All `G1`–`G8` benchmarks can be run directly from the repository root against a compiled native
FullMag build:

```bash
python3 examples/validation/magnetoelastic_g4_turov_shavrov_gap.py
python3 examples/validation/magnetoelastic_g5_yig_magnon_polaron_anticrossing.py
python3 examples/validation/magnetoelastic_g6_hbar_yig_ggg_pumping.py
python3 examples/validation/magnetoelastic_g7_melcher_rotational_birefringence.py
```

For pure-phonon (`0`-magnet `elastic_only`) Bulk, Lamb, Rayleigh, Love, and Sezawa examples, see
{doc}`../isolated-phonons/index`.
