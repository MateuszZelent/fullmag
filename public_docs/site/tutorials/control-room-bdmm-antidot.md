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

Use the self-contained {download}`model.py
</_static/examples/tutorials/bdmm-antidot/model.py>` with a matching Fullmag
backend. Choose one of the following ways to run the Python file directly.
The script requests an interactive session and waits for **Compute** after
preparing the mesh.

### From the desktop app

1. Save `model.py` in a new writable folder and review the script.
2. On the {doc}`Home screen </frontend/control-room/start-screen>`, choose
   **Open script…** and select that file.
3. Select the script in **Recent work**. In the details panel, choose
   **Run in new window**. Keep **Build the model, then wait for COMPUTE**
   enabled. Choose **Review and run…**, confirm the launch and wait for
   the model to appear.

### From a browser connected to Docker

Follow {doc}`/getting-started/installation` through the storage setup. Use
an empty workspace. Place `model.py` in a new folder under the checkout,
for example `examples/bdmm_ui`. If you already have a script output folder,
use a new subfolder there and adjust the command below.

For a new setup, create the folder before starting the services. Set
`FULLMAG_SCRIPT_OUTPUT_DIRECTORY=examples/bdmm_ui` in the main checkout's
local `.env`. This grants the backend write access to that folder so it
can save `model.zarr` beside the script. From the selected checkout, run

```console
just docker-dev-toolchain
just docker-dev "$PWD"
```

With the services running, open a terminal in the same checkout and run

```console
just docker-dev-script examples/bdmm_ui/model.py "$PWD"
```

Leave this terminal open. Follow its **Web interface** link. If you selected
a port explicitly at startup, pass that same port after `"$PWD"` in the
last command. Wait for **Waiting for Compute in the web interface** before
inspecting the stages.

```{warning}
**Home → Import → Create project…** converts the script to an editable
project. For this example the conversion can report **Round trip failed**.
The converted scene can lose the periodic mesh pairs and the choice of
saved mode profiles. If you see that warning, open the original script
using one of the routes above before computing the reference bands.
```

## 2. Inspect the cell and stages

The cell is 80 nm long, 60 nm wide and 8 nm thick. The through-hole has a
22 nm diameter. The air box extends 16 nm beyond the bar on each side in y
and z. The material uses $M_s=800\,\mathrm{kA/m}$ and
$A_{\mathrm{ex}}=13\,\mathrm{pJ/m}$.

1. In the **Model** tree, open **Study → Execution**. Check FEM, CPU
   and FP64 (Double). While the solver runs, check **FEM CPU f64** in
   the lower right corner. The global GPU selector at the top can still
   read **Smart Auto**.
2. Inspect the model in the viewport. The bar is magnetized initially along
   +x. The two x faces form a periodic pair. The air box supplies the
   magnetostatic domain.
3. Expand **Study → Stages** in the tree. Choose **Relax 1** (stage ID
   `relax`). The script uses nonlinear
   conjugate gradients with a torque tolerance of $10^{-6}\,\mathrm{T}$
   and a limit of 30,000 steps. The applied field is 30 mT along +x.
4. Choose **Eigenmodes 2** (stage ID `antidot_bloch`). Under **Setup &
   Equilibrium**, check **Dispersion k-Path** and **Equilibrium source →
   Preceding Relax stage**. In **Physics & Wavevector**, check **Linearized
   operator → Bloch dynamic matrix (BDMM)**, **Include demagnetization**,
   **Magnetostatic BC → Bloch–Floquet (k ≠ 0) airbox** and **Damping
   policy → Conservative (α = 0)**.
   The script supplies an explicit Floquet condition. Keep **Custom / JSON BC**
   under **Lateral boundary condition** when it contains the `x_faces`
   pair ID. The **Boundary configuration and pair IDs** field reads

   ```json
   {"kind":"floquet","pair_ids":["x_faces"],"phase_convention":"exp_minus_i_k_dot_delta_r"}
   ```

   The reference mesh has two surface pairs on this axis, one for the bar
   and one for the air. They have 42 and 112 matched triangles per side.
   The 88 distinct node pairs include 34 magnetic pairs.
5. In **Solver & Outputs**, check **Spectral target → Window**,
   **Window minimum** 0.1 GHz, **Window maximum** 20 GHz and
   **Number of modes** 2.
6. Back in **Physics & Wavevector → Wavevector Sampling**, check
   **k-path**. The coordinates are in rad/m. The script takes eight intervals
   on each segment, giving 17 points including Γ once.

   ```text
   -q:-19634954.084936205,0,0; Gamma:0,0,0; +q:19634954.084936205,0,0 | samples=8,8
   ```

