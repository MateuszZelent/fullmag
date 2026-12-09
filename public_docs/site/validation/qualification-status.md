---
title: Qualification Status
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: "Frozen-spins qualification contract and evidence gates"
---

(public-docs-validation-qualification-status)=
# Qualification Status

Qualification in FullMag is per workload, per execution lane, and strictly evidence-backed. One
validated feature or one targeted A/B verification campaign never promotes an unrelated workload,
precision mode, or backend lane.

## Qualification governance

FullMag enforces a fail-closed qualification policy across all four execution lanes (`FDM CPU`,
`FDM GPU`, `FEM CPU`, `FEM GPU`):

- **Source presence, compilation, skipped tests, and superseded historical snapshots never promote
  a lane.** In particular, the superseded July 2026 relaxation snapshot is retired and is not valid
  evidence for current production promotion.
- **Universal matrix gates vs per-feature A/B verification:** The universal four-lane relaxation
  production matrix gate (**`FM-RELAX-017`**, covering **16/16 legal cells** across
  `FDM/FEM × CPU/GPU × FP64/FP32 × {llg_overdamped, projected_gradient_bb, nonlinear_cg, tangent_plane_implicit}`
  plus **4/4 explicit `not_applicable` TPI cells**) is **`QUALIFIED`** on a **December 2026 clean-tree
  RTX 4080 SUPER (`sm_89`)** build (`bacb2046c210`, `source_tree_sha256 = e9e03d79b063...`,
  manifest `checksum_sha256 = a5c47e34f7b8815ed3590dcb5cda78f54fd88b7016b20400a34296ffa79d741d`,
  single-OpenMP `libgomp.so.1` 3/3 PASS). All four official lanes (`fdm_cpu_reference` 3/3,
  `fdm_gpu_production` 6/6 FP64+FP32, `fem_cpu_public` 4/4 incl. `tangent_plane_implicit`,
  `fem_gpu_public` 3/3) passed independent-oracle verification (including exact FEM tetrahedral
  lumped-volume weighting and `active_node_mask` airbox checks), three-level mesh refinement,
  five-run repeatability (`0.0` spread), zero silent fallback, and strict CPU↔GPU parity
  (`FP64` $\Delta E_{\mathrm{rel}} \le 1.56\times 10^{-14}$, $\Delta m \le 1.81\times 10^{-14}$;
  `FP32` $\Delta E_{\mathrm{rel}} \le 7.08\times 10^{-8}$, $\Delta m \le 1.72\times 10^{-7}$),
  backed by the new device-resident single-layer CUDA `native_cuda_nonlinear_cg` realization
  (zero hot-loop H2D/D2H transfers), two-stage FP32 Armijo backtracking, and unified `1e-11`
  FEM CPU/GPU exchange-mass preconditioning.
  Targeted November–December 2026 A/B parity, GPU rig, and performance verifications (PRs `#539`,
  `#558`, `#561`, `#562`, `#564`, `#567`, `#577`, `#578`, `#660`) qualify only their explicitly
  tested workloads and device contracts as summarized below.
- **No silent fallback:** Unsupported heterogeneous CUDA payloads, unsupported adaptive/tableau
  combinations, over-budget forced `cuDSS` requests, and unavailable explicit GPU requests fail
  closed at capability or preflight checks rather than substituting CPU execution, Heun, another
  minimizer, or a looser physical model.

Status labels used in the matrix below:

| Label | Meaning |
|---|---|
| `validated` / `qualified` | Executed runtime/device gate plus recorded source-bound receipt passed acceptance tolerances for the named workload |
| `production_executable` | Executable on the intended production lane (separate from broader scientific `validated` status) |
| `partial_production_executable` | Executable and verified only for the explicitly bounded production workload tuple |
| `reference_executable` | Executable on the reference lane used for correctness oracles and comparison |
| `development_executable` | Executable in development/explicitly scoped modes; pending universal clean-tree matrix receipts |
| `implemented` / `source_visible` | Source, planner, or contract tests exist; managed end-to-end runtime qualification remains open |
| `semantic_only` / `unsupported` | Canonical schema only or explicitly rejected fail-closed |

## Four-lane qualification matrix

Synchronized against the repository capability register and November 2026 executed device
verifications (RTX 4080 SUPER SM 8.9 and RTX 5050, `FP64` unless stated). See
{ref}`numerical-methods-performance` and {doc}`cpu-gpu-parity` for full measured numbers.

### Relaxation and time integration

