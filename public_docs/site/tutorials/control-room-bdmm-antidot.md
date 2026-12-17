---
title: Bloch bands of a perforated bar in Control Room
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: public_docs/site/_static/examples/tutorials/bdmm-antidot/model.py
---

(public-docs-tutorials-control-room-bdmm-antidot)=
# Bloch bands of a perforated bar in Control Room

This walkthrough calculates two spin-wave branches in a magnetic bar with a
circular hole. The cell repeats along x. The magnetization first relaxes in a
30 mT field, then a Bloch dynamic matrix (BDMM) solve finds small oscillations
about that state. You can inspect the bands, mode profiles and Fourier weights
in **Analyze → Eigensolve**.

The example uses **FEM · CPU · double precision**. It includes exchange and
dynamic demagnetization. The {doc}`Bloch dynamic matrix method
</numerical-methods/eigensolvers/bloch-dynamic-matrix>` explains the equations,
boundary conditions and supported realizations.

```{figure} /_static/images/tutorials/control-room-bdmm-antidot/equilibrium-and-bands.png
:alt: Initial and relaxed magnetization on the top surface of a perforated bar, with two calculated Bloch branches
:width: 100%

The arrows show the in-plane magnetization. Colour shows its y component on
the top surface. The two curves join the sampled frequencies for each rank.
```

## 1. Load the example

Download the self-contained {download}`model.py
</_static/examples/tutorials/bdmm-antidot/model.py>` or use the same file in
the repository. Keep the file in a location accessible to your Fullmag backend
or desktop host. Use the Python package and runtime from the same checkout.

1. Connect Control Room to the backend. Open the **Home** tab, choose
   **Import** and select the downloaded `model.py`.
2. Read the Python source in the **Review** panel. Choose **Create project…**.
   In **Run this script to create a project?**, verify the file name and
   select **Run script and create project**. This executes the trusted
   script to read the model.
3. Review any import warnings. Check that the hole, shared magnetic and air
   mesh, periodic faces and both stages described below are present before
   starting the calculation.

On a desktop installation you can also open the file directly. Choose
**Home → Open script…**, select the file in **Recent work** and choose
**Run in new window**. Keep **Build the model, then wait for COMPUTE**
enabled to inspect the study first. Use this route if the imported
project omits settings.

See {doc}`/frontend/control-room/start-screen` for the desktop and server
requirements. The script creates the model and registers its stages. Computing
the mesh and running the stages can take several minutes.

## 2. Inspect the cell and stages

The cell is 80 nm long, 60 nm wide and 8 nm thick. The through-hole has a
22 nm diameter. The air box extends 16 nm beyond the bar on each side in y
and z. The material uses $M_s=800\,\mathrm{kA/m}$ and
$A_{\mathrm{ex}}=13\,\mathrm{pJ/m}$.

1. In **Study → Execution**, select FEM, CPU and FP64 (Double). Check the
   resolved device in the run details.
2. Inspect the model in the viewport. The bar is magnetized initially along
   +x. The two x faces form a periodic pair. The air box supplies the
   magnetostatic domain.
3. Open **Study → Stages** and select **relax**. The script uses nonlinear
   conjugate gradients with a torque tolerance of $10^{-6}\,\mathrm{T}$
   and a limit of 30,000 steps. The applied field is 30 mT along +x.
4. Select **antidot_bloch**. In **Setup & Equilibrium**, check
   **Equilibrium source → Preceding Relax stage**. In **Physics & Wavevector**,
   set **Linearized operator → Bloch dynamic matrix (BDMM)**. Enable
   **Include demagnetization** and use **Lateral boundary condition → Floquet**
   with **Magnetostatic BC → Bloch–Floquet (k ≠ 0) airbox**. Set
   **Damping policy → Conservative (α = 0)**.
5. In **Solver & Outputs**, check **Spectral target → Window**,
   **Window minimum** 0.1 GHz, **Window maximum** 20 GHz and
   **Number of modes** 2.
   Under **Wavevector Sampling**, use **k-path** along x from
   $-1.9634954\times10^7\,\mathrm{rad/m}$ through Γ to
   $+1.9634954\times10^7\,\mathrm{rad/m}$. The script takes eight intervals
   on each segment, giving 17 points including Γ once.

The modal stage receives the certified relaxed state. If relaxation fails to
converge, inspect its torque and termination reason before running the bands.
Changing the geometry, material or field requires a new equilibrium.

## 3. Compute and inspect the bands

The tutorial script enables **Wait for Compute**. After reviewing the study,
choose **Compute** in the Study ribbon.
Check **Results** for the completed relaxation and eigenmodes stages. The
reference run used 3,973 tetrahedra, 443 magnetic nodes and 34 magnetic
periodic pairs. Relaxation took 15,636 steps.

1. Open **Analyze → Eigensolve** with the eigenmodes result selected.
2. Select **Dispersion f(k)**. The horizontal axis is the sampled Bloch
   wavevector and the vertical axis is frequency. At Γ the reference frequencies
   were 8.2724 GHz and 12.3105 GHz. At the ends of the path they are approximately
   8.55 GHz and 11.39 GHz.
3. Select a point to inspect its mode. If necessary, choose the wavevector
   and mode from the list. Switch to **3D field** or **Chart + 3D** for a
   saved profile. Use the phase control to inspect the oscillation.
4. The example saves profiles for both modes at the two endpoints and Γ.
   To view other points, add their sample indices to the script's
   `study.save("mode", ...)` call and compute again.

