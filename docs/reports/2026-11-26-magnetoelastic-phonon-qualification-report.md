# Bidirectional Magnetoelastic & Coupled Magnon–Polaron Solver Qualification Report (`G1`–`G8` + 4-Rank MPI + `elastic_only`)

- **Date:** 2026-12-03 (Qualification baseline `2026-11-26` specification package; Fix Round 1 + PR #631 Solver Hardening Re-Qualified)
- **Branch:** `codex/magnetoelastic-solver-fixes` (PR #631; supersedes PR #612 merged baseline `74cd8fa074`)
- **Base Commit:** `abe6a3289` (+ hardware-qualification solver & contract fixes documented in §5.2)
- **Verified Native Build Provenance (`backend-1`):**
  - `fullmag-bin --version`: `fullmag 0.1.0-dev.20261203.g2008ad958121.dirty.sbb798cd7d959+9833`
  - `built_at_utc`: `2026-12-03T09:30:30Z`
  - `source_snapshot_sha256`: `bb798cd7d959915802962bd726e7e3248781ba02dac0df9e8a2eaa37b1b69654`
  - **Hardware / Runtime:** `NVIDIA GeForce RTX 4080 SUPER` (`sm_89`), `CUDA_LAUNCH_BLOCKING` unset, single OpenMP runtime verified by `ldd` (`libgomp.so.1` ONLY on `fullmag-bin`, `libfullmag_fdm.so`, and `libfullmag_fem.so`; ZERO `libiomp5.so`, ZERO `not found`).
- **Authoritative Specifications:**
  - `docs/physics/0700-shared-magnetoelastic-semantics.md` (with `.source-map.json`)
  - `docs/physics/0710-fdm-magnetoelastic-small-strain.md` (with `.source-map.json`)
  - `docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md` (with `.source-map.json`)
  - `docs/physics/0725-coupled-magnon-polaron-frequency-domain.md` (with `.source-map.json`)
  - `docs/specs/capability-matrix-v0.md`
  - Qualification Gate Specification: Chapter 02 §8.4, Chapter 06 §§2.1–2.7, 3.4, 3.5, 4, and External Audit #2 §§7–8.
- **Verdict:** **PASS — 8/8 Canonical Qualification Gates (`G1`–`G8`, 91/91 individual checks) + 4-Rank MPI `G8` (`docker_dev_mpi.py --np 4`) + Task 15b `elastic_only` (6/6 groups) + Full Task 05/07–15 Validation Suites GREEN across all 4+1 execution lanes (`fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu`).**

---

## 1. Executive Gate Summary (`G1`–`G8` + MPI + `elastic_only`)

Every gate script in `examples/validation/magnetoelastic_g[1-8]_*.py` was executed individually inside the managed Docker DEV `backend-1` container (`unset CUDA_LAUNCH_BLOCKING`) against the real compiled native engines (`fullmag-bin`, `libfullmag_fdm.so`, `libfullmag_fem.so`), producing reproducible `.zarr` artifacts (SHA-256 tree digests recorded verbatim below) and structured Chapter 06 §4 JSON qualification records (`geometry`, `boundary_conditions`, `si_parameters`, `observable_definition`, `reference_oracle`, `error_norm`, `resolved_execution_lane`, `execution_receipt`, `zarr_archive_sha256`).

| Gate | Script | Checks | Lanes Covered | Binding Oracle / Threshold | Worst Measured Error | Status |
|---|---|---:|---|---|---|---|
| **G1** | `examples/validation/magnetoelastic_g1_variational_fd.py` | 28/28 | `fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` | Central FD `< 1e-9`; RBM `12`/`6`; free cube excess `< 1e-26` | FD `1.41e-10` (adjoint `9.36e-10`); cube excess `1.16e-29` (`fem_native_gpu`: `6.50e-31`) | **PASS** |
| **G2** | `examples/validation/magnetoelastic_g2_bilayer_ni_al_and_cantilever.py` | 5/5 | `fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` | Flauger Ni/Al `d_x u_x = -4.48228e-6`, $\sigma^{\text{tot}} = (0, +0.443746, -2.971754)\,\text{MPa}$ (`< 1e-4` / `< 1e-3`, direct solver-exported Zarr `eps`/`sigma` on all 4 lanes); cantilever `p_u=2 < 1%`, `Prism6 < 5%` (rank `12`) | Ni/Al `< 8.51e-14` (`fdm_cpu`: `1.42e-14`, `fdm_gpu`: `8.51e-14`, `fem_cpu`: `4.67e-14`, `fem_gpu`: `6.14e-14`); cantilever `p_u=2: 0.807%`, `Prism6: 0.850%` (rank `12`) | **PASS** |
| **G3** | `examples/validation/magnetoelastic_g3_rayleigh_saw_and_thomsen.py` | 13/13 | `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fdm_cpu_reference`, `fem_cpu_native`, `fem_native_gpu` | Rayleigh SAW $\text{SiO}_2$ `3410.84 m/s`, $\text{YZ-LiNbO}_3$ `3389.88 m/s` (`< 0.5%`); Thomsen bipolar inversion; `ABL` & `ADE-CFS-PML` $R < 10^{-3}$ at $0^\circ, 30^\circ, 60^\circ$ + FEM GPU CD & Gen-$\alpha$ PML `< 1e-3` | SAW eigen `0.131%`/`0.013%`, IDT TD `0.466%`; Thomsen `c_L` `0.301%`; FDM PML `1.62e-5`, ABL `5.08e-4`; FEM CPU `1.59e-4`, FEM GPU CD `5.30e-4` & Gen-$\alpha$ `3.75e-4` | **PASS** |
| **G4** | `examples/validation/magnetoelastic_g4_turov_shavrov_gap.py` | 22/22 | `fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` | `stress_free` `36.040`/`17.704 A/m` (`1.268`/`0.623 MHz`); `clamped` `8.535`/`36.040 A/m` (`< 2e-4`); live 5-lane bidirectional 1× $\Delta K_{c1}^{\text{ms}}$ (`< 1e-9`) | Static `< 2.27e-8`; TD FMR `1.99e-6`; 5-lane live 1× $\Delta K_{c1}^{\text{ms}}$ `< 1.14e-12` (`fdm`/`fem_gpu` `< 9.50e-16`) | **PASS** |
| **G5** | `examples/validation/magnetoelastic_g5_yig_magnon_polaron_anticrossing.py` | 6/6 | `fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` | 1-TA `79.6312 MHz`, 3D `112.6155 MHz` + dark `5.000 GHz` (`< 0.5%`); $|\chi_{\text{ph}}-0.5|\le 5\times 10^{-3}$; $\sin(2\varphi)$ LA & $\cos(2\varphi)$ SH | Eigen `0.003%`; TD FFT `0.251%`; $|\chi_{\text{ph}}-0.5| = 1.41\times 10^{-3}$; LA `6.93e-7`, SH `3.50e-3` | **PASS** |
| **G6** | `examples/validation/magnetoelastic_g6_hbar_yig_ggg_pumping.py` | 7/7 | `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` | Passive YIG/GGG Fresnel (`< 0.3%`); active FMR $u_\pm(z)$ in GGG + active YIG ($\sigma^{\text{el}}\neq\sigma^{\text{tot}}$); Mason HBAR + thick FSR; FEM GPU Sylvester (`0` missed, `NPIVOTS=0`); coupled `FrequencyResponse` MKL/cuDSS on BOTH FDM and FEM | Passive `0.028%` ($R_P+T_P=0.999996$); YIG $|\sigma^{\text{mel}}|/|\sigma^{\text{el}}|=0.718$; Mason `0.161%`/`0.043%`; Sylvester `9/9`, `NPIVOTS=0`, `7.03e-15`; FDM FR `0.000%` (`34.7×`, `1.99e-12`); FEM FR `0.000%` (`28.1×`, `3.40e-11`, `max_res=2.98e-13`, `NPIVOTS=0`) | **PASS** |
| **G7** | `examples/validation/magnetoelastic_g7_melcher_rotational_birefringence.py` | 6/6 | `fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native` | Matrix ratio $|B_2-K_{u1}|/|B_2+K_{u1}|$, 3D gap ratio $\sqrt{2}\cdot$ (`< 0.5%`); Melcher cancellation $B_2=K_{u1}$ ($H_{\text{ext}}>0$); Thm 5.1 $\mathcal{O}(\Delta t^2)$ with active drive + Gilbert; $\mathbf{L}_{\text{lat}}+\mathbf{S}_{\text{spin}}$ + `--verify-record` | Matrix `0.00`; 3D `1.55e-6`; cancellation $k_z=0.00978\,\text{MHz}<0.01$, $k_x=29.59\,\text{MHz}>10$; Thm 5.1 ratios `4.13, 4.04` (FEM `3.69`); $|\Delta J|/|\Delta S| = 3.29\times 10^{-4}$ | **PASS** |
| **G8** | `examples/validation/magnetoelastic_g8_four_lane_parity.py` | 5/5 | All 4 lanes + `fdm_cpu_native_hpc` + MPI `N=1,2,4` | Langevin FDT $\langle E_{\text{tot},n}\rangle = k_B T$ & consistent FEM mass cov (`< 3%` strict on ALL 4 lanes); FDM `< 1e-11`; FEM `< 1e-10`; FDM↔FEM `< 5e-3`; MPI signed displacement `< 1e-12` / `< 1e-9` | FDT `tot=1.0156 k_B T` (`SE=0.0138`), FEM cov `CPU=1.10%`, `GPU=2.10%` (`< 3%`); FDM `1.87e-16`; FEM `2.72e-16`; FDM↔FEM `3.69e-5`; MPI FDM `1.79e-16`, FEM signed `4.41e-14` | **PASS** |
| **MPI-4** | `examples/validation/magnetoelastic_g8_four_lane_parity.py` (`scripts/docker_dev_mpi.py --np 4`, `FULLMAG_MPI_BATCH=1`) | 4/4 ranks | `fem_cpu_native` + ParMETIS + `mumps_blr` | 4-rank batch execution (`docker-dev-mpi-script` contract), bit-identical Gmsh mesh & terminal energy across all 4 ranks | `status=completed`, `total_steps=3`, `final_E_ex=3.144518e-35 J`, `final_E_total=-7.681120e-20 J`, `max_torque=9.3937e-2 T` identical across all 4 ranks | **PASS** |
| **15b** | `examples/validation/test_task15b_pure_phonon_elastic_only.py` | 6/6 groups | All 4 lanes (`0` magnets, `elastic_only`) | Bulk LA/TA, Lamb ($S_0,A_0,S_1,A_1$), Rayleigh SAW, Love ($L_0,L_1$), Sezawa ($M_{11},M_{21}$), fail-closed API/DSL/IR/Zarr/FMVP v5 | Bulk FEM `3.63e-14`, FDM `0.167%`; Lamb `0.004%–0.434%`; Love `0.022%–0.561%`; Sezawa `0.026%–0.819%` | **PASS** |

---

## 2. Explicit Conventions & Conscious v1/v2 Physics Scope Table (External Audit #2 §§7–8)

To eliminate ambiguity when comparing FullMag outputs against published magnetoacoustics / magnon–polaron literature (Dreher 2012, Kikkawa 2016, An 2020, Flauger 2022, Berk 2019, Melcher 1970/1972), all qualification observables in `G1`–`G8` adhere strictly to the following declared conventions and v1/v2 physics boundaries:

| Quantity / Topic | FullMag Canonical Convention | Literature Disambiguation & Scope Boundary |
|---|---|---|
| **Anticrossing Splitting ($2g$ vs $g$)** | Full frequency gap $\Delta f = f_+ - f_- = \dfrac{2g}{2\pi}$ (`G5`: `79.6312 MHz` 1-TA, `112.6155 MHz` 3D doublet); half-splitting (coupling rate) is $g/(2\pi) = \Delta f / 2$ (`39.8156 MHz` 1-TA, `56.3077 MHz` 3D). | Always report both $g/(2\pi)$ and full splitting $2g/(2\pi)$ explicitly to prevent factor-of-2 confusion with papers quoting $g/(2\pi)$. In 3D cubic YIG along $[001]$, the $\sqrt{2}$ enhancement between 1-TA and full 3D arises from hybridization with the circularly polarized $\text{TA}_+$ mode while $\text{TA}_-$ stays uncoupled at $5.000\,\text{GHz}$. |
| **Linewidth (HWHM vs FWHM)** | Eigenvalue imaginary part $\Gamma_n = \operatorname{Im}(\omega_n)$ defines the **HWHM** angular damping rate ($\Delta f_{\text{HWHM}} = \Gamma_n / (2\pi)$); **FWHM** is $\Delta f_{\text{FWHM}} = 2\,\Delta f_{\text{HWHM}} = \Gamma_n / \pi$. | In Gilbert LLG, $\Delta f_{\text{HWHM}} = \alpha f_0$ and $\Delta f_{\text{FWHM}} = 2\alpha f_0$. All cooperativity expressions $C = g^2 / (\Gamma_m \Gamma_p)$ use HWHM rates $\Gamma_m, \Gamma_p$. |
| **Reflection Coefficient ($R$ vs $R^2$)** | `G3` absorber specification $R(\omega) = \|\hat{\mathbf{u}}_{\text{refl}}(\omega)\|_2 / \|\hat{\mathbf{u}}_{\text{inc}}(\omega)\|_2 < 10^{-3}$ is an **amplitude** reflection coefficient; power reflection is $R_P = R^2 < 10^{-6}$ (`-60 dB`). | In `G6`, Fresnel transmission explicitly distinguishes displacement/velocity amplitude $T_{u,v} = 2 Z_1 / (Z_1 + Z_2) = 0.8805$, traction amplitude $T_\sigma = 2 Z_2 / (Z_1 + Z_2) = 1.1195$, and acoustic power $T_P = 4 Z_1 Z_2 / (Z_1 + Z_2)^2 = 0.9857$ with $R_P + T_P = 1$. |
| **Strain Storage & Voigt Convention** | Zarr `eps` fields store **tensor** shear components `[xx, yy, zz, yz, xz, xy]` (`strain_storage="tensor"`). Mode 1 `MechanicalLoadIR::PrescribedStrain` takes **engineering** Voigt strain `[xx, yy, zz, 2*yz, 2*xz, 2*xy]`. | Explicitly documented in `docs/physics/0700-shared-magnetoelastic-semantics.md` and `G1`/`G4`. Mode 2 removes the hydrostatic trace offset $-\frac{1}{3}B_1 \operatorname{tr}\boldsymbol{\varepsilon}$ from $\mathbf{H}_{\text{mel}}$ so $\mathbf{H}_{\text{mel}} \perp \mathbf{m}$ up to pure-shear/deviatoric equivalence. |
| **Piezoelectric Scope (`G3` $\text{YZ-LiNbO}_3$)** | v2.0 solves purely elastic elastodynamics with short-circuit stiffness $C^E_{ijkl}$ ($e_{ijk} = 0$, no electrostatic potential $\varphi_e$ and no $50\,\Omega$ $S_{21}$ microwave port network). | Both the secular Stroh oracle (`3389.88 m/s`) and FullMag use identical short-circuit $C^E_{ijkl}$ constants (no piezoelectric stiffening $e \otimes e / \epsilon^S$); coupled piezoelectric $\varphi_e$ / $S_{21}$ ports are consciously outside v2.0 scope. |
| **Interface Compliance (Schoenberg)** | v2.0 models ideally bonded multi-domain interfaces ($\llbracket \mathbf{u} \rrbracket = 0$, $\llbracket \mathbf{T}\mathbf{n} \rrbracket = 0$, including $\boldsymbol{\sigma}^{\text{drive}}$). | Compliant / imperfect Schoenberg interfaces ($K_I, D_I$) with displacement jumps are consciously excluded from v2.0 scope. |
| **Deferred v2.1 Physics Flags (Fail-Closed)** | `include_barnett_gyromagnetic=True` $\to$ `barnett_gyromagnetic_deferred_to_v2_1`; `include_shape_rotation=True` (moving surface demag charge $\delta\mathbf{n}$) $\to$ `shape_rotation_deferred_to_v2_1`; $\nu_{\text{eff}} \ge 0.499$ $\to$ `incompressible_taylor_hood_deferred_to_v2_1`. | All three fail closed in planning across FDM and FEM; `include_rotation=True` implements bulk Melcher $\mathcal{O}(\omega^2)$ rotational magnetoelasticity with stationary reference boundary normals. |
| **Thermal Bath Regime & Paramagnetic Substrates** | Classical white-noise Langevin FDT ($\langle E_{\text{tot},n}\rangle = k_B T = \frac{1}{2}k_B T + \frac{1}{2}k_B T$ per active harmonic mode $\omega_n > 0$ excluding $6 N_{\text{free\_comp}}$ RBMs). | Valid in the classical equipartition regime $k_B T \gg \hbar\omega$; cryogenic quantum noise ($T \ll hf/k_B = 0.240\,\text{K}$ at $5\,\text{GHz}$) and paramagnetic GGG susceptibility $\chi_{\text{GGG}}(\omega, T, H)$ are consciously outside v2.0 scope. |
| **Discretization / Precision Boundaries** | All bidirectional magnetoelastic, coupled spectral (`Eigenmodes`, `FrequencyResponse`), and FEM mechanics lanes require **FP64 (`double`)**. | `Float32` coupled/spectral/FEM mechanics and `Hybrid` backend fail closed (`unsupported`/`planned`). |

---

## 3. Detailed Gate-by-Gate Evidence, Receipts & `.zarr` Archive SHA-256 Digests

### 3.1. Gate `G1` — Variational Finite-Difference Consistency, Hydrostatic Offset, Two-Body RBM & Free Magnetostrictive Cube

- **Script:** `examples/validation/magnetoelastic_g1_variational_fd.py` (**28/28 PASS**)
- **Coverage:** Central FD of total energy vs $-\mu_0\int M_s\mathbf{H}_{\text{mel}}\cdot\boldsymbol{\xi}\,dV$ and $\int\sigma_{ij}\partial_j\eta_i\,dV$ across 5 physics models (`cubic`, `hexagonal B1..B4 base`, `hexagonal B4-only perturbed`, `trigonal 3m C14 != 0`, `Bond SO(3) + Melcher O(omega^2)`) on all 4 lanes (`fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu`), Mode 1 vs Mode 2 hydrostatic offset $-\frac{1}{3}B_1\operatorname{tr}\boldsymbol{\varepsilon}$, two-body RBM nullspace (`12` free / `6` clamped+free), and free magnetostrictive cube $\varepsilon_{xx} = +\lambda_{100}$ with excess form $\frac{1}{2}\|\boldsymbol{\varepsilon}_h - \boldsymbol{\varepsilon}^{\text{mag}}\|_{\mathbf{C}_h}^2 / E_{\text{scale}}^{\text{mel}} < 10^{-26}$.

| Case ID | `resolved_execution_lane` | Error Norm (`rel_err_dm`, `rel_err_du` / `excess_ratio`) | Threshold | `.zarr` Archive SHA-256 |
|---|---|---|---|---|
| `g1_cubic_variational_fdm_cpu` | `fdm_cpu_reference` | `5.269e-11`, `9.421e-14` | `< 1e-9` | `a8b03c5e840b8570e7b90391a79b1da23b05934f0ccb76dccbc058059ace15dd` |
| `g1_hexagonal_b1_b4_base_fdm_cpu` | `fdm_cpu_reference` | `1.408e-10`, `2.495e-14` | `< 1e-9` | `e5030cc7ce7d7d7c590317e7ee981435432a99256e38daa78cfb91494c411c48` |
| `g1_hexagonal_b4_only_perturbed_fdm_cpu` | `fdm_cpu_reference` | `1.069e-10`, `4.584e-13` | `< 1e-9` | `fac3c0ecd2fced910dff0c80acfd13afa25297d198508a01c3a580be60ebd582` |
| `g1_trigonal_3m_c14_nonzero_fdm_cpu` | `fdm_cpu_reference` | `2.568e-11`, `5.442e-13` | `< 1e-9` | `7d22bf1be4b07a4dac8963d0c5791da8d3a5f5fed76a80e9ba862b010777636f` |
| `g1_bond_so3_melcher_rotational_fdm_cpu` | `fdm_cpu_reference` | `5.207e-11`, `9.338e-14` | `< 1e-9` | `f22d68c910d384642cb899c3f5976dbc39ea1dc723c5baa524c25feb34a2df7f` |
| `g1_cubic_variational_fdm_gpu` | `fdm_gpu_cuda` | `1.275e-11`, `9.561e-14` | `< 1e-9` | `50ba451516bc2d1b37022b0550c265283e5072d37c7d53f81fd21a06bee1f930` |
| `g1_bond_so3_melcher_rotational_fdm_gpu` | `fdm_gpu_cuda` | `2.156e-11`, `3.222e-14` | `< 1e-9` | `c0c15877375fa9c47acdf00d2e4e18a108340b9b38647c6b89959bd76b983415` |
| `g1_cubic_variational_fem_cpu` | `fem_cpu_native` | `1.697e-11`, `7.314e-14` | `< 1e-9` | `aa2c59e3709f83301364cf081e79423d9934acd3417c9fd4674cec54f0e0cf1c` |
| `g1_bond_so3_melcher_rotational_fem_cpu` | `fem_cpu_native` | `7.101e-11`, `7.788e-16` | `< 1e-9` | `968e1288362e286ebf17805cc51035cd995791f2d5bb780383ead0cc73a64ce1` |
| `g1_cubic_variational_fem_gpu` | `fem_native_gpu` | `2.781e-11`, `2.135e-13` | `< 1e-9` | `b56a0cb9e9d91e49b3dd9e00334d838d5ba9780647752b7dfd43cf1aae6edd34` |
| `g1_bond_so3_melcher_rotational_fem_gpu` | `fem_native_gpu` | `1.749e-11`, `1.555e-13` | `< 1e-9` | `fde988e0fd98483906e8a8fe5bf91a00bb7ae444be1c111720ca8f7ed7a15645` |
| `g1_melcher_o_omega2_discrete_adjoint` | `fdm_cpu_reference + fem_cpu_native + fem_native_gpu` | `fdm_fd_h_mel=9.359e-10`, `fdm_power=0.0`, `fem_cpu=5.386e-10`, `fem_gpu=3.557e-13` | `< 1e-9` | `f22d68c910d384642cb899c3f5976dbc39ea1dc723c5baa524c25feb34a2df7f` |
| `g1_hydrostatic_offset_mode1_vs_mode2` | `fdm_cpu_reference` | `rel_err = 2.274e-16` (`Mode1 = 1000.0 J/m^3`, `Mode2 = 1.71e-13 J/m^3`) | `< 1e-12` | `a8b03c5e840b8570e7b90391a79b1da23b05934f0ccb76dccbc058059ace15dd` |
| `g1_two_body_rbm_nullspace` | `fdm_cpu_native_hpc + fem_cpu_native` | `fdm=(12, 6)`, `fem=(12, 6)` (exact) | `12`, `6` | `aa2c59e3709f83301364cf081e79423d9934acd3417c9fd4674cec54f0e0cf1c` |
| `g1_free_cube_eigenstrain_fdm_cpu` | `fdm_cpu_reference` | `eps_xx_err = 1.69e-16`, `excess = 1.764e-30` | `< 1e-26` | `cbc38ac60df986552a38cb6f0dad48ba043a96f6d2907642e39a8ef280417c2a` |
| `g1_free_cube_eigenstrain_fdm_gpu` | `fdm_gpu_cuda` | `eps_xx_err = 8.47e-16`, `excess = 1.160e-29` | `< 1e-26` | `7c9552a14d09059e98aa1ad593faec3fe646642880c52993f40be345a505cdfc` |
| `g1_free_cube_eigenstrain_fem_cpu` | `fem_cpu_native` | `eps_xx_err = 3.39e-16`, `excess = 8.269e-31` | `< 1e-26` | `a523333b372a434063fc51978594dbabeed8c995f206ae1f49a2ceb22c9cae94` |
| `g1_free_cube_eigenstrain_fem_gpu` | `fem_native_gpu` | `eps_xx_err = 5.08e-16`, `excess = 6.499e-31` | `< 1e-26` | `7e462b7993b23b7b542ff71fe3161494e316bd38bf0eabbf24da63b2adb98634` |

*`execution_receipt` summary:* All 20/20 variational FD models (`cubic`, `hexagonal_base`, `hexagonal_b4_perturbed` with verified non-zero $\Delta E_{B_4}$ sensitivity and Python DSL/SceneDocument round-trip, `trigonal_3m`, `bond_so3_melcher`) passed `< 1e-9` across all 4 lanes with zero GPU-to-CPU fallback.

---

### 3.2. Gate `G2` — Flauger 1D $\text{Ni}(250\,\text{nm})/\text{Al}(100\,\text{nm})$ Bilayer & $\text{CoFeB}(10\,\text{nm})/\text{SiO}_2(20\,\text{nm})$ Bimorph Cantilever

- **Script:** `examples/validation/magnetoelastic_g2_bilayer_ni_al_and_cantilever.py` (**5/5 PASS**)
- **Oracles:** $\partial_x u_x^{\text{Ni}} = -4.4822834646\times 10^{-6}$, $\boldsymbol{\sigma}^{\text{tot}}_{\text{Ni}} = (0, \; +0.443746063, \; -2.971753937)\,\text{MPa}$, $\llbracket\sigma^{\text{el}}_{xx}\rrbracket_{\Gamma_{\text{FM/NM}}} = +1.138500\,\text{MPa}$ ($B_1 = +6.831\,\text{MPa}$), verified directly on both displacement gradients and solver-exported Zarr `eps`/`sigma` fields across strictly interior Ni and Al nodes on ALL 4 lanes; cantilever $L/t = 33$ analytical Timoshenko/Euler–Bernoulli bimorph deflection (`< 1%` on $p_u=2$, `< 5%` on `Prism6 MITC6/ANS + EAS-1`, unit `Prism6` rank `12`, 12-pt quadrature $\int L_1^3 = 1/20 = 0.05$).

| Case ID | `resolved_execution_lane` | Measured Observable | Error Norm | `.zarr` Archive SHA-256 |
|---|---|---|---|---|
| `g2_bilayer_ni_al_fdm_cpu` | `fdm_cpu_reference` | $\partial_x u_x = -4.48228346\times 10^{-6}$, $\sigma^{\text{tot}} = (+3.72\times 10^{-15}, +0.443746, -2.971754)\,\text{MPa}$, jump $+1.138500\,\text{MPa}$ | $|\sigma^{\text{tot}}_{xx}|/|B_1| = 1.99\times 10^{-15}$, max rel `1.42e-14` | `ea957bc5b71956374ace6546afdc7f4a978fccaa588cd2baaeed6c88779a79b7` |
| `g2_bilayer_ni_al_fdm_gpu` | `fdm_gpu_cuda` | $\partial_x u_x = -4.48228346\times 10^{-6}$, $\sigma^{\text{tot}} = (-4.88\times 10^{-14}, +0.443746, -2.971754)\,\text{MPa}$, jump $+1.138500\,\text{MPa}$ | $|\sigma^{\text{tot}}_{xx}|/|B_1| = 8.97\times 10^{-15}$, max rel `8.51e-14` | `6bc3de15b0c7802d66fd2b8c5fcbd474c7886ca0428295aa9e7dcc4dbca6ee16` |
| `g2_bilayer_ni_al_fem_cpu` | `fem_cpu_native` | $\partial_x u_x = -4.48228346\times 10^{-6}$, $\sigma^{\text{tot}} = (+3.18\times 10^{-15}, +0.443746, -2.971754)\,\text{MPa}$, jump $+1.138500\,\text{MPa}$ (incl. direct Zarr `eps`/`sigma`) | $|\sigma^{\text{tot}}_{xx}|/|B_1| = 4.94\times 10^{-15}$, max rel `4.67e-14` | `2574a3c85e6eec08bb3eb1abf9eaf18bdc85d54bf551675eb9544a37b67dff61` |
| `g2_bilayer_ni_al_fem_gpu` | `fem_native_gpu` | $\partial_x u_x = -4.48228346\times 10^{-6}$, $\sigma^{\text{tot}} = (-1.89\times 10^{-14}, +0.443746, -2.971754)\,\text{MPa}$, jump $+1.138500\,\text{MPa}$ (incl. direct Zarr `eps`/`sigma`) | $|\sigma^{\text{tot}}_{xx}|/|B_1| = 6.51\times 10^{-15}$, max rel `6.14e-14` | `c05f4d8c96a0fe2dd9ec895ae54d47b2061ec3e4e77a367a052e04994a5644ed` |
| `g2_cantilever_cofeb_sio2_lt33` | `fem_cpu_native + fdm_gpu_cuda` | `rank=12`, torsion `0.0277777778`, $\int L_1^3=0.05$, $p_u=2$ err `0.807%`, `Prism6 MITC6+EAS-1` err `0.850%`, FDM GPU `tip_uz=-7.270e-10 m` | `p_u=2: 0.807% (< 1%)`, `Prism6: 0.850% (< 5%)` | `314970877b81a1417ca44bf75a7863944d431c2da23487fa374359ab52cb4225` |

*`execution_receipt` summary:* Conforming FM+NM FEM meshes preserve the bonded $\Gamma_{\text{FM/NM}}$ interface without node duplication on both `fem_cpu_native` (MKL PARDISO) and `fem_native_gpu` (cuDSS with 2-step device-resident iterative refinement), including mixed-body certificate Loop-2 NM exclusion (`backends/fem/core/fem_mesh.cpp`).

---

### 3.3. Gate `G3` — Rayleigh SAW ($\text{SiO}_2$ & Trigonal $3m$ $\text{YZ-LiNbO}_3$), Thomsen Bipolar Pulse & Oblique `ABL`/`ADE-CFS-PML` Reflection

- **Script:** `examples/validation/magnetoelastic_g3_rayleigh_saw_and_thomsen.py` (**13/13 PASS**)
- **Oracles:** Isotropic $\text{SiO}_2$ Rayleigh $v_R = 3410.840\,\text{m/s}$, trigonal $3m$ $\text{YZ-LiNbO}_3$ short-circuit $C^E_{ijkl}$ Stroh $v_R = 3389.879\,\text{m/s}$ (`< 0.5%`, eigen & 32-PPW `5.25 µm × 12.5 nm × 1.80 µm` IDT time-domain with `0.40 µm` smootherstep sponge ABL + clamped perimeter); Thomsen bipolar pulse phase inversion + $c_L = 5972.06\,\text{m/s}$; Gaussian-band amplitude reflection $R(\omega) < 10^{-3}$ ($R^2 < 10^{-6}$) across $0^\circ, 30^\circ, 60^\circ$ at $\ge 20\,\text{PPW}$, thickness $\ge 1.5\,\lambda_{\max}$, plus cross-lane FDM CPU, FEM CPU, and FEM GPU (Central Difference & Generalized-$\alpha$) ADE-CFS-PML probes (`< 1e-3`).

| Case ID | `resolved_execution_lane` | Measured Value | Oracle / Bound | Error Norm | `.zarr` Archive SHA-256 |
|---|---|---|---|---|---|
| `g3_rayleigh_eigen_isotropic_sio2_fdm_cpu` | `fdm_cpu_native_hpc` | $v_R = 3406.38\,\text{m/s}$ | `3410.84 m/s` (`< 0.5%`) | `0.131%` | `a9a7d30e736a86c96e08446681f463decd1cd9c0a30edd36d71c2e7dcac3e29f` |
| `g3_rayleigh_eigen_isotropic_sio2_fdm_gpu` | `fdm_gpu_cuda` (`fdm_cuda`) | $v_R = 3406.38\,\text{m/s}$ | `3410.84 m/s` (`< 0.5%`) | `0.131%` | `3ca3b00159a13eb2c1ccc928dfa3df1c7d9c43a8fdcfe5205128afb096a6a5e6` |
| `g3_rayleigh_eigen_trigonal_3m_yz_linbo3_fdm_cpu` | `fdm_cpu_native_hpc` | $v_R = 3389.45\,\text{m/s}$ | `3389.88 m/s` (`< 0.5%`) | `0.013%` | `894f2a58192ef8d7843855a9a84078852d4eecdc94dd66aecceb6cc9a2605edb` |
| `g3_rayleigh_eigen_trigonal_3m_yz_linbo3_fdm_gpu` | `fdm_gpu_cuda` (`fdm_cuda`) | $v_R = 3389.45\,\text{m/s}$ | `3389.88 m/s` (`< 0.5%`) | `0.013%` | `94eeaab1b5160140367d73a3716ce25ea705bd3f05911012bd9d1ece91b45e4e` |
| `g3_rayleigh_idt_time_domain_yz_linbo3` | `fdm_gpu_cuda` (`cuda_fdm`) | $v_{R,\text{TD}} = 3374.10\,\text{m/s}$ (`add_idt`, 32 PPW, `5.25 µm × 12.5 nm × 1.80 µm`) | `3389.88 m/s` (`< 0.5%`) | `0.466%` | `455b87d9ad55dc2f5b1247bf08515ca273f8dafa9e76e6e329ad888a848a9bce` |
| `g3_thomsen_bipolar_phase_inversion` | `fdm_gpu_cuda` (`cuda_fdm`) | $\varepsilon_{xx,\max}=+3.273\times 10^{-4}$ @ `90.0 ps`, $\varepsilon_{xx,\min}=-2.777\times 10^{-4}$ @ `93.5 ps` (ratio `0.849`), $c_L = 5954.1\,\text{m/s}$ | Bipolar + `5972.1 m/s` | `0.301%` | `5311e76b266dda28f84f26a750575a326f1e64ac3e8c59b2dbaece89a3c534fe` |
| `g3_ade_cfs_pml_reflection_theta_0deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 1.362\times 10^{-5}$ ($R_{f_0}=7.983\times 10^{-6}$, $R_{\text{TD}}=9.368\times 10^{-5}$) | $R < 10^{-3}$ ($R^2 < 10^{-6}$) | `1.362e-5` | `807c4dec089498332cf11b08f1aff158345c964b4b340cb882094e3cebdedacf` |
| `g3_ade_cfs_pml_reflection_theta_30deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 1.546\times 10^{-5}$ ($R_{f_0}=1.461\times 10^{-5}$, $R_{\text{TD}}=1.567\times 10^{-5}$) | $R < 10^{-3}$ | `1.546e-5` | `e4555dc01f7a6873ee5440bf60367f60e54ecc704a57f1f392a12f15a8694d69` |
| `g3_ade_cfs_pml_reflection_theta_60deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 1.616\times 10^{-5}$ ($R_{f_0}=1.360\times 10^{-5}$, $R_{\text{TD}}=1.704\times 10^{-5}$) | $R < 10^{-3}$ | `1.616e-5` | `01f98f67eacacf89bb8a57be78122891dfe7eb0f83ce07667b1e3c158a31ce43` |
| `g3_abl_reflection_theta_0deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 1.306\times 10^{-4}$ ($R_{f_0}=1.163\times 10^{-4}$) | $R < 10^{-3}$ | `1.306e-4` | `de904acb9af359d378eb30233246de7cdd36096912999073c1565ab683b3e3b5` |
| `g3_abl_reflection_theta_30deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 2.209\times 10^{-5}$ ($R_{f_0}=5.598\times 10^{-6}$) | $R < 10^{-3}$ | `2.209e-5` | `a6135c9360b310187b6b74bfec520bce5ad71df334e50d82a8d72138eaf1c53a` |
| `g3_abl_reflection_theta_60deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 5.082\times 10^{-4}$ ($R_{f_0}=4.879\times 10^{-4}$) | $R < 10^{-3}$ | `5.082e-4` | `e2926108c270858d4f722b8cb2b05627935131ee8411f3d8d891b692ca036189` |
| `g3_cross_lane_pml_probes_fdm_cpu_fem_cpu_fem_gpu` | `fdm_cpu_reference + fem_cpu_native + fem_native_gpu` | `fdm_cpu_R = 1.545e-7`, `fem_cpu_R = 1.595e-4`, `fem_gpu_cd_R = 5.298e-4`, `fem_gpu_gen_alpha_R = 3.749e-4` | $R < 10^{-3}$ (all) | `5.298e-4` | `807c4dec089498332cf11b08f1aff158345c964b4b340cb882094e3cebdedacf` |

---

### 3.4. Gate `G4` — Turov–Shavrov $\mathbf{k}=\mathbf{0}$ Frozen-Lattice Magnetoelastic Gap in YIG

- **Script:** `examples/validation/magnetoelastic_g4_turov_shavrov_gap.py` (**22/22 PASS**, including direct 5-lane live bidirectional $\Delta K_{c1}^{\text{ms}}$ 1× lock inside `G4`)
- **Oracles (`demag=False` uniform cube, $\gamma_0 = 2.211\times 10^5\,\mathrm{m\,A^{-1}\,s^{-1}}$):**
  - `stress_free` ($\Delta K_{c1}^{\text{ms}} = \frac{B_2^2}{2C_{44}} - \frac{B_1^2}{C_{11}-C_{12}} = +2.419462\,\text{J/m}^3$): $[001]$ **$36.040\,\text{A/m}$** ($\Delta f_{\text{TS}}^{[001]} = 1.268\,\text{MHz}$), $[111]$ **$17.704\,\text{A/m}$** ($\Delta f_{\text{TS}}^{[111]} = 0.623\,\text{MHz}$);
  - `clamped` ($\Delta K_{c1}^{\text{ms}} = 0$): $[001]$ **$8.535\,\text{A/m}$** ($0.300\,\text{MHz}$), $[111]$ **$36.040\,\text{A/m}$** ($1.268\,\text{MHz}$).

| Lane (`resolved_execution_lane`) | `stress_free` $[001]$ [A/m] (err) | `stress_free` $[111]$ [A/m] (err) | `clamped` $[001]$ [A/m] (err) | `clamped` $[111]$ [A/m] (err) | Representative `.zarr` SHA-256 (`stress_free [001]`) |
|---|---|---|---|---|---|
| `fdm_cpu_reference` (`cpu_reference`) | `36.0402` (`1.18e-10`) | `17.7036` (`5.32e-11`) | `8.5352` (`1.67e-11`) | `36.0402` (`3.19e-11`) | `390856703c57c856df56c0314a5d9164309e41440f5b5aebfa1701337612157c` |
| `fdm_gpu_cuda` (`cuda_fdm`) | `36.0402` (`1.18e-10`) | `17.7036` (`3.28e-11`) | `8.5352` (`1.67e-11`) | `36.0402` (`1.80e-11`) | `89df91065242ddb6131d34d8d61994ef50c6d8b1a34c6b15ff1f4ad0c343d81e` |
| `fem_cpu_native` | `36.0402` (`1.19e-10`) | `17.7036` (`2.27e-08`) | `8.5352` (`1.80e-11`) | `36.0402` (`1.12e-08`) | `5616845b41b0c0b0eb69d7b22fef5766f62c6e533af477509342807e39202c64` |
| `fem_native_gpu` | `36.0402` (`1.18e-10`) | `17.7036` (`3.35e-11`) | `8.5352` (`1.67e-11`) | `36.0402` (`1.67e-11`) | `857a24044adf3a3f6098083b5de49444f1eef9e87b888eeb44b0595b361453e7` |

- **Time-Domain FMR Precession Check (`cuda_fdm`, 50 ns RK4, `demag_disabled_uniform_cube`):** $\Delta f_{\text{TS}}^{[001]} = 1.26822\,\text{MHz}$ vs exact `1.26822 MHz` (`rel_err = 1.99e-6 << 2e-4`), SHA-256 `0e1fa10d627ed5ee381799a74189fcb18802fa923dbabea7656c50d13aeb1a5b`.
- **Direct 5-Lane Live Bidirectional $\Delta K_{c1}^{\text{ms}}$ 1× Check (`G4` cases 18–22, Bug #3 regression lock at off-axis $\mathbf{m}=(0.3,0.2,\sqrt{0.87})$):**
  - `fdm_cpu_reference`: ratio `1.000000000000` (`rel_err = 6.573e-16`, SHA-256 `c05cd1ce0ddc47157f21b7af33d3200734a0d548fe860a7ac424cfa1d93c4da6`)
  - `fdm_cpu_native_hpc`: ratio `1.000000000000` (`rel_err = 7.836e-16`, SHA-256 `bbdd3209161d8ab5f9a7cf63158cc02a49338820b7f5393a177babf32456c09c`)
  - `fdm_gpu_cuda`: ratio `1.000000000000` (`rel_err = 5.841e-16`, SHA-256 `a9b6d4c3fa013da56757098d3b37531200ad8069a52557e474bbd2f079bdb218`)
  - `fem_cpu_native`: ratio `1.000000000001` (`rel_err = 1.144e-12`, SHA-256 `5791f7778b95524a2bbbdb908175b4d05c2e86e1c47106c01b9ba78e8ba252be`)
  - `fem_native_gpu`: ratio `1.000000000000` (`rel_err = 9.505e-16`, SHA-256 `08c9f002bf964915f07d6ac2d3c1f42f8b30d55996a906bb9d6f6684bba0f850`)

---

### 3.5. Gate `G5` — YIG Magnon–Polaron Anticrossing ($f^* = 5.0\,\text{GHz}$) & Angular Selection Rules

- **Script:** `examples/validation/magnetoelastic_g5_yig_magnon_polaron_anticrossing.py` (**6/6 PASS**)
- **Oracles ($\mathbf{k}\parallel\mathbf{m}_0\parallel[001]$, $K_{u1}=0$, $\gamma_0 = 2.211\times 10^5\,\mathrm{m\,A^{-1}\,s^{-1}}$):**
  - Reduced 1-TA mode space: $2g_{\text{1-TA}}/(2\pi) = \mathbf{79.6312\,\text{MHz}}$ ($g/(2\pi) = 39.8156\,\text{MHz}$);
  - Full 3D cubic TA doublet: $2g_{\text{3D}}/(2\pi) = \mathbf{112.6155\,\text{MHz}}$ ($g/(2\pi) = 56.3077\,\text{MHz}$) + unshifted dark mode $\text{TA}_-$ at **$5.000\,\text{GHz}$**;
  - Post-unscaling phonon character: $|\chi_{\text{ph}}^{(\pm)}(k^*) - 0.5| \le 5\times 10^{-3}$;
  - In-plane angular selection rules: LA $\propto |\sin(2\varphi)|$, SH $\propto |\cos(2\varphi)|$.

| Case ID | `resolved_execution_lane` | 1-TA Gap [MHz] (err) | 3D Doublet [MHz] (err) | Dark $\text{TA}_-$ [GHz] ($\chi_{\text{ph}}$) | Hybrid $\chi_{\text{ph}}^{(\pm)}$ | `.zarr` SHA-256 |
|---|---|---|---|---|---|---|
| `g5_yig_anticrossing_fdm_cpu` | `fdm_cpu_reference` | `79.6308` (`0.001%`) | `112.6135` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` | `55d6847c0e41d7a59a9f2eb4f17af7bfe01117645bfe050396fe38e69406e8ff` |
| `g5_yig_anticrossing_fdm_gpu` | `fdm_gpu_cuda` (`cuda_fdm`) | `79.6308` (`0.001%`) | `112.6135` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` | `646455f46f67b531d83f6ac9942eef427d4501f3031c94e937a69b7aa970944b` |
| `g5_yig_anticrossing_fem_cpu` | `fem_cpu_native` | `79.6337` (`0.003%`) | `112.6177` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` | `e5b99647bc6844d0ecc7493b08b66a7099731138a8311baa958ca94a2b91a9ff` |
| `g5_yig_anticrossing_fem_gpu` | `fem_native_gpu` (`fem_gpu_cuda`) | `79.6337` (`0.003%`) | `112.6177` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` | `77b1a545ec8463e1aacf3c6e6e64efe0818ab6c04c76b9665e17ff84bbe4e188` |
| `g5_yig_anticrossing_time_domain_fft` | `fdm_gpu_cuda` (`cuda_fdm`) | — | `112.3327` (`0.251%`, 48 PPW, 40 ns; $f_-=4.94021, f_+=5.05255\,\text{GHz}$) | — | — | `d74d48256d6da90524967ab12954d018665443293048d6a6b805ad1323bb9c9f` |
| `g5_angular_selection_rules_la_sh` | `fdm_cpu_native_hpc` | LA $\sin(2\varphi)$ max err `6.934e-7`; SH $\cos(2\varphi)$ max err `3.504e-3` | — | — | — | `211bcab18d78cc7274233701ee921771fa01c045c684943b32930f9736b40631` |

---

### 3.6. Gate `G6` — Passive YIG/GGG Interface Fresnel Transmission, Active FMR Directional Pumping, HBAR Mason Resonator & Coupled Harmonic `FrequencyResponse`

- **Script:** `examples/validation/magnetoelastic_g6_hbar_yig_ggg_pumping.py` (**7/7 PASS**)
- **Oracles:** $Z_{\text{YIG}} = 19.874\,\text{MRayl}$, $Z_{\text{GGG}} = 25.271\,\text{MRayl}$ on `YIG(2400 nm) / GGG(2080 nm)` $\implies T_{u,v} = 0.8805$, $T_\sigma = 1.1195$, $T_P = 0.9857$, $R_P + T_P = 1$ (`< 0.3%`); directional wave decomposition $u_\pm(z) = \frac{1}{2}[u_x(z) \mp (\mathrm{i}\omega Z)^{-1}\sigma^{\text{el}}_{xz}(z)]$ using purely elastic $\sigma^{\text{el}}_{xz} = C_{44}\partial_z u_x$ verified in BOTH passive GGG and **active YIG** (where $\sigma^{\text{mel}}_{xz} \neq 0$, proving $|\sigma^{\text{mel}}_{xz}|/|\sigma^{\text{el}}_{xz}| = 71.8\%$ and showing $\sigma^{\text{tot}}_{xz}$ corrupts $u_\pm^{\text{YIG}}$ by $58.1\%$); Mason transfer matrix roots + thick-substrate FSR limit $\Delta f_{\text{HBAR}} \to c_{T,\text{GGG}}/(2 t_{\text{GGG}})$; FEM GPU Sylvester inertia (`9/9`, `NPIVOTS=0`); coupled active FMR-pumped HBAR `FrequencyResponse` sweep across MKL PARDISO `mtype=13` and cuDSS `CUDSS_C_64F` (`NPIVOTS=0`) on **both** FDM (`fdm_cpu_native_hpc`, `fdm_cuda`) and conforming Tet4 FEM (`fem_cpu_native`, `fem_native_gpu`).

| Case ID | `resolved_execution_lane` | Measured Value | Oracle / Bound | Error Norm | `.zarr` Archive SHA-256 |
|---|---|---|---|---|---|
| `g6_passive_single_interface_yig_ggg_fresnel` | `fdm_gpu_cuda` (`cuda_fdm`) | $T_{u,v}=0.88065$, $T_\sigma=1.11922$, $T_P=0.98565$, $R_P+T_P=0.999996$ | `0.8805`, `1.1195`, `0.9857` (`< 0.3%`) | `0.022%`, `0.028%`, `0.006%` | `753eb7ca8fb2cb07b0c5aeb168bf1f6bb810cf805a588aae2282faf3b0182a97` |
| `g6_active_fmr_pumping_directional_decomposition` | `fdm_gpu_cuda` (`cuda_fdm`) | GGG: $|u_-|=4.010\times 10^{-14}\,\text{m}$, $|u_+|/|u_-|=2.252\times 10^{-3}$, $S_z = -20.05\,\text{W/m}^2$; Active YIG: $|u_-|=8.842\times 10^{-14}\,\text{m}$, $|\sigma^{\text{mel}}_{xz}|/|\sigma^{\text{el}}_{xz}|=0.718$, $\sigma^{\text{tot}}$ corruption `0.581`, $S_z^{\text{YIG}}=-47.49\,\text{W/m}^2$ | Unidirectional wave, exact flux identity, $\sigma^{\text{el}}\neq\sigma^{\text{tot}}$ in YIG | `backscatter=2.25e-3`, `flux_err=1.77e-16` / `1.50e-16` | `8881d1e97b90cbcfa3cfed25777c84c4c067a6ad1b427f4bd6994386c6e2efb7` |
| `g6_active_hbar_mason_t_ggg_1500nm` | `fdm_gpu_cuda` (`fdm_cuda`) | 4 HBAR roots `1.1342, 2.2663, 3.3943, 4.5162 GHz`, FSR `1.1273 GHz` (thick limit `1.1898 GHz`) | Mason transfer matrix (`< 0.5%`) | `max_mason_err = 0.161%` | `cc8fda922e7e0f7ab7d0be3d96c98d3d3ee013a886c5e2924992e78ee2903372` |
| `g6_active_hbar_mason_t_ggg_3000nm` | `fdm_gpu_cuda` (`fdm_cuda`) | 4 HBAR roots `0.5807, 1.1613, 1.7414, 2.3210 GHz`, FSR `0.5801 GHz` (thick limit `0.5949 GHz`) | Mason transfer matrix (`< 0.5%`) | `max_mason_err = 0.043%` | `aa4468d9e44ee295a834c2329648bd03468b599360e319b00b6b958c6451e6fe` |
| `g6_fem_hbar_sylvester_inertia_gpu` | `fem_native_gpu` | `dense_reference_mode_count = 9`, `cudss_inertia_mode_count = 9`, `gpu_windowed_mode_count = 9`, `cudss_npivots = 0`, `gpu_max_freq_rel_diff_vs_dense = 4.352e-15` | `0` missed modes, `NPIVOTS=0`, `< 1e-9` | `missed=0`, `4.352e-15` | `cc8fda922e7e0f7ab7d0be3d96c98d3d3ee013a886c5e2924992e78ee2903372` |
| `g6_active_hbar_coupled_frequency_response_cpu_and_gpu` | `fdm_cpu_native_hpc` (MKL PARDISO `mtype=13`) + `fdm_cuda` (cuDSS `CUDSS_C_64F`) | Active FMR-pumped YIG/GGG HBAR sweep (`f_peak = 1.1343 GHz` vs Mason `1.1343 GHz`, `peak/off = 34.7×`, `max_block_residual = 3.76e-14`, `cudss_npivots = 0`) | `< 0.5%` vs Mason, CPU↔GPU `< 1e-10`, `NPIVOTS=0` | `f_peak_err = 0.000%`, CPU↔GPU `1.99e-12` | `3d08c28e6701feb399a46d154a647df988010a2b78f7dfd517bfa993feea8a42` |
| `g6_active_hbar_coupled_frequency_response_fem_cpu_and_gpu` | `fem_cpu_native` (oneMKL PARDISO `mtype=13`) + `fem_native_gpu` (cuDSS `CUDSS_C_64F`) | Conformal 6-tet Kuhn periodic Tet4 YIG(100 nm)/GGG(1500 nm) HBAR sweep (`f_peak = 1.1343 GHz` vs Mason `1.1343 GHz`, `peak/off = 28.1×`, `max_block_residual = 1.71e-13` CPU / `2.98e-13` GPU, `cudss_npivots_max = 0`, `fdm_fem_f_peak_rel_diff = 0.000%`) | `< 0.5%` vs Mason, CPU↔GPU `< 1e-10`, `max_res <= 1e-8`, `NPIVOTS=0` | `f_peak_err = 0.000%`, CPU↔GPU `dm=3.18e-15`, `u_zarr=3.40e-11` | `bcadee9df0f1bad5098cb04262cc63cbd5b73ce1f6b3f2f4cd97f59f824955fa` |

---

### 3.7. Gate `G7` — Melcher Rotational Birefringence ($K_{u1} \neq 0$), Exact Cancellation ($B_2 = K_{u1}$), Theorem 5.1 Semi-Discrete Power Identity & Total Angular Momentum Conservation

- **Script:** `examples/validation/magnetoelastic_g7_melcher_rotational_birefringence.py` (**6/6 PASS**)
- **Oracles:** Uniaxial crystal ($\mathbf{m}_0\parallel\hat{\mathbf{z}}\parallel\hat{\mathbf{e}}_u$, `demag=False`, common $\omega^*$): (a) mass-normalized coupling matrix-element ratio $|B_2-K_{u1}|/|B_2+K_{u1}| = 0.500000$; (b) full 3D spectral gap ratio $\sqrt{2}|B_2-K_{u1}|/|B_2+K_{u1}| = 0.707107$ (`< 0.5%`); (c) Melcher exact cancellation at $B_2 = K_{u1} = 2\times 10^5\,\text{J/m}^3$ with positive $H_{\text{ext}} = +104.2\,\text{kA/m} > 0$: $\Delta f(k_z) < 0.01\,\text{MHz}$ while $\Delta f(k_x) > 10\,\text{MHz}$; Theorem 5.1 semi-discrete power balance $\mathcal{O}(\Delta t^2)$ with BOTH active volumetric thermoelastic drive ($-\int\boldsymbol{\sigma}^{\text{drive}}:\nabla\mathbf{v}\,dV$ counted once) AND nonzero Gilbert rotational dissipation ($\alpha = 0.05 > 0$, `include_rotation=True`); linearized total angular momentum $\mathbf{L}_{\text{lat}}(t) + \mathbf{S}_{\text{spin}}(t)$ (`demag=False`, $B_1=B_2=0$).

| Case ID | `resolved_execution_lane` | Measured Value | Oracle / Bound | Error Norm | `.zarr` Archive SHA-256 |
|---|---|---|---|---|---|
| `g7_melcher_matrix_element_ratio` | `fdm_cpu_reference` | `0.500000000000` | `0.500000000000` | `0.00e+00` | `aa6480afa8491a9457d270c76a6fbd7c7830c8bb8cd00bb9f46eb4cefa7dbb01` |
| `g7_melcher_3d_spectral_gap_ratio_fdm_cpu` | `fdm_cpu_native_hpc` | $\Delta f(k_z)=41.8525$, $\Delta f(k_x)=59.1884\,\text{MHz}$, ratio `0.707106` | `0.707107` (`< 0.5%`) | `1.549e-6` (`0.000%`) | `7ce1e24917518c8848c62ac3c32c5a86adada04e761ad2282596ec6a5d4ceffb` |
| `g7_melcher_3d_spectral_gap_ratio_fdm_gpu` | `fdm_gpu_cuda` (`fdm_cuda`) | $\Delta f(k_z)=41.8525$, $\Delta f(k_x)=59.1884\,\text{MHz}$, ratio `0.707106` | `0.707107` (`< 0.5%`) | `1.549e-6` (`0.000%`) | `abccbb6e90efaead77688d08bf61acfb7f384bd4902f03507eea007abe74a6d6` |
| `g7_melcher_exact_cancellation_b2_eq_ku1` | `fdm_cpu_native_hpc` | $B_2 = K_{u1} = 2\times 10^5\,\text{J/m}^3$, $H_{\text{ext}} = +104.2\,\text{kA/m} > 0$: $\Delta f(k_z)=0.009780\,\text{MHz}$, $\Delta f(k_x)=29.5942\,\text{MHz}$ | $\Delta f(k_z) < 0.01\,\text{MHz}$, $\Delta f(k_x) > 10\,\text{MHz}$ | `0.009780 MHz` | `2efa0d0dec4b7303690ca0ed0c42103b2c8356cd3e5aaf7a37f2839c7bca3d9a` |
| `g7_thm51_semi_discrete_power_identity_o_dt2` | `fdm_cpu_reference + fem_cpu_native` | Active drive $W_{\text{drive}}=+1.672\times 10^{-21}\,\text{J}$, Gilbert $W_{\text{G}}=+4.841\times 10^{-20}\,\text{J}$, $\Delta E_{\text{tot}}=-4.674\times 10^{-20}\,\text{J}$; residuals `[5.81e-5, 1.41e-5, 3.48e-6]`, ratios **`[4.13, 4.04]`**; FEM ratio `3.69`; adjoint `9.36e-10` | $\mathcal{O}(\Delta t^2)$ (`ratio > 3.0`), adjoint `< 1e-9` | `adj = 9.359e-10`, min ratio `4.04` | `45f5466b41d31e28decf3346beb9ac98fe9818c1898301ef90efa5c021665f59` |
| `g7_linearized_total_angular_momentum_conservation` | `fdm_cpu_reference` (`cpu_reference`) | `rot_on`: $|\Delta J|/|\Delta S| = 3.289\times 10^{-4}$ ($\Delta L / \Delta S = 0.9997$); `rot_off` violation `1.0000` | Conservation with `include_rotation=True` | `3.289e-4` | `6eee8b454b5afd3b8aa9c29790342c5be1fdc2a33f6d10d248815728057f1946` |

---

### 3.8. Gate `G8` — Langevin FDT Equipartition, 4-Lane Cuboid `YIG/GGG` Parity & 4-Rank MPI Execution

- **Script:** `examples/validation/magnetoelastic_g8_four_lane_parity.py` (**5/5 PASS** + 4-rank MPI batch **EXIT 0**)
- **Part (a) Langevin FDT Equipartition ($\mathcal{H}_0 = T + E_{\text{pot},0}$, $t_{\text{eq}} = 30\,\text{ps} \ge 5/\Gamma_{\min} = 25\,\text{ps}$, excluding $6 N_{\text{free\_comp}}$ RBMs; strict `< 3%` across ALL 4 lanes):**
  - `fdm_gpu_cuda` (`cuda_fdm`, 32 active modes, 1.60 ns production window): $\langle E_{\text{kin}}\rangle / (\frac{1}{2}N k_B T) = \mathbf{1.0038}$, $\langle E_{\text{pot}}\rangle / (\frac{1}{2}N k_B T) = \mathbf{1.0274}$, $\langle E_{\text{tot}}\rangle / (N k_B T) = \mathbf{1.0156}$ ($\tau_{\text{int}} = 5.19$, autocorrelation-adjusted $\text{SE} = 0.0138$, max error `2.74% < 3%`), SHA-256 `14571b2bfae126edc4b9b92142c73d33505561eef6bea3ff69f36ac0e395b4a8`.
  - `fdm_cpu_reference` probe: `(kin=0.9994, pot=1.0188)` (`max_err = 1.88% < 3%`).
  - Consistent FEM mass quadrature-sampled covariance error (`2 k_B T D_h dt` with non-zero off-diagonals): `fem_cpu_native = 1.096e-2` (`1.10% < 3%`), `fem_native_gpu = 2.096e-2` (`2.10% < 3%`, 40,000 Philox cuRAND realizations).
- **Part (b) 4-Lane & MPI Parity on Cuboid `YIG(40 nm)/GGG(40 nm)` Bilayer (FP64):**

| Case ID | `resolved_execution_lane` | Measured Relative Norm | Threshold | `.zarr` Archive SHA-256 |
|---|---|---|---|---|
| `g8_parity_fdm_ref_vs_hpc_vs_gpu` | `fdm_cpu_reference` (`cpu_reference`) + `fdm_cpu_native_hpc` + `fdm_gpu_cuda` (`cuda_fdm`) | `ref↔hpc`: `m=0.0`, `u=5.924e-17`; `ref↔gpu`: `m=8.866e-17`, `u=1.865e-16` | `< 1e-11` | `30acd8cc7cc7ba29b6de0bc06bee7c092865d0b5546592f9c86f7f7db3e5ca44` |
| `g8_parity_fem_cpu_vs_fem_gpu` | `fem_cpu_native` + `fem_native_gpu` | `m = 1.523e-16`, `u = 2.719e-16` (identical conforming 768-tet mesh) | `< 1e-10` | `bb29795b1a96298f7689021eaa39331feb8b9e7b8dc9b6d3ea88b5d0794a3e4c` |
| `g8_parity_fdm_vs_fem_converged_and_spectral` | `fdm_cpu_reference` vs `fem_cpu_native` | $\langle\mathbf{m}\rangle(t)$: `7.044e-7`, $\langle\mathbf{u}\rangle$: `6.571e-14`, $\omega_{\text{3D}}$: `3.687e-5`, $\omega_{\text{1-TA}}$: `3.687e-5` ($\ge 20\,\text{PPW}$) | `< 5e-3` | `7a01d44222c4a6e97ca5f5e5f51c429f790a6a19ea6967844371405efdf0c6c5` |
| `g8_parity_mpi_n1_n2_n4_fdm_and_fem` | `fdm_cpu_native_hpc` MPI + `fem_cpu_native` (`mumps_blr`) MPI | FDM $N=1,2,4$ column halo: `1.791e-16`; FEM $N=1,2,4$ MUMPS BLR signed displacement: `4.414e-14` (`np4` $L_\infty$ `2.504e-14`, `parmetis_ncon3_ok=True`) | `< 1e-12` (FDM), `< 1e-9` (FEM) | `93fb29930afbda40660ce83423c28426f3b555603a905e6766465a3cba5a4a06` |

- **4-Rank MPI Batch Execution on `G8` (`docker-dev-mpi-script` contract):**
  - Executed directly via the host wrapper `python3 scripts/docker_dev_mpi.py --repo-root "$PWD" --port 3372 --np 4 --script examples/validation/magnetoelastic_g8_four_lane_parity.py` against `backend-1` on final build `sbb798cd7d959+9833` (`FULLMAG_API_PORT=0`, `FULLMAG_MPI_BATCH=1`, `OMP_PROC_BIND=close`, `OMP_PLACES=cores`, deterministic 1-thread Gmsh under MPI):
    - **Result:** **exit code 0**, all 4 MPI ranks `status: completed` (`problem: g8_yig_fem_cpu_mpi_4rank_mumps_blr`, `total_steps: 3`, `final_time: 6.000000e-14 s`, `final_E_ex: 3.144518e-35 J`, `final_E_total: -7.681120e-20 J`, `max_torque: 9.3937e-2 T` bit-identical across all 4 ranks).

---

## 4. Task 15b `elastic_only` Pure-Phonon Mode Qualification Summary (0 Magnets)

- **Script:** `examples/validation/test_task15b_pure_phonon_elastic_only.py` (**6/6 groups PASS**)
- **Scope:** Zero `Ferromagnet` objects (only `NonMagneticSolid` + `Elasticity`), all 4 execution lanes (`fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu`), all 4 study types (`Eigenmodes`, `FrequencyResponse`, `Quasistatic`, `Elastodynamics` time-domain with `verlet`, `imex_z`, `generalized_alpha`, `central_difference`).
- **Verified Analytical Phonon Benchmarks:**
  1. **Bulk LA / TA (`SiO2`, 4 lanes):** `Eigenmodes` (`FEM CPU`: `3.93e-14`/`9.77e-14`, `FEM GPU`: `3.63e-14`/`8.19e-14`, `FDM CPU/GPU`: `0.1666%` exact central-stencil `sinc(k*dx/2)` dispersion, CPU↔GPU `< 1e-14`, $\chi_{\text{ph}}=1.0$); `FrequencyResponse` quarter-wave resonance parity `< 1e-14`; `Quasistatic` uniaxial stretch (`< 7.74e-15` across all 4 lanes); `Elastodynamics` step wave across all 4 integrators (CPU↔GPU `< 1e-14`).
  2. **Lamb Waves ($S_0, A_0, S_1, A_1$, free `SiO2` plate, $kd \in [0.6, 5.5]$):** `0.0038%`–`0.4339%` vs Rayleigh–Lamb secular equation; FEM P1 cross-check at $kd=2.0$: $A_0$ `0.0671%`, $S_0$ `0.0062%`.
  3. **Rayleigh SAW (`SiO2` & trigonal $3m$ `YZ-LiNbO3`, $kH = 12$):** `0.1307%` (`SiO2`) and `0.0125%` (`YZ-LiNbO3`) on both `FDM CPU` and `FDM GPU` (15-digit CPU↔GPU parity).
  4. **Love Waves ($L_0, L_1$, slow-on-fast `SiO2/Si`, pure SH `pol_uy = 1.0000`):** `0.0222%`–`0.5612%` across $kd \in [1.2, 6.0]$.
  5. **Sezawa Waves ($M_{11}, M_{21}$, `SiO2/Si`, sagittal P–SV `pol_uy < 1e-24`):** `0.0260%`–`0.8191%` vs exact $6\times 6$ Farnell–Adler secular determinant.
  6. **Fail-Closed Contracts:** Python DSL, Rust `ProblemIR`, `fullmag-authoring`, REST API v2 `readiness` (`ready_to_run=true` at 0 magnets; `exchange_enabled=true` HTTP 400), Zarr `.zattrs` (`carrier_domain="mechanical_domain"`, no `m_initial.json`/`m_final.json`), and `FMVP v5` (`u`, `sigma:von_mises` HTTP 200; `m` HTTP 400).

---

## 5. Solver Defects Discovered by Physical Qualification & Resolved

### 5.1. Initial Qualification & Fix Round 1 (Baseline PR #612)

Running the strict `G1`–`G8` physics oracles and Fix Round 1 audit surfaced **5 genuine solver bugs** that were fixed in source, rebuilt inside `backend-1`, and re-verified across `G1`–`G8` plus the full regression suite:

1. **Bug #1 (`FDM GPU` stale zero `sigma_rot` in `backends/fdm/gpu/cuda/elastodynamics/workspace.cu`):** `compute_cell_h_mel_and_energies_kernel` and `kMechFieldSigmaRot` D2H readout had not wired `ws->d_cell_mel_rot`, causing `G1` Bond $SO(3)$ + Melcher rotational FD on `fdm_gpu_cuda` to miss the rotational stress variation. Fixed by wiring `d_cell_mel_rot` in kernel writeback and D2H export (`G1` `rel_err_du = 3.222e-14 < 1e-9`).
2. **Bug #2 (Conforming FEM FM+NM solid bilayers split/misclassified across `fullmag-plan`, C ABI, MFEM core/CPU/GPU, and `fullmag-runner`):** `pack_mesh_by_analysis` duplicated shared interface vertices on touching bodies and `magnetic_element_mask` / `validate_mixed_body_certificate_v2` (both Loop 1 and Loop 2 in `backends/fem/core/fem_mesh.cpp`) treated non-magnetic solid elements as magnetic, breaking `G2` Ni/Al and `G8` YIG/GGG conforming FEM bilayers. Fixed via `pack_mesh_by_analysis_with_options(..., keep_bonded_interfaces=true)` for v2 mechanics, append-only `fullmag_fem_backend_create_with_nm_markers_v1` (preserving frozen ABI struct layouts), and non-magnetic solid exclusion in MFEM + runner (`G2` Ni/Al FEM CPU/GPU `4.67e-14` / `6.14e-14` including direct Zarr `eps`/`sigma`, `G8` YIG/GGG FEM CPU↔GPU `1.52e-16` / `2.72e-16`).
3. **Bug #3 (`FDM CPU native_hpc` & `FDM GPU` 2× double-counting of `stress_free` $\Delta K_{c1}^{\text{ms}}$):** `crates/fullmag-plan/src/fdm.rs` already folds `delta_kc1_ms_j_m3` into `cubic_anisotropy_kc1`, while `crates/fullmag-runner/src/fdm/cpu/native_hpc.rs` and `crates/fullmag-runner/src/fdm/gpu/cuda/elastodynamics_binding.rs` forwarded `delta_kc1_ms_j_m3` a second time into native kernels (`ratio = 2.0` vs `fdm_cpu_reference`/`fem_cpu`/`fdm/spectral.rs`). Fixed by passing `0.0` (matching `fdm/spectral.rs`); permanently locked inside `G4` across all 5 lanes (`ratio = 1.000000000000`, `< 1.14e-12`).
4. **Bug #4 (`FEM GPU` stale host read in `build_multicomponent_rbms_and_pins` in `backends/fem/gpu/cuda/mechanics/mechanical_state.cpp`):** Calling `mfem::Vector::GetData()` / `operator()` without `.HostWrite()`/`.HostRead()` under active `mfem::Device("cuda")` left all 6 free-body RBMs unpinned (`cuDSS` singular / `eps ~ 1e115`) in `G1` free cube and `G4` free YIG on `fem_native_gpu`. Fixed with pure-host CSR multiply (`HostReadI`/`HostReadJ`/`HostReadData`) and two-pass re-orthogonalized Gram–Schmidt matching `fem_cpu_native` (`G1` free cube `fem_native_gpu` excess `6.499e-31 << 1e-26`; `G4` `fem_native_gpu` `< 1.18e-10`).
5. **Bug #5 (`FEM GPU` cross-stream initialization race in `gpu_upload_vector` / `gpu_alloc_zero` in `backends/fem/gpu/cuda/mechanics/mechanical_state.cpp`):** Removing the silent `.get(..., 0.0)` default on `fem-gpu-mechanics-probe` in `G3` surfaced an intermittent ~40% reflection jump (`1.399e-3` vs `4.448e-4`) caused by asynchronous `cudaMemset` and small ($\le 64\,\text{KB}$) staging-buffer `cudaMemcpy` calls on legacy default stream `0` racing with subsequent kernels launched on `cudaStreamNonBlocking` compute streams. Fixed by adding `cudaStreamSynchronize(nullptr)` inside the one-time setup helpers `gpu_upload_vector` and `gpu_alloc_zero` (zero hot-loop synchronization); verified deterministic `fem_gpu_cd_R = 5.298e-4 < 1e-3` and `fem_gpu_gen_alpha_R = 3.749e-4 < 1e-3` with `CUDA_LAUNCH_BLOCKING` unset.

### 5.2. PR #631 Hardening & Hardware Re-Qualification Fixes (`codex/magnetoelastic-solver-fixes`)

Full RTX 4080 SUPER re-qualification of PR #631 (strict true-residual enforcement, MPI signed-displacement parity, and Task 05–15b regression sweeps) surfaced **5 additional defects** that were fixed in source, unit-tested, rebuilt, and verified 100% green:

1. **Bug #6 (`FDM CPU` quasistatic PCG recursive vs true residual drift in `crates/fullmag-engine/src/fdm/cpu/elastodynamics/quasistatic.rs`):** On ill-conditioned multi-material bilayers (`G2` Ni/Al), the recursive PCG residual reached `rtol` while the true residual $\|b - Ku\|_2 / \|b\|_2$ remained at `4.19e-14 > 1e-14`, tripping PR #631's strict true-residual gate. Fixed by computing the true residual at convergence and performing residual-replacement PCG restarts (up to 8 restarts), backed by unit test `quasistatic_pcg_restarts_residual_to_meet_tight_true_rtol_on_bilayer` (`G2` FDM CPU max rel `1.42e-14`).
2. **Bug #7 (`FEM GPU` cuDSS single-shot direct solve residual in `backends/fem/gpu/cuda/mechanics/cudss_elastic_solver.cpp`):** Unlike `CpuMklPardisoSolver`, `CuDssElasticSolver` had no iterative refinement after direct solves, leaving `G2` Ni/Al `rel_res = 2.98e-14`. Added 2-step device-resident iterative refinement (`cublasDaxpy` on `d_r_true_`), reducing `rel_res` to `1.74e-14` (`G2` FEM GPU max rel `6.14e-14`). Also updated `G2` Ni/Al & $L/t=33$ cantilever `elastic_rtol` (`1e-12` / `1e-10`) to remain physically above the IEEE-754 FP64 conditioning floor after PR #631 eliminated silent tolerance loosening.
3. **Bug #8 (`MPI-4` non-deterministic multi-threaded Gmsh meshing in `packages/fullmag-py/src/fullmag/meshing/_gmsh_infra.py`):** `_resolve_gmsh_thread_count` honored container `FULLMAG_CPU_THREADS=4` ahead of MPI rank detection (`FULLMAG_MPI_BATCH=1`, `OMPI_COMM_WORLD_SIZE>1`, `PMIX_SIZE>1`, `PMI_SIZE>1`), causing 4 MPI ranks to generate divergent tet counts (`1168` vs `1165`) and abort `MpiMumpsElasticSolver`. Fixed precedence so MPI multi-rank forces deterministic 1-thread Gmsh + unit tests in `packages/fullmag-py/tests/test_meshing.py`; verified 4-rank `docker_dev_mpi.py --np 4` on `G8` (exit 0, bit-identical across all 4 ranks).
4. **Bug #9 (`fullmag-runner` scalar schedule allowlist missing `"E_ani"` and `"E_dmi"` in `crates/fullmag-runner/src/schedules.rs`):** Task 07 & Task 08 validation studies requesting `E_dmi` failed planning (`not executable in Phase 1`). Added `"E_ani"` and `"E_dmi"` to `collect_scalar_schedules` + unit test `scalar_schedules_accept_dmi_and_anisotropy_energies`.
5. **Bug #10 (`FDM GPU` strict workspace preflight & validation tolerances across `backends/fdm/gpu/cuda/runtime/context.cu` and Tasks 05/07/11/13):** `context_upload_prescribed_mel` omitted `context_mark_gpu_workspace_setup_complete(ctx)` (failing Task 08 strict GPU preflight); Task 07 `load_latest_field` lacked a `.zarr` fallback for GPU snapshots; Tasks 05 & 11 compared CUDA reduction energies with exact `==` instead of 1-ULP FP64 tolerances (`1e-13 * energy_scale` / `rel_tol=1e-14`); Task 13 L1590 used `count=3` instead of `count=6` under `roller_symmetry` where the lowest phonon doublet sits at `73.3 GHz` above the 4 lowest magnon modes. All fixed and verified 100% PASS across Tasks 05, 07–15b, hex, FFI ABI, and IR contracts.

### 5.3. v2.1 Coupled FEM HBAR `FrequencyResponse` Qualification (`codex/v21-fem-hbar-g6-fr`, 2026-12-04)

Executed on `NVIDIA GeForce RTX 4080 SUPER` (`sm_89`, build `0.1.0-dev.20261204.gfc0e4e97cd4a.dirty.sd1dfa0c6c90a+9834`, `source_snapshot_sha256 = d1dfa0c6c90a087a28a3afd490ed7e2f2eb797bc3803b68eb7f16554b346e183`, single-OpenMP `libgomp.so.1` ONLY):
- Fixed 5 coupled FEM `FrequencyResponse` defects for multi-body FM+NM bilayers (`G6-B1`..`G6-B5`): union-CSR single symbolic `oneMKL PARDISO mtype=13` Phase 11 factorization across frequency sweeps (with real-split `MUMPS` MPI fallback and proper `cudss_npivots = -2` -> `"not_applicable"` on CPU), single symbolic `cuDSS CUDSS_C_64F` analysis on GPU, masking non-magnetic solid nodes out of equilibrium-field checks in `crates/fullmag-runner/src/fem/magnon_polaron.rs`, and exposing complex `u_complex` / `delta_m_complex` Zarr payloads alongside exact SI block residuals.
- **Verification:** Gate `G6` **7/7 PASS** (`g6_active_hbar_coupled_frequency_response_fem_cpu_and_gpu`: `f_peak = 1.1343 GHz` vs Mason `1.1343 GHz` (`0.000%`), `peak/off = 28.1×`, `FEM CPU ↔ FEM GPU = 3.40e-11`, `max_block_residual = 2.98e-13`, `NPIVOTS = 0`, Zarr SHA-256 `bcadee9df0f1bad5098cb04262cc63cbd5b73ce1f6b3f2f4cd97f59f824955fa`) + Task 13 FEM magnon–polaron suite **6/6 PASS**.
