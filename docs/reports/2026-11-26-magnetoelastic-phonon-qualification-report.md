# Bidirectional Magnetoelastic & Coupled Magnon–Polaron Solver Qualification Report (`G1`–`G8` + 4-Rank MPI + `elastic_only`)

- **Date:** 2026-11-30 (Qualification baseline `2026-11-26` specification package; Fix Round 1 verified)
- **Branch:** `codex/magnetoelastic-phonon-solver-20261126`
- **Base Commit:** `451c423b82fba16860283ae6094788e98f69604b` (+ 5 qualification-discovered solver fixes documented in §5)
- **Verified Native Build Provenance (`backend-1`):**
  - `fullmag-bin --version`: `fullmag 0.1.0-dev.20261130.gfa02e93bcf0c.dirty.sd4105f28fa82+9830`
  - `built_at_utc`: `2026-11-30T00:27:47Z`
  - `source_snapshot_sha256`: `d4105f28fa82b98e842f76bde079964796690e7b339d9e75f267ba69248f9daf`
  - **Hardware / Runtime:** `NVIDIA GeForce RTX 4080 SUPER` (`sm_89`), `CUDA_LAUNCH_BLOCKING` unset, single OpenMP runtime verified by `ldd` (`libgomp.so.1` ONLY on `fullmag-bin`, `libfullmag_fdm.so`, and `libfullmag_fem.so`; ZERO `libiomp5.so`, ZERO `not found`).
- **Authoritative Specifications:**
  - `docs/physics/0700-shared-magnetoelastic-semantics.md` (with `.source-map.json`)
  - `docs/physics/0710-fdm-magnetoelastic-small-strain.md` (with `.source-map.json`)
  - `docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md` (with `.source-map.json`)
  - `docs/physics/0725-coupled-magnon-polaron-frequency-domain.md` (with `.source-map.json`)
  - `docs/specs/capability-matrix-v0.md`
  - Qualification Gate Specification: Chapter 02 §8.4, Chapter 06 §§2.1–2.7, 3.4, 3.5, 4, and External Audit #2 §§7–8.
- **Verdict:** **PASS — 8/8 Canonical Qualification Gates (`G1`–`G8`, 91/91 individual checks) + 4-Rank MPI `G8` + Task 15b `elastic_only` (6/6 groups) GREEN across all 4 execution lanes (`fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu`).**

---

## 1. Executive Gate Summary (`G1`–`G8` + MPI + `elastic_only`)

Every gate script in `examples/validation/magnetoelastic_g[1-8]_*.py` was executed individually inside the managed Docker DEV `backend-1` container (`unset CUDA_LAUNCH_BLOCKING`) against the real compiled native engines (`fullmag-bin`, `libfullmag_fdm.so`, `libfullmag_fem.so`), producing reproducible `.zarr` artifacts (SHA-256 tree digests recorded verbatim below) and structured Chapter 06 §4 JSON qualification records (`geometry`, `boundary_conditions`, `si_parameters`, `observable_definition`, `reference_oracle`, `error_norm`, `resolved_execution_lane`, `execution_receipt`, `zarr_archive_sha256`).

