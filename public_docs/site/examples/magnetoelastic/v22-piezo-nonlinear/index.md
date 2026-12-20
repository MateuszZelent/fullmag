---
title: Piezoelectricity, compliant interfaces & finite-strain elasticity (G12–G13)
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-examples-magnetoelastic-v22-piezo-nonlinear)=
# Piezoelectricity, compliant interfaces & finite-strain elasticity (`G12`–`G13`)

Choose the example that matches your sample. The piezoelectric calculation
starts with electrodes. The other three cover nearly incompressible layers,
an imperfect bond and a solid under large strain. The tables identify which
FDM and FEM cases ran on CPU or GPU in double precision. An interdigital
transducer (IDT) launches a surface acoustic wave (SAW). Ferromagnetic
resonance (FMR) describes the magnetic response near resonance.

1. **Coupled 2D/3D piezoelectricity, IDT electrodes & `Ni / YZ-LiNbO3` SAW–FMR (`G12`):**
   quasi-electrostatic coupling of stress, strain and electric field across
   five verified SI crystal presets
   (`YX-LiTaO3`, `AlN`, `ZnO`, `YZ-LiNbO3`, `128YX-LiNbO3`), all five electric boundary condition
   variants (`open_circuit`, `grounded`, `dirichlet`, `floating_electrode`, `idt_voltage`),
   8×8 Stroh SAW dispersion and vacuum half-space DtN closure, TX$\leftrightarrow$RX
   reciprocity, purely IDT-driven `Ni / YZ-LiNbO3` SAW–FMR, and native `"phi_e"`, `"e_field"`,
   and `"d_field"` Zarr snapshots.
2. **Near-incompressible FEM Taylor–Hood `P2/P1` coupled spectral solvers (`G13.1`):**
   locking-free `Eigenmodes` and `FrequencyResponse` for $\nu_{\mathrm{eff}} \ge 0.499$ on
   `FEM CPU` (`oneMKL PARDISO mtype=13` / `SLEPc`) and `FEM GPU` (`cuDSS CUDSS_C_64F` /
   Block-Ritz, `NPIVOTS = 0`), reproducing Lamb/SH elastomer dispersion (`A0 = 0.001%`,
   `SH0/S0 = 0.000%`) and coupled YIG/elastomer Kramers–Kronig power balance (`8.05e-16`–`8.28e-16`)
   while rejecting locked linear `Tet4` at $\nu_{\mathrm{eff}} \ge 0.48$.
3. **Compliant Schoenberg linear-slip acoustic interfaces (`G13.2`):**
   zero-thickness imperfect-bonding interfaces (`fm.SchoenbergInterface` via
   `study.mechanical_interfaces`) with positive-definite stiffness and
   positive-semidefinite damping,
   exact $P/S$ $R/T$ unitarity (`1.49e-14` FDM / `1.34e-13` FEM), Floquet eigenmodes (`0.009%`),
   thin-layer $\mathcal{O}(h)$ halving (`16 → 8 → 4 nm`), and lossless time-domain energy conservation.
4. **Finite-strain Green–Lagrange nonlinear elasticity (`G13.3`):**
   Total-Lagrangian Saint Venant–Kirchhoff (`"saint_venant_kirchhoff"`) and compressible
   Neo-Hookean (`"neo_hookean"`) hyperelasticity (`kinematics="green_lagrange"`) with exact
   $SO(3)$ frame-indifference (`3.89e-16`–`8.88e-16`), uniaxial finite stretch
   $\lambda \in [1.05, 1.30]$ (`P33_err = 1.77e-13`, 4-lane parity `2.63e-14`), large-amplitude
   lossless elastodynamics, native `"gl_strain"`, `"pk2_stress"`, and `"pk1_stress"` snapshots,
   and fail-closed rejection of inverted elements ($J = \det\mathbf{F} \le 0$).

The reported GPU results come from RTX 4080 SUPER
(`sm_89`, `Float64`, single-OpenMP `libgomp.so.1`) qualification runs of
`examples/validation/magnetoelastic_g12_piezo_saw.py` (`87/87` PASS, `95` Zarr archives) and
`examples/validation/magnetoelastic_g13_v22_th_schoenberg_nl.py` (`47/47` PASS, `107` Zarr
archives). For continuum derivations, API references, and solver libraries, see
{doc}`../../../physics/interactions/magnetoelastic/index`,
{doc}`../../../python-api/interactions/magnetoelastic`, and
{doc}`../../../validation/qualification-status`.

---

## 1. Coupled 2D/3D piezoelectricity, IDT electrodes & `Ni / YZ-LiNbO3` SAW–FMR (`G12`)

In the quasi-electrostatic model, the electric potential sets the field
$\mathbf{E}=-\nabla\varphi_e$. The stress and electric displacement satisfy

$$
\begin{aligned}
\mathbf{T} &= \mathbf{C}^E\boldsymbol{\varepsilon}-\mathbf{e}^{\mathsf T}\mathbf{E},\\
\mathbf{D} &= \mathbf{e}\boldsymbol{\varepsilon}+\boldsymbol{\epsilon}^S\mathbf{E},\\
\nabla\cdot\mathbf{D} &= \rho_{\mathrm{free}}.
\end{aligned}
$$

The electric enthalpy density is

$$
H_{\mathrm{piezo}} =
\frac{1}{2}\boldsymbol{\varepsilon}^{\mathsf{T}}\mathbf{C}^E\boldsymbol{\varepsilon}
- \frac{1}{2}\mathbf{E}^{\mathsf{T}}\boldsymbol{\epsilon}^S\mathbf{E}
- \mathbf{E}^{\mathsf{T}}\mathbf{e}\boldsymbol{\varepsilon}.
$$