| Capability / workload | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Qualification boundary & Nov 2026 evidence |
|---|---|---|---|---|---|
| `llg_overdamped` relaxation | `qualified` (`reference_executable`) | `qualified` (`FP64` & `FP32`) | `qualified` | `qualified` | **Dec 2026 clean-tree `FM-RELAX-017 QUALIFIED` (`bacb2046c210`, manifest `a5c47e34f7b8`, RTX 4080 SUPER):** all 5 legal cells (`FDM CPU/GPU FP64+FP32`, `FEM CPU/GPU FP64`) passed independent oracle, 3-level refinement, repeatability, and CPU↔GPU parity (`FDM FP64` $\Delta E_{\mathrm{rel}} \le 4.14\times 10^{-16}$, `FDM FP32` $\le 7.08\times 10^{-8}$, `FEM FP64` $\le 8.38\times 10^{-16}$); see {doc}`../numerical-methods/relaxation/index` |
| `projected_gradient_bb` relaxation | `qualified` (`reference_executable`) | `qualified` (`FP64` & `FP32`) | `qualified` | `qualified` | **Dec 2026 clean-tree `FM-RELAX-017 QUALIFIED` (`bacb2046c210`, manifest `a5c47e34f7b8`):** all 5 legal cells passed (`FDM FP64` $\Delta E_{\mathrm{rel}} \le 1.56\times 10^{-14}$ / $\Delta m \le 5.00\times 10^{-16}$, `FDM FP32` $\le 7.54\times 10^{-9}$, `FEM FP64` $\le 8.38\times 10^{-16}$ / $\Delta m \le 7.77\times 10^{-16}$). Prior Nov–Dec 2026 A/B PASS: PR #561 `native_cuda_pgbb` (`0` hot-loop transfers, `5.84×–9.65×`), PR #578 GPU `bb_exchange_mass` default (`6.18×–10.52×` fewer steps, `2.82×–6.11×`), PR #577 `pure_prism_p2` (`-0.43%` vs FDM), and SP4 FEM coarse baseline (`mumax3_sp4_v1`, `E = 6.2307e-19 J`) |
| `nonlinear_cg` relaxation | `qualified` (`reference_executable`) | `qualified` (`FP64` & `FP32`, `native_cuda_nonlinear_cg`) | `qualified` | `qualified` | **Dec 2026 clean-tree `FM-RELAX-017 QUALIFIED` (`bacb2046c210`, manifest `a5c47e34f7b8`):** all 5 legal cells passed with new device-resident single-layer `native_cuda_nonlinear_cg` (`0` hot-loop H2D/D2H transfers): `FDM FP64` $\Delta E_{\mathrm{rel}} \le 7.78\times 10^{-15}$, `FDM FP32` $\le 8.21\times 10^{-9}$, `FEM FP64` $\Delta E_{\mathrm{rel}} = 0.0$ / $\Delta m \le 8.88\times 10^{-16}$; FEM demag requires `rtol <= 1e-12` |
| `tangent_plane_implicit` relaxation | `not_applicable` (`unsupported`) | `not_applicable` (`unsupported`) | `qualified` (`extended` only) | `not_applicable` (`unsupported`) | **Dec 2026 clean-tree `FM-RELAX-017 QUALIFIED` (`bacb2046c210`, manifest `a5c47e34f7b8`):** `fem_cpu_public` `FP64` cell qualified with zero fallback across all 3 mesh levels; fail-closed in `strict` mode and on GPU/FDM (`4/4` explicit `not_applicable`) |
| Single-grid LLG precision policies (`full_double` & `single_storage_fp64_reduction`) | `implemented` | `physics_validated` (exact workloads) | `implemented` | `implemented` | Source-bound CUDA single-grid receipt (Heun/RK4/RK23/DP45/ABM3 + Newell thin-film/periodic oracles) + **PR #561** D2Z/Z2D & R2C/C2R cuFFT A/B (`34` cases, FP64 rel. $\Delta E \le 2.63\times 10^{-14}$). FP32 PBC, boundary-correction, thermal, heterogeneous, and multilayer fail closed |
| Fixed-step `abm3` (`time_integrator.abm3.fixed.v1`) | `reference_executable` | `unsupported` | `source_visible` | `unsupported` | Single-grid CPU FP64 with exact checkpoint/resume; adaptive ABM3 and GPU fail closed |
| FEM GPU core demag (`Poisson` / `FEM-BEM` / `PBC`) & explicit RK FSAL/predictor | `unsupported` | `unsupported` | `production_executable` (reference oracles) | `production_executable` (Nov–Dec 2026 A/B PASS) | **PR #550 / #564:** `gpu_strategy` (`"auto"`, `"cg_amg"`, `"cudss"`), `19.1×–218.4×` open Poisson, `26.8×–35.5×` PBC 1D/2D, `34.6×` GPU FEM/BEM (`4.88e-14` vs CPU), fail-closed VRAM cap. **PR #578 Track 2:** short-range GPU kernels `1.80×` E2E RK4 (`< 2e-15` parity). **PR #660 (Issue #584) + Dec 2026 clean-tree (`67bbb7cba`):** CUDA-Graph batched HYPRE PCG/AMG (`4.75×` speedup, `17.7×` / `-94.3%` PCIe RX reduction via NVML probe), deterministic 1-thread Gmsh, and `cuDSS 0.8` deterministic mode **100% bitwise identical** across 110 steps at `hmax = 4 nm` (`verify_cudss_determinism.py`: `passed = true`, `bitwise_identical = true`, `max_abs_diff = 0.0`, identical SHA-256 `scalars.csv` & `samples.csv`) |
| FEM `pure_prism_p2` & unified CSR GPU DMI | `unsupported` | `unsupported` | `implemented` (CPU MFEM ref) | `implemented` (Nov 2026 A/B PASS) | **PR #577:** `pure_prism_p2` `L=2` Aharoni `-0.60%`, CPU/GPU RK4 $\le 10^{-10}$ & PGBB $\le 10^{-9}$; CSR DMI across 15 configs ($h_{\mathrm{rel}} \le 1.12\times 10^{-15}$, `780×–4,812×` vs CPU) |
| FDM periodic demag (`fdm_periodic_demag_boundary_semantics`) | `reference_executable` | `production_executable` | `unsupported` | `unsupported` | Truncated-images realization on CPU/CUDA; periodic local exchange/DMI with `demag="open"` fails closed |
| FDM multilayer fixed-step explicit RK | `reference_executable` | `implemented` (`cuda-fp64` D-07 Phase E aligned stacks `L=1..8` PASS) | `unsupported` | `unsupported` | **Dec 2026 RTX 4080 SUPER D-07 Phase E `cuda-fp64` receipts (`71f759b059`):** `cuda_native_multilayer_demag_v2` (`cuFFT`, `warm_step_h2d = 0`, `warm_step_d2h = 0`, `pair_accumulation_count = L^2`) **qualified** via `verify_fdm_multilayer_cuda_parity.py --lane cuda-fp64` on checked-in `scenario_l3_cuda_v2_small` (`1.91e-7 A/m`) and aligned `three_d` `identity` stacks `L = 1` (`1.02e-10`), `2` (`1.18e-7`), `3` (`1.86e-7`), `4` (`1.34e-6`), and `8` (`1.04e-4 A/m`, all below `2.30e-3–2.85e-3 A/m` gates). Airbox CPU observation passed (`structural_validation_status = passed`, coupling reciprocity `8.80e-10`); `two_d_stack` GPU (`fdm_cuda_multilayer_two_d_stack_unqualified`), shifted `L = 3` XY-offset GPU (`fdm_cuda_multilayer_push_pull_unqualified` + `fdm_cuda_multilayer_xy_offset_unqualified`), and `cuda-fp32` multilayer (grid-certificate admission & `fdm_cuda_device_resident_multilayer_fp32_not_qualified`) fail closed |

### Spin torques, transport, and Oersted fields

