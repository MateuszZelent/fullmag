---
title: µMAG Standard Problems
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-validation-mumag-standard-problems)=
# µMAG Standard Problems

µMAG standard problems and external-solver community harnesses benchmark FullMag against published
reference trajectories and spectra. This page covers **NIST µMAG Standard Problem 4** (SP4, FEM and
FDM), **bounded µMAG Standard Problem 5** (SP5, FDM CPU/CUDA FP64 fixed-step `converged_demag` and
diagnostic FEM), and the **COMSOL-aligned nonzero-$k$ spin-wave dispersion harness**.

## µMAG Standard Problem 4 (SP4)

> **Dedicated comparative article:** For the complete publication-grade comparative analysis of
> **FullMag FDM GPU** (`2.5 nm` Newell FFT) versus **FullMag FEM GPU** (`3.0 nm` and `2.0 nm`
> `all_tet` $P_2$ `cuDSS`) against the **NIST OOMMF** (`1 nm`), **NIST Albuquerque** (`2 nm`–`4 nm`),
> and **MuMax3** corpora — including governing equations, dual-theme reversal trajectories, 2D
> midplane spatial snapshots, $P_1 \to P_2$ thin-film convergence, and RTX 4080 SUPER benchmarks —
> see {doc}`mumag-sp4-fem-fdm-study`.

### Problem definition

SP4 is a $500 \times 125 \times 3\;\mathrm{nm}$ Permalloy film with saturation magnetization
$M_s = 800\,000\;\mathrm{A\,m^{-1}}$, exchange stiffness
$A_{\mathrm{ex}} = 1.3 \times 10^{-11}\;\mathrm{J\,m^{-1}}$, and damping $\alpha = 0.02$. An
S-shaped magnetization state is relaxed in zero external field, then one of two applied fields
drives a dynamic reversal:

- **Field 1 (Case A):** $\mathbf{B} = (-24.6, 4.3, 0)\;\mathrm{mT}$;
- **Field 2 (Case B):** $\mathbf{B} = (-35.5, -6.3, 0)\;\mathrm{mT}$.

The canonical observable is the volume-weighted average of the reduced magnetization; the first
zero-crossing of $\bar{m}_x$ and the trajectory envelope are compared against the NIST reference
corpus (NIST is authoritative; MuMax3/OOMMF endpoints are supplementary regression metrics only).

### FullMag FEM setup

- **Meshes:** Magnetic element sizes $3.0$, $2.0$, and $1.5\;\mathrm{nm}$; airboxes
  $700^3\;\mathrm{nm}$ and $1000 \times 500 \times 500\;\mathrm{nm}$ (plus $1200 \times 600 \times 550\;\mathrm{nm}$
  graded airbox in the relaxation scenario).
- **Thin-film prismatic route:** SP4 relaxation supports the strict mixed-prism thin-film route
  (`film.mesh.thin_film(..., layers=1, topology="prismatic", exact_layers=True, transition="pyramid_to_tetrahedra", order=1)`)
  as well as the `transition="pure_prism"` extruded wedge route (see {doc}`fem-fdm-comparison`).
  The topology-only mesh contract lives in
  [`tests/standard_problems/mumag/sp4/fem/scenarios/mesh_single_prism_layer.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/standard_problems/mumag/sp4/fem/scenarios/mesh_single_prism_layer.py).
- **Execution lanes and GPU demag resolution:** Strict FEM CPU and strict FEM GPU in double
  precision (`FP64`). GPU demagnetization must resolve to `device_hypre_poisson` (with
  `resolved_linear_solver = "cudss_direct"` or `"hypre_krylov"`, controlled by
  `gpu_strategy` in `study.fem_demag_solver(...)`), never `hybrid_cpu_poisson`.
- **Observables:** Native $M_s \times V$ lumped-volume averages from `scalars.csv`; unweighted
  node averages are not accepted as the NIST observable.
- **Sampling:** Uninterrupted trajectories are sampled every $1\;\mathrm{ps}$; replay runs start
  from the same S-state and stop at the bracketing zero-crossing.

The public relaxation stage scenario is
[`tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py),
and the managed qualification gate is:

