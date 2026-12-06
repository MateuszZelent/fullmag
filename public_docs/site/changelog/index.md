---
title: Documentation changelog
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: git-history
orphan: true
---

(public-docs-documentation-changelog)=
# Documentation changelog

The **Last changes** date above refers to this page’s own source file. Check **Latest repository change** in the GitHub tab for the latest commit included in this published build.

```{versionadded} development
This public page and the accompanying Sphinx version-change index were added to make documentation evolution directly inspectable.
```

```{versionchanged} development
The changelog now exposes separate Documentation and GitHub / code tabs, each with its own latest-change timestamp and history. The version-change report is published at the directory entry point and retains the full generated report at `changes.html`.
```

```{versionchanged} development
The 5 October 2026 documentation update corrected the getting-started, Control Room, installation, and architecture guides against the current implementation. The Documentation tab links the exact commit and changed pages.
```

```{versionchanged} development
The November 2026 documentation synchronization updated the getting-started, architecture, Control Room, physics, numerical-methods, Python API, and validation references against commit `752450f8d2` and added the dedicated {ref}`Computational Optimizations and Hardware Acceleration <numerical-methods-performance>` subtree covering FDM/FEM CPU and CUDA acceleration, preflight budgets, and verified A/B parity evidence.
```

```{versionchanged} development
The December 2026 magnetoelastic & material-classes update documented the v2 bidirectional magnetoelastic physics and solver qualification (**PR #631**, **PR #636** — `G1`–`G8` 91/91, 4-rank MPI `G8`, and pure-phonon `elastic_only` 6/6 on RTX 4080 SUPER) alongside first-class `ferromagnet`, `magnetoelastic`, and `elastic_solid` material classes, the verified 10-material SI catalog (`fm.materials`), `fm.MagnetoelasticMaterial`, upgraded v1+v2 `fm.ElasticMaterial`, `fm.NonMagneticSolid`, Control Room Material Library & elastic solid authoring, and physics-grouped viewport defaults (**PR #639**).
```

```{versionchanged} development
Control Room (`MaterialLibraryDialog` and `ObjectMaterialInspectorPanel`), OpenAPI v2, the SQLite v2 Material Library, and Python catalog round-trip (`to_catalog_properties` / `from_catalog_properties`) now support all seven elastic crystal symmetries (`isotropic`, `cubic`, `hexagonal`, `trigonal_3m`, `tetragonal_4mmm`, `orthorhombic`, and 21-constant `anisotropic` `voigt_21` via `Voigt21MatrixEditor`), $SO(3)$ crystal orientations (`crystal_rotation_so3` via `CrystalOrientationEditor` with Miller-index `(x, z)` construction and live orthogonality/determinant checks), and all five v2 mechanical damping models (`none`, `mass_proportional`, `kelvin_voigt` direct Voigt-21 or Akhiezer `from_fQ`, `rayleigh` with `from_Q_window`, and `combined` via `MechanicalDampingEditor`), backed by exact $6\times 6$ FP64 Cholesky Born positive-definiteness and cyclic Jacobi viscosity PSD validation across Rust, Python, and TypeScript.
```

```{versionchanged} development
The v2.1 coupled FEM HBAR `FrequencyResponse` qualification closed the remaining `G6` FEM CPU (`oneMKL PARDISO mtype=13`) and FEM GPU (`cuDSS CUDSS_C_64F`) cells on RTX 4080 SUPER (`f_peak = 1.1343 GHz` vs Mason `0.000%`, `28.1×` peak/off-resonance, CPU↔GPU `3.40e-11`, `max_block_residual = 2.98e-13`, `NPIVOTS = 0`; Gate `G6` 7/7 and Task 13 6/6 PASS).
```