| Capability / workload | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Qualification boundary & Nov 2026 evidence |
|---|---|---|---|---|---|
| `zhang_li.mumax3.v1` / `zhang_li.fullmag.v1` (SP5 & skew-tetra) | `reference_executable` (`validated` SP5 fixed-step) | `production_executable` (`validated` SP5 fixed-step) | `reference_executable` (`zl_central_reference_v1`) | `implemented` (`zl_central_reference_v1`) | FDM qualified only for FP64 fixed-step SP5 vs MuMax3 `DemagAccuracy = 24` ($\le 4.4\times 10^{-5}$, CPU–CUDA $\le 7.5\times 10^{-16}$). **PR #689 (`71f759b059`):** `examples/fem_zhang_li_skew_tetra_runtime.py` migrated to canonical `fm.study(...)` with 10-run CPU+GPU verification (`cpu_gpu_max_abs_diff = 1.55e-15`, `dt` order `2.000`, mesh order `1.807`, reversal dot `< 0`), and `examples/mumax_standard_problem_5_fem.py` upgraded to sliver-free `thin_film` tetrahedral meshing with 3-level `8, 6, 4 nm` $1.0\;\mathrm{ns}$ GPU $h$-refinement (`4 nm` $E_{\mathrm{ex}}$ `+0.024%`, $E_{\mathrm{total}}$ `-1.18%`, `(-mx, -my, mz)` within `0.0035` L2 of FDM; see {doc}`mumag-standard-problems`). Adaptive FDM, `FP32`, and full FEM SP5 qualification remain open |
| `SlonczewskiSTT` (`slonczewski.fullmag.v2` thin-layer homogenized) | `reference_executable` | `production_executable` | `reference_executable` | `reference_executable` | Managed 1-step & 8-step CPU/GPU contracts + **PR #562** bit-identical CUDA fused RK45 STT (`0` separate RHS launches); `interface_flux` remains `semantic_only` |
| `PrescribedSpinOrbitTorque` (`fullmag.v1`) | `reference_executable` | `production_executable` | `reference_executable` | `reference_executable` | **PR #562** bit-identical CUDA fused RK45 SOT (`0` separate RHS launches); never substitutes for direct/inverse SHE |
| M1 Ohmic charge transport (`fdm_gpu_bounded_m1.v1` & FEM Wave 2) | `semantic_only` | `partial_production_executable` | `reference_executable` (Wave 2 MUMPS/HYPRE) | `implemented` (`cuda_cudss_spd` A/B PASS) | **PR #561:** FDM GPU AMG-PCG (`<= 4.32e-14`, `1.46×–7.48×`) & `cuDSS` (`<= 4.12e-13`, `1.36×–8.53×`). **PR #567:** FEM 8-terminal charge `5.82×–8.02×` (`<= 2.04e-12`). General multi-component/convergence remains open |
| M1 steady spin drift-diffusion & direct SHE | `reference_executable` | `implemented` (PR #562 A/B PASS) | `reference_executable` | `implemented` (`cuda_cudss_lu` A/B PASS) | **PR #562:** bit-identical FDM CUDA M1 (`46×` small / `1.8×` medium). **PR #567:** FEM stiff M1/M2 `cuda_cudss_lu` (`4.25×–5.50×`, `<= 4.99e-15` vs MUMPS). General production qualification remains open |
| M2 reciprocal iSHE & AMR/PHE/AHE | `reference_executable` (bounded manufactured) | `semantic_only` | `reference_executable` (`fem_bounded_m2.v1`) | `implemented` (`cuda_cudss_lu` A/B PASS) | Onsager sweeps, heterogeneous/interface nonlinear coupling, and cross-backend parity remain open |
| M3 transient spin drift-diffusion (`coupled_imex_ark2.v1`) | `reference_executable` (`validated` M3 ref) | `semantic_only` | `semantic_only` | `semantic_only` | `just verify-fdm-transient-spin-m3-reference` on single-grid FP64 CPU |
| Oersted fields (legacy cylinder/midpoint & canonical OE-F1 / OE-F2 / OE-T0) | `reference_executable` (legacy) | `production_executable` (legacy) | `production_executable` (legacy) / `implemented` (canonical OE-F1/F2) | `production_executable` (legacy) / `implemented` (OE-F1 hybrid GPU) | **PR #567** native Wave 2 A/B PASS: OE-F2 sparse MUMPS/HYPRE (`68×–105×`, up to `68 921` DOFs), OE-F1 CPU `13.53×` 0-ULP & `GpuHybridFarField` `18.93×` (`5.59e-17`), OE-T0 2-rank MPI bit-exact. **PR #688 (`37bc41e131`):** canonical `fm.OerstedField(..., realization="direct_tetra_quadrature" \| "fem_vector_potential")` wired end-to-end across Python, Rust IR/authoring/OpenAPI v2, planner, and normal FEM runtime (`normal_runtime_dispatches_explicit_oe_f1_direct_tetra_and_oe_f2_vector_potential`, `examples/fem_external_lead_oersted_public.py` & `scripts/validate_fem_external_lead_oersted_runtime.py` PASS); full device-resident GPU OE-F2 remains open |
| MTJ Milestone 1 — Multilayer interfaces, FVM Robin tunnel barrier, DAE & sweeps (`M1.1`–`M1.2`) | `reference_executable` (`physics_validated`) | `production_executable` (`physics_validated`) | `unsupported` (see M2 FEM) | `unsupported` (see M2 FEM) | **Clean-tree `c3c8642eb27c` RTX 3080 (`sm_86`, `FULLMAG_REQUIRE_CUDA_TESTS=1`):** `MTJ-EV-M1-1-SAF-B1` (5/5), `M1-2-TRANSPORT-CIRCUIT` (6/6), `B2-RH` (2/2), `B3-MODES` (3/3), `B4-CHIRALITY` (3/3), `B6-IV-RECTENNA` (4/4) **PASS** with `0` warm transfers and `0` fallback (`just verify-mtj-qualification`) |
| MTJ Milestone 2 — Swept-prism FEM interfaces, broken-$H^1$ Robin, `Full2x2`/`cuDSS` eigenmodes & sweeps (`M2.1`–`M2.2e`) | `unsupported` (see M1 FDM) | `unsupported` (see M1 FDM) | `production_executable` (`physics_validated`) | `production_executable` (`physics_validated`) | **Clean-tree `c3c8642eb27c` RTX 3080 (`sm_86`, `FULLMAG_REQUIRE_CUDA_TESTS=1`):** `MTJ-EV-M2-1-B1-FEM-SAF` (4/4), `M2-1-B3-FEM-EIGEN` (10/10), `M2-2A` (3/3), `M2-2C` (4/4), `M2-2D` (4/4), `M2-2D2` (7/7), `M2-2E-FEM-GPU-PARITY` (6/6) **PASS** (`0` warm transfers, `0` fallback; `FP32` and non-conservative `Relaxation` fail closed) |
| MTJ Milestone 3.1 — Tier-2 Valet–Fert transport (`mtj.tier2_valet_fert_transport.m3_1.v1`) | `reference_executable` (`physics_validated`) | `partial_production_executable` (`physics_validated`) | `partial_production_executable` (`physics_validated`) | `partial_production_executable` (`physics_validated`) | **Clean-tree `c3c8642eb27c` RTX 3080 (`FULLMAG_REQUIRE_CUDA_TESTS=1`):** `MTJ-EV-M3-1C-VALET-FERT-FEM` (4/4) & `MTJ-EV-M3-1D-MULTILAYER-FDM` (4/4) **PASS** (`0` warm H2D/D2H, CPU↔CUDA `<= 1e-10`, FDM↔FEM `< 1%`); `Relaxation` with STT and `FP32` fail closed |
| MTJ Milestone 3.1 — Volumetric MgO reference (`mtj.tunnel_barrier.volumetric_ref.fem_m3_1.v1`) | `unsupported` | `unsupported` | `partial_production_executable` (`physics_validated`) | `partial_production_executable` (`physics_validated`) | **Clean-tree `c3c8642eb27c` RTX 3080 (`FULLMAG_REQUIRE_CUDA_TESTS=1`):** `MTJ-EV-M3-1B-VOLUMETRIC-2B` (4/4) **PASS** (1D flux balance `< 1e-10`, 40 nm `2B` vs `2A` `< 1%`, `cuDSS` GPU parity); opt-in only, FDM/`Relaxation`/`FP32` fail closed |
| MTJ Milestone 3.1 — Solved-antenna circuit drive (`mtj.external_circuit.solved_antenna_drive.m3_1.v1`) | `unsupported` | `unsupported` | `partial_production_executable` (`physics_validated`) | `partial_production_executable` (`physics_validated`) | **Clean-tree `c3c8642eb27c` RTX 3080 (`FULLMAG_REQUIRE_CUDA_TESTS=1`):** `MTJ-EV-M3-1A-SOLVED-ANTENNA` (5/5) **PASS** (`0950` drive into `ExternalCircuit` DAE + tamper/shape fail-closed checks); missing antenna stage and `FP32` fail closed |
| MTJ Milestone 3.2 — Granular Voronoi, Sampled materials & moving-aperture vortex energy (`mtj.voronoi_granular_and_vortex_energy.m3_2.v1`) | `reference_executable` (`physics_validated`) | `production_executable` (`physics_validated`) | `production_executable` (`physics_validated`) | `production_executable` (`physics_validated`) | **Clean-tree `c3c8642eb27c` RTX 3080 (`FULLMAG_REQUIRE_CUDA_TESTS=1`):** `MTJ-EV-M3-2A-VORONOI-FEM` (2/2), `M3-2B-VORONOI-FDM` (3/3), `M3-2C-B5-VORTEX-ENERGY` (4/4) **PASS** across all four `FP64` lanes ($r_{\mathrm{ap}} = 16\;\mathrm{nm}$, `0` silent fallback); `FP32` spatial fields fail closed |
| MTJ Milestone 3.3 — Four-lane thermal Langevin sLLG (`mtj.thermal_sllg_four_lane.m3_3.v1`) | `reference_executable` (`physics_validated`) | `production_executable` (`physics_validated`) | `production_executable` (`physics_validated`) | `production_executable` (`physics_validated`) | **Clean-tree `c3c8642eb27c` RTX 3080 (`FULLMAG_REQUIRE_CUDA_TESTS=1`):** `MTJ-EV-M3-3B-FDM-THERMAL` (3/3) & `MTJ-EV-M3-3C-FOUR-LANE-THERMAL` (3/3) **PASS** (Boltzmann equipartition FDT & B5 `300 K` Voronoi/Prism6 MTJ parity); `FP32`/adaptive thermal and `Relaxation`/`Eigenmodes` fail closed |
| MTJ Milestone 3.4 — Control Room API v2, parameter parity & UI overlays (`mtj.control_room_authoring_and_analysis.m3_4.v1`) | `implemented` (`unvalidated`) | `implemented` (`unvalidated`) | `implemented` (`unvalidated`) | `implemented` (`unvalidated`) | **Clean-tree `c3c8642eb27c` receipts PASS:** `MTJ-EV-M3-4-API-V2` (5/5), `MTJ-EV-M3-4-AUTHORING-PARITY` (5/5 across 4 layers, 0 skipped), and `MTJ-EV-M3-4-CONTROL-ROOM-UI` (22/22 across 6 Vitest suites); live headless Chromium `smoke:mtj-authoring-ui` in CI pending Stage 2 |

### Magnetoelasticity and pure-phonon elastodynamics

Re-qualified in **PR #631** (2026-12-03, `G1`–`G8`), **PR #652** (2026-12-04, `G6` coupled FEM
HBAR `FrequencyResponse`), **v2.1 PR 2** (2026-12-04, `G9`–`G11`, build `s3de96f6f97f5`),
**v2.2 Track B1 PR #661** (2026-12-05, clean-tree `62d79fda4f45` / `0fa4ee01e14c`, `G12`), and
**v2.2 Track B2 PR #662** (2026-12-05, **clean-tree** build `0.1.0-dev.20261205.gb60a91d142c5+9835`,
`source_snapshot_sha256 = ddc51af11ce88c8be2210f56737bc9801788bbf921bf48fbd08d489dc1f9264c`, `G13`)
across **13/13 canonical qualification gates (`G1`–`G13`, 300/300 checks)**, 4-rank MPI `G8`
(`scripts/docker_dev_mpi.py --np 4`), and zero-magnet `elastic_only` (6/6 benchmark groups) in
`FP64` on `NVIDIA GeForce RTX 4080 SUPER` (`sm_89`) with single-OpenMP `libgomp.so.1` linkage
(3/3 binaries PASS, zero `libiomp5.so`, zero `not found`):