```console
just verify-fem-standard-problem-4
```

### Canonical stage-first SP4 Python authoring pattern

```python
import fullmag as fm

study = fm.study("mumag_sp4_strict")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(1200e-9, 600e-9, 550e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(
    minimum_element_size=10e-9,
    maximum_element_size=110e-9,
    maximum_element_growth_rate=1.9,
    grading="geometric",
)

film = study.geometry(
    fm.Box(size=(500e-9, 125e-9, 3e-9), name="film"),
    name="film",
)
film.Ms = 8.0e5
film.Aex = 1.3e-11
film.alpha = 0.02
film.m = fm.init.UniformMagnetization((1.0, 0.1, 0.0))
film.mesh.thin_film(
    minimum_element_size=3e-9,
    maximum_element_size=3e-9,
    layers=1,
    topology="prismatic",
    exact_layers=True,
    transition="pyramid_to_tetrahedra",
    order=1,
)

study.demag(realization="poisson_robin")
study.fem_demag_solver(
    solver="CG",
    preconditioner="AMG",
    rtol=1e-12,
    max_iterations=600,
    gpu_strategy="auto",
)

# Stage 1: zero-field S-state relaxation (PG-BB direct minimization)
study.stages.add_relax(
    stage_id="relax",
    algorithm="projected_gradient_bb",
    max_steps=100_000,
    tolT=5.8349e-9,
)

# Stage 2: NIST SP4 Field 1 (Case A) dynamic reversal
study.b_ext(-24.6e-3, 4.3e-3, 0.0)
study.solver(integrator="rk4", fix_dt=2e-13, gamma=2.211e5)
study.stages.add_run(until=1.0e-9, stage_id="reversal_case_a")
```

### Functions and arguments relevant to SP4

| Function / class | Key arguments for SP4 |
|---|---|
| `GeometryMeshHandle.thin_film` | `hmax`, `hmin`, `maximum_element_size`, `minimum_element_size`, `order`, `layers`, `topology` (`"prismatic"` or `"tetrahedral"`), `exact_layers`, `transition` (`"pyramid_to_tetrahedra"`, `"pure_prism"`, or `"reject"`), `interface_maximum_element_size`, `edge_maximum_element_size`, `corner_maximum_element_size` |
| `PerObjectMeshRecipe` | `mesh_strategy="swept_prism"`, `topology="prismatic"`, `through_thickness_elements` (`1`, `2`, `3`), `exact_layer_count=True`, `transition_policy`, `element_family="prism"`, `order=1` |
| `study.fem_demag_solver` | `solver="CG"`, `preconditioner="AMG"`, `rtol=1e-12`, `max_iterations=600`, `gpu_strategy` (`"auto"`, `"cg_amg"`, or `"cudss"`) |
| `study.mode` | `"strict"` (gates certified topology, GPU residency, and fail-closed provenance) |

### FDM SP4 vs MuMax3 comparison evidence

On the canonical $128 \times 32 \times 1$ Cartesian grid ($3.90625 \times 3.90625 \times 3\;\mathrm{nm}$,
$4\,096$ cells), FullMag FDM S-state relaxation agrees closely with MuMax3 3.12:

- **August 2026 texture comparison** (`projected_gradient_bb` CPU vs MuMax3 `minimize()`):
  FullMag mean `(0.96696102, 0.12528809, -1.9e-27)` vs MuMax3 `(0.96696658, 0.12527857, 0)`;
  cellwise vector RMSE `2.342e-5`, maximum per-cell vector error `1.041e-4`, mean component
  differences $\sim 10^{-5}$.
- **November 2026 four-lane audit comparison:** FullMag FDM CPU (`6.29771e-19 J`, `29.07 s`) and
  FDM GPU `nativecuda` (`6.29771e-19 J`, `1.45 s`) match MuMax3 (`6.29602e-19 J`, `2.38 s`) to
  within **`0.03%`** on $E_{\mathrm{total}}$ and $\sim 10^{-6}$ on $\langle m_x \rangle, \langle m_y \rangle$
  (see the full four-lane table on {doc}`fem-fdm-comparison`).

