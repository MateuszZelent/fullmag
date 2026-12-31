# Analytical Damping Linewidth & Thiele Gyration Models (Stage 2)

This scientific specification defines the Stage 2 analytical FMR damping linewidth models (`damping.gilbert`, `damping.two_magnon_arias_mills`) and topological texture gyration model (`textures.thiele_vortex_gyration`) in Fullmag's independent `fullmag-analytical-models` library (`crates/fullmag-analytical-models`).

(problem-statement)=
## 1. Problem Statement

Quantitative spectroscopy and texture-dynamics validation across Fullmag's four execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) requires analytical models for two core physical domains beyond uniform FMR and thin-film dispersion:

1. **Frequency-swept FMR linewidth analysis (`delta_f_of_f`)**: separating intrinsic viscous Gilbert damping $\alpha$ (including the exact Verba–Körber precession ellipticity enhancement $E_\nu(f) \ge 1$ in thin films) from frequency-independent inhomogeneous broadening $\Delta f_0$ and extrinsic nonlinear two-magnon scattering $\Gamma_{\mathrm{TMS}}$ (Arias & Mills 1999; Lenz et al. 2006).
2. **Topological vortex and skyrmion gyrotropic dynamics (`f0_scalar`, `core_orbit_xy_t`)**: predicting the gyrotropic eigenfrequency $f_G$ and damped core trajectory $(x(t), y(t))$ from the massless and massive Thiele equations (`docs/physics/1080`) and the exact Guslienko (2002) finite-aspect-ratio two-vortex nanodisk confining stiffness (`docs/physics/1050`).

### Solver Lane Support and Qualification Matrix

| Solver | Device | Status | Scope and Provenance |
|---|---|---|---|
| `FDM` | `CPU` | documented | Backend-neutral reference models compared against FDM CPU linewidth sweeps and vortex/skyrmion time-domain tracks. |
| `FDM` | `GPU` | documented | Consumes SI observables from FDM GPU runs; analytical evaluation executes in deterministic `f64` Rust/CPU and never claims GPU solver parity. |
| `FEM` | `CPU` | documented | Consumes SI observables from FEM CPU eigenmode and texture dynamics runs with explicit applicability grading. |
| `FEM` | `GPU` | documented | Consumes SI observables from FEM GPU runs; model evaluation remains backend-neutral and never substitutes for GPU runtime proof. |

(governing-equations)=
## 2. Governing Equations

### 2.1 Gilbert / Verba–Körber FMR Linewidth (`damping.gilbert`)

For frequency-swept ferromagnetic resonance with small damping ($\alpha \ll 1$), full-width at half-maximum (FWHM) linewidth $\Delta f(f)$ combines inhomogeneous broadening $\Delta f_0$ and ellipticity-enhanced Gilbert relaxation:

```{math}
:label: eq-gilbert-fwhm
\Delta f(f) = \Delta f_0 + 2\alpha E_\nu(f)\,f
```

In `linear_constant_ellipticity`, $E_\nu \ge 1$ is held constant ($E_\nu = 1$ for circular out-of-plane FMR). In `in_plane_kittel_ellipticity`, eliminating the in-plane bias field via the Kittel relation $f^2 = f_H(f_H + f_{M,\mathrm{eff}})$ with $f_{M,\mathrm{eff}} = (\gamma/2\pi)(\mu_0 M_s - 2 K_{u,\perp}/M_s) \ge 0$ yields the exact closed-form Verba–Körber ellipticity factor and linewidth:

```{math}
:label: eq-gilbert-kittel-ellipticity
E_\nu(f) = \sqrt{1 + \left(\frac{f_{M,\mathrm{eff}}}{2f}\right)^2}, \qquad \Delta f(f) = \Delta f_0 + 2\alpha\sqrt{f^2 + \left(\frac{f_{M,\mathrm{eff}}}{2}\right)^2}
```