| Capability / workload | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Qualification boundary & Dec 2026 (v2.0 + v2.1) evidence |
|---|---|---|---|---|---|
| Mode 1 prescribed strain (`B1`, `B2`) | `validated` | `validated` | `validated` | `validated` | Exact `B1`/`B2` field, engineering-shear halving, and Mode 1 vs. Mode 2 hydrostatic offset (`2.27e-16`) verified in `G1` |
| Bidirectional quasistatic & elastodynamics (`G1`–`G8`) | `validated` | `validated` | `validated` | `validated` | All 7 crystal symmetries, Bond $SO(3)$, hexagonal `B1..B4`, Melcher $\mathcal{O}(\omega^2)$ rotation, 5 damping models, Flauger Ni/Al bilayer `< 8.51e-14` across all 4 lanes (PCG residual-replacement restart + 2-step `cuDSS` GPU refinement), `ABL` / `Lysmer–Kuhlemeyer` / `ADE-CFS-PML` ($R < 10^{-3}$), Langevin FDT (`< 3%`), CPU$\leftrightarrow$GPU parity `< 2.72e-16`, FDM$\leftrightarrow$FEM `3.69e-5` |
| Coupled magnon–polaron spectrum (`G5` native probes) | `validated` | `validated` | `validated` | `validated` | FDM and FEM spectral probes reproduce the YIG 5 GHz 1-TA (`79.6312 MHz`) and 3D doublet (`112.6155 MHz`) gaps within `0.003%` (`0.251%` time-domain FFT) |
| Coupled HBAR `FrequencyResponse` (`G6`) | `validated` (`PARDISO`) | `validated` (`cuDSS`) | `validated` (`PARDISO`) | `validated` (`cuDSS`) | Active FMR-pumped YIG/GGG HBAR sweep reproduced Mason `f_peak = 1.1343 GHz` to `0.000%` across all 4 lanes: FDM (`34.7×` peak/off-resonance, CPU$\leftrightarrow$GPU `1.99e-12`, `NPIVOTS=0`) and conforming Tet4 FEM (`28.1×` peak/off-resonance, CPU$\leftrightarrow$GPU `3.40e-11`, `max_block_residual = 2.98e-13`, `NPIVOTS=0`). FEM GPU Sylvester-inertia check found 9/9 modes (`7.03e-15`, `NPIVOTS=0`) |
| 4-rank MPI coupled FEM (`G8`) | `validated` (column halo) | `not_applicable` | `validated` (`ParMETIS` `ncon=3` + `MUMPS`) | `not_applicable` | `scripts/docker_dev_mpi.py --np 4` exact batch exit `0` with bit-identical terminal energy across 4 ranks (`final_E_total=-7.681120e-20 J`, deterministic 1-thread Gmsh); FDM halo `1.79e-16`, FEM MUMPS signed displacement `4.41e-14` (`np=4` $L_\infty$ `2.50e-14`) |
| Pure-phonon `elastic_only` mode (`0` magnets) | `validated` | `validated` | `validated` | `validated` | Bulk LA/TA (`3.63e-14` FEM), Lamb (`0.004%`–`0.434%`), Rayleigh SAW (`0.013%` `YZ-LiNbO3`), Love (`0.022%`–`0.561%`), Sezawa (`0.026%`–`0.819%`); magnetic terms fail closed |
| Barnett gyromagnetic & Einstein–de Haas (`G9`, `include_barnett_gyromagnetic=True`) | `validated` | `validated` | `validated` | `validated` | **v2.1 `G9` (20/20 PASS, 22 Zarr archives):** $\alpha=0$ lab-frame invariance `0.0` across all 4 lanes; Barnett ODE (`4.06e-14` FDM CPU, `1.72e-14` FDM GPU, `7.29e-10` FEM CPU/GPU; parity `1.67e-15` FDM / `2.99e-12` FEM); Einstein–de Haas $\mathbf{L}_{\mathrm{lat}}+\mathbf{S}_{\mathrm{spin}}$ conservation (`1.42e-6`–`1.57e-6`), rotational Gilbert power balance (`5.67e-6`), quasistatic null ($\le 2.88\times 10^{-16}$), `omega_lat_dot` & `sigma_edh` export; $(k,\omega)$ cross-susceptibility `2.64e-9` (FDM) / `8.61e-16` (FEM CPU) / `6.60e-16` (FEM GPU) + 1D-$z$ Floquet chiral dichroism (`2.57e-8`) |
| Nanson surface-tilt shape rotation & chiral SAW (`G10`, `include_shape_rotation=True`) | `validated` | `validated` | `validated` | `validated` | **v2.1 `G10` (24/24 PASS, 26 Zarr archives):** central-FD variational adjoint `< 5.57e-10` ($\partial E/\partial\mathbf{m}$) & `< 6.56e-13` ($\partial E/\partial\mathbf{u}$) on canonical $\hat{\mathbf{z}}$ and oblique $(1,2,3)/\sqrt{14}$ normals across all 4 lanes (parity `4.29e-15`–`5.94e-15` FDM, `2.80e-13`–`3.46e-13` FEM); HBAR null ($\le 1.72\times 10^{-14}$), pure tilt ($\le 2.90\times 10^{-12}$), Goldstone energy ($\le 4.60\times 10^{-8}$) & spectral cancellation (`3.01e-5`, `23,328×` suppression); Xu *et al.* chiral SAW nonreciprocity `31.99–32.02 dB` (`rel_err = 2.57e-5` FDM, `1.58e-3` FEM; parity `2.85e-10` FDM / `1.04e-10` FEM) |
| Near-incompressible mixed $u$–$p$ & Taylor–Hood `P2/P1` (`G11`, $\nu_{\mathrm{eff}} \ge 0.499$) | `validated` (AL-Uzawa / `PARDISO mtype=-2`) | `validated` (`cuDSS` sym. indef.) | `validated` (`P2/P1` `PARDISO mtype=-2` / `MUMPS`) | `validated` (`P2/P1` `cuDSS` sym. indef.) | **v2.1 `G11` (30/30 PASS, 32 Zarr archives, $\nu \in \{0.499, 0.4999, 0.49999\}$):** FEM `Tet10/P1` quadratic patch `u` `1.79e-14`–`1.82e-12`, `p` `5.19e-16`–`2.68e-12`, residual $\le 5.78\times 10^{-16}$, CPU$\leftrightarrow$GPU $\le 3.93\times 10^{-13}$; FDM staggered $u$–$p$ exact $\mathcal{O}(h^2)$ (`2.002` across all $\nu$), `p` $\le 2.61\times 10^{-12}$; 3D cantilever locking drift `0.0665%` (FDM) / `0.1015%` (FEM); coupled free cube at $\nu=0.4999$ (`4`-lane parity `2.18e-14`, $\|p\|_\infty/\lvert B_{\mathrm{iso}}\rvert \le 6.39\times 10^{-15}$) and lossless dynamics (`8.78e-15` FEM CPU / `1.25e-15` FEM GPU / `3.73e-7` FDM) |
| Coupled 2D/3D piezoelectricity & SAW-FMR (`G12`, `fm.Piezoelectricity` / `fm.PiezoelectricMaterial`) | `validated` (`PARDISO` + GMRES / `zgeev`) | `validated` (`cuDSS` / `cusolverDnXgeev`) | `validated` (`PARDISO` / `MUMPS` / `SLEPc`) | `validated` (`cuDSS` / Block-Ritz) | **v2.2 Track B1 `G12` clean-tree (`0fa4ee01e14c`, 87/87 PASS, 95 Zarr archives):** 1D `AlN`/`ZnO` actuator, open-circuit sensor & floating electrode (`4.44e-16`–`1.17e-14`, Gauss `6.92e-34`–`6.56e-15`); 8×8 Stroh SAW dispersion across all 5 SI presets (`0.093%`–`0.183%`, strict $K^2$ hierarchy, vacuum DtN `0.120%`, parity `8.21e-14` FDM / `5.99e-15` FEM); IDT FRF, lossless Hann-burst enthalpy (`1.63e-16`, FEM GPU drift `4.90e-16`), TX$\leftrightarrow$RX reciprocity (`0.00`–`1.17e-10`), `Ni/YZ-LiNbO3` SAW-FMR gap (`74.03`/`71.43 MHz` vs `70.81 MHz` oracle) & IDT-driven SAW-FMR (`3.3×` FDM / `16.0×` FEM, `B=0` $\le 4.17\times 10^{-21}$, parity `1.33e-10` FDM / `2.80e-13` FEM); 4×6 fail-closed negative gates + `G1` regression (28/28) |
| FEM Taylor–Hood `P2/P1` coupled spectral (`G13.1`, $\nu_{\mathrm{eff}} \ge 0.499$) | `not_applicable` | `not_applicable` | `validated` (`PARDISO mtype=13` / `SLEPc`) | `validated` (`cuDSS CUDSS_C_64F` / Block-Ritz) | **v2.2 Track B2 `G13.1` clean-tree (`ddc51af11ce8`, 7/7 PASS):** free elastomer plate ($\nu=0.4995$, $k_x d=1$): `A0=0.001%`, `SH0/S0=0.000%`, zero spurious pressure modes, residual `1.47e-13` CPU / `7.03e-11` GPU, CPU$\leftrightarrow$GPU **`3.21e-14`** (`Tet4` $\nu=0.485$ blocked, $\nu=0.475$ `+10.6%` locking); coupled YIG/elastomer `FrequencyResponse` vs `Eigenmodes` (`1.40e-8`), Kramers–Kronig power **`8.05e-16` / `8.28e-16`**, CPU$\leftrightarrow$GPU **`2.13e-12`** |
| Compliant Schoenberg linear-slip interfaces (`G13.2`, `fm.SchoenbergInterface`, `K_if`, `D_if`) | `validated` | `validated` | `validated` (split facets) | `validated` (split facets) | **v2.2 Track B2 `G13.2` clean-tree (`ddc51af11ce8`, 22/22 PASS):** static $[\![ u ]\!] = K_{\mathrm{if}}^{-1}t$ & $E_{\mathrm{if}}$ (`1.13e-15`–`5.65e-13`, 4 lanes); spectral $P/S$ $R/T$ unitarity **`1.49e-14`** (FDM) / **`1.34e-13`** (FEM), damped $D_{\mathrm{if}}>0$ (`0.28%`–`0.34%`), parity `1.13e-14`/`3.02e-14`, Floquet `0.009%`; thin-layer $h\to 0$ exact $\mathcal{O}(h)$ halving; lossless TD drift **`3.29e-15`/`3.89e-15`** (FEM) / `5.30e-5` (FDM), parity **`7.67e-15`** FEM |
| Finite-strain Green–Lagrange nonlinear elasticity (`G13.3`, `kinematics="green_lagrange"`, SVK & Neo-Hookean) | `validated` (Total-Lagrangian NR + Verlet/HHT) | `validated` (CUDA NR + Verlet, 0 H2D hot-loop) | `validated` (Total-Lagrangian NR + Gen-$\alpha$/CD) | `validated` (CUDA NR + Gen-$\alpha$/CD) | **v2.2 Track B2 `G13.3` clean-tree (`ddc51af11ce8`, 18/18 PASS):** exact $SO(3)$ objectivity (`3.89e-16`–`8.88e-16`, `90°` `0.00`–`7.41e-16`); uniaxial SVK & Neo-Hookean ($\lambda \in [1.05, 1.30]$, 1D & 3D free lateral): `P33_err = 1.77e-13`, `Psi_err = 2.66e-13`, **4-lane parity `2.63e-14`**; large-amplitude lossless TD (`peak \lvert E\rvert = 0.895 / 0.938`, parity `2.44e-15` FDM / `1.17e-15` FEM); 12/12 fail-closed negative gates incl. $J \le 0$ inversion |