It couples displacement $\mathbf{u}$ and electric potential $\varphi_e$ in
a symmetric saddle-point system. A frequency-domain system can be complex
when the model also includes a magnetostrictive ferromagnet. The strain $\boldsymbol{\varepsilon}$ and stress $\mathbf{T}$ describe
the mechanical response. $\mathbf{E}$ is the electric field, $\mathbf{D}$ the
electric displacement, and $\rho_{\mathrm{free}}$ the free charge density.
The tensors $\mathbf{C}^E$, $\mathbf{e}$ and $\boldsymbol{\epsilon}^S$ describe
stiffness at fixed electric field, piezoelectric coupling and permittivity at fixed
strain, respectively.

### Python example (`G12.1` 1D AlN actuator & open-circuit / floating-electrode authoring)

Use `fm.PiezoelectricMaterial` presets (or custom `fm.Piezoelectricity.from_hexagonal_6mm(...)` /
`fm.Piezoelectricity.from_trigonal_3m(...)`) together with `body.electric_bc.*` and native
piezoelectric field exports `"phi_e"`, `"e_field"`, and `"d_field"`:

```python
import fullmag as fm

study = fm.study("g12_1_aln_piezo_actuator")
study.engine("fdm")                      # switch to "fem" + study.objects.mesh.defaults(hmax=20e-9, order=1)
study.device("cpu", precision="double")  # or "gpu"
study.mode("strict")
study.cell(20.0e-9, 20.0e-9, 10.0e-9)

plate = study.solid(
    fm.Box(20.0e-9, 20.0e-9, 80.0e-9).translate((10.0e-9, 10.0e-9, 40.0e-9)),
    name="aln_plate",
    object_id="aln-plate",
)
# Built-in SI preset (sets both Elasticity C^E and Piezoelectricity e_voigt, epsilon^S)
plate.material = fm.PiezoelectricMaterial.aln()
plate.mechanical_bc.clamped(faces=("z-",))
plate.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
plate.mechanical_bc.traction_free(faces=("z+",))

# Electric BCs: grounded bottom, +5 V Dirichlet top, open-circuit side walls
plate.electric_bc.open_circuit(faces=("x-", "x+", "y-", "y+"))
plate.electric_bc.grounded(faces=("z-",))
plate.electric_bc.dirichlet(faces=("z+",), voltage_v=5.0)
# For an open-circuit sensor use plate.electric_bc.open_circuit(faces=("z+",));
# for a floating electrode use plate.electric_bc.floating_electrode("z+", electrode_id="top_el", total_charge_c=0.0).

study.save("u", every=1.0e-12)
study.save("phi_e", every=1.0e-12)
study.save("e_field", every=1.0e-12)
study.save("d_field", every=1.0e-12)
study.stages.add_relax(
    mechanics="quasistatic",
    mechanical_solver="direct",
    elastic_rtol=1.0e-12,
)

ir = study.to_ir(stage_index=0, include_geometry_assets=False)
assert len(ir["piezoelectric_modules"]) == 1
assert len(ir["electric_bcs"]) == 6
```

### Python example (`G12.3d` purely IDT-driven `Ni / YZ-LiNbO3` SAW–FMR)

Attaching `fm.PiezoelectricMaterial.yz_linbo3(...)` to the substrate and a bipolar
`sub.electric_bc.idt_voltage(...)` drive on the exterior surface while orienting the magnetic
excitation field parallel to $\mathbf{m}_0$ ($\mathbf{m}_0 \times \mathbf{H}_{\mathrm{exc}} = \mathbf{0}$)
ensures that 100% of magnetization precession is excited acoustically via the piezoelectric SAW:

```python
import math
import fullmag as fm

MU0 = 4.0 * math.pi * 1.0e-7
GAMMA0 = 2.2127615e5
phi = math.radians(45.0)
mx, my = math.cos(phi), math.sin(phi)
lam_saw = 400.0e-9
t_ni, h_sub = 40.0e-9, 800.0e-9
lz_tot = t_ni + h_sub
f_saw = 8.22835e9
h0_a_m = 227.168e3

study = fm.study("g12_3d_idt_driven_ni_saw_fmr")
study.engine("fem")                      # or "fdm" + study.cell(20e-9, 40e-9, 20e-9)
study.device("cpu", precision="double")  # or "gpu"
study.mode("strict")
study.objects.mesh.defaults(hmax=40.0e-9, order=1)
study.pbc(x=1, y=1, z=0)

ni = study.geometry(
    fm.Box(lam_saw, 40.0e-9, t_ni).translate((0.5 * lam_saw, 20.0e-9, 0.5 * t_ni)),
    name="ni_film",
    object_id="ni-film",
)
ni.Ms = 4.85e5
ni.Aex = 8.0e-12
ni.alpha = 0.01
ni.m = fm.texture.uniform(mx, my, 0.0)
ni.elasticity = fm.Elasticity.isotropic(
    rho=8908.0,
    E=200.0e9,
    nu=0.31,
    damping=fm.RayleighDamping(alpha_r_per_s=1.0e9, beta_r_s=0.0),
)
ni.magnetoelastic = fm.MagnetoelasticCoupling.cubic(
    B1=9.38e6,
    B2=9.38e6,
    include_rotation=False,
    include_shape_rotation=False,
    anisotropy_reference="clamped",
)
ni.mechanical_bc.clamped(faces=("z-",))

sub = study.solid(
    fm.Box(lam_saw, 40.0e-9, h_sub).translate((0.5 * lam_saw, 20.0e-9, t_ni + 0.5 * h_sub)),
    name="yz_linbo3_sub",
    object_id="yz-linbo3-sub",
)
sub.material = fm.PiezoelectricMaterial.yz_linbo3(
    damping=fm.RayleighDamping(alpha_r_per_s=1.0e9, beta_r_s=0.0)
)
sub.mechanical_bc.traction_free(faces=("z+",))
sub.electric_bc.idt_voltage(
    drive_id="idt_saw_fmr",
    surface="z+",
    center_m=(0.5 * lam_saw, 20.0e-9, lz_tot),
    direction=(1.0, 0.0, 0.0),
    pitch_m=lam_saw,
    finger_pairs=1,
    metallization_ratio=0.5,
    aperture_m=160.0e-9,
    voltage_amplitude_v=1.0,
    voltage_phasor_v=(1.0, 0.0),
    frequency_hz=f_saw,
    bipolar=True,
)

study.exchange()
study.disable_demag()
study.b_ext(MU0 * h0_a_m * mx, MU0 * h0_a_m * my, 0.0)
study.solver(gamma=GAMMA0)
study.stages.add_frequency_response(
    frequencies_hz=[0.95 * f_saw, f_saw, 1.05 * f_saw],
    excitation_field_au_per_m=(mx, my, 0.0),  # parallel to m0 => zero direct magnetic torque
    k_sampling=fm.KPoint("G", (0.0, 0.0, 0.0)),
    include_demag=False,
    include_mechanics=True,
    damping_policy="include",
    mechanical_damping_policy="include",
    observable="u_complex",
    bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
)

ir = study.to_ir(stage_index=0, include_geometry_assets=False)
assert any(bc["kind"] == "idt_voltage_drive" for bc in ir["electric_bcs"])
```

```{figure} figures/g12-piezo-stroh-saw-fmr.png
:alt: Three-panel Gate G12 qualification figure showing (a) 8x8 Stroh SAW electromechanical coupling K^2 hierarchy and velocity errors across all five SI piezoelectric presets (YX-LiTaO3, AlN, ZnO, YZ-LiNbO3, 128YX-LiNbO3) on FDM GPU and FEM GPU, (b) Ni(40 nm)/YZ-LiNbO3 SAW-FMR anticrossing gap compared to the Stroh+LLG oracle, and (c) purely IDT-driven SAW-FMR resonant enhancement (3.25x FDM, 16.02x FEM) versus B=0 magnetoelastic ablation.
:width: 100%
:name: fig-v22-g12-piezo-stroh-saw-fmr

Gate `G12` clean-tree RTX 4080 SUPER qualification (`87/87` PASS, `95` Zarr archives). **(a)** 8×8
Stroh SAW electromechanical coupling $K^2 = 2(v_{\mathrm{open}} - v_{\mathrm{short}})/v_{\mathrm{open}}$
and phase-velocity accuracy (`0.093%`–`0.183%`) across all five verified SI presets, together with
1D-$z$ Floquet vacuum half-space DtN (`0.120%`) and CPU$\leftrightarrow$GPU parity (`8.21e-14` FDM,
`5.99e-15` FEM). **(b)** Coupled `Ni(40 nm)/YZ-LiNbO3` SAW–FMR anticrossing gap (`71.43 MHz` FEM,
`74.03 MHz` FDM vs. `70.81 MHz` oracle). **(c)** Purely IDT-driven SAW–FMR resonant enhancement
(`3.25×` FDM, `16.02×` FEM) collapsing to `0.0` (FDM) / `4.17e-21` (FEM) when $B_1 = B_2 = 0$.
```

### Verified `G12` results across all four lanes (`87/87` PASS + `G1` `28/28`)

| Sub-gate & observable | `FDM CPU` | `FDM GPU` | `FEM CPU` | `FEM GPU` | Oracle / bound |
|---|---|---|---|---|---|
| `G12.1` 1D `AlN`/`ZnO` actuator, sensor & float (max rel err) | `4.44e-16`–`3.67e-15` | `4.12e-15`–`1.17e-14` | `4.42e-16`–`1.38e-15` | `4.94e-16`–`1.86e-15` | `< 1e-10`; Gauss `6.92e-34`–`6.87e-15` |
| `G12.2` 5-preset 8×8 Stroh SAW $\Delta v / v$ (`kH = 18`) | `0.109%`–`0.183%` | `0.109%`–`0.183%` | `0.093%`–`0.177%` | `0.093%`–`0.177%` | `< 1%`; strict $K^2$ order (`0.073%`–`5.528%`) |
| `G12.2` Vacuum DtN (`D_n = +\epsilon_0\lvert k\rvert\varphi_e`) / parity | `0.120%` | `0.120%` (`8.21e-14`) | — | (`5.99e-15`) | $v_{\mathrm{short}} < v_{\mathrm{vac}} < v_{D_n=0}$ |
| `G12.3a` Bipolar IDT FRF block residual (`YZ-LiNbO3`) | `5.04e-15` | `7.40e-15` | `1.39e-15` | `2.98e-15` | `< 1e-10` |
| `G12.3b` Lossless Hann-burst $H_{\mathrm{piezo}}$ id. / ringdown drift | `1.63e-16` / `3.99e-5` | `1.63e-16` / `3.99e-5` | `1.63e-16` / `1.96e-15` | `3.26e-16` / `4.90e-16` | Enthalpy `< 1e-12`, FEM drift `< 1e-11` |
| `G12.3c` 2-port TX$\leftrightarrow$RX floating reciprocity | `1.17e-10` | `1.54e-12` | `0.00` | `7.92e-16` | `< 1e-8` |
| `G12.3d` `Ni / YZ-LiNbO3` SAW–FMR gap & IDT enhancement | `74.03 MHz` / `3.25×` | `74.03 MHz` / `3.25×` | `71.43 MHz` / `16.02×` | `71.43 MHz` / `16.02×` | Oracle `70.81 MHz`; `B=0` $\le$ `4.17e-21` |
| `G12.3` Aggregate CPU$\leftrightarrow$GPU parity / `G12.4` negative | `1.33e-10` (FDM) | `24/24` fail-closed | `2.80e-13` (FEM) | `G1` reg. `28/28` | Parity `< 1e-9`; 0 silent fallbacks |