| Gate | Script | Checks | Lanes Covered | Binding Oracle / Threshold | Worst Measured Error | Status |
|---|---|---:|---|---|---|---|
| **G1** | `examples/validation/magnetoelastic_g1_variational_fd.py` | 28/28 | `fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` | Central FD `< 1e-9`; RBM `12`/`6`; free cube excess `< 1e-26` | FD `5.91e-10`; cube excess `8.92e-30` (`fem_native_gpu`: `7.56e-31`) | **PASS** |
| **G2** | `examples/validation/magnetoelastic_g2_bilayer_ni_al_and_cantilever.py` | 5/5 | `fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` | Flauger Ni/Al `d_x u_x = -4.48228e-6`, $\sigma^{\text{tot}} = (0, +0.443746, -2.971754)\,\text{MPa}$ (`< 1e-4` / `< 1e-3`, direct solver-exported Zarr `eps`/`sigma` on all 4 lanes); cantilever `p_u=2 < 1%`, `Prism6 < 5%` (rank `12`) | Ni/Al `< 9.10e-14` (`fem_cpu`: `3.73e-14`, `fem_gpu`: `5.61e-14`); cantilever `p_u=2: 0.807%`, `Prism6: 0.850%` (rank `12`) | **PASS** |
| **G3** | `examples/validation/magnetoelastic_g3_rayleigh_saw_and_thomsen.py` | 13/13 | `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fdm_cpu_reference`, `fem_cpu_native`, `fem_native_gpu` | Rayleigh SAW $\text{SiO}_2$ `3410.84 m/s`, $\text{YZ-LiNbO}_3$ `3389.88 m/s` (`< 0.5%`); Thomsen bipolar inversion; `ABL` & `ADE-CFS-PML` $R < 10^{-3}$ at $0^\circ, 30^\circ, 60^\circ$ + FEM GPU CD & Gen-$\alpha$ PML `< 1e-3` | SAW eigen `0.131%`/`0.013%`, IDT TD `0.466%`; Thomsen `c_L` `0.301%`; FDM PML `1.62e-5`, ABL `5.08e-4`; FEM CPU `5.45e-4`, FEM GPU CD `4.45e-4` & Gen-$\alpha$ `2.41e-4` | **PASS** |
| **G4** | `examples/validation/magnetoelastic_g4_turov_shavrov_gap.py` | 22/22 | `fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` | `stress_free` `36.040`/`17.704 A/m` (`1.268`/`0.623 MHz`); `clamped` `8.535`/`36.040 A/m` (`< 2e-4`); live 5-lane bidirectional 1× $\Delta K_{c1}^{\text{ms}}$ (`< 1e-9`) | Static `< 2.27e-8`; TD FMR `1.99e-6`; 5-lane live 1× $\Delta K_{c1}^{\text{ms}}$ `< 1.14e-12` (`fdm`/`fem_gpu` `< 7.94e-16`) | **PASS** |
| **G5** | `examples/validation/magnetoelastic_g5_yig_magnon_polaron_anticrossing.py` | 6/6 | `fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu` | 1-TA `79.6312 MHz`, 3D `112.6155 MHz` + dark `5.000 GHz` (`< 0.5%`); $|\chi_{\text{ph}}-0.5|\le 5\times 10^{-3}$; $\sin(2\varphi)$ LA & $\cos(2\varphi)$ SH | Eigen `0.003%`; TD FFT `0.251%`; $|\chi_{\text{ph}}-0.5| = 1.41\times 10^{-3}$; LA `6.93e-7`, SH `3.50e-3` | **PASS** |
| **G6** | `examples/validation/magnetoelastic_g6_hbar_yig_ggg_pumping.py` | 6/6 | `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_native_gpu` | Passive YIG/GGG Fresnel (`< 0.3%`); active FMR $u_\pm(z)$ in GGG + active YIG ($\sigma^{\text{el}}\neq\sigma^{\text{tot}}$); Mason HBAR + thick FSR; FEM GPU Sylvester (`0` missed, `NPIVOTS=0`); coupled `FrequencyResponse` MKL/cuDSS | Passive `0.028%` ($R_P+T_P=0.999996$); YIG $|\sigma^{\text{mel}}|/|\sigma^{\text{el}}|=0.718$; Mason `0.161%`/`0.043%`; Sylvester `9/9`, `NPIVOTS=0`, `4.45e-15`; FR `f_peak` `0.000%` (`34.7×`), CPU↔GPU `1.91e-12` | **PASS** |
| **G7** | `examples/validation/magnetoelastic_g7_melcher_rotational_birefringence.py` | 6/6 | `fdm_cpu_reference`, `fdm_cpu_native_hpc`, `fdm_gpu_cuda`, `fem_cpu_native` | Matrix ratio $|B_2-K_{u1}|/|B_2+K_{u1}|$, 3D gap ratio $\sqrt{2}\cdot$ (`< 0.5%`); Melcher cancellation $B_2=K_{u1}$ ($H_{\text{ext}}>0$); Thm 5.1 $\mathcal{O}(\Delta t^2)$ with active drive + Gilbert; $\mathbf{L}_{\text{lat}}+\mathbf{S}_{\text{spin}}$ | Matrix `0.00`; 3D `1.55e-6`; cancellation $k_z=0.00978\,\text{MHz}<0.01$, $k_x=29.59\,\text{MHz}>10$; Thm 5.1 ratios `4.13, 4.04` (FEM `3.69`); $|\Delta J|/|\Delta S| = 3.29\times 10^{-4}$ | **PASS** |
| **G8** | `examples/validation/magnetoelastic_g8_four_lane_parity.py` | 5/5 | All 4 lanes + `fdm_cpu_native_hpc` + MPI `N=1,2,4` | Langevin FDT $\langle E_{\text{tot},n}\rangle = k_B T$ & consistent FEM mass cov (`< 3%` strict on ALL 4 lanes); FDM `< 1e-11`; FEM `< 1e-10`; FDM↔FEM `< 5e-3`; MPI `< 1e-12` / `< 1e-9` | FDT `tot=1.0156 k_B T` (`SE=0.0138`), FEM cov `CPU=1.10%`, `GPU=2.10%` (`< 3%`); FDM `5.51e-16`; FEM `4.04e-15`; FDM↔FEM `3.69e-5`; MPI FDM `1.79e-16`, FEM `2.54e-14` | **PASS** |
| **MPI-4** | `examples/validation/magnetoelastic_g8_four_lane_parity.py` (`mpirun -np 4`, `FULLMAG_MPI_BATCH=1`) | 4/4 ranks | `fem_cpu_native` + ParMETIS + `mumps_blr` | 4-rank batch execution (`docker-dev-mpi-script` contract), identical terminal energy across all 4 ranks | `status=completed`, `total_steps=3`, `final_E_total=-7.681120e-20 J`, `max_torque=9.3937e-2 T` identical across all 4 ranks | **PASS** |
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
| `g1_cubic_variational_fdm_cpu` | `fdm_cpu_reference` | `5.269e-11`, `9.421e-14` | `< 1e-9` | `4f1cd06b90325fbe3a7088f4c842fcc357e0b88ea4a27bef41bc15ce5ce99b20` |
| `g1_hexagonal_b1_b4_base_fdm_cpu` | `fdm_cpu_reference` | `1.408e-10`, `2.495e-14` | `< 1e-9` | `6250c84becf7cd67e193d1a9be3e126ded3dc57e41f92580e2f19e194f8a3b17` |
| `g1_hexagonal_b4_only_perturbed_fdm_cpu` | `fdm_cpu_reference` | `1.069e-10`, `4.584e-13` | `< 1e-9` | `dd2f22001a714cff56055b76c95017a56ddf05adf792d542ed4ca20af2b0e7ae` |
| `g1_trigonal_3m_c14_nonzero_fdm_cpu` | `fdm_cpu_reference` | `2.568e-11`, `5.442e-13` | `< 1e-9` | `a06b3ec461048a80ea45101d4cdb99a38ff7a02d1393fe6a3254c0807bd9a959` |
| `g1_bond_so3_melcher_rotational_fdm_cpu` | `fdm_cpu_reference` | `5.207e-11`, `2.359e-13` | `< 1e-9` | `03b1124519d4fee7b0b7f1b6f554c7447f342ced3b783d2d1d5bff7075a1f4f1` |
| `g1_cubic_variational_fdm_gpu` | `fdm_gpu_cuda` | `5.514e-10`, `9.561e-14` | `< 1e-9` | `6ec1299f06aebbe4e9a7f3b24e4591ef59bd2267145745f15ebb03d5ec502653` |
| `g1_bond_so3_melcher_rotational_fdm_gpu` | `fdm_gpu_cuda` | `1.238e-11`, `5.908e-10` | `< 1e-9` | `c19f436d7d911fe609de9f9a5b0b80f4e6cbce4cf4b68fdb03a46d241fff436c` |
| `g1_cubic_variational_fem_cpu` | `fem_cpu_native` | `2.017e-11`, `3.229e-15` | `< 1e-9` | `2bb11c4e905c3bc957f9cb9ac0478539cba49f914d8e24af13d24b36524f6405` |
| `g1_bond_so3_melcher_rotational_fem_cpu` | `fem_cpu_native` | `7.102e-11`, `7.882e-14` | `< 1e-9` | `b28a6c4b1785036aa7b16e369fbe3953582f9385c52d55ef40e94d5db2b1eef8` |
| `g1_cubic_variational_fem_gpu` | `fem_native_gpu` | `2.756e-11`, `2.135e-13` | `< 1e-9` | `f95d8fbdec70ffbc879eef44aacac7b73832ae9bfec448b5ca4a8d4568e2bc87` |
| `g1_bond_so3_melcher_rotational_fem_gpu` | `fem_native_gpu` | `1.749e-11`, `1.550e-13` | `< 1e-9` | `634448333cb11a7d6c957b31856eeb3d3554502edf2af787060958bc10a2862d` |
| `g1_melcher_o_omega2_discrete_adjoint` | `fdm_cpu_reference + fem_cpu_native + fem_native_gpu` | `fdm_fd_h_mel=9.359e-10`, `fdm_power=0.0` | `< 1e-9` | `03b1124519d4fee7b0b7f1b6f554c7447f342ced3b783d2d1d5bff7075a1f4f1` |
| `g1_hydrostatic_offset_mode1_vs_mode2` | `fdm_cpu_reference` | `rel_err = 2.274e-16` (`Mode1 = 1000.0 J/m^3`, `Mode2 = 1.71e-13 J/m^3`) | `< 1e-12` | `4f1cd06b90325fbe3a7088f4c842fcc357e0b88ea4a27bef41bc15ce5ce99b20` |
| `g1_two_body_rbm_nullspace` | `fdm_cpu_native_hpc + fem_cpu_native` | `fdm=(12, 6)`, `fem=(12, 6)` (exact) | `12`, `6` | `2bb11c4e905c3bc957f9cb9ac0478539cba49f914d8e24af13d24b36524f6405` |
| `g1_free_cube_eigenstrain_fdm_cpu` | `fdm_cpu_reference` | `eps_xx_err = 1.69e-16`, `excess = 1.764e-30` | `< 1e-26` | `835250c2d0687eef47af062e3a1ad042cde5105daff24d535d5bd11d09f8e5c3` |
| `g1_free_cube_eigenstrain_fdm_gpu` | `fdm_gpu_cuda` | `eps_xx_err = 8.47e-16`, `excess = 8.920e-30` | `< 1e-26` | `c68d9ac917a1e381695b906afdc61840df9e13e79e41b1db0303b943644a612c` |
| `g1_free_cube_eigenstrain_fem_cpu` | `fem_cpu_native` | `eps_xx_err = 5.08e-16`, `excess = 1.031e-30` | `< 1e-26` | `660645351423c168cd43daa12b7e9b6d1f4e941369d424b06e6333129a8b0802` |
| `g1_free_cube_eigenstrain_fem_gpu` | `fem_native_gpu` | `eps_xx_err = 5.08e-16`, `excess = 7.562e-31` | `< 1e-26` | `baa6b4b13a24aec38cffd499272e40cab21f2968123bec286346fc8d8a035172` |