### Current SP4 status

RTX 4080 SUPER (`sm_89`) **FEM (`FP64`, `all_tet` $P_2$ `mumax3_sp4_v1`, `device_hypre_poisson` / `cuDSS`, `lossy_fallback_used = false`, `provenance_errors = []`)** receipts were collected across `coarse` ($3.0\;\mathrm{nm}$, `193 298` $P_2$ DOFs, `0.75 GB` VRAM, including `11/11` verified NIST manifest files & zero-crossing replays on **2026-12-06**) and extended to **`medium` ($2.0\;\mathrm{nm}$, `48 864` nodes / `360 450` $P_2$ DOFs, `1.29 GB` `cuDSS` VRAM)** plus **`coarse` CPU↔GPU relaxation parity** on **2026-12-07** (`71f759b059`):

| SP4 FEM `all_tet` ($P_2$, `baseline`) phase | Measured RTX 4080 SUPER result | NIST reference / gate | Phase check |
|---|---|---|---|
| `coarse` ($3\;\mathrm{nm}$) S-state relax (`pgbb` GPU & CPU, `ncg` GPU) | GPU `pgbb` (`46 s`, `85` steps) $E_{\mathrm{total}} = 6.230721 \times 10^{-19}\;\mathrm{J}$, CPU `pgbb` (`132 s`, `85` steps) rel. diff **`1.24e-9`**; `ncg` matches to 7 digits; norm defect $2.22 \times 10^{-16}$; midplane corr. **`0.999918`** (RMSE `[0.0074, 0.0105, 5.2e-5]`) | OOMMF `stdprob4-start.omf` ($\ge 0.90$, RMSE $\le 0.15$) | **PASS** (GPU + CPU parity) |
| **`medium` ($2\;\mathrm{nm}$) S-state relax (`pgbb` GPU)** | `95 s`, `76` steps, $E_{\mathrm{ex}} = 8.2648 \times 10^{-20}\;\mathrm{J}$, $E_{\mathrm{demag}} = 5.4178 \times 10^{-19}\;\mathrm{J}$, $E_{\mathrm{total}} = 6.244324 \times 10^{-19}\;\mathrm{J}$ (`+0.22%` toward FDM), midplane corr. **`0.999941`** (RMSE `[0.0065, 0.0088, 6.8e-5]`) | OOMMF `stdprob4-start.omf` ($\ge 0.90$, RMSE $\le 0.15$) | **PASS** |
| `coarse` ($3\;\mathrm{nm}$) Field 1 (`case-a`, $1.0\;\mathrm{ns}$, `593 s`) | Crossing **`138.185 ps`**; envelope `norm_rms = [0.349, 0.533, 0.300]`, `norm_p99 = [0.834, 1.415, 0.626]`; zero-crossing map corr. **`0.999855`**, RMSE `[0.0122, 0.0111, 0.0044]` | Crossing `[137.969, 139.897] ps`, `norm_rms <= 1.0`, `norm_p99 <= 3.0`, map corr. $\ge 0.90$ | **PASS** ($1\;\mathrm{ns}$ envelope & map) |
| **`medium` ($2\;\mathrm{nm}$) Field 1 (`case-a`, $1.0\;\mathrm{ns}$, `1 405 s`, `38 401` steps)** | Crossing **`138.099 ps`**; envelope improves to `norm_rms = [0.281, 0.420, 0.242]`, `norm_p99 = [0.665, 1.109, 0.507]`; `coarse → medium` RMSE `[0.0018, 0.0051, 0.0012]`, $\Delta t_{\mathrm{cross}} = 0.086\;\mathrm{ps}$, $E_{\mathrm{total}}(1\;\mathrm{ns})$ diff **`0.009%`** | Crossing `[137.969, 139.897] ps`, `norm_rms <= 1.0`, `norm_p99 <= 3.0` | **PASS** ($1\;\mathrm{ns}$ NIST envelope; $5\;\mathrm{ns}$ & map replay open) |
| `coarse` ($3\;\mathrm{nm}$) Field 2 (`case-b`, $1.0\;\mathrm{ns}$, `577 s`) | Crossing **`136.095 ps`** (`-0.125 ps` ahead of NIST lower bound); `norm_rms = [1.483, 1.652, 0.934]`, `norm_p99 = [5.031, 5.588, 2.702]`; zero-crossing map corr. **`0.998315`**, RMSE `[0.0391, 0.0423, 0.0073]` | Crossing `[136.220, 138.239] ps`, `norm_rms <= 1.0`, `norm_p99 <= 3.0`, map corr. $\ge 0.90$ | **Spatial map PASS; timing/envelope open** |
| **`medium` ($2\;\mathrm{nm}$) Field 2 (`case-b`, $1.0\;\mathrm{ns}$, `1 398 s`, `38 235` steps)** | Crossing **`136.021 ps`** (`-0.198 ps` ahead of NIST lower bound on `baseline` airbox); envelope improves `-17%` to `norm_rms = [1.261, 1.370, 0.796]`, `norm_p99 = [4.526, 4.790, 2.324]`, `endpoint_err = 0.0623`; `coarse → medium` RMSE `[0.0079, 0.0131, 0.0034]`, $\Delta t_{\mathrm{cross}} = 0.073\;\mathrm{ps}$ | Crossing `[136.220, 138.239] ps`, `norm_rms <= 1.0`, `norm_p99 <= 3.0` | **Envelope improved; `baseline` airbox phase lead open** |