### 2.2 Arias–Mills / Lenz Two-Magnon Scattering (`damping.two_magnon_arias_mills`)

In an in-plane magnetized ultrathin film (`in_plane_tms`), surface/interface defects scatter the uniform $k = 0$ FMR magnon into degenerate $k > 0$ backward-volume spin waves, adding the concave Arias & Mills (1999) / Lenz et al. (2006) relaxation kernel:

```{math}
:label: eq-arias-mills-tms
\Delta f(f) = \Delta f_0 + 2\alpha E_\nu(f)\,f + \Gamma_{\mathrm{TMS}}\,\Phi_{\mathrm{AM}}\!\left(f_{\mathrm{eff}}; f_{M,\mathrm{eff}}\right), \qquad \Phi_{\mathrm{AM}}\!\left(f_{\mathrm{eff}}; f_{M,\mathrm{eff}}\right) = \arcsin\!\sqrt{\frac{\sqrt{f_{\mathrm{eff}}^2 + (f_{M,\mathrm{eff}}/2)^2} - f_{M,\mathrm{eff}}/2}{\sqrt{f_{\mathrm{eff}}^2 + (f_{M,\mathrm{eff}}/2)^2} + f_{M,\mathrm{eff}}/2}}
```

where $f_{\mathrm{eff}} = \max(0, f - f_{\mathrm{onset}})$. For out-of-plane saturation ($\theta_M < 45^\circ$ from film normal $\hat{\mathbf{z}}$, `out_of_plane_suppressed`), the $k = 0$ FMR mode sits at the bottom of the spin-wave manifold so no degenerate $k > 0$ states exist and $\Gamma_{\mathrm{TMS}} \equiv 0$.

### 2.3 Massless & Massive Thiele Equation (`textures.thiele_vortex_gyration`)

Following Thiele (1973), Büttner et al. (2015), and `docs/physics/1080` (§2.4 & §2.6), the center coordinate $\mathbf{R}_c(t) = (x(t), y(t))$ of a quasi-rigid topological texture with topological charge $Q$ ($|Q| = 1/2$ for a vortex, $|Q| = 1$ for a skyrmion), effective inertial mass $\mathcal{M}$, gyrovector $\mathbf{G} = G_z\hat{\mathbf{z}}$, isotropic dissipation dyadic $\mathcal{D}$, harmonic trap stiffness $\kappa$, spin drift velocity $\mathbf{u}_s$, and static force $\mathbf{F}_{\mathrm{ext}}$ obeys:

```{math}
:label: eq-thiele-eom
\mathcal{M}\ddot{\mathbf{R}}_c + \mathbf{G}\times\left(\dot{\mathbf{R}}_c - \mathbf{u}_s\right) + \alpha\mathcal{D}\left(\dot{\mathbf{R}}_c - \mathbf{u}_s\right) + \kappa\mathbf{R}_c = \mathbf{F}_{\mathrm{ext}}, \qquad G_z = -\frac{4\pi\mu_0 M_s L_z}{\gamma_0}\,Q = -\frac{2 M_s L_z}{\gamma/(2\pi)}\,Q
```

Introducing complex displacement $Z(t) = x(t) + \mathrm{i} y(t)$ and equilibrium shift $Z_{\mathrm{eq}} = [\mathbf{F}_{\mathrm{ext}} + (\alpha\mathcal{D} + \mathrm{i}G_z)\mathbf{u}_s]/\kappa$, the exact analytical characteristic roots are $s = -\kappa / (\alpha\mathcal{D} + \mathrm{i}G_z)$ for $\mathcal{M} = 0$ (giving undamped gyrotropic frequency $f_{G_0} = \kappa / (2\pi|G_z|)$) and:

```{math}
:label: eq-thiele-massive-roots
s_{\pm} = \frac{-(\alpha\mathcal{D} + \mathrm{i}G_z) \pm \sqrt{(\alpha\mathcal{D} + \mathrm{i}G_z)^2 - 4\mathcal{M}\kappa}}{2\mathcal{M}}, \qquad Z(t) = Z_{\mathrm{eq}} + C_+ e^{s_+ t} + C_- e^{s_- t}
```