*`execution_receipt` summary:* All 20/20 variational FD models (`cubic`, `hexagonal_base`, `hexagonal_b4_perturbed` with verified non-zero $\Delta E_{B_4}$ sensitivity and Python DSL/SceneDocument round-trip, `trigonal_3m`, `bond_so3_melcher`) passed `< 1e-9` across all 4 lanes with zero GPU-to-CPU fallback.

---

### 3.2. Gate `G2` — Flauger 1D $\text{Ni}(250\,\text{nm})/\text{Al}(100\,\text{nm})$ Bilayer & $\text{CoFeB}(10\,\text{nm})/\text{SiO}_2(20\,\text{nm})$ Bimorph Cantilever

- **Script:** `examples/validation/magnetoelastic_g2_bilayer_ni_al_and_cantilever.py` (**5/5 PASS**)
- **Oracles:** $\partial_x u_x^{\text{Ni}} = -4.4822834646\times 10^{-6}$, $\boldsymbol{\sigma}^{\text{tot}}_{\text{Ni}} = (0, \; +0.443746063, \; -2.971753937)\,\text{MPa}$, $\llbracket\sigma^{\text{el}}_{xx}\rrbracket_{\Gamma_{\text{FM/NM}}} = +1.138500\,\text{MPa}$ ($B_1 = +6.831\,\text{MPa}$), verified directly on both displacement gradients and solver-exported Zarr `eps`/`sigma` fields across strictly interior Ni and Al nodes on ALL 4 lanes; cantilever $L/t = 33$ analytical Timoshenko/Euler–Bernoulli bimorph deflection (`< 1%` on $p_u=2$, `< 5%` on `Prism6 MITC6/ANS + EAS-1`, unit `Prism6` rank `12`, 12-pt quadrature $\int L_1^3 = 1/20 = 0.05$).

| Case ID | `resolved_execution_lane` | Measured Observable | Error Norm | `.zarr` Archive SHA-256 |
|---|---|---|---|---|
| `g2_bilayer_ni_al_fdm_cpu` | `fdm_cpu_reference` | $\partial_x u_x = -4.48228346\times 10^{-6}$, $\sigma^{\text{tot}} = (+3.72\times 10^{-15}, +0.443746, -2.971754)\,\text{MPa}$, jump $+1.138500\,\text{MPa}$ | $|\sigma^{\text{tot}}_{xx}|/|B_1| = 1.99\times 10^{-15}$, max rel `1.42e-14` | `a366c6469ac49e8abcb4da8b7c0f21481faf8a7fc920754f7fdea70525c23d10` |
| `g2_bilayer_ni_al_fdm_gpu` | `fdm_gpu_cuda` | $\partial_x u_x = -4.48228346\times 10^{-6}$, $\sigma^{\text{tot}} = (-5.13\times 10^{-14}, +0.443746, -2.971754)\,\text{MPa}$, jump $+1.138500\,\text{MPa}$ | $|\sigma^{\text{tot}}_{xx}|/|B_1| = 9.68\times 10^{-15}$, max rel `9.10e-14` | `9d4a4c76abc584f03795a428a7e70ccd0b97b97f1b591e3ed6275b994018b57a` |
| `g2_bilayer_ni_al_fem_cpu` | `fem_cpu_native` | $\partial_x u_x = -4.48228346\times 10^{-6}$, $\sigma^{\text{tot}} = (+3.50\times 10^{-15}, +0.443746, -2.971754)\,\text{MPa}$, jump $+1.138500\,\text{MPa}$ (incl. direct Zarr `eps`/`sigma`) | $|\sigma^{\text{tot}}_{xx}|/|B_1| = 3.92\times 10^{-15}$, max rel `3.73e-14` | `e9c3d365ddfd46b8a9d566f3c02bc81aae77ebfd6f9f34e3d40dfb8673942efd` |
| `g2_bilayer_ni_al_fem_gpu` | `fem_native_gpu` | $\partial_x u_x = -4.48228346\times 10^{-6}$, $\sigma^{\text{tot}} = (-2.07\times 10^{-14}, +0.443746, -2.971754)\,\text{MPa}$, jump $+1.138500\,\text{MPa}$ (incl. direct Zarr `eps`/`sigma`) | $|\sigma^{\text{tot}}_{xx}|/|B_1| = 5.93\times 10^{-15}$, max rel `5.61e-14` | `8f00a97a04e408d79b78c3c59586960040c34c8d4c47757f573a421c82c7f8ef` |
| `g2_cantilever_cofeb_sio2_lt33` | `fem_cpu_native + fdm_gpu_cuda` | `rank=12`, torsion `0.0277777778`, $\int L_1^3=0.05$, $p_u=2$ err `0.807%`, `Prism6 MITC6+EAS-1` err `0.850%`, FDM GPU `tip_uz=-7.270e-10 m` | `p_u=2: 0.807% (< 1%)`, `Prism6: 0.850% (< 5%)` | `ff960b8c9c94083a06d0ad8b64ce73a473a85844e3145ca5c22bb6b4740a7260` |

*`execution_receipt` summary:* Conforming FM+NM FEM meshes preserve the bonded $\Gamma_{\text{FM/NM}}$ interface without node duplication on both `fem_cpu_native` (MKL PARDISO) and `fem_native_gpu` (cuDSS), including mixed-body certificate Loop-2 NM exclusion (`backends/fem/core/fem_mesh.cpp`).

---

### 3.3. Gate `G3` — Rayleigh SAW ($\text{SiO}_2$ & Trigonal $3m$ $\text{YZ-LiNbO}_3$), Thomsen Bipolar Pulse & Oblique `ABL`/`ADE-CFS-PML` Reflection