---

## 2. Near-incompressible FEM Taylor–Hood `P2/P1` coupled spectral solvers (`G13.1`)

Building on the v2.1 static/dynamic Taylor–Hood `P2/P1` promotion (`G11`), FullMag v2.2 lifts the
mixed $[\mathcal{P}_2]^3 \times \mathcal{P}_1$ saddle-point discretization into both
`Eigenmodes` and `FrequencyResponse` on `FEM CPU` (`oneMKL PARDISO mtype=13` + `SLEPc`) and
`FEM GPU` (`cuDSS CUDSS_C_64F` + Block-Ritz, `NPIVOTS = 0`). Whenever any elastic solid satisfies
$\nu_{\mathrm{eff}} \ge 0.499$, the planner automatically promotes the mechanical space to
Taylor–Hood `P2/P1` (`use_taylor_hood_p2_p1 = True`), eliminating the severe volumetric locking
that corrupts linear `Tet4` elements (`+10.57%` $A_0$ shift at $\nu = 0.475$, fail-closed blocked
for $\nu_{\mathrm{eff}} \ge 0.48$).

### Python examples (`G13.1a` elastomer plate Lamb modes & `G13.1b` YIG/elastomer bilayer)

Free-standing near-incompressible elastomer plate ($\nu = 0.4995$, $d = 100\,\mathrm{nm}$,
$k_x d = 1.0$, `elastic_only` with zero ferromagnets):

```python
import fullmag as fm

nu = 0.4995
mu = 1.0e9
E_mod = 2.0 * mu * (1.0 + nu)
rho = 1000.0

study = fm.study("g13_1a_taylor_hood_elastomer_plate")
study.engine("fem")
study.device("cpu", precision="double")  # or "gpu"
study.mode("strict")
study.objects.mesh.defaults(hmax=100.0e-9 / 6.0, order=1)
study.pbc(x=1, y=1, z=0)

plate = study.solid(
    fm.Box(20.0e-9, 20.0e-9, 100.0e-9).translate((10.0e-9, 10.0e-9, 50.0e-9)),
    name="elastomer_plate",
    object_id="elastomer-plate",
)
plate.elasticity = fm.Elasticity(symmetry="isotropic", E=E_mod, nu=nu, rho=rho)
plate.mechanical_bc.traction_free(faces=("z-", "z+"))
study.save("spectrum")
study.stages.add_eigenmodes(
    count=8,
    k_sampling=fm.KPoint("KX_PLATE", (1.0e7, 0.0, 0.0)),
    target="lowest",
    include_demag=False,
    include_mechanics=True,
    damping_policy="ignore",
    mechanical_damping_policy="ignore",
    bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
)

ir = study.to_ir(stage_index=0, include_geometry_assets=False)
assert ir["study"]["include_mechanics"] is True
```

Coupled `YIG (40 nm) / nearly-incompressible elastomer (80 nm, ν = 0.4995)` bilayer
`FrequencyResponse` (compare directly against `add_eigenmodes` at $\Gamma$):

```python
import fullmag as fm

nu = 0.4995
mu = 1.0e9
E_mod = 2.0 * mu * (1.0 + nu)
rho = 1000.0

study = fm.study("g13_1b_yig_elastomer_bilayer_fr")
study.engine("fem")
study.device("cpu", precision="double")  # or "gpu"
study.mode("strict")
study.objects.mesh.defaults(hmax=20.0e-9, order=1)
study.pbc(x=1, y=1, z=0)

yig = study.geometry(
    fm.Box(20.0e-9, 20.0e-9, 40.0e-9).translate((10.0e-9, 10.0e-9, 20.0e-9)),
    name="yig_layer",
    object_id="yig-layer",
)
yig.Ms = 1.40e5
yig.Aex = 3.7e-12
yig.alpha = 2.0e-4
yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
yig.elasticity = fm.Elasticity(
    symmetry="cubic",
    C11=269.0e9,
    C12=107.7e9,
    C44=76.4e9,
    rho=5170.0,
    damping=fm.RayleighDamping(alpha_r_per_s=2.0e6, beta_r_s=0.0),
)
yig.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic", B1=0.0, B2=6.96e5, include_rotation=True, anisotropy_reference="clamped"
)
yig.mechanical_bc.clamped(faces=("z-",))

elastomer = study.solid(
    fm.Box(20.0e-9, 20.0e-9, 80.0e-9).translate((10.0e-9, 10.0e-9, 80.0e-9)),
    name="elastomer_layer",
    object_id="elastomer-layer",
)
elastomer.elasticity = fm.Elasticity(
    symmetry="isotropic",
    E=E_mod,
    nu=nu,
    rho=rho,
    damping=fm.RayleighDamping(alpha_r_per_s=2.0e6, beta_r_s=0.0),
)
elastomer.mechanical_bc.traction_free(faces=("z+",))

study.exchange()
study.disable_demag()
study.b_ext(0.0, 0.0, 0.14)
study.solver(gamma=2.2127615e5)
study.stages.add_frequency_response(
    frequencies_hz=[3.91e9, 3.92016e9, 3.93e9],
    excitation_field_au_per_m=(10.0, 0.0, 0.0),
    k_sampling=fm.KPoint("GAMMA", (0.0, 0.0, 0.0)),
    equilibrium_source="provided",
    include_demag=False,
    include_mechanics=True,
    damping_policy="include",
    mechanical_damping_policy="include",
    bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
)

ir = study.to_ir(stage_index=0, include_geometry_assets=False)
assert len(ir["elasticity_modules"]) == 2
assert ir["study"]["include_mechanics"] is True
```