### 2.4 Guslienko Two-Vortex Disk Stiffness (`guslienko_vortex_disk`)

For a cylindrical vortex nanodisk of radius $R$, thickness $L_z$, and aspect ratio $\beta = L_z / R$, the Guslienko et al. (2002) two-vortex magnetostatic confining stiffness (zero side surface charge) and finite-$\beta$ gyrotropic frequency are:

```{math}
:label: eq-guslienko-two-vortex
\kappa_{\mathrm{TV}}(\beta) = 4\pi\mu_0 M_s^2 L_z\,F_{\mathrm{TV}}(\beta), \qquad F_{\mathrm{TV}}(\beta) = \int_0^\infty \frac{\left[\int_0^1 u\,J_1(tu)\,\mathrm{d}u\right]^2}{t}\left(1 - \frac{1 - e^{-\beta t}}{\beta t}\right)\mathrm{d}t, \qquad \kappa_{\mathrm{TV}}(\beta) \xrightarrow{\beta\to 0} \frac{10}{9}\mu_0 M_s^2\frac{L_z^2}{R}
```

which converges identically to `eq-1050-thiele-finite-beta` in the thin-disk limit $\beta \to 0^+$.

(symbols-and-si-units)=
## 3. Symbols and SI Units

| Symbol | Exact LaTeX Token | Scientific Meaning | SI Unit |
|---|---|---|---|
| $\Delta f(f)$ | `\Delta f(f)` | Frequency-swept FMR full-width at half-maximum linewidth | $\mathrm{Hz}$ |
| $\Delta f_0$ | `\Delta f_0` | Zero-frequency inhomogeneous linewidth broadening | $\mathrm{Hz}$ |
| $f$ | `f` | Ferromagnetic resonance frequency | $\mathrm{Hz}$ |
| $f_{\mathrm{eff}}$ | `f_{\mathrm{eff}}` | Shifted frequency above two-magnon onset | $\mathrm{Hz}$ |
| $f_{\mathrm{onset}}$ | `f_{\mathrm{onset}}` | Two-magnon scattering threshold frequency | $\mathrm{Hz}$ |
| $f_{M,\mathrm{eff}}$ | `f_{M,\mathrm{eff}}` | Effective magnetization frequency | $\mathrm{Hz}$ |
| $\alpha$ | `\alpha` | Dimensionless Gilbert damping parameter | $1$ |
| $E_\nu(f)$ | `E_\nu(f)` | Verba-Korber precession ellipticity factor | $1$ |
| $\Gamma_{\mathrm{TMS}}$ | `\Gamma_{\mathrm{TMS}}` | Arias-Mills two-magnon scattering strength | $\mathrm{Hz}$ |
| $\Phi_{\mathrm{AM}}$ | `\Phi_{\mathrm{AM}}` | Dimensionless Arias-Mills scattering frequency kernel | $\mathrm{rad}$ |
| $M_s$ | `M_s` | Saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $K_{u,\perp}$ | `K_{u,\perp}` | Perpendicular uniaxial anisotropy constant | $\mathrm{J\,m^{-3}}$ |
| $\gamma/(2\pi)$ | `\gamma/(2\pi)` | Reduced gyromagnetic ratio | $\mathrm{Hz\,T^{-1}}$ |
| $\gamma_0$ | `\gamma_0` | Gyromagnetic ratio for magnetic field H | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\mu_0$ | `\mu_0` | Vacuum magnetic permeability | $\mathrm{H\,m^{-1}}$ |
| $\mathcal{M}$ | `\mathcal{M}` | Effective inertial core mass | $\mathrm{kg}$ |
| $\mathbf{R}_c$ | `\mathbf{R}_c` | Instantaneous texture core position vector | $\mathrm{m}$ |
| $\mathbf{G}$ | `\mathbf{G}` | Topological Thiele gyrovector | $\mathrm{N\,s\,m^{-1}}$ |
| $G_z$ | `G_z` | Axial z-component of Thiele gyrovector | $\mathrm{N\,s\,m^{-1}}$ |
| $\mathcal{D}$ | `\mathcal{D}` | Isotropic Thiele dissipation dyadic scalar | $\mathrm{N\,s\,m^{-1}}$ |
| $\kappa$ | `\kappa` | Harmonic confining potential stiffness | $\mathrm{N\,m^{-1}}$ |
| $\kappa_{\mathrm{TV}}$ | `\kappa_{\mathrm{TV}}` | Guslienko two-vortex magnetostatic disk stiffness | $\mathrm{N\,m^{-1}}$ |
| $\mathbf{u}_s$ | `\mathbf{u}_s` | Spin-transfer drift velocity vector | $\mathrm{m\,s^{-1}}$ |
| $\mathbf{F}_{\mathrm{ext}}$ | `\mathbf{F}_{\mathrm{ext}}` | External static generalized core force | $\mathrm{N}$ |
| $Q$ | `Q` | Topological skyrmion or vortex charge | $1$ |
| $L_z$ | `L_z` | Magnetic layer thickness | $\mathrm{m}$ |
| $R$ | `R` | Cylindrical nanodisk radius | $\mathrm{m}$ |
| $\beta$ | `\beta` | Cylindrical disk aspect ratio L_z / R | $1$ |
| $F_{\mathrm{TV}}(\beta)$ | `F_{\mathrm{TV}}(\beta)` | Guslienko two-vortex magnetostatic integral | $1$ |
| $J_1$ | `J_1` | Bessel function of the first kind order one | $1$ |
| $Z(t)$ | `Z(t)` | Complex core orbit coordinate x + i y | $\mathrm{m}$ |
| $Z_{\mathrm{eq}}$ | `Z_{\mathrm{eq}}` | Shifted complex equilibrium core coordinate | $\mathrm{m}$ |
| $s_{\pm}$ | `s_{\pm}` | Complex massive Thiele characteristic roots | $\mathrm{s^{-1}}$ |
| $C_+$ | `C_+` | Gyrotropic eigenmode complex amplitude | $\mathrm{m}$ |
| $C_-$ | `C_-` | Inertial cyclotron eigenmode complex amplitude | $\mathrm{m}$ |
| $t$ | `t` | Physical elapsed time | $\mathrm{s}$ |