```{versionchanged} development
**2026-12-04 — v2.1 Magnetoelastic Physics Release (`G9`–`G11` across all four execution lanes):** Lifted all three remaining v2.1 mechanics gates in `FP64` across `FDM CPU`, `FDM GPU`, `FEM CPU`, and `FEM GPU` on RTX 4080 SUPER (build `s3de96f6f97f5`, single-OpenMP `libgomp.so.1` only): (1) **Barnett gyromagnetic & Einstein–de Haas coupling** (`include_barnett_field=True` / `include_barnett_gyromagnetic=True`) via rotationally invariant inertial-frame Gilbert dissipation and reciprocal antisymmetric stress, with new `"omega_lat_dot"` and `"sigma_edh"` snapshots (`G9` 20/20 PASS); (2) **Nanson surface-tilt shape-anisotropy rotation** (`include_shape_rotation=True`, `shape_normal=(nx, ny, nz)`) preserving exact variational adjoint consistency (`< 5.57e-10`), Goldstone zero mode, and Xu *et al.* chiral SAW rectification (`32 dB`, `G10` 24/24 PASS); and (3) **near-incompressible mixed $u$–$p$ elasticity for $\nu_{\mathrm{eff}} \ge 0.499$** via automatic FEM Taylor–Hood `P2/P1` (`oneMKL PARDISO mtype=-2`, `MUMPS SYM=2`, `cuDSS` symmetric indefinite) and staggered FDM mixed $u$–$p$ (`AL-Uzawa`, `PARDISO mtype=-2`, `cuDSS`), with native `"pressure"` snapshots (`G11` 30/30 PASS across $\nu \in \{0.499, 0.4999, 0.49999\}$), alongside 100% `G1`–`G8` + `Task05` + `Task15b` regression verification.
```

```{versionchanged} development
**2026-12-04 — Track A Control Room v2.1 Authoring & Worked Examples (`G9`–`G11`):** Control Room now exposes interactive v2.1 magnetoelastic controls (`include_barnett_gyromagnetic`, `include_shape_rotation`, and `ShapeNormalVectorEditor` for `shape_normal` with live normalization, zero-vector validation, and `PlaneStress2D` hint across `MagnetoelasticModuleCard` and `ObjectMaterialInspectorPanel`), automatic near-incompressible Taylor–Hood `P2/P1` / mixed $u$–$p$ status (`IncompressibleMechanicsStatusBadge` & `computeEffectiveVoigtPoissonRatio` for $\nu_{\mathrm{eff}} \ge 0.499$, plus stage `mechanics` preservation in `StudyStageAuthoringModel.ts`), v2.1 visualization quantities (`pressure`, `omega_lat_dot`, `sigma_edh` in `quantityIds.ts` and `planarQuantitySymbol.tsx`), and full authoring for all 8 `mechanical_bcs` and all 3 `acoustic_drives` IR variants via `MechanicalBoundaryConditionsInspectorPanel`, `MechanicalBoundaryConditionInspectorPanel`, `AcousticDrivesInspectorPanel`, `AcousticDriveInspectorPanel`, and the **Physics → Mechanics & Acoustics** ribbon group (`physics-mechanics`). Public documentation also adds the worked v2.1 examples page {doc}`/examples/magnetoelastic/v21-advanced-physics/index` with executable `fm.study(...)` studies and RTX 4080 SUPER qualification figures for `G9`–`G11`.
```