```{figure} figures/g13-1-taylor-hood-spectral.png
:alt: Two-panel Gate G13.1 qualification figure showing (a) relative modal frequency error on a 100 nm elastomer plate (nu=0.4995, kx*d=1) comparing locked Tet4 P1 (+10.57% at nu=0.475) against locking-free FEM Taylor-Hood P2/P1 (A0 0.0010%, S0 9.24e-5%, SH0 1.08e-12%), and (b) coupled YIG/elastomer bilayer FrequencyResponse vs Eigenmodes agreement (1.40e-8), Kramers-Kronig power balance (8.05e-16 CPU / 8.28e-16 GPU), block residuals, and CPU-GPU parity.
:width: 100%
:name: fig-v22-g13-1-taylor-hood-spectral

Gate `G13.1` clean-tree RTX 4080 SUPER qualification (`7/7` PASS). **(a)** Free-standing elastomer
plate ($\nu = 0.4995$, $k_x d = 1.0$): automatic FEM Taylor–Hood `P2/P1` eliminates the `+10.57%`
linear `Tet4` locking shift, achieving `0.0010%` on flexural $A_0$, `9.24e-5%` on $S_0$, and
`1.08e-12%`–`2.13e-12%` on $SH_0$ with zero spurious pressure modes. **(b)** Coupled
`YIG(40 nm)/Elastomer(80 nm)` bilayer at $f_{\mathrm{peak}} = 3.92016\,\mathrm{GHz}$ confirming
resonance alignment (`1.40e-8`), Kramers–Kronig power identity (`8.05e-16` / `8.28e-16`), and
`cuDSS NPIVOTS = 0`.
```

### Verified `G13.1` results (`7/7` PASS)

| Sub-gate & observable | `FEM CPU` (`PARDISO mtype=13` / `SLEPc`) | `FEM GPU` (`cuDSS CUDSS_C_64F` / Block-Ritz) | Oracle / bound |
|---|---|---|---|
| `G13.1a` Elastomer plate ($\nu = 0.4995$): $A_0$ / $S_0$ / $SH_0$ err | `0.00101%` / `0.00009%` / `2.13e-12%` | `0.00101%` / `0.00009%` / `1.08e-12%` | `< 0.5%`; `0` spurious $p$ modes |
| `G13.1a` Modal block residual / CPU$\leftrightarrow$GPU parity | `1.47e-13` | `7.03e-11` / parity `3.21e-14` | `< 1e-8` / `< 1e-10` |
| `G13.1a` Negative control (`Tet4 P1`) | $\nu = 0.475$: `+10.57%` $A_0$ locking | $\nu = 0.485$: fail-closed rejected | `tet4_volumetric_locking_blocked_for_nu_ge_0_48` |
| `G13.1b` Coupled YIG/elastomer $f_{\mathrm{peak}}$ vs. $f_{\mathrm{eig}}$ | `1.40e-8` (`f = 3.92016 GHz`) | `1.40e-8` (`cuDSS NPIVOTS = 0`) | `< 1e-4` |
| `G13.1b` Kramers–Kronig power id. / FR residual / parity | `8.05e-16` / `6.26e-14` | `8.28e-16` / `1.86e-13` / parity `2.13e-12` | `< 1e-10` / `< 1e-9` |

---

## 3. Compliant Schoenberg linear-slip acoustic interfaces (`G13.2`)

An ultrathin adhesive, oxide or imperfect bond can allow a displacement
jump between materials A and B. Define it as
$\llbracket\mathbf{u}\rrbracket=\mathbf{u}_B-\mathbf{u}_A$.
The interface traction then follows

$$\mathbf{t} = \mathbf{K}_{\mathrm{if}}\llbracket\mathbf{u}\rrbracket + \mathbf{D}_{\mathrm{if}}\llbracket\dot{\mathbf{u}}\rrbracket, \qquad \mathbf{K}_{\mathrm{if}} \succ 0,\quad \mathbf{D}_{\mathrm{if}} \succeq 0.$$

FullMag implements Schoenberg linear-slip interfaces via split faces on `FDM` and split conforming
facets on `FEM` across static equilibrium, `FrequencyResponse`, 1D-$z$ Floquet `Eigenmodes`, and
time-domain elastodynamics, with interface energy

$$
E_{\mathrm{if}}=\frac{1}{2}\int
\llbracket\mathbf{u}\rrbracket^{\mathsf{T}}\mathbf{K}_{\mathrm{if}}
\llbracket\mathbf{u}\rrbracket\,dS.
$$