A companion **14-run `mixed_p1` ($P_1$ scalar potential, `L = 1`, `native`)** 2-mesh (`coarse`/`medium`) × 2-airbox (`baseline`/`expanded`) × 2-solver (`cuDSS` vs `hypre_krylov`) diagnostic campaign on the same RTX 4080 SUPER build quantified two key solver and discretization facts:

- **Linear-solver parity & speedup (`cuDSS` vs `hypre_krylov`, `coarse/baseline`):** Relaxation agrees to `7.8e-10` in $E_{\mathrm{total}}$ (`70 s` vs `64 s`); dynamic `case-a` ($1.0\;\mathrm{ns}$, `5 701` vs `5 732` RK45 steps) runs **`6.40×` faster end-to-end** (`111 s` vs `710 s`; `6 ms/step` vs `108 ms/step` = **`18×`** per step) with **`1.2e-14`** relative terminal energy agreement, `crossing_delta = 1.73e-24 s`, `trajectory_rmse <= 4.85e-7`, and `endpoint_delta <= 2.91e-13`.
- **Why $P_2$ is required for thin-film SP4 accuracy (`P1` vs `P2`):** Across both meshes and airboxes, `mixed_p1` ($P_1$) exhibits a persistent ~15% thin-film demagnetization energy deficit ($E_{\mathrm{total}} = 5.33\text{–}5.40 \times 10^{-19}\;\mathrm{J}$ vs $6.23\text{–}6.24 \times 10^{-19}\;\mathrm{J}$ for `all_tet` $P_2$ and $6.298 \times 10^{-19}\;\mathrm{J}$ for FDM/MuMax3; expanding the airbox shifts $E_{\mathrm{total}}$ by `-1.76%` to `-1.83%` and crossings by `-0.38` to `-0.67 ps`), causing `3.15–4.42 ps` early switching (`134.8–134.0 ps` `case-a`, `132.3–131.8 ps` `case-b`) and `max_norm_rms = 4.66–7.93`. Additionally, `coarse` `mixed_p1` CPU (`cpu_poisson_hypre/cg`) fails closed because FullMag's independent Euclidean residual certifier measures `3.536e-12 > rtol = 1e-12`, whereas `coarse` `all_tet` $P_2$ CPU passes `rtol = 1e-12` cleanly.