(assumptions-and-validity)=
## 4. Assumptions and Validity Domain

- **`damping.gilbert`**: Assumes small-angle linear FMR ($\alpha \ll 1$); simulations with $\alpha > 0.25$ are flagged `outside_validity_range`, and oblique/OOP fields on `in_plane_kittel_ellipticity` are flagged `approximation`.
- **`damping.two_magnon_arias_mills`**: In-plane TMS requires $\theta_M \ge 45^\circ$ from film normal $\hat{\mathbf{z}}$. Out-of-plane simulations ($\theta_H < 45^\circ$) are flagged `incompatible` on `in_plane_tms`, and enabling `two_magnon_scattering` on `out_of_plane_suppressed` fails closed at composition validation.
- **`textures.thiele_vortex_gyration`**: Assumes a quasi-rigid single-core topological texture ($|Q| > 0$) without core polarity switching, edge expulsion, or pair creation. Uniform single-domain states are flagged `incompatible`, and thick disks ($\beta = L_z/R > 0.6$) are flagged `outside_validity_range` due to 3D thickness bending modes.

(python-api)=
## 5. Python API

All three models execute through `fm.analysis.models` (`evaluate`, `fit`, `validate`, `load_preset`) via `_fullmag_analytical` or HTTP API v2.

### Public Parameters