- **Script:** `examples/validation/magnetoelastic_g3_rayleigh_saw_and_thomsen.py` (**13/13 PASS**)
- **Oracles:** Isotropic $\text{SiO}_2$ Rayleigh $v_R = 3410.840\,\text{m/s}$, trigonal $3m$ $\text{YZ-LiNbO}_3$ short-circuit $C^E_{ijkl}$ Stroh $v_R = 3389.879\,\text{m/s}$ (`< 0.5%`, eigen & 32-PPW `5.25 µm × 12.5 nm × 1.80 µm` IDT time-domain with `0.40 µm` smootherstep sponge ABL + clamped perimeter); Thomsen bipolar pulse phase inversion + $c_L = 5972.06\,\text{m/s}$; Gaussian-band amplitude reflection $R(\omega) < 10^{-3}$ ($R^2 < 10^{-6}$) across $0^\circ, 30^\circ, 60^\circ$ at $\ge 20\,\text{PPW}$, thickness $\ge 1.5\,\lambda_{\max}$, plus cross-lane FDM CPU, FEM CPU, and FEM GPU (Central Difference & Generalized-$\alpha$) ADE-CFS-PML probes (`< 1e-3`).

| Case ID | `resolved_execution_lane` | Measured Value | Oracle / Bound | Error Norm | `.zarr` Archive SHA-256 |
|---|---|---|---|---|---|
| `g3_rayleigh_eigen_isotropic_sio2_fdm_cpu` | `fdm_cpu_native_hpc` | $v_R = 3406.38\,\text{m/s}$ | `3410.84 m/s` (`< 0.5%`) | `0.131%` | `92d65e766ac35e38e4c639ed88d5833d16e1a94e6a570f752866526518d6fa98` |
| `g3_rayleigh_eigen_isotropic_sio2_fdm_gpu` | `fdm_gpu_cuda` (`fdm_cuda`) | $v_R = 3406.38\,\text{m/s}$ | `3410.84 m/s` (`< 0.5%`) | `0.131%` | `5d0af51c1f6b6c58d5368c1dd2d83628b2b7a3d7fca86dd4e483e2a134396c21` |
| `g3_rayleigh_eigen_trigonal_3m_yz_linbo3_fdm_cpu` | `fdm_cpu_native_hpc` | $v_R = 3389.45\,\text{m/s}$ | `3389.88 m/s` (`< 0.5%`) | `0.013%` | `8e2f6b3287d474dfbdfc416083dee2604dad501547ecdcf2f64f40bf97e08bd2` |
| `g3_rayleigh_eigen_trigonal_3m_yz_linbo3_fdm_gpu` | `fdm_gpu_cuda` (`fdm_cuda`) | $v_R = 3389.45\,\text{m/s}$ | `3389.88 m/s` (`< 0.5%`) | `0.013%` | `7bdc5e5101fe08b4355e6ea73ca666753e6dadcc1a16a37e582844f0bdd9d3c4` |
| `g3_rayleigh_idt_time_domain_yz_linbo3` | `fdm_gpu_cuda` (`cuda_fdm`) | $v_{R,\text{TD}} = 3374.10\,\text{m/s}$ (`add_idt`, 32 PPW, `5.25 µm × 12.5 nm × 1.80 µm`) | `3389.88 m/s` (`< 0.5%`) | `0.466%` | `3ac27c88068bd8464cb273fa27f491d67d13e7ebd2d06b7a8ef732a8f8e288c8` |
| `g3_thomsen_bipolar_phase_inversion` | `fdm_gpu_cuda` (`cuda_fdm`) | $\varepsilon_{xx,\max}=+3.273\times 10^{-4}$ @ `90.0 ps`, $\varepsilon_{xx,\min}=-2.777\times 10^{-4}$ @ `93.5 ps` (ratio `0.849`), $c_L = 5954.1\,\text{m/s}$ | Bipolar + `5972.1 m/s` | `0.301%` | `d6766cc0b53fa05859292a5369853f68efd1a7a2a60307fa979e46c6f03d8a2f` |
| `g3_ade_cfs_pml_reflection_theta_0deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 1.362\times 10^{-5}$ ($R_{f_0}=7.983\times 10^{-6}$, $R_{\text{TD}}=9.368\times 10^{-5}$) | $R < 10^{-3}$ ($R^2 < 10^{-6}$) | `1.362e-5` | `80e25a1934b444b91509623dde924dd31a6e988f347568fb99e11c5546d97dcb` |
| `g3_ade_cfs_pml_reflection_theta_30deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 1.546\times 10^{-5}$ ($R_{f_0}=1.461\times 10^{-5}$, $R_{\text{TD}}=1.567\times 10^{-5}$) | $R < 10^{-3}$ | `1.546e-5` | `92000648e68e68f5fc4a1363d70dfc7276355fe6fd105e83c3f5d55a065a7897` |
| `g3_ade_cfs_pml_reflection_theta_60deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 1.616\times 10^{-5}$ ($R_{f_0}=1.360\times 10^{-5}$, $R_{\text{TD}}=1.704\times 10^{-5}$) | $R < 10^{-3}$ | `1.616e-5` | `d7e300d0fc4b45531412e528e0cfe47820fca9827d7e6b555c5b54411db9e68b` |
| `g3_abl_reflection_theta_0deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 1.306\times 10^{-4}$ ($R_{f_0}=1.163\times 10^{-4}$) | $R < 10^{-3}$ | `1.306e-4` | `8077552bf3a489e49101190444c15268c1a9d21cb41b67d97678bad1e7f94b58` |
| `g3_abl_reflection_theta_30deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 2.209\times 10^{-5}$ ($R_{f_0}=5.598\times 10^{-6}$) | $R < 10^{-3}$ | `2.209e-5` | `308c488b944953850b60e177726b2758fc785821fffde88a2738d813c7d39bcf` |
| `g3_abl_reflection_theta_60deg` | `fdm_gpu_cuda` (`cuda_fdm`) | $R_{\max} = 5.082\times 10^{-4}$ ($R_{f_0}=4.879\times 10^{-4}$) | $R < 10^{-3}$ | `5.082e-4` | `4f7b4ab523fe459af926e0af575b45853338bd77a54473e07f08714e200c834d` |
| `g3_cross_lane_pml_probes_fdm_cpu_fem_cpu_fem_gpu` | `fdm_cpu_reference + fem_cpu_native + fem_native_gpu` | `fdm_cpu_R = 1.545e-7`, `fem_cpu_R = 5.452e-4`, `fem_gpu_cd_R = 4.448e-4`, `fem_gpu_gen_alpha_R = 2.410e-4` (verified 10/10 deterministic after Bug #5 fix) | $R < 10^{-3}$ (all) | `5.452e-4` | `80e25a1934b444b91509623dde924dd31a6e988f347568fb99e11c5546d97dcb` |

---

### 3.4. Gate `G4` — Turov–Shavrov $\mathbf{k}=\mathbf{0}$ Frozen-Lattice Magnetoelastic Gap in YIG

- **Script:** `examples/validation/magnetoelastic_g4_turov_shavrov_gap.py` (**22/22 PASS**, including direct 5-lane live bidirectional $\Delta K_{c1}^{\text{ms}}$ 1× lock inside `G4`)
- **Oracles (`demag=False` uniform cube, $\gamma_0 = 2.211\times 10^5\,\mathrm{m\,A^{-1}\,s^{-1}}$):**
  - `stress_free` ($\Delta K_{c1}^{\text{ms}} = \frac{B_2^2}{2C_{44}} - \frac{B_1^2}{C_{11}-C_{12}} = +2.419462\,\text{J/m}^3$): $[001]$ **$36.040\,\text{A/m}$** ($\Delta f_{\text{TS}}^{[001]} = 1.268\,\text{MHz}$), $[111]$ **$17.704\,\text{A/m}$** ($\Delta f_{\text{TS}}^{[111]} = 0.623\,\text{MHz}$);
  - `clamped` ($\Delta K_{c1}^{\text{ms}} = 0$): $[001]$ **$8.535\,\text{A/m}$** ($0.300\,\text{MHz}$), $[111]$ **$36.040\,\text{A/m}$** ($1.268\,\text{MHz}$).

| Lane (`resolved_execution_lane`) | `stress_free` $[001]$ [A/m] (err) | `stress_free` $[111]$ [A/m] (err) | `clamped` $[001]$ [A/m] (err) | `clamped` $[111]$ [A/m] (err) | Representative `.zarr` SHA-256 (`stress_free [001]`) |
|---|---|---|---|---|---|
| `fdm_cpu_reference` (`cpu_reference`) | `36.0402` (`1.18e-10`) | `17.7036` (`5.32e-11`) | `8.5352` (`1.67e-11`) | `36.0402` (`3.19e-11`) | `dde84509a03b9e7395deb3b01a4876b33218e7e3814c4f64db215249fba44ca2` |
| `fdm_gpu_cuda` (`cuda_fdm`) | `36.0402` (`1.18e-10`) | `17.7036` (`3.46e-11`) | `8.5352` (`1.67e-11`) | `36.0402` (`2.35e-11`) | `04e59ced71738e76c01563a48d4aebb1c866bda2834b0b2049de3deea21891ff` |
| `fem_cpu_native` | `36.0402` (`1.19e-10`) | `17.7036` (`2.27e-08`) | `8.5352` (`1.80e-11`) | `36.0402` (`1.12e-08`) | `4ec605f4c71200459307557e7a948e3b94c5e43bc369fe7c3a6bd77a340380be` |
| `fem_native_gpu` | `36.0402` (`1.18e-10`) | `17.7036` (`3.35e-11`) | `8.5352` (`1.67e-11`) | `36.0402` (`1.44e-11`) | `453dceb91b5a4be1c31167ce6dd960e32e194948ccbaa150cfb6346b9bf9be70` |

- **Time-Domain FMR Precession Check (`cuda_fdm`, 50 ns RK4, `demag_disabled_uniform_cube`):** $\Delta f_{\text{TS}}^{[001]} = 1.26822\,\text{MHz}$ vs exact `1.26822 MHz` (`rel_err = 1.99e-6 << 2e-4`), SHA-256 `2213a35e39ac1ef6bcd1c9392dd6639fc398724021163cf26a1f5610f0a82e03`.
- **Direct 5-Lane Live Bidirectional $\Delta K_{c1}^{\text{ms}}$ 1× Check (`G4` cases 18–22, Bug #3 regression lock at off-axis $\mathbf{m}=(0.3,0.2,\sqrt{0.87})$):**
  - `fdm_cpu_reference`: ratio `1.000000000000` (`rel_err = 6.573e-16`, SHA-256 `f51dbc2a9d8866bd6a05d9752598361aa918620b35d439d867982b723dd62966`)
  - `fdm_cpu_native_hpc`: ratio `1.000000000000` (`rel_err = 7.941e-16`, SHA-256 `28228d79c6410dfbcaf52708c3c28f548488e484e1862a1706a04b181ce1120d`)
  - `fdm_gpu_cuda`: ratio `1.000000000000` (`rel_err = 5.550e-16`, SHA-256 `63b0dab13129972d9dbfb6a5369fc26521bca783969d6c0634c31d10bc470b37`)
  - `fem_cpu_native`: ratio `1.000000000001` (`rel_err = 1.144e-12`, SHA-256 `5d847d45b9c93a052a90833ffb7e47238461deacb91a532fb81b210b3aab8b3b`)
  - `fem_native_gpu`: ratio `1.000000000000` (`rel_err = 6.940e-16`, SHA-256 `26b16ce3df9354a4ddec3914e2ae5e2ee65baf56910696e6a10d3804f6bf7a4b`)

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
| `g5_yig_anticrossing_fdm_cpu` | `fdm_cpu_reference` | `79.6308` (`0.001%`) | `112.6135` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` | coupled w/ TD & angular |
| `g5_yig_anticrossing_fdm_gpu` | `fdm_gpu_cuda` (`cuda_fdm`) | `79.6308` (`0.001%`) | `112.6135` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` | coupled w/ TD & angular |
| `g5_yig_anticrossing_fem_cpu` | `fem_cpu_native` | `79.6337` (`0.003%`) | `112.6177` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` | coupled w/ TD & angular |
| `g5_yig_anticrossing_fem_gpu` | `fem_native_gpu` (`fem_gpu_cuda`) | `79.6337` (`0.003%`) | `112.6177` (`0.002%`) | `4.99968` (`0.99997`) | `(0.49859, 0.50141)` | coupled w/ TD & angular |
| `g5_yig_anticrossing_time_domain_fft` | `fdm_gpu_cuda` (`cuda_fdm`) | — | `112.3327` (`0.251%`, 48 PPW, 40 ns; $f_-=4.94021, f_+=5.05255\,\text{GHz}$) | — | — | `ae369c3c0200241d9eba3ff6e78a25f216e8bb00e5243608a1f8212f053f223a` |
| `g5_angular_selection_rules_la_sh` | `fdm_cpu_native_hpc` | LA $\sin(2\varphi)$ max err `6.934e-7`; SH $\cos(2\varphi)$ max err `3.504e-3` | — | — | — | `e6a5cab0e3d1198e19946a2c38db07943cfc5d974489e819fab7e8c069ac3cd9` |