The traction $\mathbf{t}$ is force per unit area. The stiffness
$\mathbf{K}_{\mathrm{if}}$ relates it to the displacement jump, and
$\mathbf{D}_{\mathrm{if}}$ accounts for the rate of that jump. Their units
are $\mathrm{Pa/m}$ and $\mathrm{Pa\,s/m}$, respectively. Positive-definite
stiffness stores positive elastic energy. Positive-semidefinite damping dissipates
energy or leaves a direction undamped.

### Python example (`G13.2` Schoenberg bilayer acoustic scattering `FrequencyResponse`)

Attach interfaces through `study.mechanical_interfaces.add_schoenberg(...)` (or
`study.mechanical_interfaces.add(fm.SchoenbergInterface(...))`, `add_from_compliance(...)`, or
`add_from_thin_layer(...)`):

```python
import fullmag as fm

study = fm.study("g13_2_schoenberg_bilayer_scattering")
study.engine("fdm")                      # or "fem" + study.objects.mesh.defaults(hmax=7.5e-9, order=1)
study.device("cpu", precision="double")  # or "gpu"
study.mode("strict")
study.pbc(x=1, y=1, z=0)
study.cell(20.0e-9, 20.0e-9, 7.5e-9)

slab_a = study.solid(
    fm.Box(20.0e-9, 20.0e-9, 120.0e-9).translate((10.0e-9, 10.0e-9, 60.0e-9)),
    name="slab_a",
    object_id="slab-a",
)
slab_b = study.solid(
    fm.Box(20.0e-9, 20.0e-9, 120.0e-9).translate((10.0e-9, 10.0e-9, 180.0e-9)),
    name="slab_b",
    object_id="slab-b",
)
el = fm.Elasticity.isotropic(rho=2200.0, E=73.0e9, nu=0.17)
slab_a.elasticity = el
slab_b.elasticity = el
slab_a.mechanical_bc.traction_free(faces=("z-",))
slab_b.mechanical_bc.traction_free(faces=("z+",))

# Compliant Schoenberg interface (SPD K_if in Pa/m, optional PSD damping D_if in Pa*s/m)
study.mechanical_interfaces.add(
    fm.SchoenbergInterface(
        "glue_interface",
        slab_a,
        slab_b,
        k_n=4.0e17,
        k_t=2.0e17,
        d_n=0.0,   # set > 0 for viscoelastic interfacial absorption
        d_t=0.0,
        normal=(0.0, 0.0, 1.0),
    )
)

study.acoustic_drives.add_harmonic_traction(
    drive_id="shear_wave_drive",
    target=slab_a,
    surface="z-",
    traction_phasor_pa=((1.0e5, 0.0), (0.0, 0.0), (0.0, 0.0)),
)
study.stages.add_frequency_response(
    frequencies_hz=[4.5e9, 7.5e9],
    k_sampling=fm.KPoint("G", (0.0, 0.0, 0.0)),
    include_demag=False,
    include_mechanics=True,
    damping_policy="ignore",
    mechanical_damping_policy="ignore",
    bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
)

ir = study.to_ir(stage_index=0, include_geometry_assets=False)
assert len(ir["mechanical_interfaces"]) == 1
assert ir["mechanical_interfaces"][0]["kind"] == "schoenberg_linear_slip"
```

```{figure} figures/g13-2-schoenberg-interface.png
:alt: Two-panel Gate G13.2 qualification figure showing (a) explicit 3-layer thin-glue thickness sweep h in {16, 8, 4} nm converging with exact O(h) halving to the zero-thickness Schoenberg reflection/transmission limit on both FDM and FEM, and (b) log-scale FP64 errors for static displacement jumps, lossless R/T unitarity, damped interfacial absorption, 1D Floquet shear modes, and lossless time-domain energy conservation across all four lanes.
:width: 100%
:name: fig-v22-g13-2-schoenberg-interface

Gate `G13.2` clean-tree RTX 4080 SUPER qualification (`22/22` PASS). **(a)** Explicit 3-layer
thin-glue scattering convergence ($h \in \{16, 8, 4\}\,\mathrm{nm}$, $S$-wave at $7.5\,\mathrm{GHz}$):
both FDM (`4.60% → 2.28% → 1.14%`) and FEM (`4.46% → 2.17% → 1.04%`) halve cleanly as $\mathcal{O}(h)$
toward the zero-thickness Schoenberg analytical limit. **(b)** Four-lane FP64 errors across static
traction-jump recovery (`1.13e-15`–`2.15e-14`), lossless $R/T$ unitarity (`1.49e-14` FDM, `1.34e-13`
FEM), damped $D_{\mathrm{if}} > 0$ scattering (`0.28%`–`0.34%`), 1D-$z$ Floquet (`0.009%`), and
lossless time-domain drift (`3.29e-15`–`3.89e-15` FEM).
```

### Verified `G13.2` results across all four lanes (`22/22` PASS)