**Remaining fail-closed mechanics boundaries:** `Float32` coupled/spectral/FEM/piezoelectric/finite-strain
mechanics, `Hybrid` coupling, anisotropic Neo-Hookean, Green–Lagrange in linear spectral stages,
element inversion ($J = \det\mathbf{F} \le 0$), `Tet4` at $\nu_{\mathrm{eff}} \ge 0.48$, `PlaneStress2D`
monolayer FDM ($N_z = 1$) with non-in-plane `shape_normal` (`|n0.z| > 1e-12`), FDM `GeometricMg` or
`SpectralZThomasPcg` at $\nu_{\mathrm{eff}} \ge 0.499$, and FEM Taylor–Hood `P2/P1` paired with
explicit `CentralDifference` or SPD `HypreBoomerAMG` fail closed at planning or runtime. See
{doc}`../examples/magnetoelastic/index` and
{doc}`../examples/magnetoelastic/v22-piezo-nonlinear/index` for reproducible scripts and `G12`–`G13`
worked examples.

### Spectral, frequency-domain, and specialized capabilities

| Capability / workload | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Qualification boundary & Nov 2026 evidence |
|---|---|---|---|---|---|
| FEM driven frequency response (`StudyIR::FrequencyResponse`) | `semantic_only` | `semantic_only` | `partial_production_executable` | `partial_production_executable` | **PR #578 Track 3:** GPU `cuDSS` A/B PASS (`151.3×–454×` vs CPU GMRES open-airbox, `2.89×–4.22×` vs GPU GMRES `periodic_airbox_k0`, `rel_l2 <= 5.32e-10`, `0` perturbed pivots, up to `42 907` DOFs). Nonzero-$k$ `demag-k` & Floquet DMI assembly remain open |
| FEM modal eigensolve (`StudyIR::Eigenmodes`) | `semantic_only` | `semantic_only` | `partial_production_executable` (SLEPc/MUMPS `k=0` & Floquet controls PASS) | `partial_production_executable` (open/periodic `k=0` & Floquet `cuDSS` PASS) | **PR #539 / #558:** open-airbox Robin $k=0$ GPU `cuDSS` adapter with guarded Hermitian inertia window certificate, shared `CudssModalShift` memory budget, and native single-$k$ GPU Floquet adapter (`augmented_floquet_cudss_cuda`). **PR #688 (`37bc41e131`):** fixed orphan 0D Gmsh `Circle` center nodes, scale-relative tet filtering, and 3 COMSOL SLEPc OOM/$\mathcal{O}(N^2)$ bottlenecks (`c0` `10.5 GB` peak RAM, `2.7e-15`; `c1` $\Gamma$/BV; `a1` `28 568` nodes). **Dec 2026 clean-tree RTX 4080 SUPER (`3f4b0f6038`, `52b813374b`, `d2568efb5a`, `dc8590c75b`):** runtime `manifest.v1` truthfully advertises `production_cpu`/`production_gpu` modal & dispersion plus `boundary.floquet_modal`; CPU Floquet reuses MUMPS symbolic analysis (`SAME_NONZERO_PATTERN`) with `ICNTL(14)` escalation and `INFOG(12)/2` Sylvester-inertia bisection/pruning; live attested two-container Control Room GPU `cuDSS` E2E passed on Py magnonic-crystal antidot (`1 µm` unit cell, `7 030` local nodes) for both FMR $k=0$ (`28/28` modes + 3D fields in `26.1 s`, `max_res = 1.23e-12`, `k0_poisson_airbox_gpu_augmented_cudss`, `fallback_used = false`, 5-digit CPU↔GPU parity) and 5-$k$ $\Gamma \to Y$ Damon–Eshbach Floquet dispersion (`60/60` modes + 3D Bloch fields in `74.4 s`, `max_res = 9.31e-11`, `floquet_airbox_gpu_augmented_cudss`, `0` hot-loop H2D/D2H, 5-digit $\Gamma$ parity vs FMR), with Control Room Analyze Studio `k=0` FMR / `Dispersion f(k)` plots, 3D Scientific & Presentation shading, and harmonic phase $\varphi$ animation verified live in browser. Full 61-$k$ `a1` COMSOL 8-band validation remains open |
| FEM element-DG0 $M_s$ time evolution | `unsupported` | `unsupported` | `partial_production_executable` | `unsupported` | Validated for CPU FP64 consistent-mass exchange + optional Poisson demag/Zeeman; GPU and direct relaxation fail closed |
| FEM live preview energy density | `unsupported` | `unsupported` | `partial_production_executable` | `partial_production_executable` | Bounded observation semantics only (CPU DG0 + GPU uniform-$M_s$ anisotropy/DMI) |
| Mixed-P1 swept prism / pyramid–tet topology | `unsupported` | `unsupported` | `implemented` | `implemented` | **PR #577:** `layers=2` Chebyshev untangler (`same_side 6 → 0`); managed public-runtime promotion remains separate |
| `RegionalFieldDrive` / `absorbing_boundary` damping layer | `reference_executable` | `unsupported` | `source_visible` / `implemented` | `unsupported` / `implemented` | Heterogeneous cellwise FDM CUDA fields fail closed without CPU fallback |
| `antenna_source_k_spectrum` | `semantic_only` | `semantic_only` | `reference_executable` | `semantic_only` | Full-wave FIT surface gap-port remains research-only CPU script ({doc}`analytical-cases`) |
| `frozen_spins.v1` | `qualified` (`60/60`) | `qualified` (`60/60`, single-grid) | `qualified` (`60/60`) | `qualified` (`60/60`) | **PR #686 (`8cb2493e9f`) — `QUALIFIED` (`60/60` required `FS-P*` IDs):** unified clean-tree RTX 4080 SUPER P15/P16 release receipt (`fullmag.frozen_spins_qualification.v1`) with approved 48-thread 0-alloc Rayon performance threshold, live Control Room WebGL FDM+FEM browser receipts, and all native suites PASS (CUDA multilayer v2 explicitly out-of-scope / fail-closed) |