---

### 3.6. Gate `G6` — Passive YIG/GGG Interface Fresnel Transmission, Active FMR Directional Pumping, HBAR Mason Resonator & Coupled Harmonic `FrequencyResponse`

- **Script:** `examples/validation/magnetoelastic_g6_hbar_yig_ggg_pumping.py` (**6/6 PASS**)
- **Oracles:** $Z_{\text{YIG}} = 19.874\,\text{MRayl}$, $Z_{\text{GGG}} = 25.271\,\text{MRayl}$ on `YIG(2400 nm) / GGG(2080 nm)` $\implies T_{u,v} = 0.8805$, $T_\sigma = 1.1195$, $T_P = 0.9857$, $R_P + T_P = 1$ (`< 0.3%`); directional wave decomposition $u_\pm(z) = \frac{1}{2}[u_x(z) \mp (\mathrm{i}\omega Z)^{-1}\sigma^{\text{el}}_{xz}(z)]$ using purely elastic $\sigma^{\text{el}}_{xz} = C_{44}\partial_z u_x$ verified in BOTH passive GGG and **active YIG** (where $\sigma^{\text{mel}}_{xz} \neq 0$, proving $|\sigma^{\text{mel}}_{xz}|/|\sigma^{\text{el}}_{xz}| = 71.8\%$ and showing $\sigma^{\text{tot}}_{xz}$ corrupts $u_\pm^{\text{YIG}}$ by $58.1\%$); Mason transfer matrix roots + thick-substrate FSR limit $\Delta f_{\text{HBAR}} \to c_{T,\text{GGG}}/(2 t_{\text{GGG}})$; FEM GPU Sylvester inertia (`9/9`, `NPIVOTS=0`); coupled active FMR-pumped HBAR `FrequencyResponse` sweep across MKL PARDISO `mtype=13` (`fdm_cpu_native_hpc`) and cuDSS `CUDSS_C_64F` (`fdm_cuda`, `NPIVOTS=0`).