| Sub-gate & observable | `FDM CPU` | `FDM GPU` | `FEM CPU` | `FEM GPU` | Oracle / bound |
|---|---|---|---|---|---|
| `G13.2a` Static jump $\llbracket u\rrbracket$ / $E_{\mathrm{if}}$ rel err | `1.13e-15` / `9.54e-13` | `2.75e-15` / `5.57e-15` | `2.15e-14` / `5.65e-13` | `7.43e-15` / `6.72e-14` | `< 1e-10`; parity `6.33e-13` / `1.40e-13` |
| `G13.2b` Lossless $P/S$ $R/T$ unitarity ($\lvert R\rvert^2 + \lvert T\rvert^2 = 1$) | `1.91e-14` | `1.49e-14` | `1.34e-13` | `1.75e-13` | `< 1e-10`; parity `1.13e-14` / `3.02e-14` |
| `G13.2b` Damped $D_{\mathrm{if}} > 0$: $R/T$ err / absorption | `0.336%` / `19.99%` | `0.336%` / `19.99%` | `0.282%` / `19.98%` | `0.282%` / `19.98%` | Err `< 2%`, positive absorption |
| `G13.2b` 1D-$z$ Floquet eigenmode (`2.590 GHz`) | `8.72e-5` (`0.009%`) | `8.72e-5` (`0.009%`) | — | — | `< 0.5%` |
| `G13.2c` Thin-layer $h \to 0$ (`16 → 8 → 4 nm`) | `4.60% → 2.28% → 1.14%` | — | `4.46% → 2.17% → 1.04%` | — | Exact $\mathcal{O}(h)$ halving (`2.0×`) |
| `G13.2d` Lossless TD energy drift / CPU$\leftrightarrow$GPU parity | `5.30e-5` | `5.30e-5` (`5.92e-13`) | `3.29e-15` | `3.89e-15` (`7.67e-15`) | `< 1e-3` (FDM) / `< 1e-10` (FEM) |

---

## 4. Finite-strain Green–Lagrange nonlinear elasticity (`G13.3`)

For large deformations ($\lVert\nabla\mathbf{u}\rVert \sim \mathcal{O}(0.1\text{–}1)$) or finite
rigid-body rotations, linear small-strain kinematics produces spurious non-zero strain energy.
FullMag v2.2 introduces Total-Lagrangian finite-strain elasticity with the exact **Green–Lagrange
strain tensor**

$$
\mathbf{E}=\frac{1}{2}(\mathbf{F}^{\mathsf{T}}\mathbf{F}-\mathbf{I}),
\qquad \mathbf{F}=\mathbf{I}+\nabla_0\mathbf{u},
\qquad J=\det\mathbf{F}>0.
$$

The solver uses a consistent Newton–Raphson linearization and supports
two hyperelastic constitutive laws.

For **Saint Venant–Kirchhoff** (`constitutive_model="saint_venant_kirchhoff"`),
the stiffness tensor can represent all seven crystal symmetries.

$$
\Psi=\frac{1}{2}\mathbf{E}:\mathbb{C}:\mathbf{E},
\qquad \mathbf{S}=\mathbb{C}:\mathbf{E},
\qquad \mathbf{P}=\mathbf{F}\mathbf{S}.
$$

For **compressible Neo-Hookean** elasticity (`constitutive_model="neo_hookean"`),
FullMag supports the isotropic law and rejects anisotropic inputs.

$$
\begin{aligned}
\Psi &= \frac{\mu}{2}(\operatorname{tr}\mathbf{C}-3)
       -\mu\ln J+\frac{\lambda}{2}(\ln J)^2,\\
\mathbf{S} &= \mu(\mathbf{I}-\mathbf{C}^{-1})
       +\lambda(\ln J)\mathbf{C}^{-1}.
\end{aligned}
$$

Here $\mathbf{F}$ maps reference line elements to the deformed configuration and $J$
is the local volume ratio. The Green–Lagrange strain $\mathbf{E}$ is unchanged by a
superposed rigid rotation. In these laws $\mathbf{C}=\mathbf{F}^{\mathsf{T}}\mathbf{F}$
is the right Cauchy–Green tensor, $\mathbb{C}$ is the elastic stiffness tensor,
and $\Psi$ is energy per reference volume. The tensors $\mathbf{S}$ and $\mathbf{P}$
are the second and first Piola–Kirchhoff stresses. The parameters $\lambda$ and $\mu$
in the isotropic law are the Lamé constants.


### Python example (`G13.3` uniaxial Neo-Hookean / SVK stretch & finite-strain exports)

Set `kinematics="green_lagrange"` and `constitutive_model="neo_hookean"` (or
`"saint_venant_kirchhoff"`) on `fm.Elasticity`, pass `kinematics="green_lagrange"` on the
`add_relax` or `add_run` stage, and schedule displacement/strain/stress snapshots (`"u"`, `"eps"`,
`"sigma"` — under Green–Lagrange kinematics the native finite-strain engine materializes the
Green–Lagrange strain `"gl_strain"` ($\mathbf{E}$), second Piola–Kirchhoff stress `"pk2_stress"`
($\mathbf{S}$), and first Piola–Kirchhoff stress `"pk1_stress"` ($\mathbf{P}$) tensors):