## Frozen-spins qualification

`frozen_spins` constraints are implemented via the typed `FrozenSpins` contract in API and planner
inputs and governed by the `frozen_spins.v1` qualification scope (`scope_revision: 2`,
`product_version: frozen_spins.v1`). **In PR #686 (`8cb2493e9f`, December 2026), `frozen_spins.v1`
reached release `qualification_status = QUALIFIED` across all `60/60` required `FS-P*` case IDs**
on a unified clean-tree RTX 4080 SUPER (`sm_89`) build (`fullmag.frozen_spins_qualification.v1`),
closing every P15 and P16 gate:

- **Native solver & cross-discretization receipts:** scope/authoring/aggregator unit tests
  (`13/13 PASS`), `fdm-cpu` scientific (`14/14 PASS` + ABM3 checkpoint), `fdm-multilayer` +
  stateful ABM3 (`30/30 PASS`), `cross-discretization` runtime (`6/6` FDM↔FEM plans PASS, relative
  error `0.0`), `fdm-cuda` single-grid (`FP64`+`FP32`, `max_abs_component_diff = 1.110e-16`,
  `max_normalized_error = 2.220e-11`, capability/boundary/hot-rebuild PASS), and `fem-gpu`
  (`MFEM 4.10` / `Hypre 3.1.0` / `CUDA 12.6`, `0` hot-loop transfers, hot-rebuild PASS).