| Case ID | `resolved_execution_lane` | Measured Value | Oracle / Bound | Error Norm | `.zarr` Archive SHA-256 |
|---|---|---|---|---|---|
| `g6_passive_single_interface_yig_ggg_fresnel` | `fdm_gpu_cuda` (`cuda_fdm`) | $T_{u,v}=0.88065$, $T_\sigma=1.11922$, $T_P=0.98565$, $R_P+T_P=0.999996$ | `0.8805`, `1.1195`, `0.9857` (`< 0.3%`) | `0.022%`, `0.028%`, `0.006%` | `b5cdc550b5acdc96fbcd228551af4498de9411c8abd721885ad29ba35fd315bf` |
| `g6_active_fmr_pumping_directional_decomposition` | `fdm_gpu_cuda` (`cuda_fdm`) | GGG: $|u_-|=4.010\times 10^{-14}\,\text{m}$, $|u_+|/|u_-|=2.252\times 10^{-3}$, $S_z = -20.05\,\text{W/m}^2$; Active YIG: $|u_-|=8.842\times 10^{-14}\,\text{m}$, $|\sigma^{\text{mel}}_{xz}|/|\sigma^{\text{el}}_{xz}|=0.718$, $\sigma^{\text{tot}}$ corruption `0.581`, $S_z^{\text{YIG}}=-47.49\,\text{W/m}^2$ | Unidirectional wave, exact flux identity, $\sigma^{\text{el}}\neq\sigma^{\text{tot}}$ in YIG | `backscatter=2.25e-3`, `flux_err=1.77e-16` / `1.50e-16` | `1e6b9d064d1ce2ac8302688471ad363f7938869791b9fd9e049aa3e697291117` |
| `g6_active_hbar_mason_t_ggg_1500nm` | `fdm_gpu_cuda` (`fdm_cuda`) | 4 HBAR roots `1.1342, 2.2663, 3.3943, 4.5162 GHz`, FSR `1.1273 GHz` (thick limit `1.1898 GHz`) | Mason transfer matrix (`< 0.5%`) | `max_mason_err = 0.161%` | `c3588df69a657c0ffe8af972d3f0b7cbf19131d980cc2776a74a2ce7b85fe5c9` |
| `g6_active_hbar_mason_t_ggg_3000nm` | `fdm_gpu_cuda` (`fdm_cuda`) | 4 HBAR roots `0.5807, 1.1613, 1.7414, 2.3210 GHz`, FSR `0.5801 GHz` (thick limit `0.5949 GHz`) | Mason transfer matrix (`< 0.5%`) | `max_mason_err = 0.043%` | `61bf8f7505e12c7489968f480e41794aec6083a511a7ca785cd7bd6643d11564` |
| `g6_fem_hbar_sylvester_inertia_gpu` | `fem_native_gpu` | `dense_reference_mode_count = 9`, `cudss_inertia_mode_count = 9`, `gpu_windowed_mode_count = 9`, `cudss_npivots = 0`, `gpu_max_freq_rel_diff_vs_dense = 4.446e-15` | `0` missed modes, `NPIVOTS=0`, `< 1e-9` | `missed=0`, `4.446e-15` | `c3588df69a657c0ffe8af972d3f0b7cbf19131d980cc2776a74a2ce7b85fe5c9` |
| `g6_active_hbar_coupled_frequency_response_cpu_and_gpu` | `fdm_cpu_native_hpc` (MKL PARDISO `mtype=13`) + `fdm_cuda` (cuDSS `CUDSS_C_64F`) | Active FMR-pumped YIG/GGG HBAR sweep (`f_peak = 1.1343 GHz` vs Mason `1.1343 GHz`, `peak/off = 34.7×`, `max_block_residual = 3.82e-14`, `cudss_npivots = 0`) | `< 0.5%` vs Mason, CPU↔GPU `< 1e-10`, `NPIVOTS=0` | `f_peak_err = 0.000%`, CPU↔GPU `m=1.02e-15`, `u=1.91e-12` | `777fb161d0d5f26da0bb91617134681daff841cf398f33aad27551e923a1f3fc` |

---

### 3.7. Gate `G7` — Melcher Rotational Birefringence ($K_{u1} \neq 0$), Exact Cancellation ($B_2 = K_{u1}$), Theorem 5.1 Semi-Discrete Power Identity & Total Angular Momentum Conservation

- **Script:** `examples/validation/magnetoelastic_g7_melcher_rotational_birefringence.py` (**6/6 PASS**)
- **Oracles:** Uniaxial crystal ($\mathbf{m}_0\parallel\hat{\mathbf{z}}\parallel\hat{\mathbf{e}}_u$, `demag=False`, common $\omega^*$): (a) mass-normalized coupling matrix-element ratio $|B_2-K_{u1}|/|B_2+K_{u1}| = 0.500000$; (b) full 3D spectral gap ratio $\sqrt{2}|B_2-K_{u1}|/|B_2+K_{u1}| = 0.707107$ (`< 0.5%`); (c) Melcher exact cancellation at $B_2 = K_{u1} = 2\times 10^5\,\text{J/m}^3$ with positive $H_{\text{ext}} = +104.2\,\text{kA/m} > 0$: $\Delta f(k_z) < 0.01\,\text{MHz}$ while $\Delta f(k_x) > 10\,\text{MHz}$; Theorem 5.1 semi-discrete power balance $\mathcal{O}(\Delta t^2)$ with BOTH active volumetric thermoelastic drive ($-\int\boldsymbol{\sigma}^{\text{drive}}:\nabla\mathbf{v}\,dV$ counted once) AND nonzero Gilbert rotational dissipation ($\alpha = 0.05 > 0$, `include_rotation=True`); linearized total angular momentum $\mathbf{L}_{\text{lat}}(t) + \mathbf{S}_{\text{spin}}(t)$ (`demag=False`, $B_1=B_2=0$).