```python
import fullmag as fm

L = 40.0e-9
study = fm.study("g13_3_green_lagrange_neohookean_stretch")
study.engine("fem")                      # or "fdm" + study.cell(20e-9, 20e-9, 20e-9)
study.device("cpu", precision="double")  # or "gpu"
study.mode("strict")
study.objects.mesh.defaults(hmax=20.0e-9, order=1)

cube = study.solid(
    fm.Box(L, L, L).translate((0.5 * L, 0.5 * L, 0.5 * L)),
    name="hyperelastic_cube",
    object_id="nl-cube",
)
cube.elasticity = fm.Elasticity.isotropic(
    rho=1100.0,
    E=10.0e9,
    nu=0.30,
    kinematics="green_lagrange",
    constitutive_model="neo_hookean",  # or "saint_venant_kirchhoff"
)
# 3D traction-free Poisson contraction (no barreling): roller symmetry on x-, y-, z-
cube.mechanical_bc.roller_symmetry(faces=("x-", "y-", "z-"))
cube.mechanical_bc.traction_free(faces=("x+", "y+"))
cube.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 2.484958826e9))  # lambda = 1.30

study.save("u", every=1.0e-12)
study.save("eps", every=1.0e-12)
study.save("sigma", every=1.0e-12)
study.stages.add_relax(
    mechanics="quasistatic",
    mechanical_solver="direct",
    elastic_rtol=1.0e-12,
    kinematics="green_lagrange",
    newton_max_iterations=25,
    newton_rtol=1.0e-12,
    newton_atol=1.0e-24,
    load_steps=1,
)

ir = study.to_ir(stage_index=0, include_geometry_assets=False)
assert ir["elasticity_modules"][0]["kinematics"] == "green_lagrange"
assert ir["elasticity_modules"][0]["constitutive_model"] == "neo_hookean"
```

```{figure} figures/g13-3-green-lagrange-finite-strain.png
:alt: Three-panel Gate G13.3 qualification figure showing (a) exact analytical first Piola-Kirchhoff stress P33(lambda) curves for SVK and Neo-Hookean (1D confined and 3D traction-free) overlaid with FullMag FEM GPU and FDM GPU points at lambda in {1.05, 1.15, 1.30}, (b) exact SO(3) rigid-rotation strain energy (~4e-43 J) compared to the spurious linear small-strain artifact (2.41e-11 J), and (c) four-lane parity, large-amplitude lossless TD parity, and fail-closed verification.
:width: 100%
:name: fig-v22-g13-3-green-lagrange-finite-strain

Gate `G13.3` clean-tree RTX 4080 SUPER qualification (`18/18` PASS). **(a)** Uniaxial finite-stretch
curves $P_{33}(\lambda)$ for $\lambda \in [1.05, 1.30]$ across all four analytical SVK and
Neo-Hookean branches, matched to `P33_err <= 1.77e-13`, `Psi_err <= 2.66e-13`, and 4-lane parity
`2.63e-14`. **(b)** Exact $SO(3)$ frame-indifference under rigid $90^\circ$ rotation eliminates
over 31 orders of magnitude of spurious small-strain energy (`~4e-43 J` vs. `2.41e-11 J`). **(c)**
Four-lane $SO(3)$ accuracy, uniaxial parity, large-amplitude lossless TD (`peak |E| = 0.895 / 0.938`,
CPU$\leftrightarrow$GPU parity `1.17e-15`–`2.44e-15`), and `12/12` fail-closed negative gates.
```

### Verified `G13.3` results across all four lanes (`18/18` PASS)

| Sub-gate & observable | `FDM CPU` | `FDM GPU` | `FEM CPU` | `FEM GPU` | Oracle / bound |
|---|---|---|---|---|---|
| `G13.3a` $SO(3)$ frame-indifference $\max\lvert E\rvert$ | `8.88e-16` | `3.89e-16` | `5.55e-16` | `4.44e-16` | `< 1e-12` ($\Psi \sim 4\times 10^{-43}\,\mathrm{J}$) |
| `G13.3a` $90^\circ$ rigid rotation $\Delta E$ rel diff | `0.00` | `0.00` | `3.70e-16` | `7.41e-16` | `< 1e-12` |
| `G13.3b` Uniaxial $\lambda \in [1.05, 1.30]$: $P_{33}$ / $\Psi$ err | `1.77e-13` / `2.66e-13` | `1.76e-13` / `2.65e-13` | `1.77e-13` / `2.66e-13` | `1.77e-13` / `2.66e-13` | `< 1e-10`; 4-lane parity `2.63e-14` |
| `G13.3c` Lossless NL dynamics peak $\lvert E\rvert$ / energy drift | `0.895` / `7.69e-5` | `0.895` / `7.69e-5` | `0.938` / `2.39e-4` | `0.938` / `2.39e-4` | `< 5e-3` (free coast, 0 H2D GPU) |
| `G13.3c` Lossless NL dynamics CPU$\leftrightarrow$GPU parity | — | `2.44e-15` (FDM) | — | `1.17e-15` (FEM) | `< 1e-10` |
| `G13.3d` Fail-closed negative gates (`12/12` PASS) | `Float32`, GL spectral, aniso NH, zero-contact Schoenberg, GL+mixed $u$–$p$, $J \le 0$ | All deterministically rejected | All deterministically rejected | All deterministically rejected | `0` silent fallbacks |

---

## 5. Reproducing the v2.2 qualification suite

Run the v2.2 checks from the repository root with the native solvers available.

```bash
python3 examples/validation/magnetoelastic_g12_piezo_saw.py --json-out /tmp/g12_final.json
python3 examples/validation/magnetoelastic_g13_v22_th_schoenberg_nl.py --json-out /tmp/g13_final.json
```

For pure-phonon (`elastic_only`) Bulk, Lamb, Rayleigh, Love, and Sezawa examples, see
{doc}`../isolated-phonons/index`; for `G4`–`G7` coupled magnon–polaron benchmarks, see
{doc}`../coupled-magnon-polarons/index`; and for v2.1 Barnett/EdH, Nanson shape rotation, and
static/dynamic Taylor–Hood `P2/P1` (`G9`–`G11`), see {doc}`../v21-advanced-physics/index`.