FDM S-state relaxation matches MuMax3 to $0.03\%$ in total energy. Full FEM time-domain SP4
qualification (`just verify-fem-standard-problem-4 --qualifying`) truthfully remains
**`unvalidated` / `partial`**: Field 2 (`case-b`) on the `baseline` airbox retains a `0.13–0.20 ps`
phase lead relative to NIST across `coarse` and `medium`, and closing the full 16-run `5 ns` matrix
across `fine` ($1.5\;\mathrm{nm}$), $P_2$ `expanded` airbox, `5.0 ns` equilibrium tail, zero-crossing
replays on `medium`/`fine`, and strict CPU↔GPU dynamic parity (`medium` GPU $1\;\mathrm{ns} \approx 23.4\;\mathrm{min}$,
so full `fine` CPU $5\;\mathrm{ns}$ requires a multi-day batch campaign) remains open.

## µMAG Standard Problem 5 (SP5) — bounded FDM qualification

SP5 (Najafi et al., 2009) models current-driven vortex dynamics under Zhang–Li spin-transfer torque
in a $100 \times 100 \times 10\;\mathrm{nm}$ Permalloy plate ($32 \times 32 \times 4$ cells of
$3.125 \times 3.125 \times 2.5\;\mathrm{nm}$, $M_s = 800\;\mathrm{kA\,m^{-1}}$,
$A_{\mathrm{ex}} = 13\;\mathrm{pJ\,m^{-1}}$, $\alpha = 0.1$,
$\gamma_0 = 2.211 \times 10^5\;\mathrm{m\,A^{-1}\,s^{-1}}$). After relaxing a vortex
(`circulation = 1`, `core_polarity = 1`), a uniform current density
$\mathbf{J}_c = (10^{12}, 0, 0)\;\mathrm{A\,m^{-2}}$ with $P = 1.0$, $\xi = \beta = 0.05$, and
$g = 2.0$ drives the magnetization for $1\;\mathrm{ns}$ using the source-compatible central stencil
(`formula_version="zhang_li.mumax3.v1"`, `operator_version="zl_mumax3_central_v1"` in
[`examples/mumax_standard_problem_5_fdm.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/examples/mumax_standard_problem_5_fdm.py)).

### Bounded `converged_demag` qualification results (FDM CPU & CUDA FP64)

FullMag evaluates the analytic Newell demagnetizing tensor, whereas MuMax3 evaluates numerical
quadrature controlled by `DemagAccuracy`. Full-field diagnostics on a common state confirm that the
demagnetizing-field relative RMS against MuMax3 decreases monotonically from $1.1728 \times 10^{-3}$
(`DemagAccuracy = 6`), through $4.9233 \times 10^{-4}$ (`12`), to $2.2833 \times 10^{-4}$ (`24`).
Using the explicit MuMax3 `DemagAccuracy = 24` full-field reference (`converged_demag`) validated by
[`scripts/validate_fdm_sp5_runtime.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/scripts/validate_fdm_sp5_runtime.py#L129):

| Fixed timestep $\Delta t$ [$\mathrm{s}$] | FullMag CPU vs MuMax3 (`DemagAccuracy = 24`) full-field RMS | Max component error (gate $\le 10^{-4}$) | CPU–CUDA max component diff | Schedule & provenance |
|---:|---:|---:|---:|---|
| $1.0 \times 10^{-13}$ | $9.7093 \times 10^{-6}$ | $4.3982 \times 10^{-5}$ (**PASS**) | $6.9389 \times 10^{-16}$ (vector RMS $1.14 \times 10^{-16}$) | Identical `10 000` dynamic steps (`12 458` total), `FP64`, `lossy_fallback_used = false` |
| $5.0 \times 10^{-14}$ | $9.7045 \times 10^{-6}$ | $4.3967 \times 10^{-5}$ (**PASS**) | $7.4940 \times 10^{-16}$ | Exact fixed-step schedule parity, `FP64`, zero fallback |

### Explicit SP5 scope boundaries (what remains open)

- **Literal MuMax3 default-accuracy golden (`DemagAccuracy = 6`):** Reported separately as a known
  failure (`max_component = 2.28e-4 > 1e-4`) isolated to MuMax3's default quadrature approximation
  relative to the analytic Newell tensor; FullMag never degrades its Newell kernel to match default
  quadrature.
- **Additional integrators and precisions:** Fixed-step FDM CPU `abm3`
  (`time_integrator.abm3.fixed.v1`) is `reference_executable` with source-level third-order and
  bitwise-checkpoint coverage, but has no managed SP5 qualification receipt. Adaptive RK45, `FP32`,
  general grids, and the canonical `zhang_li.fullmag.v1` family remain unvalidated.
- **FEM SP5 counterpart & Zhang–Li skew-tetra convergence (PR #689):**
  [`examples/mumax_standard_problem_5_fem.py`](https://github.com/MateuszZelent/fullmag/blob/71f759b0598294c768caa9a013f05b6120bf22ba/examples/mumax_standard_problem_5_fem.py)
  uses the canonical `zhang_li.fullmag.v1` / `zl_central_reference_v1` operator. In **PR #689 (`71f759b059`)**,
  replacing unconstrained OCC 3D meshing (which fell back to Frontal and introduced two `452 pm`
  slivers, collapsing `rk45` to `1.31 fs` / `761 825` steps) with sliver-free
  `plate.mesh.thin_film(..., layers=max(2, round(10nm/hmax)), topology="tetrahedral", order=1)`
  (`min_char_size = 3.06 nm` at `8 nm`, **50× faster** stepping) enabled a 3-level RTX 4080 SUPER
  `FP64` `projected_gradient_bb` + $1.0\;\mathrm{ns}$ GPU $h$-refinement campaign (`8`, `6`, `4 nm`)
  compared against FDM SP5 (`32×32×4`, fixed-step `heun` CPU↔GPU `avg_m_l2_difference = 3.56e-14`):

  | Discretization ($t = 1.0\;\mathrm{ns}$, RTX 4080 SUPER `FP64`) | Relax `E_total` [$\mathrm{aJ}$] (eq. $\lVert \bar{\mathbf{m}} \rVert_2$) | Dynamic `E_ex` [$\mathrm{aJ}$] | Dynamic `E_demag` [$\mathrm{aJ}$] | Dynamic `E_total` [$\mathrm{aJ}$] | Dynamic $\bar{\mathbf{m}}(1.0\;\mathrm{ns})$ | RHS evals |
  |---|---:|---:|---:|---:|---|---:|
  | **FDM SP5** (`32×32×4`, `zhang_li.mumax3.v1`) | `3.7164` (`m_z = 0.02674`) | `2.7333` | `1.1940` | `3.9273` | `(-0.23466, -0.09451, +0.02294)` | fixed `heun` |
  | **FEM `thin_film`** $h_{\max} = 8\;\mathrm{nm}$ | `3.4597` (`0.04597`) | `2.7240` | `0.8041` | `3.5282` | `(+0.01585, -0.20718, +0.00028)` | `22 843` |
  | **FEM `thin_film`** $h_{\max} = 6\;\mathrm{nm}$ | `3.6677` (`0.01981`) | `2.7287` | `1.0472` | `3.7759` | `(+0.21863, +0.07540, +0.01836)` | `40 125` |
  | **FEM `thin_film`** $h_{\max} = 4\;\mathrm{nm}$ | `3.6772` (`0.001382`, `m_z = 0.02573`) | **`2.7340`** (`+0.024%`) | `1.1471` | **`3.8811`** (`-1.18%`) | `(+0.23191, +0.09256, +0.02189)` | `55 149` |

  At $h_{\max} = 4\;\mathrm{nm} < \ell_{\mathrm{ex}}$, FEM converges cleanly toward FDM: exchange
  energy agrees to `+0.024%`, total energy to `-1.18%`, and `(-mx, -my, mz)` matches FDM to
  **`0.0035` L2**, exposing an exact opposite in-plane `(mx, my)` sign convention between canonical
  `zhang_li.fullmag.v1` (`zl_central_reference_v1`) and MuMax3 `zhang_li.mumax3.v1`
  (`zl_mumax3_central_v1`). On the same PR,
  [`examples/fem_zhang_li_skew_tetra_runtime.py`](https://github.com/MateuszZelent/fullmag/blob/71f759b0598294c768caa9a013f05b6120bf22ba/examples/fem_zhang_li_skew_tetra_runtime.py)
  was migrated to canonical `fm.study(...)` and passed its full 10-run CPU+GPU skew-tetra matrix
  (`cpu_gpu_max_abs_diff = 1.5543e-15`, `reversal_dot_product = -1.5862e-8 < 0`,
  `observed_dt_order = 2.000170` across `32/64/128` Heun steps, `observed_mesh_order = 1.806593`
  across `1/8/64` skew tetrahedra). Exact affine-$P_1$ volume restriction
  ([`build_tet4_cartesian_restriction`](https://github.com/MateuszZelent/fullmag/blob/71f759b0598294c768caa9a013f05b6120bf22ba/packages/fullmag-py/src/fullmag/analysis/fem_cartesian_restriction.py#L603))
  is implemented, while finer $h_{\max} \le 2\;\mathrm{nm}$ refinement, controlled $\Delta t$ sweeps,
  sign-convention alignment, and formal FEM SP5 qualification remain open.

## COMSOL-aligned nonzero-$k$ spin-wave dispersion harness

FullMag maintains an executable FEM modal-dispersion benchmark harness under
[`tests/standard_problems/mumag/comsol_nonzero_k_dispersion/`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/standard_problems/mumag/comsol_nonzero_k_dispersion/problem.py)
(`benchmark_id = "comsol-py-antidot-square-v1"`) targeting a square Permalloy magnonic crystal
antidot lattice:

- **Geometry and materials:** Lattice period $a = 200\;\mathrm{nm}$, film thickness
  $d = 10\;\mathrm{nm}$, circular antidot hole radius $r = 50\;\mathrm{nm}$ (case `a1`),
  $2.0\;\mu\mathrm{m}$ top/bottom Dirichlet airbox padding on each side, $M_s = 800\;\mathrm{kA\,m^{-1}}$,
  $A_{\mathrm{ex}} = 13\;\mathrm{pJ\,m^{-1}}$, $\gamma_0 = 2.211 \times 10^5\;\mathrm{m\,A^{-1}\,s^{-1}}$,
  static bias $\mu_0 \mathbf{H}_0 = (0.1, 0, 0)\;\mathrm{T}$, relaxation $\alpha = 0.5$, eigen
  $\alpha = 0$ (`damping_policy="ignore"`).
- **Controls and path:** Three controls selectable via `FULLMAG_COMSOL_DISPERSION_CASE`:
  - `c0` — uniform full film at $\Gamma$ (exchange + Zeeman only; analytic reference $2.800\;\mathrm{GHz}$);
  - `c1` — uniform full film with finite Dirichlet Floquet airbox ($\Gamma$ reference $9.299\;\mathrm{GHz}$,
    plus auxiliary $k = 10^7\;\mathrm{rad\,m^{-1}}$ Kalinikos–Slavin backward-volume and
    Damon–Eshbach slab controls);
  - `a1` — square antidot lattice along $\Gamma \to X \to M \to \Gamma$ ($61$ $k$-samples, $20$
    intervals per segment, targeting $8$ positive physical bands inside $[1\;\mathrm{MHz}, 30\;\mathrm{GHz}]$
    with external comparison target $\varepsilon_{\max} = 0.005$).
- **Gate status (`partial` — controls executed in PR #688; full 61-$k$ `a1` external COMSOL comparison open):**
  Authoring, `ProblemIR` lowering, Bloch phase convention ($\exp(-i\mathbf{k}\cdot\Delta\mathbf{r})$),
  mesh-contract, and parameter consistency tests pass (**14/14 PASS** in
  [`test_contract.py`](https://github.com/MateuszZelent/fullmag/blob/37bc41e131d625094a9f51ffebc1901f71b74b49/tests/standard_problems/mumag/comsol_nonzero_k_dispersion/test_contract.py)).
  In **PR #688 (`37bc41e131`)**, fixing orphan 0D Gmsh `Circle` center nodes (`_gmsh_extraction.py`),
  scale-relative degenerate-tet filtering (`asset_pipeline.py`), and three stacked SLEPc OOM/$\mathcal{O}(N^2)$
  defects enabled live runtime verification across the controls:
  - **`c0` (CPU SLEPc):** `2m 20s`, `10.5 GB` peak RAM (down from `98.9 GB` OOM),
    **`2.8002642129151025 GHz`** vs `2.8002642129151100 GHz` oracle (`2.7e-15` rel. err,
    `residual_norm = 2.234e-16`, `eps_full = 2.590e-14`, `full_descriptor_certified = true`).
  - **`c1` $\Gamma$ (CPU SLEPc):** `24/24` modes in `225 s`, **`9.299249697 GHz`** vs `9.299250 GHz`
    finite-airbox Kittel oracle (sub-ppm, `residual = 3.300e-12`).
  - **`c1` BV (CPU SLEPc & GPU RTX 4080 SUPER):** `dynamic_demag_operator_probe` PASS
    (`hermitian_relative_defect = 1.353e-18`), CPU BV **`9.260167 GHz`** vs Kalinikos–Slavin
    `9.263655 GHz` (`-3.76e-4`); on GPU, `gpu_modal_device_krylov` solved `24` modes (`14 848` DOFs)
    in **`12.4 s`** (`kernel_duration = 5.10 s`, `alloc = 0, h2d = 0, d2h = 0, host_sync = 0`,
    `43 803` CUPTI records) before failing closed on unmanaged dev-binary runtime attestation; native
    `fem_gpu_k0_modal_petsc_slepc_contract` passed on RTX 4080 SUPER (`cuDSS` Floquet, DtN Robin,
    KPath symbolic reuse).
  - **`a1` (perforated square antidot):** compacted `28 568` nodes (`0` orphan nodes, `159 936` tets)
    verified entering native MFEM CPU Poisson demag cleanly; full 61-$k$ runtime execution and
    external COMSOL 8-band frequency validation remain open.

## Code references

- [`tests/standard_problems/mumag/sp4/fem/scenarios/mesh_single_prism_layer.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/standard_problems/mumag/sp4/fem/scenarios/mesh_single_prism_layer.py)
- [`tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py)
- [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L2335) (`GeometryMeshHandle.thin_film`, [`StudyBuilder.fem_demag_solver`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L6860))
- [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L694) (`PerObjectMeshRecipe`, [`SweptMeshControls`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L413))
- [`packages/fullmag-py/tests/test_mixed_element_meshing.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/tests/test_mixed_element_meshing.py)
- [`examples/mumax_standard_problem_5_fdm.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/examples/mumax_standard_problem_5_fdm.py), [`examples/mumax_standard_problem_5_fem.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/examples/mumax_standard_problem_5_fem.py), and [`scripts/validate_fdm_sp5_runtime.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/scripts/validate_fdm_sp5_runtime.py#L129)
- [`tests/standard_problems/mumag/comsol_nonzero_k_dispersion/problem.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/standard_problems/mumag/comsol_nonzero_k_dispersion/problem.py) and [`config.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/standard_problems/mumag/comsol_nonzero_k_dispersion/config.py)

## Bibliography

- NIST µMAG Standard Problem 4 specification and reference corpus.
- Najafi, M., Krüger, B., Bohlens, S., Franchin, M., Fangohr, H., et al. “Proposal for a standard problem for micromagnetic simulations including spin-transfer torque,” *Journal of Applied Physics* **105**, 113914 (2009), [doi:10.1063/1.3126702](https://doi.org/10.1063/1.3126702).
- Abert, C. “Micromagnetics and spintronics: models and numerical methods,” *European Physical Journal B* **92**, 120 (2019), [doi:10.1140/epjb/e2019-90599-6](https://doi.org/10.1140/epjb/e2019-90599-6).