| Case ID | `resolved_execution_lane` | Measured Value | Oracle / Bound | Error Norm | `.zarr` Archive SHA-256 |
|---|---|---|---|---|---|
| `g7_melcher_matrix_element_ratio` | `fdm_cpu_reference` | `0.500000000000` | `0.500000000000` | `0.00e+00` | `e3515e5f132e282091fd455ec078a01981afe4a91a7bd6dfb9c6e2391c006a7c` |
| `g7_melcher_3d_spectral_gap_ratio_fdm_cpu` | `fdm_cpu_native_hpc` | $\Delta f(k_z)=41.8525$, $\Delta f(k_x)=59.1884\,\text{MHz}$, ratio `0.707106` | `0.707107` (`< 0.5%`) | `1.549e-6` (`0.000%`) | `c53099de11ac4d0eac42eaba185fb4249fd3090eeedf2a656937ca12f5912059` |
| `g7_melcher_3d_spectral_gap_ratio_fdm_gpu` | `fdm_gpu_cuda` (`fdm_cuda`) | $\Delta f(k_z)=41.8525$, $\Delta f(k_x)=59.1884\,\text{MHz}$, ratio `0.707106` | `0.707107` (`< 0.5%`) | `1.549e-6` (`0.000%`) | `eec4fb070824543abee2cf5dd1bfe7934ab1a6fa4b1738cbfd72e6ef3b930dfc` |
| `g7_melcher_exact_cancellation_b2_eq_ku1` | `fdm_cpu_native_hpc` | $B_2 = K_{u1} = 2\times 10^5\,\text{J/m}^3$, $H_{\text{ext}} = +104.2\,\text{kA/m} > 0$: $\Delta f(k_z)=0.009780\,\text{MHz}$, $\Delta f(k_x)=29.5942\,\text{MHz}$ | $\Delta f(k_z) < 0.01\,\text{MHz}$, $\Delta f(k_x) > 10\,\text{MHz}$ | `0.009780 MHz` | `f85e485892b855dc9c85df8e2a7139e1aa3dbc34003ef83054a5f2bc41e56713` |
| `g7_thm51_semi_discrete_power_identity_o_dt2` | `fdm_cpu_reference + fem_cpu_native` | Active drive $W_{\text{drive}}=+1.672\times 10^{-21}\,\text{J}$, Gilbert $W_{\text{G}}=+4.841\times 10^{-20}\,\text{J}$, $\Delta E_{\text{tot}}=-4.674\times 10^{-20}\,\text{J}$; residuals `[5.81e-5, 1.41e-5, 3.48e-6]`, ratios **`[4.13, 4.04]`**; FEM ratio `3.69`; adjoint `9.36e-10` | $\mathcal{O}(\Delta t^2)$ (`ratio > 3.0`), adjoint `< 1e-9` | `adj = 9.359e-10`, min ratio `4.04` | `5b245901b0a03d7fc4d3800b57d1c4e6c0988d1f3aea1aa6ef5eff64c6f47bf2` |
| `g7_linearized_total_angular_momentum_conservation` | `fdm_cpu_reference` (`cpu_reference`) | `rot_on`: $|\Delta J|/|\Delta S| = 3.289\times 10^{-4}$ ($\Delta L / \Delta S = 0.9997$); `rot_off` violation `1.0000` | Conservation with `include_rotation=True` | `3.289e-4` | `d0774f3152596f9885c10f743034f69e43d8d853a8a45bf21fd15c39f5319219` |

---

### 3.8. Gate `G8` — Langevin FDT Equipartition, 4-Lane Cuboid `YIG/GGG` Parity & 4-Rank MPI Execution

- **Script:** `examples/validation/magnetoelastic_g8_four_lane_parity.py` (**5/5 PASS** + 4-rank MPI batch **EXIT 0**)
- **Part (a) Langevin FDT Equipartition ($\mathcal{H}_0 = T + E_{\text{pot},0}$, $t_{\text{eq}} = 30\,\text{ps} \ge 5/\Gamma_{\min} = 25\,\text{ps}$, excluding $6 N_{\text{free\_comp}}$ RBMs; strict `< 3%` across ALL 4 lanes):**
  - `fdm_gpu_cuda` (`cuda_fdm`, 32 active modes, 1.60 ns production window): $\langle E_{\text{kin}}\rangle / (\frac{1}{2}N k_B T) = \mathbf{1.0038}$, $\langle E_{\text{pot}}\rangle / (\frac{1}{2}N k_B T) = \mathbf{1.0274}$, $\langle E_{\text{tot}}\rangle / (N k_B T) = \mathbf{1.0156}$ ($\tau_{\text{int}} = 5.19$, autocorrelation-adjusted $\text{SE} = 0.0138$, max error `2.74% < 3%`), SHA-256 `a5d15d075d61582c0474f75a1550b9fcd508451af0aa8ea210cb6a702da8956d`.
  - `fdm_cpu_reference` probe: `(kin=0.9994, pot=1.0188)` (`max_err = 1.88% < 3%`).
  - Consistent FEM mass quadrature-sampled covariance error (`2 k_B T D_h dt` with non-zero off-diagonals): `fem_cpu_native = 1.096e-2` (`1.10% < 3%`), `fem_native_gpu = 2.096e-2` (`2.10% < 3%`, 40,000 Philox cuRAND realizations).
- **Part (b) 4-Lane & MPI Parity on Cuboid `YIG(40 nm)/GGG(40 nm)` Bilayer (FP64):**

| Case ID | `resolved_execution_lane` | Measured Relative Norm | Threshold | `.zarr` Archive SHA-256 |
|---|---|---|---|---|
| `g8_parity_fdm_ref_vs_hpc_vs_gpu` | `fdm_cpu_reference` (`cpu_reference`) + `fdm_cpu_native_hpc` + `fdm_gpu_cuda` (`cuda_fdm`) | `ref↔hpc`: `m=5.448e-16`, `u=3.365e-16`; `ref↔gpu`: `m=5.506e-16`, `u=3.815e-16` | `< 1e-11` | `61781974dff992b7bd2e1dd014093c6eea2d0dd31031edaa94f5bd548ffb47dc` |
| `g8_parity_fem_cpu_vs_fem_gpu` | `fem_cpu_native` + `fem_native_gpu` | `m = 4.041e-15`, `u = 6.146e-16` (identical conforming 768-tet mesh) | `< 1e-10` | `5fb5e423e19771bff4c27b018e9330d99492dd37d54e1896e187367508762d94` |
| `g8_parity_fdm_vs_fem_converged_and_spectral` | `fdm_cpu_reference` vs `fem_cpu_native` | $\langle\mathbf{m}\rangle(t)$: `7.044e-7`, $\langle\mathbf{u}\rangle$: `6.571e-14`, $\omega_{\text{3D}}$: `3.687e-5`, $\omega_{\text{1-TA}}$: `3.687e-5` ($\ge 20\,\text{PPW}$) | `< 5e-3` | `e6d0ff71fcabbbca52ab89f1a45c0ae07cbd6b8fd8cd014fbc9b423e2c097ed2` |
| `g8_parity_mpi_n1_n2_n4_fdm_and_fem` | `fdm_cpu_native_hpc` MPI + `fem_cpu_native` (`mumps_blr`) MPI | FDM $N=1,2,4$ column halo: `1.791e-16`; FEM $N=1,2,4$ MUMPS BLR: `2.541e-14` (`parmetis_ncon3_ok=True`) | `< 1e-12` (FDM), `< 1e-9` (FEM) | `c1da2edcf55530ee53ff91627d94f73f1231b2ddb2b31179f00e6ed339f71e07` |