```{figure} /_static/images/tutorials/control-room-bdmm-antidot/study.png
:alt: Control Room with Relax 1 running, the perforated bar in the viewport and Eigenmodes 2 selected in the Inspector
:width: 100%

The **Model** tree on the left shows both stages. The Inspector on the
right shows the two modes requested in the frequency window. During
relaxation, **Telemetry → Overview** shows the step count and convergence.
```

The modal stage receives the certified relaxed state. If relaxation fails to
converge, inspect its torque and termination reason before running the bands.
Changing the geometry, material or field requires a new equilibrium.

## 3. Compute and inspect the bands

The tutorial script enables **Wait for Compute**. After reviewing the study,
choose **Compute** in the Study ribbon.
Check **Results** for the completed relaxation and eigenmodes stages. The
reference run used 3,973 tetrahedra, 443 magnetic nodes and 34 magnetic
periodic pairs. Relaxation took 15,636 steps.

1. Choose **Analyze** above the viewport. In **Runs & Sweeps**, check the
   completed run for **34 modes · 17 k-pts · 6 3D**. Choose **Eigensolve**
   on the left rail or **Open in Eigensolve** on the run.
2. In **Charts**, choose **Dispersion f(k)**. The vertical axis is frequency.
   The horizontal coordinate **Path s** measures distance from the first
   point in rad/µm. On this path, $q_x = s - 19.635$ in the same units.
   The centre at $s \approx 19.635$ is Γ. The reference frequencies
   there are 8.2724 GHz and 12.3105 GHz. At both ends they are approximately
   8.55 GHz and 11.39 GHz.
3. Choose **Gamma** in **Wavevector k filter** and select a mode with a
   **3D** badge. You can also click a point in the chart. Use **Analyze 3D**
   or **Split +3D** on the ribbon to view a saved profile and adjust the
   oscillation phase.
4. The example saves profiles for both modes at the two endpoints and Γ.
   To view other points, add their sample indices to the script's
   `study.save("mode", ...)` call and compute again.

```{figure} /_static/images/tutorials/control-room-bdmm-antidot/dispersion.png
:alt: The Eigensolve chart with two frequency branches over a path of length 39.27 rad per micrometre, and 34 modes in the list
:width: 100%

The chart shows the optimized run. Its horizontal axis starts at the
negative endpoint. The signed wavevector in the first figure starts at
−19.635 rad/µm.
```

```{note}
**Published** and **Incomplete window** can appear together. The example
requests two modes per point in a 0.1–20 GHz window. It found both at all
17 points. The warning in this run flags Γ, where the solver did not certify
that the window contained no other modes. The other points also use a
two-mode limit. A verified pair of modes does not establish a complete
spectrum in the whole window. Increase the count and check completeness
before interpreting missing bands as a gap.
```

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
2. Use **Reciprocal order** to switch between **Order (0, 0, 0)**,
   **Order (-1, 0, 0)** and **Order (1, 0, 0)**. The RGB channels represent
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

### BDMM before and after the optimization

We ran the same script once per version on an AMD Ryzen Threadripper
3960X with 12 CPU threads. Both runs started from uniform magnetization.
The mesh and the relaxed magnetization matched exactly. The downloadable
curves come from the full solve.

| Timed interval | Full solve | With reuse | Time change |
| --- | ---: | ---: | ---: |
| Eigenmodes up to the start of publication | 82.26 s | 45.02 s | -45.3% |
| Eigenmodes including result handling | 114.95 s | 77.38 s | -32.7% |
| Relaxation | 1222.99 s | 1401.15 s | +14.6% |
| Start of relaxation to end of eigenmodes | 1340.38 s | 1481.15 s | +10.5% |

The first row measures elapsed time from the modal progress timer start
to the start of result publication. The second covers the full modal
worker allocation. The last row includes the gap between stages. Model
import and meshing precede all four measurements. Only the eigenmodes
stage uses this optimization. The second run spent an extra 178 s in the
relaxation stage. Both runs took 15,636 steps. The time between writing
the relaxation completion record and releasing the worker grew from 31 s
to 129 s. The faster modal solve saved 38 s, so this full run took longer.
These single-run timings include differences in machine load and I/O.

The solver accepted the reduced result at 15 of the 17 points and
reused the magnetic assembly 14 times. Across the 34 frequencies,
the largest absolute difference was 0.0004 Hz
and the largest relative difference was 4.82e-14.
The 102 harmonics differed by at most 9e-13
in any Cartesian weight. All six saved profiles had an absolute
overlap above 0.999999 in the P1 mass inner product after normalization.
The {download}`reference record </_static/examples/tutorials/bdmm-antidot/reference.json>`
identifies both result generations.