| Public Parameter | Type | Default | SI Unit | Validation Domain | Meaning | Backend Support | Provenance / IR Destination |
|---|---|---|---|---|---|---|---|
| `damping.gilbert.alpha` | `float` | `0.008` | $1$ | `0 <= alpha <= 1` | Intrinsic Gilbert damping parameter | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["alpha"]` |
| `damping.gilbert.delta_f0_hz` | `float` | `50000000.0` | $\mathrm{Hz}$ | `0 <= delta_f0_hz <= 5e10` | Inhomogeneous FWHM linewidth offset | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["delta_f0_hz"]` |
| `damping.gilbert.ellipticity` | `float` | `1.0` | $1$ | `1 <= ellipticity <= 100` | Constant precession ellipticity factor | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["ellipticity"]` |
| `damping.two_magnon_arias_mills.alpha` | `float` | `0.006` | $1$ | `0 <= alpha <= 1` | Intrinsic Gilbert damping parameter | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["alpha"]` |
| `damping.two_magnon_arias_mills.gamma_tms_hz` | `float` | `350000000.0` | $\mathrm{Hz}$ | `0 <= gamma_tms_hz <= 5e10` | Arias-Mills two-magnon strength | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["gamma_tms_hz"]` |
| `damping.two_magnon_arias_mills.Ms` | `float` | `800000.0` | $\mathrm{A\,m^{-1}}$ | `1 <= Ms <= 5e6` | Saturation magnetization for f_M | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ms"]` |
| `textures.thiele_vortex_gyration.Ms` | `float` | `800000.0` | $\mathrm{A\,m^{-1}}$ | `1 <= Ms <= 5e6` | Saturation magnetization | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ms"]` |
| `textures.thiele_vortex_gyration.thickness_m` | `float` | `2e-08` | $\mathrm{m}$ | `2e-10 <= thickness_m <= 1e-4` | Magnetic disk or film thickness | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["thickness_m"]` |
| `textures.thiele_vortex_gyration.disk_radius_m` | `float` | `1.5e-07` | $\mathrm{m}$ | `5e-9 <= disk_radius_m <= 1e-3` | Cylindrical nanodisk radius | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["disk_radius_m"]` |
| `textures.thiele_vortex_gyration.kappa_n_per_m` | `float` | `0.002116877921` | $\mathrm{N\,m^{-1}}$ | `1e-12 <= kappa_n_per_m <= 1e3` | Harmonic trap confining stiffness | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["kappa_n_per_m"]` |
| `textures.thiele_vortex_gyration.effective_mass_kg` | `float` | `4e-23` | $\mathrm{kg}$ | `0 <= effective_mass_kg <= 1e-15` | Effective core inertial mass | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["effective_mass_kg"]` |

### Complete Executable Example

```python
# %% [1] Import Fullmag analytical model library
import fullmag as fm

# %% [2] Evaluate Gilbert ellipticity-corrected linewidth and Arias-Mills TMS
gilbert_res = fm.analysis.models.evaluate(
    "damping.gilbert",
    formulation="in_plane_kittel_ellipticity",
    effects=["inhomogeneous_broadening"],
    parameters={"alpha": 0.008, "delta_f0_hz": 50e6, "Ms": 800e3},
    quantity="delta_f_of_f",
    sampling={"axis_x": {"min": 2e9, "max": 25e9, "samples": 47}},
)
tms_res = fm.analysis.models.evaluate(
    "damping.two_magnon_arias_mills",
    formulation="in_plane_tms",
    effects=["two_magnon_scattering", "inhomogeneous_broadening"],
    parameters={"alpha": 0.006, "delta_f0_hz": 40e6, "gamma_tms_hz": 350e6, "Ms": 800e3},
    quantity="delta_f_of_f",
    sampling={"axis_x": {"min": 2e9, "max": 25e9, "samples": 47}},
)

# %% [3] Evaluate Guslienko vortex disk gyrotropic frequency and core orbit
f_gyro = fm.analysis.models.evaluate(
    "textures.thiele_vortex_gyration",
    formulation="guslienko_vortex_disk",
    effects=[],
    parameters={"Ms": 800e3, "Aex": 13e-12, "thickness_m": 20e-9, "disk_radius_m": 150e-9, "alpha": 0.008},
    quantity="f0_scalar",
)
orbit = fm.analysis.models.evaluate(
    "textures.thiele_vortex_gyration",
    formulation="guslienko_vortex_disk",
    effects=[],
    parameters={"Ms": 800e3, "Aex": 13e-12, "thickness_m": 20e-9, "disk_radius_m": 150e-9, "alpha": 0.008, "r0_x_m": 20e-9},
    quantity="core_orbit_xy_t",
    sampling={"axis_x": {"min": 0.0, "max": 5e-9, "samples": 201}},
)

# %% [4] Inspect scalar marker, curve IDs, and provenance
print("Gilbert branch:", gilbert_res["payload"]["branches"][0]["branch_id"])
print("TMS branch:", tms_res["payload"]["branches"][0]["branch_id"])
print("Vortex f_G [MHz]:", f_gyro["payload"]["value_si"] * 1e-6, "orbit samples:", len(orbit["payload"]["branches"][0]["sample_ids"]))
```