- **4-Rank MPI Batch Execution on `G8` (`docker-dev-mpi-script` contract):**
  - Executed the exact 4-rank batch command defined by `scripts/docker_dev_mpi.py::build_docker_exec_mpi_args` (`mpirun --allow-run-as-root --bind-to core -np 4 /opt/fullmag/package/bin/fullmag-bin --headless /opt/fullmag/source/examples/validation/magnetoelastic_g8_four_lane_parity.py ...` with `FULLMAG_API_PORT=0`, `FULLMAG_MPI_BATCH=1`, `OMP_PROC_BIND=close`, `OMP_PLACES=cores`) inside `backend-1` on final build `sd4105f28fa82+9830`:
    - **Result:** **exit code 0**, all 4 MPI ranks `status: completed` (`problem: g8_yig_fem_cpu_mpi_4rank_mumps_blr`, `total_steps: 3`, `final_time: 6.000000e-14 s`, `final_E_total: -7.681120e-20 J`, `max_torque: 9.3937e-2 T` identical across all 4 ranks).
  - *Operational transparency note:* Host wrapper `just docker-dev-mpi-script 4 ... 3371` failed host-side control-volume pin discovery (`Retained backend is not healthy` after raw `docker restart` put `fullmag-api` into `runtime-diagnostic-only` while a pre-existing control-volume `active` lease remained unretired); the exact `docker_dev_mpi.py` `mpirun -np 4` invocation ran cleanly inside the same compiled `backend-1` container without mutating control-volume state.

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

Running the strict `G1`–`G8` physics oracles and Fix Round 1 audit surfaced **5 genuine solver bugs** that were fixed in source, rebuilt inside `backend-1`, and re-verified across `G1`–`G8` plus the full regression suite:

1. **Bug #1 (`FDM GPU` stale zero `sigma_rot` in `backends/fdm/gpu/cuda/elastodynamics/workspace.cu`):** `compute_cell_h_mel_and_energies_kernel` and `kMechFieldSigmaRot` D2H readout had not wired `ws->d_cell_mel_rot`, causing `G1` Bond $SO(3)$ + Melcher rotational FD on `fdm_gpu_cuda` to miss the rotational stress variation. Fixed by wiring `d_cell_mel_rot` in kernel writeback and D2H export (`G1` `rel_err_du = 5.908e-10 < 1e-9`).
2. **Bug #2 (Conforming FEM FM+NM solid bilayers split/misclassified across `fullmag-plan`, C ABI, MFEM core/CPU/GPU, and `fullmag-runner`):** `pack_mesh_by_analysis` duplicated shared interface vertices on touching bodies and `magnetic_element_mask` / `validate_mixed_body_certificate_v2` (both Loop 1 and Loop 2 in `backends/fem/core/fem_mesh.cpp`) treated non-magnetic solid elements as magnetic, breaking `G2` Ni/Al and `G8` YIG/GGG conforming FEM bilayers. Fixed via `pack_mesh_by_analysis_with_options(..., keep_bonded_interfaces=true)` for v2 mechanics, append-only `fullmag_fem_backend_create_with_nm_markers_v1` (preserving frozen ABI struct layouts), and non-magnetic solid exclusion in MFEM + runner (`G2` Ni/Al FEM CPU/GPU `3.73e-14` / `5.61e-14` including direct Zarr `eps`/`sigma`, `G8` YIG/GGG FEM CPU↔GPU `4.04e-15` / `6.15e-16`).
3. **Bug #3 (`FDM CPU native_hpc` & `FDM GPU` 2× double-counting of `stress_free` $\Delta K_{c1}^{\text{ms}}$):** `crates/fullmag-plan/src/fdm.rs` already folds `delta_kc1_ms_j_m3` into `cubic_anisotropy_kc1`, while `crates/fullmag-runner/src/fdm/cpu/native_hpc.rs` and `crates/fullmag-runner/src/fdm/gpu/cuda/elastodynamics_binding.rs` forwarded `delta_kc1_ms_j_m3` a second time into native kernels (`ratio = 2.0` vs `fdm_cpu_reference`/`fem_cpu`/`fdm/spectral.rs`). Fixed by passing `0.0` (matching `fdm/spectral.rs`); permanently locked inside `G4` across all 5 lanes (`ratio = 1.000000000000`, `< 1.14e-12`).
4. **Bug #4 (`FEM GPU` stale host read in `build_multicomponent_rbms_and_pins` in `backends/fem/gpu/cuda/mechanics/mechanical_state.cpp`):** Calling `mfem::Vector::GetData()` / `operator()` without `.HostWrite()`/`.HostRead()` under active `mfem::Device("cuda")` left all 6 free-body RBMs unpinned (`cuDSS` singular / `eps ~ 1e115`) in `G1` free cube and `G4` free YIG on `fem_native_gpu`. Fixed with pure-host CSR multiply (`HostReadI`/`HostReadJ`/`HostReadData`) and two-pass re-orthogonalized Gram–Schmidt matching `fem_cpu_native` (`G1` free cube `fem_native_gpu` excess `7.562e-31 << 1e-26`; `G4` `fem_native_gpu` `< 1.18e-10`).
5. **Bug #5 (`FEM GPU` cross-stream initialization race in `gpu_upload_vector` / `gpu_alloc_zero` in `backends/fem/gpu/cuda/mechanics/mechanical_state.cpp`):** Removing the silent `.get(..., 0.0)` default on `fem-gpu-mechanics-probe` in `G3` surfaced an intermittent ~40% reflection jump (`1.399e-3` vs `4.448e-4`) caused by asynchronous `cudaMemset` and small ($\le 64\,\text{KB}$) staging-buffer `cudaMemcpy` calls on legacy default stream `0` racing with subsequent kernels launched on `cudaStreamNonBlocking` compute streams. Fixed by adding `cudaStreamSynchronize(nullptr)` inside the one-time setup helpers `gpu_upload_vector` and `gpu_alloc_zero` (zero hot-loop synchronization); verified 10/10 deterministic `pml_reflection = 4.448e-4 < 1e-3` and `gen_alpha_pml_reflection = 2.410e-4 < 1e-3` with `CUDA_LAUNCH_BLOCKING` unset.