- **P15 performance & million-site gate (`FS-P15-PERFORMANCE`, `FS-P15-MILLION-SITES`):** approved
  `frozen_spins_performance_thresholds.v1.json` policy with `4096`-cell chunked AoS Rayon hot loops
  and zero steady-state allocations (`4 096` sites `partial_mask`: `1.49 ms`, `1.02×` vs `no_mask`,
  `0` allocations; `1 000 000` sites `partial_mask`: `724 ms`, `1.58×` vs `no_mask`, within the
  `<= 3.0×` median ratio threshold).
- **P15 live Control Room WebGL receipts (`FS-P15-BROWSER-QUANTITY`, `FS-P15-PREVIEW-SOLVER-PARITY`):**
  clean-tree headless browser FDM + FEM WebGL quantity rendering and preview-vs-solver parity PASS.
- **Explicit fail-closed boundary:** CUDA multilayer v2 `frozen_spins` remains explicitly
  out-of-scope and fails closed without silent fallback.

Feature coverage is verified through dedicated commands (`just verify-frozen-spins-qualification`
and lane companions) rather than by inference from relaxation or dynamics tables, covering:

- selector and membership behavior (`static` vs `snapshot_at_activation`);
- reference mode semantics (`capture_current_at_activation`, `initial_state`, `explicit_field_asset`);
- empty and inactive selection policy (`error`, `warn_and_intersect`);
- stage activation epochs, checkpoint resume portability without recapture, and visualization
  support.

### Frozen-spins authoring and contract details

`FrozenSpins` is a typed stage-aware constraint contract validated before planning; unsupported
combinations fail closed:

- [`class FrozenSpins`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/constraints.py#L137)
  validates `id`, `selector`, `name`, `enabled`, `reference`, `membership`, `activation`,
  `stage_ids`, `empty_selection`, and `inactive_selection`.
- [`ObjectRegion.freeze_spins`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L593)
  builds `FrozenSpins` via `in_region_selection(...)`.
- [`Ferromagnet.freeze_spins`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L877)
  builds `FrozenSpins` via `in_object_selection(...)`.

```python
import fullmag as fm
from fullmag.model.constraints import FrozenSpins
from fullmag.model.selection import in_region_selection

nm = 1.0e-9
study = fm.study("frozen_constructor_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(cell_size=(2 * nm, 2 * nm, 2 * nm))
body = study.geometry(fm.Box(40 * nm, 20 * nm, 4 * nm), name="film")
body.Ms = 800.0e3
body.Aex = 13.0e-12
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.stages.add_run(stage_id="run", until=1.0e-12)

# Direct constructor (public source class contract)
frozen = FrozenSpins(
    id="film_frozen",
    selector=in_region_selection("film", "all"),
    reference="capture_current_at_activation",
    membership=None,
    empty_selection="error",
    inactive_selection="warn_and_intersect",
)
```

```python
import fullmag as fm

nm = 1.0e-9
study = fm.study("frozen_region_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(cell_size=(2 * nm, 2 * nm, 2 * nm))
film = study.geometry(fm.Box(40 * nm, 20 * nm, 4 * nm), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
film_region = film.add_region("core", fm.Box(20 * nm, 20 * nm, 4 * nm))
frozen_region = film_region.freeze_spins(
    id="film_frozen_region",
    reference="capture_current_at_activation",
    membership="snapshot_at_activation",
    stage_ids=("run",),
)
study.stages.add_run(stage_id="run", until=1.0e-12)
```

| Function | Arguments and meanings |
|---|---|
| `FrozenSpins.__init__(*, id, selector, name=None, enabled=True, reference="capture_current_at_activation", membership=None, activation=None, stage_ids=None, empty_selection="error", inactive_selection="warn_and_intersect")` | `frozen_spins` contract; selection and stage activation are normalized through `_reference_ir(...)` and `_activation_ir(...)`. |
| `ObjectRegion.freeze_spins(*, id=None, name=None, enabled=True, reference="capture_current_at_activation", membership=None, activation=None, stage_ids=None, empty_selection="error", inactive_selection="warn_and_intersect")` | Region-scoped freeze helper; `id` defaults to `<region_id>_frozen`, selector is `in_region_selection`. |
| `Ferromagnet.freeze_spins(*, id, name=None, enabled=True, reference="capture_current_at_activation", membership=None, activation=None, stage_ids=None, empty_selection="error", inactive_selection="warn_and_intersect")` | Object-scoped freeze helper; requires explicit `object_id`, selector is `in_object_selection`. |
| `TimeEvolution.constraints` | Sequence of `FrozenSpins` objects transported from study stages into the lowered problem contract. |

### Code references

- [`packages/fullmag-py/src/fullmag/model/constraints.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/constraints.py#L137) (`class FrozenSpins`, [`__init__`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/constraints.py#L148))
- [`packages/fullmag-py/src/fullmag/model/structure.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L593) (`ObjectRegion.freeze_spins`)
- [`packages/fullmag-py/src/fullmag/model/structure.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L877) (`Ferromagnet.freeze_spins`)
- [`packages/fullmag-py/src/fullmag/model/problem.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/problem.py#L2733) (`class Problem` aggregate and constraint lowering)
- [`packages/fullmag-py/src/fullmag/model/study.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/study.py#L761) (`class TimeEvolution` transport and constraints handling)

## Per-interaction support matrices

Physics and numerical terminal pages own their detailed four-lane FDM/FEM CPU/GPU support and
qualification matrices:

- {doc}`../physics/interactions/index` — canonical interaction pages;
- {doc}`../numerical-methods/index` — method and solver-lane realizations;
- {ref}`numerical-methods-performance` — hardware A/B performance and optimization references.

## Not yet qualified

- Full 3-mesh/2-airbox CPU+GPU `5 ns` time-domain NIST µMAG SP4 FEM qualification (`just verify-fem-standard-problem-4 --qualifying` remains `unvalidated` / `partial`): on **2026-12-07** (RTX 4080 SUPER, `FP64`, `lossy_fallback_used = false`, `provenance_errors = []`), **`all_tet` ($P_2$, `mumax3_sp4_v1`)** extended verification from `coarse` ($3.0\;\mathrm{nm}$, CPU↔GPU relax parity `1.24e-9`) to **`medium` ($2.0\;\mathrm{nm}$, `360 450` $P_2$ DOFs, `1.29 GB` `cuDSS` VRAM)**, improving S-state correlation to **`0.999941`**, `case-a` NIST envelope to `max_norm_rms = 0.420` / `max_norm_p99 = 1.109` (`crossing = 138.099 ps` inside NIST, `0.009%` energy convergence vs `coarse`), and `case-b` envelope from `1.652` to `1.370` (while `case-b` crossing `136.021 ps` still leads NIST `[136.220, 138.239] ps` by `0.198 ps` on the `baseline` airbox); a companion 14-run `mixed_p1` ($P_1$) matrix confirmed `cuDSS` vs `hypre_krylov` **`6.40×`** wall speedup (`1.2e-14` energy / `1.7e-24 s` crossing parity) while quantifying the ~15% $P_1$ thin-film demag deficit. `fine` ($1.5\;\mathrm{nm}$), $P_2$ `expanded` airbox, `5.0 ns` equilibrium tail, and CPU dynamic parity remain open.
- Full FEM SP5 qualification: **PR #689** completed sliver-free `thin_film` 3-level GPU $h$-refinement (`8, 6, 4 nm`, $1.0\;\mathrm{ns}$; `4 nm` $E_{\mathrm{ex}}$ `+0.024%`, $E_{\mathrm{total}}$ `-1.18%`, `(-mx, -my, mz)` within `0.0035` L2 of FDM) and 10-run skew-tetra CPU+GPU parity (`1.55e-15`), while finer $h_{\max} \le 2\;\mathrm{nm}$ convergence, controlled $\Delta t$ sweeps, and explicit sign-convention alignment (`zhang_li.fullmag.v1` vs `zhang_li.mumax3.v1`) remain open.
- Full 61-$k$ `a1` external COMSOL 8-band frequency validation remains open (`c0`/`c1` CPU SLEPc controls and `a1` orphan-node-free mesh ingestion passed in **PR #688**; live attested two-container RTX 4080 SUPER Control Room GPU `cuDSS` FMR $k=0$ `28`-mode and 5-$k$ $\Gamma \to Y$ Floquet dispersion `60`-mode workflows passed in **Dec 2026** on `dc8590c75b`).
- `cuda-fp32` FDM multilayer, GPU shifted/XY-offset or `two_d_stack` FDM multilayer, and device-resident FEM GPU `OE-F2` assembly/solve (all remain explicitly fail-closed).
- Full-matrix `box500` managed FEM GPU strict-residency rerun and automated cross-backend FDM $\leftrightarrow$ FEM differential suite.
- Promotion of research-only full-wave FIT surface gap-port excitation into canonical `ProblemIR`.

These items remain explicitly open until their dedicated managed gates pass with source- and
device-bound artifacts.

## Bibliography

- Abert, C. “Micromagnetics and spintronics: models and numerical methods,” *European Physical Journal B* **92**, 120 (2019), [doi:10.1140/epjb/e2019-90599-6](https://doi.org/10.1140/epjb/e2019-90599-6).