(problem-ir)=
## 6. ProblemIR and Scientific Provenance Contract

Evaluations return immutable `ScientificModelProvenance` alongside stable `branch_id`, `mode_id`, and `sample_id`/`sample_ids` without modifying simulation `ProblemIR`:

```json
{
  "model_id": "textures.thiele_vortex_gyration",
  "model_version": "1.0.0",
  "implementation_version": "fullmag-analytical-models/0.1.0",
  "formulation_id": "guslienko_vortex_disk",
  "enabled_effects": [],
  "effective_parameters_si": {
    "Aex": 1.3e-11,
    "Ms": 800000.0,
    "alpha": 0.008,
    "disk_radius_m": 1.5e-07,
    "thickness_m": 2e-08,
    "vortex_polarity": 1.0
  },
  "implementation_validation_status": "verified_publication_reproduction",
  "applicability_status": "unknown",
  "input_sha256": "<64-hex-sha256>"
}
```

(round-trip-and-failure-semantics)=
## 7. Round-Trip and Failure Semantics

- **Requested intent vs. resolved execution:** Requested intent (`model_id`, `formulation_id`, `enabled_effects`, `parameters_si`, `quantity`, `sampling`) is resolved deterministically into complete `effective_parameters_si` and SHA-256 `input_sha256` without side effects.
- **Unsupported combinations:** Enabling `two_magnon_scattering`, `kittel_ellipticity`, or `perpendicular_pma` on `out_of_plane_suppressed`, or `perpendicular_pma` on `linear_constant_ellipticity`, fails closed with HTTP `400` / Python `ValueError`.
- **Validation errors:** Negative frequencies in `damping.*`, negative timestamps in `core_orbit_xy_t`, $|Q| < 10^{-6}$ in `massless_harmonic_thiele`/`massive_thiele`, or $\mathcal{M} \le 0$ in `massive_thiele` fail closed with explicit validation errors.

(discrete-realization)=
## 8. Discrete Realization

- **`damping.gilbert` & `damping.two_magnon_arias_mills`**: Direct IEEE-754 `f64` evaluation using `f64::hypot` to prevent overflow/underflow in $\sqrt{f^2 + (f_M/2)^2}$; joint bounded Levenberg–Marquardt (`run_model_fit`) separates $(\alpha, \Delta f_0)$ or $(\alpha, \Delta f_0, \Gamma_{\mathrm{TMS}})$.
- **`textures.thiele_vortex_gyration`**: Computes Bessel $J_1(x)$ via exact power series ($x < 12$) and 6-term Hankel asymptotic ($x \ge 12$), radial integral $I_1(t) = \int_0^1 u J_1(tu)\,\mathrm{d}u$ via 100-panel Simpson quadrature, and $F_{\mathrm{TV}}(\beta)$ via 3-region composite midpoint quadrature (`[1e-8, 20]`, `[20, 100]`, `[100, 400]`); solves the complex linear Thiele ODE analytically with zero time-step discretization drift.