The curve labels here follow frequency rank. Near a crossing, compare profiles
before identifying two points as the same physical branch. A mode's
normalization sets an arbitrary amplitude.

```{figure} /_static/images/tutorials/control-room-bdmm-antidot/mode-profiles.png
:alt: Normalized top-surface amplitudes of both modes at negative wavevector, Gamma and positive wavevector
:width: 100%

The archived profiles show where the two modes oscillate. Each image has
its own maximum, so the colours cannot compare absolute amplitudes between
modes. These are top-surface views of the calculated fields.
```

## 4. Inspect the Fourier weights

1. In **Analyze → Eigensolve**, choose **Bloch projection**.
2. Use **Reciprocal order** to select an order. The RGB channels represent
   x, y and z components, and opacity represents relative weight.
3. Compare order 0 with orders −1 and +1 at Γ. The second mode has very
   little weight at order 0 and approximately 0.498 in each side order.
   The first mode has approximately 0.963 in order 0.

For period $a$, the orders are $k_x=q_x+nG$ with $G=2\pi/a$. These are
projections of the eigenvectors in the finite-element mass metric. An
experiment's intensity also depends on the drive and detector overlap.
The figure combines the three Cartesian weights for each order.

```{figure} /_static/images/tutorials/control-room-bdmm-antidot/fourier-weights.png
:alt: Fourier weights of the two bands in reciprocal orders minus one, zero and plus one
:width: 100%

The colour scale is logarithmic. Each panel contains only the sampled range
for that reciprocal order.
```

## 5. Check accuracy and cost

The serial FEM CPU solver can reuse the magnetic matrix before applying
Bloch phases. It uses earlier modes to construct a small trial space for
the next nonzero wavevector. The example requests two bands. A smaller
trial space still has to recover two independent modes and pass the full
magnetic and potential equations. Otherwise the solver repeats that point
in the full space. Γ has its own solver. No additional setting is required.

The downloadable reference data predate this optimization. In that run,
relaxation took about 20 min 23 s. The eigenmodes stage
took about 115 s including result handling, with 82.3 s elapsed at the start
of publication. These are timings from one run. Hardware, mesh, air box and
solver settings affect the cost.

An independent SciPy assembly on the same mesh agreed with all 34 reference
frequencies to a maximum relative difference of $4.73\times10^{-14}$.
This checks the discrete equations. To assess physical accuracy, refine the
magnetic mesh and vary the air-box padding. Compare both frequencies and
profiles across these runs.

### Verify that the optimization ran

The example requests diagnostics. In the committed eigenmode result, open
`eigen/diagnostics/solver.v1.json` and look under
`sample_solver_diagnostics[i].diagnostics.bdmm_continuation` at nonzero
wavevectors. The first point provides the starting modes. A later point
with `used: true` and `reason: certified` passed the reduced solve.
`basis_size` counts trial vectors. `assembly_cache_hits` counts reuse of
the magnetic matrix over the path. If `reason` is `mode_count_changed`,
the trial interval did not isolate the requested number of modes. That
point takes the full solver route.

With the matching Fullmag Python package and a source checkout, replace
`after.zarr` by the saved run directory. The first command checks the
17-point reference path and requires at least one certified reduced solve
and one magnetic assembly cache hit. The second command is optional. It
compares two runs of the same model with matching mesh and relaxed state.
Use a full-solve reference for `before.zarr`.

```bash
python examples/validation/check_bdmm_fem.py antidot after.zarr --require-continuation
python examples/validation/compare_bdmm_fem.py before.zarr after.zarr --csv comparison.csv
```

Expect 34 frequency comparisons, 102 spatial harmonics and six saved
profiles. `comparison.csv` lists the frequency and profile differences.
`comparison-weights.csv` contains the three Cartesian weights per harmonic.
The downloadable CSV files below are useful for plotting the reference
curves. The comparison commands need the original run directories.

## Complete script and reference data

The following script uses the public Python API. It waits for Compute so the
model can be reviewed in Control Room. Set `study.wait_for_solve(False)` if
you want a matching command-line run to start immediately. It saves the spectrum,
diagnostics and the six selected mode profiles. Run it with a matching
Fullmag installation and open the results in Control Room.

```{literalinclude} /_static/examples/tutorials/bdmm-antidot/model.py
:language: python
```

The downloadable reference data are
{download}`bands.csv </_static/examples/tutorials/bdmm-antidot/bands.csv>`,
{download}`harmonics.csv </_static/examples/tutorials/bdmm-antidot/harmonics.csv>`,
{download}`surface.npz </_static/examples/tutorials/bdmm-antidot/surface.npz>`
and {download}`reference.json </_static/examples/tutorials/bdmm-antidot/reference.json>`.
The {download}`plot script </_static/examples/tutorials/bdmm-antidot/plot.py>`
recreates the three figures from these files with NumPy and Matplotlib.

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Stage authoring | `packages/fullmag-py/src/fullmag/world.py` | `StudyStagesBuilder.add_eigenmodes` |
| Eigenmode parameters | `packages/fullmag-py/src/fullmag/model/study.py` | `Eigenmodes` |
| Stage controls | `apps/control-room/src/modules/inspector/inspectors/study/stages/EigenmodesStageSpec.tsx` | `EigenmodesStageInspectorPanel` |
| Band and projection views | `apps/control-room/src/modules/analysis-eigensolve/components/EigenmodeSpectrumCard.tsx` | `EigenmodeSpectrumCard` |
| Mode phase controls | `apps/control-room/src/modules/inspector/panels/ModeVisualizationInspectorPanel.tsx` | `ModeVisualizationInspectorPanel` |