```{versionchanged} development
**2026-12-05 — v2.2 Track B1 Coupled Piezoelectricity & SAW-FMR Release (`G12` across all four execution lanes):** Added self-consistent 2D/3D quasi-electrostatic piezoelectricity ($\nabla\cdot\mathbf{D} = \rho_{\mathrm{free}}$, $\mathbf{T} = \mathbf{C}^E\boldsymbol{\varepsilon} - \mathbf{e}^{\mathsf{T}}\mathbf{E}$, $\mathbf{D} = \mathbf{e}\boldsymbol{\varepsilon} + \boldsymbol{\epsilon}^S\mathbf{E}$) across the Python DSL (`fm.Piezoelectricity`, `fm.PiezoelectricMaterial` with 5 verified SI presets `YZ-LiNbO3`, `128YX-LiNbO3`, `YX-LiTaO3`, `AlN`, `ZnO`, and `body.electric_bc.*` for `open_circuit`, `grounded`, `dirichlet`, `floating_electrode`, `idt_voltage`), `ProblemIR`, planner, OpenAPI v2, append-only C ABI, and all four `FP64` execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`), exporting `"phi_e"`, `"e_field"`, `"d_field"` fields and `E_elec`, `H_piezo`, `gauss_residual_norm` scalars. Clean-tree RTX 4080 SUPER qualification (`62d79fda4f45` / `0fa4ee01e14c`, single-OpenMP `libgomp.so.1` 3/3) passed **Gate `G12` 87/87** (95 Zarr archives: 1D `AlN`/`ZnO` `< 1.17e-14`, 5-preset 8×8 Stroh SAW `0.093%`–`0.183%` & vacuum DtN `0.120%`, IDT FRF, lossless Hann-burst enthalpy, TX↔RX reciprocity, `Ni/YZ-LiNbO3` SAW-FMR anticrossing `71.43 MHz` vs `70.81 MHz` oracle & `16.0×` IDT-driven FMR, CPU↔GPU parity `1.33e-10` FDM / `2.80e-13` FEM) plus **Gate `G1` 28/28** zero-regression verification.
```

```{versionchanged} development
**2026-12-05 — v2.2 Track B2 Advanced Mechanics Release (`G13` across all four execution lanes):** Lifted all three remaining v2.2 mechanics gates in `FP64` across Python DSL, `ProblemIR`, planner, OpenAPI v2, append-only C ABI, and all four execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) on RTX 4080 SUPER (clean-tree `b60a91d142c5` / `ddc51af11ce8`, single-OpenMP `libgomp.so.1` 3/3, **Gate `G13` 47/47 PASS**, 107 Zarr archives): (1) **FEM Taylor–Hood `P2/P1` coupled spectral `Eigenmodes` & `FrequencyResponse`** (`oneMKL PARDISO mtype=13`/SLEPc + `cuDSS CUDSS_C_64F`/Block-Ritz; `A0=0.001%`, `SH0/S0=0.000%`, KK power `8.05e-16`/`8.28e-16`, CPU↔GPU `3.21e-14`/`2.13e-12`); (2) **compliant Schoenberg linear-slip acoustic interfaces** (`fm.SchoenbergInterface`, `study.mechanical_interfaces`, SPD $K_{\mathrm{if}}$ & PSD $D_{\mathrm{if}}$; static jump `1.13e-15`–`5.65e-13`, spectral $R/T$ unitarity `1.49e-14`/`1.34e-13`, Floquet `0.009%`, thin-layer $h\to 0$ $\mathcal{O}(h)$, FEM lossless TD drift `3.29e-15`/`3.89e-15`); and (3) **finite-strain Green–Lagrange nonlinear elasticity** (`kinematics="green_lagrange"`, Total-Lagrangian `svk` & `neo_hookean`, consistent Newton–Raphson tangent, `"gl_strain"`, `"pk2_stress"`, `"pk1_stress"`, fail-closed $J\le 0$; exact $SO(3)$ objectivity `3.89e-16`–`8.88e-16`, uniaxial finite stretch `1.77e-13`, 4-lane parity `2.63e-14`, lossless nonlinear TD parity `1.17e-15`/`2.44e-15`, 12/12 fail-closed negative gates).
```

```{versionchanged} development
**2026-12-05 — Track C1 + C2 GPU Rig Hardening (Issue #584) & Clean-Tree Global Qualification Audit:** Closed Issue #584 (**PR #660**) with deterministic 1-thread Gmsh, CUDA-Graph batched HYPRE PCG/AMG (`4.75×` speedup, `17.7×` / `-94.3%` PCIe RX reduction via NVML TX/RX probe), and `cuDSS 0.8` deterministic mode — re-verified clean-tree (`67bbb7cba`, RTX 4080 SUPER) as **100% bitwise identical** across 110 steps at `hmax = 4 nm` (`verify_cudss_determinism.py`: `passed = true`, `max_abs_diff = 0.0`, plus new unit test suite). Fixed three `FM-RELAX-017` harness defects (`args.lane`, nested `artifacts/` resolution, internal run-receipt filtering; 39/39 unit tests PASS) and recorded clean-tree (`2e2c150e8`) RTX 4080 SUPER verification across **NIST µMAG SP4 FEM** coarse baseline `projected_gradient_bb` relaxation (CPU `79` steps & GPU `89` steps / `8.1 s` / `cuDSS` `321 ms`, `E_total = 6.2307e-19 J` PASS), **`frozen_spins.v1`** native suites (`fdm-cpu` 14/14, `fdm-multilayer` 30/30, `cross-discretization` 6/6, `fdm-cuda` parity `1.11e-16` & `fem-gpu` hot-rebuild PASS; release status remains `UNQUALIFIED` pending browser/million-site P16 closure), and **`FM-RELAX-017`** (remains truthfully `BLOCKED` on canonical workload defects documented in {doc}`/validation/qualification-status`).
```

```{versionchanged} development
**2026-12-05 — v2.2 Control Room UI Capstone & Worked Examples (`G12`–`G13`):** Control Room now exposes full interactive v2.2 authoring across 179 routes: (1) **finite-strain Green–Lagrange elasticity** (`kinematics` and `constitutive_model` with fail-closed `validateFiniteStrainElasticityCompatibility` & `FINITE_STRAIN_SPECTRAL_COMPATIBILITY_NOTE` in `ElasticityModuleCard` and `ObjectMaterialInspectorPanel`), (2) **coupled piezoelectricity** (`PiezoelectricModuleCard` & `piezoelectricPresets.ts` with 5 verified SI presets `YZ-LiNbO3`, `128YX-LiNbO3`, `YX-LiTaO3`, `AlN`, `ZnO`, editable $3\times 6$ `e_voigt_c_per_m2`, 6-entry `epsilon_s_upper_f_per_m` with $\epsilon_r$/$\mathrm{F\,m^{-1}}$ toggle and live Sylvester SPD check `analyzePermittivitySpd`), (3) **all 5 `electric_bcs` variants** (`ElectricBoundaryConditionsInspectorPanel` / `ElectricBoundaryConditionInspectorPanel`, `model:physics:electric-bcs`, ribbon `physics-add-electric-bc` / `ribbon.physics.create-electric-bc`) and **compliant Schoenberg linear-slip `mechanical_interfaces`** (`MechanicalInterfacesInspectorPanel` / `MechanicalInterfaceInspectorPanel`, `model:physics:mechanical-interfaces`, ribbon `physics-add-mechanical-interface` / `ribbon.physics.create-mechanical-interface`), and (4) **v2.2 visualization quantities** (`phi_e`, `e_field`, `d_field`, `gl_strain`, `pk2_stress`, `pk1_stress` in `quantityIds.ts` and `planarQuantitySymbol.tsx`). Public documentation adds the worked v2.2 examples page {doc}`/examples/magnetoelastic/v22-piezo-nonlinear/index` with executable stage-first `fm.study(...)` studies and four 300-DPI RTX 4080 SUPER qualification figures for `G12` and `G13.1`–`G13.3`.
```

```{versionchanged} development
**2026-12-06 — Universal Four-Lane Relaxation Matrix `FM-RELAX-017` `QUALIFIED` (16/16 Legal Cells on RTX 4080 SUPER):** Closed the universal four-lane relaxation production matrix gate (**`FM-RELAX-017`**) to **`QUALIFIED`** across all **16/16 legal cells** (`fdm_cpu_reference` 3/3, `fdm_gpu_production` 6/6 `FP64`+`FP32`, `fem_cpu_public` 4/4 incl. `tangent_plane_implicit`, `fem_gpu_public` 3/3) plus **4/4 explicit `not_applicable` TPI cells** on a clean-tree RTX 4080 SUPER (`sm_89`) build (`bacb2046c210`, manifest `checksum_sha256 = a5c47e34f7b8815ed3590dcb5cda78f54fd88b7016b20400a34296ffa79d741d`, single-OpenMP `libgomp.so.1` 3/3 PASS) with zero tolerance relaxations. Key solver and qualification fixes: (1) new device-resident single-layer CUDA `native_cuda_nonlinear_cg` (zero hot-loop H2D/D2H transfers); (2) two-stage FP32 Armijo backtracking (`1 - cos(theta)` tangent-slope check) for `projected_gradient_bb` and `nonlinear_cg`; (3) FEM GPU NCG RK scratch allocation, FEM CPU Poisson HYPRE `TwoNorm` residual-replacement restart, and normalized `1e-11` FEM CPU/GPU `exchange_mass` preconditioner parity; (4) CUDA LLG `energy_minimizer_realization` provenance; and (5) FEM tetrahedral lumped-volume weighting and `active_node_mask` airbox validation in `verify_relaxation_independent_oracle.py`. Verified CPU↔GPU parity across all 9 GPU cells: `FP64` $\Delta E_{\mathrm{rel}} \le 1.56\times 10^{-14}$ ($\Delta m \le 1.81\times 10^{-14}$), `FP32` $\Delta E_{\mathrm{rel}} \le 7.08\times 10^{-8}$ ($\Delta m \le 1.72\times 10^{-7}$).
```

```{versionchanged} development
**2026-12-06 — `frozen_spins.v1` Clean-Tree Native Re-Verification & 89× AoS Rayon Small-Grid Fix:** Chunked FDM CPU AoS Rayon hot loops (`fields.rs`, `exchange.rs`, `zeeman.rs`, `anisotropy.rs`, `integrators.rs`, and `vector.rs` `max_norm`/`max_cross_norm`) by `4096` cells matching `SoA`, cutting `fullmag-bench frozen-spins-performance` `partial_mask` wall time at `4 096` sites from `133.0 ms` (`87×` overhead) to **`1.49 ms`** (**`1.02×`** vs `no_mask`, **`0`** steady-state allocations) and at `1 000 000` sites from `1 168 ms` to **`724 ms`** (**`1.58×`** vs `no_mask`). Re-verified all five native `frozen_spins.v1` evidence suites on one clean-tree RTX 4080 SUPER snapshot (`1b6503b28abd`): `fdm-cpu` scientific (`14/14` + ABM3), `fdm-multilayer` (`30/30`), `cross-discretization` (`6/6`), `fdm-cuda` single-grid (`FP64`+`FP32`, `max_abs_component_diff = 1.110e-16`), and `fem-gpu` (`MFEM 4.10` / `Hypre 3.1.0` / `CUDA 12.6`, `0` hot-loop transfers); release `qualification_status` remains fail-closed `UNQUALIFIED` pending owner approval of `frozen_spins_performance_thresholds.v1.json` (`48`-thread host policy), clean-tree browser WebGL receipts, and unified 60-case P16 release receipts.
```

```{versionchanged} development
**2026-12-06 — Clean-Tree NIST µMAG SP4 FEM GPU (`coarse/baseline`, `1 ns`) & FEM/FDM SP5 Diagnostic Receipts:** Recorded clean-tree RTX 4080 SUPER (`sm_89`, `1b6503b28abd`, `FP64`, `lossy_fallback_used = false`, `provenance_errors = []`) time-domain evidence on {doc}`/validation/mumag-standard-problems` and {doc}`/validation/qualification-status`: (1) **NIST µMAG SP4 FEM GPU (`coarse` $3.0\;\mathrm{nm}$ / `baseline` airbox, `mumax3_sp4_v1`)** passed both S-state relaxations (`projected_gradient_bb` & `nonlinear_cg`, $E = 6.230721 \times 10^{-19}\;\mathrm{J}$, NIST OOMMF midplane correlation **`0.999918`**), **Field 1 (`case-a`, $1\;\mathrm{ns}$)** crossing **`138.185 ps`** inside NIST `[137.969, 139.897] ps`, envelope (`norm_rms <= 0.532`, `norm_p99 <= 1.417`), and zero-crossing spatial map correlation **`0.999855`**, plus **Field 2 (`case-b`, $1\;\mathrm{ns}$)** spatial map correlation **`0.998315`**, while honestly keeping full 3-mesh/2-airbox CPU+GPU `5 ns` SP4 qualification `unvalidated` / `partial` (`coarse` `case-b` crossing `136.095 ps` leads NIST `[136.220, 138.239] ps` by `0.125 ps`); and (2) **SP5 ($1\;\mathrm{ns}$ CIP Zhang–Li)** completed a clean-tree **`fem_native_gpu`** diagnostic (`761 825` steps, $h_{\max} = 8\;\mathrm{nm}$, $E_{\mathrm{total}} = 3.57684 \times 10^{-18}\;\mathrm{J}$, $E_{\mathrm{ex}}$ within `0.83%` of FDM with `-27.4%` core demag deficit) alongside clean-tree fixed-step FDM SP5 CPU↔GPU `FP64` parity (`avg_m_l2_difference = 3.56e-14`, $\lvert\Delta E_{\mathrm{total}}\rvert = 5.32 \times 10^{-32}\;\mathrm{J}$), while also clearing the stale `FM-RELAX-017 BLOCKED` bullet from *Not yet qualified*.
```

```{versionchanged} development
**2026-12-06 — Wave 4 D-07 FDM GPU Multilayer CUDA FP64 Parity, Contract Fixes & MTJ Milestones 3.1–3.2 Synchronization:** Fixed `tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario_l3_cuda_v2_small.py` (exact integer-multiple universe `(39.0625, 23.4375, 36) nm` and strict `FULLMAG_FDM_EXECUTION` device wiring) and verified clean-tree RTX 4080 SUPER **D-07 `cuda-fp64`** parity via `scripts/verify_fdm_multilayer_cuda_parity.py` (**`status = "qualified"`**, `cuda_native_multilayer_demag_v2` / `cuFFT`, `0` warm H2D/D2H transfers, `max_abs_apm = 1.91e-7 A/m` vs `2.66e-3 A/m` gate; `cuda-fp32` multilayer remains fail-closed at strict grid-certificate admission). Updated contract assertions in `test_managed_cuda_recipe.py` (`fft_backend="auto"`) and `comsol_nonzero_k_dispersion/test_contract.py` (`parallel_execution`; **25/25 PASS**), synchronized **PR #670** MTJ Milestone 3.1 (`mtj.tier2_valet_fert_transport.m3_1.v1`, `mtj.tunnel_barrier.volumetric_ref.fem_m3_1.v1`, `mtj.external_circuit.solved_antenna_drive.m3_1.v1`) and **PR #674** Milestone 3.2 (`mtj.voronoi_granular_and_vortex_energy.m3_2.v1`) capability rows into {doc}`/validation/qualification-status`, and merged Dependabot **PR #664** (`minimatch 11.0.9 -> 11.0.10`).
```

FullMag exposes two complementary change records:

1. **Documentation history** below is generated from the repository's first-parent Git history and
   lists commits that changed the public Sphinx source, documentation workflow, source contracts,
   or public API documentation tests.
2. **Sphinx version changes** aggregate explicit `versionadded`, `versionchanged`, `deprecated`,
   and `versionremoved` directives for the current documentation version.

The Git-backed list answers “what changed in the documentation and when?”. The Sphinx index answers
“which user-visible contracts were added, changed, deprecated, or removed?”. Neither replaces
release notes for solver binaries or scientific qualification receipts.

<div class="fm-changelog-page-links">
  <a class="fm-changelog-page-link" href="../version-changes/index.html">Open Sphinx version-change report</a>
</div>

## Two change histories

**Documentation** shows commits that affect the public Sphinx sources and documentation checks. **GitHub / all changes** shows the latest 40 entries from the repository’s first-parent history, including merge commits, documentation-only and code-only changes, without filtering by path. Open **Full history on GitHub** for older entries or individual commits inside a merged pull request.

```{documentation-changelog-tabs}
:documentation-limit: 80
:code-limit: 40
:show-paths:
```