(implementation-mapping)=
## 9. Implementation Mapping

- Gilbert linewidth: `crates/fullmag-analytical-models/src/models/damping/gilbert.rs` (`GilbertDampingModel`).
- Two-magnon scattering: `crates/fullmag-analytical-models/src/models/damping/two_magnon_arias_mills.rs` (`arias_mills_tms_kernel`, `TwoMagnonAriasMillsModel`).
- Thiele / Guslienko gyration: `crates/fullmag-analytical-models/src/models/textures/thiele_vortex_gyration.rs` (`guslienko_two_vortex_integral`, `thiele_gyrocoupling_z`, `guslienko_two_vortex_stiffness_n_per_m`, `ThieleVortexGyrationModel`).

(validation)=
## 10. Validation

- **Gilbert linewidth**: `gilbert_presets_and_fit_recovery_pass` verifies linear and in-plane Verba–Körber ellipticity presets and recovers $(\alpha, \Delta f_0)$ via bounded LM Fit to $< 10^{-8}$.
- **Two-Magnon Scattering**: `tms_presets_oop_suppression_and_fit_separation_pass` verifies Lenz (2006) curved TMS preset, OOP suppression fail-closed composition rejection, and joint 3-parameter fit separation of $(\alpha, \Delta f_0, \Gamma_{\mathrm{TMS}})$.
- **Thiele & Guslienko**: `thiele_presets_thin_disk_asymptote_and_ode_residual_pass` verifies the Permalloy $R=150\,\mathrm{nm}, L_z=20\,\mathrm{nm}$ disk preset, the Büttner (2015) massive skyrmion preset, thin-disk convergence $\lim_{\beta\to 0} 2 F_{\mathrm{TV}}(\beta)/\beta = 5/(9\pi)$ (`eq-1050-thiele-finite-beta`), and direct 2nd-order ODE residual $< 10^{-5}$; `thiele_rejects_zero_topological_charge_and_non_positive_mass` verifies fail-closed guards.

(limitations)=
## 11. Limitations

- `damping.two_magnon_arias_mills` assumes isotropic in-plane defect distribution (no fourfold crystalline azimuthal dependence of $\Gamma_{\mathrm{TMS}}$).
- `textures.thiele_vortex_gyration` assumes isotropic stiffness $\kappa$ and isotropic dissipation $\mathcal{D}$ without anharmonic confinement or core-switching instabilities; anisotropic inverse trajectory identification remains in `fullmag.analysis.thiele.fit_thiele_trajectory` (`1080`).

(scientific-bibliography)=
## 12. Scientific Bibliography