An independent SciPy assembly on the same mesh agreed with all 34 reference
frequencies to a maximum relative difference of $4.73\times10^{-14}$.
This checks the discrete equations. To assess physical accuracy, refine the
magnetic mesh and vary the air-box padding. Compare both frequencies and
profiles across these runs.

### Compare BDMM with ordinary Eigensolve

Keep the same mesh, field, relaxation and 17 wavevectors. Copy the original
script to a separate results folder. In the copy, remove only
`method="bdmm",` from `study.stages.add_eigenmodes(...)`. Keep
`operator="full_2x2"`, the Floquet boundary conditions, dynamic
demagnetization and the output requests. Run each file in its own empty
workspace. For timings, exclude the time spent waiting for **Compute**.

We ran this pair on the same Fullmag build and CPU. Both scripts
produced identical mesh and equilibrium arrays. Ordinary Eigensolve solved
the full problem at each point. BDMM used a 24-vector trial space at 15
points. The solver used the full system at the starting point and Γ.

| Timed interval | Eigensolve | BDMM | Change in elapsed time |
|---|---:|---:|---:|
| Bands up to result publication | 102.52 s | 45.02 s | −56.1% |
| Eigenmodes including result handling | 156.18 s | 77.38 s | −50.5% |
| Relaxation including result handling | 1188.19 s | 1401.15 s | +17.9% |
| Start of relaxation to end of eigenmodes | 1347.43 s | 1481.15 s | +9.9% |

In this pair of runs BDMM computed the bands 2.28 times as fast.
The full modal stage saved 78.80 s. Relaxation took the same 15,636 steps
in both runs, but occupied the worker for 213 s longer in the BDMM run.
This difference includes 14.88 s versus 129.23 s between the relaxation
completion record and resource release. The speedup applies to dispersion
once an equilibrium is available.

Across all 34 eigenfrequencies the largest difference was 0.000400 Hz.
After mass normalization and phase alignment, the largest P1 norm of a
mode difference was $9.55\times10^{-12}$. Six profiles came from published
results and the other 28 from solver checkpoints checked against the
published frequencies and equilibrium. We reconstructed the three Fourier
orders from each Eigensolve field using the same P1 projection as BDMM.
The largest difference in any Cartesian weight was $9.004\times10^{-13}$.
Both methods solve the same discretized equations. These figures concern
only the two requested modes at each point.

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

With the matching Fullmag Python package and a source checkout, point
`after` to the saved Zarr directory. The first command below selects the
stage containing the committed spectrum. It assumes one eigenmodes stage
in one run, as in this example. The check requires a certified reduced
solve and a magnetic assembly cache hit on the 17-point path.

```bash
after=path/to/bdmm_fem_antidot.zarr
selector=$(find "$after" -path '*/frequency_domain/generation.v2.json')
python examples/validation/check_bdmm_fem.py antidot \
  "${selector%/frequency_domain/*}" \
  --require-continuation
```

If you also have a full-solve reference for the same mesh and relaxed
state, compare both directories.

```bash
python examples/validation/compare_bdmm_fem.py before.zarr "$after" --csv comparison.csv
```

Expect 34 frequency comparisons, 102 spatial harmonics and six saved
profiles. `comparison.csv` lists the frequency and profile differences.
`comparison-weights.csv` contains the three Cartesian weights per harmonic.
The downloadable CSV files below are useful for plotting the reference
curves. The comparison commands need the original run directories.

## Complete script and reference data

The following script uses the public Python API. It waits for Compute so the
model can be reviewed in Control Room. For a batch run that starts
immediately, set both `study.interactive(False)` and
`study.wait_for_solve(False)`. The script saves the spectrum,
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
recreates the three figures with NumPy and Matplotlib. Place it next to
`bands.csv`, `harmonics.csv` and `surface.npz`, then run `python plot.py`.
The PNG files appear in a new `figures` folder next to the script.

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Stage authoring | `packages/fullmag-py/src/fullmag/world.py` | `StudyStagesBuilder.add_eigenmodes` |
| Eigenmode parameters | `packages/fullmag-py/src/fullmag/model/study.py` | `Eigenmodes` |
| Stage controls | `apps/control-room/src/modules/inspector/inspectors/study/stages/EigenmodesStageSpec.tsx` | `EigenmodesStageInspectorPanel` |
| Band and projection views | `apps/control-room/src/modules/analysis-eigensolve/components/EigenmodeSpectrumCard.tsx` | `EigenmodeSpectrumCard` |
| Mode phase controls | `apps/control-room/src/modules/inspector/panels/ModeVisualizationInspectorPanel.tsx` | `ModeVisualizationInspectorPanel` |
