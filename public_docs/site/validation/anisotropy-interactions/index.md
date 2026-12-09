---
title: Anisotropy & Interaction Tests
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-validation-anisotropy-interactions-root)=
# Anisotropy & Interaction Tests

Interaction-level verification covering magnetocrystalline anisotropy, Dzyaloshinskii–Moriya
interaction (DMI), magnetostatics, spin-transfer/spin–orbit torques, thermal fluctuations, and
bidirectional magnetoelastic / piezoelectric couplings.

## Interaction test catalog

### Magnetocrystalline anisotropy (uniaxial & cubic)

- **Formulation & variational sign checks:** Uniaxial ($K_{u1}, K_{u2}$) and cubic ($K_{c1}, K_{c2}$)
  energy densities, effective-field derivatives, and local/rotated crystal axes across FDM and FEM
  are specified in {doc}`../../physics/interactions/anisotropy/index`,
  {doc}`../../physics/interactions/anisotropy/uniaxial`, and
  {doc}`../../physics/interactions/anisotropy/cubic`.
- **Coupled magnetoelastic cubic shift (`G4` Turov–Shavrov gate):** Five-lane verification of the
  stress-free vs. clamped YIG magnetostrictive cubic anisotropy renormalization
  $\Delta K_{c1}^{\mathrm{ms}}$ passes to **`< 1.14e-12`** across FDM and FEM lanes (static gap
  `< 2.27e-8`, time-domain FMR `1.99e-6`; see {doc}`../analytical-cases` and
  {doc}`../../examples/magnetoelastic/coupled-magnon-polarons/index`).
- **Four-lane relaxation qualification (`FM-RELAX-017`):** Universal 16/16 relaxation matrix
  verifies anisotropy-active equilibrium convergence across `FDM CPU`, `FDM GPU`, `FEM CPU`, and
  `FEM GPU` ({doc}`../qualification-status`).

### Dzyaloshinskii–Moriya interaction (interfacial, bulk & rotated DMI)

- **Variational weak-residual & chirality contracts:** Native C++ gates (`fem_dmi_weak_residual`,
  `fem_dmi_contract`) verify directional energy derivatives, spiral-pitch sign, open-boundary tilt,
  and oblique interface normals ({doc}`../analytical-cases` and
  {doc}`../../physics/interactions/dmi/validation`).
- **GPU parity across 15 CSR configurations (PR #577):** Unified sparse CSR DMI achieves CPU/GPU
  parity **`<= 1.12e-15`** across interfacial, bulk, and rotated DMI configurations on RTX 4080
  SUPER ({doc}`../cpu-gpu-parity`).
- **Göbel (2019) rotated interfacial DMI bimeron:** Stabilized in-plane bimeron benchmark with
  spatial $m_z$ profiles and relaxation metrics ({doc}`../../physics/interactions/dmi/rotated-interfacial`).

### Magnetostatics & demagnetization

- **Aharoni (1998) exact rectangular prism ($300 \times 300 \times 5\;\mathrm{nm}$):** FullMag FDM
  GPU Newell FFT matches Aharoni to **`-6e-7%`**; FEM `pure_prism_p2` ($L=2, h=5\;\mathrm{nm}$)
  reaches **`-0.60%`** and `tet P2` (`2.5 nm`) reaches **`-0.63%`** ({doc}`../analytical-cases`,
  {doc}`../fem-fdm-comparison`).
- **Uniformly magnetized sphere & Osborn ellipsoids:** Scripted FEM Poisson (`poisson_robin` /
  `poisson_dirichlet`) and Fredkin–Koehler FEM/BEM gates checking $N = 1/3$ and triaxial
  $(N_x, N_y, N_z)$ sums ({doc}`../analytical-cases`).

### Spin torques (STT, SOT), Oersted field & drift-diffusion transport

- **Slonczewski & Zhang–Li STT / prescribed SOT:** Macrospin precession-sign contracts
  (`fem_stt_contract`), bit-identical FDM GPU fused kernels (`PR #562`), and bounded µMAG SP5
  Zhang–Li vortex-translation qualification ({doc}`../cpu-gpu-parity`,
  {doc}`../mumag-standard-problems`).
- **Full SHE M1 charge & spin drift-diffusion:** 13-case GPU AMG-PCG & `cuDSS` parity
  ($\mathrm{rel}\,\max\lvert\Delta V\rvert \le 4.32 \times 10^{-14}$) and bit-identical full SHE
  M1 dynamics (`46×` GPU speedup; {doc}`../cpu-gpu-parity`).
- **Oersted field & MTJ:** Canonical Oersted gates (`OE-F1`/`OE-F2`) and MTJ (`M3.1`–`M3.3`)
  qualification boundaries ({doc}`../qualification-status`).

### Thermal noise & magnetoelastic / piezoelectric multiphysics (`G1`–`G13`)

- **Brown stochastic thermal noise:** Native variance-scaling contract
  $\sigma_{\mathrm{th}} \propto (V_i \Delta t)^{-1/2}$ (`fem_thermal_brown_contract`) and
  magnetoelastic Langevin equipartition (`G8`: $\langle E_{\mathrm{tot},n}\rangle = 1.0156\,k_B T$,
  `< 3%`; {doc}`../analytical-cases`).
- **Bidirectional magnetoelasticity, pure phonons & v2.1–v2.2 mechanics (`G1`–`G13`):** Complete
  four-lane FP64 verification spanning crystal symmetries (`G1`), Flauger bilayers (`G2`), Rayleigh
  SAW & PML (`G3`), Turov–Shavrov (`G4`), magnon–polarons (`G5`), HBAR (`G6`), Melcher (`G7`),
  4-rank MPI parity (`G8`), Barnett/Einstein–de Haas (`G9`), Nanson chiral SAW (`G10`),
  Taylor–Hood $P_2/P_1$ near-incompressibility (`G11`, `G13.1`), piezoelectric SAW-FMR (`G12`),
  Schoenberg linear-slip interfaces (`G13.2`), and finite-strain Green–Lagrange elasticity (`G13.3`)
  — see {doc}`../qualification-status` and {doc}`../../examples/magnetoelastic/index`.

## Planned dedicated interaction test articles

Future standalone benchmark articles will expand this category with publication-grade comparative
figures across FDM and FEM:

- **Uniaxial & Cubic Anisotropy Test Suite** — Stoner–Wohlfarth astroid & coercive-field hysteresis
  loops, easy-axis vs. easy-plane relaxation, and spatially varying $K_u(\mathbf{r})$ grains.
- **DMI Skyrmion, Bimeron & Domain-Wall Test Suite** — Néel/Bloch wall width & energy versus
  analytical $\sigma_{\mathrm{DW}} = 4\sqrt{A K_{\mathrm{eff}}} - \pi\lvert D\rvert$, plus
  skyrmion radius convergence across FDM and FEM.
- **STT / SOT Switching & Domain-Wall Velocity Suite** — critical current density $J_c$ and
  steady-state wall velocity $v(J)$ versus 1D collective-coordinate theory.