1. T. L. Gilbert, *A Phenomenological Theory of Damping in Ferromagnetic Materials*, IEEE Trans. Magn. **40**, 3443–3449 (2004). DOI: [10.1109/TMAG.2004.836740](https://doi.org/10.1109/TMAG.2004.836740).
2. R. Verba, V. Tiberkevich, and A. Slavin, *Damping of linear spin-wave modes in magnetic nanostructures: Local, nonlocal, and coordinate-dependent damping*, Phys. Rev. B **98**, 104408 (2018). DOI: [10.1103/PhysRevB.98.104408](https://doi.org/10.1103/PhysRevB.98.104408).
3. R. Arias and D. L. Mills, *Extrinsic contributions to the ferromagnetic resonance response of ultrathin films*, Phys. Rev. B **60**, 7395–7409 (1999). DOI: [10.1103/PhysRevB.60.7395](https://doi.org/10.1103/PhysRevB.60.7395).
4. K. Lenz, H. Wende, W. Kuch, K. Baberschke, K. Nagy, and A. Jánossy, *Two-magnon scattering and viscous Gilbert damping in ultrathin ferromagnets*, Phys. Rev. B **73**, 144424 (2006). DOI: [10.1103/PhysRevB.73.144424](https://doi.org/10.1103/PhysRevB.73.144424).
5. A. A. Thiele, *Steady-State Motion of Magnetic Domains*, Phys. Rev. Lett. **30**, 230–233 (1973). DOI: [10.1103/PhysRevLett.30.230](https://doi.org/10.1103/PhysRevLett.30.230).
6. K. Yu. Guslienko, B. A. Ivanov, V. Novosad, Y. Otani, H. Shima, and K. Fukamichi, *Eigenfrequencies of vortex state excitations in magnetic submicron-size disks*, J. Appl. Phys. **91**, 8037–8045 (2002). DOI: [10.1063/1.1450816](https://doi.org/10.1063/1.1450816).
7. F. Büttner et al., *Dynamics and inertia of skyrmionic spin structures*, Nature Phys. **11**, 225–228 (2015). DOI: [10.1038/nphys3234](https://doi.org/10.1038/nphys3234).

(source-code-index)=
## 13. Source-Code Index

| Claim / Equation | Repository Path | Stable Symbol | Responsibility | Lane | Tests | Status |
|---|---|---|---|---|---|---|
| `eq-gilbert-fwhm`, `eq-gilbert-kittel-ellipticity` | `crates/fullmag-analytical-models/src/models/damping/gilbert.rs` | `GilbertDampingModel` | Linear and Verba–Körber ellipticity-corrected Gilbert FWHM linewidth | Reference (all lanes) | `gilbert_presets_and_fit_recovery_pass` | verified |
| `eq-arias-mills-tms` | `crates/fullmag-analytical-models/src/models/damping/two_magnon_arias_mills.rs` | `arias_mills_tms_kernel` | Dimensionless Arias–Mills arcsin two-magnon scattering kernel | Reference (all lanes) | `tms_presets_oop_suppression_and_fit_separation_pass` | verified |
| `eq-arias-mills-tms` (model) | `crates/fullmag-analytical-models/src/models/damping/two_magnon_arias_mills.rs` | `TwoMagnonAriasMillsModel` | Combined Gilbert + TMS linewidth with OOP suppression guard | Reference (all lanes) | `tms_presets_oop_suppression_and_fit_separation_pass` | verified |
| `eq-thiele-eom` | `crates/fullmag-analytical-models/src/models/textures/thiele_vortex_gyration.rs` | `thiele_gyrocoupling_z` | Exact topological gyrovector axial component $G_z$ | Reference (all lanes) | `thiele_presets_thin_disk_asymptote_and_ode_residual_pass` | verified |
| `eq-guslienko-two-vortex` | `crates/fullmag-analytical-models/src/models/textures/thiele_vortex_gyration.rs` | `guslienko_two_vortex_integral` | Exact finite-aspect-ratio two-vortex magnetostatic integral $F_{\mathrm{TV}}(\beta)$ | Reference (all lanes) | `thiele_presets_thin_disk_asymptote_and_ode_residual_pass` | verified |
| `eq-guslienko-two-vortex` (stiffness) | `crates/fullmag-analytical-models/src/models/textures/thiele_vortex_gyration.rs` | `guslienko_two_vortex_stiffness_n_per_m` | Guslienko two-vortex confining stiffness $\kappa_{\mathrm{TV}}(\beta)$ | Reference (all lanes) | `thiele_presets_thin_disk_asymptote_and_ode_residual_pass` | verified |
| `eq-thiele-massive-roots` | `crates/fullmag-analytical-models/src/models/textures/thiele_vortex_gyration.rs` | `ThieleVortexGyrationModel` | Exact massless & massive Thiele gyrotropic frequency & core orbit model | Reference (all lanes) | `thiele_presets_thin_disk_asymptote_and_ode_residual_pass` | verified |
