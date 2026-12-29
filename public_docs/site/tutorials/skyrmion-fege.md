---
title: Tracking a current-driven skyrmion in FeGe
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-skyrmion-fege)=
# Tracking a current-driven skyrmion in FeGe

How far does a skyrmion travel **after the current stops**? Drive a Bloch
skyrmion along a 100 nm wide magnetic track with a uniform current for 5 ns.
Switch the current off, follow the core for another 10 ns and compare the
two parts of its path. A second run with zero current measures how much the
initial state drifts on its own. You can also extend the waiting time to
120 ns to see how much of the motion the short run misses.

For the longer runs and the comparisons with Fig. 2, Fig. 3c and Fig. S8,
go to {ref}`the validation study <fege-validation>`. You can also jump to
{ref}`the three 2 nm runs <fege-two-nm>` or {ref}`compare FDM and FEM on the same open track <fege-solvers>`.

## Download the study

{download}`Open the FeGe pilot project (.fms, no results) <../_static/tutorials/skyrmion-fege/fege-pulse.fms>`

{download}`Download all three Python files (.zip) <../_static/tutorials/skyrmion-fege/fege-python.zip>`

| File | When to use it |
|---|---|
| {download}`skyrmion_fege.py <../../../examples/skyrmion_fege.py>` | Configure the track, relax the skyrmion and apply the pulse. |
| {download}`analyze_skyrmion_fege.py <../../../examples/analyze_skyrmion_fege.py>` | Convert a completed Zarr run to a report for Analyze Studio. |
| {download}`plot_skyrmion_fege.py <../../../examples/plot_skyrmion_fege.py>` | Regenerate the figures. Keep the analysis script beside this file. |

```{figure} ../_static/tutorials/skyrmion-fege/snapshots.png
:alt: The core moves left from x = 500 nm to 463.7 nm during the pulse and then to 431.8 nm.
:width: 620px

A 350 nm window of the Fullmag track at 150 mT. Each pixel is one 5 nm cell
in layer 15. The dashed line marks the starting point. The yellow tick marks
the signed centre at each time. The length and width use the same scale.
```

To explore the data before running a simulation, download the
{download}`151-frame report <../_static/tutorials/skyrmion-fege/fig3_5.skyrmion.json>`
and open it in **Analyze Studio → Skyrmion report → Open report**.

## Open the project in Control Room

1. Download `fege-pulse.fms`. It includes the six stages of the 150 mT
   pilot and the original Python source. You only need the separate Python
   download if you want to run the example from a terminal.
2. On **Home**, select **Import → Choose file**. Pick the downloaded
   `.fms` file from your computer.

![Import on the Home screen with the Choose file button](../_static/tutorials/skyrmion-fege/import.png)

3. Check that the manifest is `manifest/project.json` and **Saved run
   manifests** is **0**. Select **Open project**. Wait for the model tree to
   appear. Opening the file prepares the study without starting the solver.
   You can now click **Compute** or check the setup first.

![Review of the FeGe project with zero saved runs](../_static/tutorials/skyrmion-fege/project.png)

![The opened FeGe project with all six stages and Compute enabled](../_static/tutorials/skyrmion-fege/ready.png)

### Check the study before computing

1. Open **Study**. Under **Objects**, find **track**. Expand **Stages**.
   Three **Set Spin Torque** actions disable the current for relaxation,
   enable it for the pulse and disable it for recovery. Stop if the model
   tree is empty or the stage sequence is different.

![The pulse stage Run 4 lasts 5 ns](../_static/tutorials/skyrmion-fege/pulse.png)

2. Select **Run 4** and **Run 6** in turn. Check the durations of 5 ns and
   10 ns. The last stage starts from the end of the pulse. Keep the magnetic
   field on.

![Run 6 follows the last torque switch and lasts 10 ns](../_static/tutorials/skyrmion-fege/free.png)

3. Under **Study → Execution** check **GPU (CUDA)**, **FP64 (Double)** and
   **Strict**. Apply any changes. With a compatible GPU available, use
   **Compute** (F5). Check the resolved device and advancing solver time.
   **Waiting for compute** with zero steps is not a completed run.

![Execution Inspector with FDM, GPU (CUDA), FP64 and Strict selected](../_static/tutorials/skyrmion-fege/execution.png)

### Check the run before opening the results

Wait for the relaxation, pulse and recovery to finish. The solver executes
three physical stages. The three torque switches change the model between
them. A short wait during preparation is normal. Once the solver starts,
watch the simulation clock and the step counter in **Telemetry**. The pilot
ends at **15 ns** and the total energy is about **−9.29522 × 10⁻¹⁶ J**.

![GPU calculation with the pulse in progress](../_static/tutorials/skyrmion-fege/progress.png)

If the clock stays at zero, inspect **Logs** and **Problems** before retrying.

![Completed FeGe simulation with the final clock and energy in Telemetry](../_static/tutorials/skyrmion-fege/finished.png)

The accepted run used FDM CUDA with double precision. We compared its 151
samples with the downloadable pilot report. The times, positions, charge
and energy agreed at every saved sample. If you have completed this run,
skip the terminal launch and go to {ref}`the analysis <fege-analysis>`.

## Choose a measurement

[Song et al., Nature Communications 15, 5614 (2024)](https://doi.org/10.1038/s41467-024-49976-6)
used Lorentz transmission electron microscopy to locate individual skyrmions
between pulses. Figure 2a shows one sequence at $8.47\times10^{10}$ A/m².
The text describing **Fig. 2b** gives an approximate high-current value.
At about $8.69\times10^{10}$ A/m² the measured speed reaches about 50 m/s.
Over a 5 ns pulse that corresponds to about **250 nm**. The authors fitted
positions over 15–30 pulses at 95 K and used 234 mT for most measurements.

Their **Fig. 3c** asks what happens *within* a pulse. This is a micromagnetic
calculation at 150 mT. At $5.7\times10^{10}$ A/m² the reported longitudinal
distance is about 40 nm by switch-off, followed by another 85 nm as the
roughly 5 nm transverse deflection relaxes. Keep these two comparisons separate.

## 1. Prepare the track

Use the FDM GPU solver in double precision. The long axis is periodic, so
the simulated 1 µm segment has no end face. The two sides and both surfaces
through the thickness are free. The background points along the applied
field $+z$ and the core points down. A positive conventional current runs
along $+x$. Electron flow is toward $-x$.

| Input | Value | Role |
|---|---|---|
| Length × width × thickness | 1000 × 100 × 150 nm³ | FeGe track |
| $M_s$ | 384 kA/m | Saturation magnetization |
| $A$, $D$ | 3.25 pJ/m, 0.583 mJ/m² | Exchange and bulk DMI |
| $\alpha$, $\beta$, $P$ | 0.0167, 0.1336, 0.7 | Damping, nonadiabaticity and spin polarization |
| Seed radius and wall width | 35 and 10 nm | Initial guess for relaxation |
| Cubic cells | 5 nm for a pilot, 2 nm for the paper mesh | 120,000 or 1,875,000 cells |

The units for $A$ and $D$ follow the energy density
$A|\nabla\mathbf m|^2+D\mathbf m\cdot(\nabla\times\mathbf m)$.
The printed units in the [Methods](https://pmc.ncbi.nlm.nih.gov/articles/PMC11224351/)
are dimensionally inconsistent. These SI values give a helical period
$4\pi A/|D|$ of about 70 nm. Bulk DMI also tilts the spins at the free
surfaces. See {doc}`../physics/interactions/dmi/bulk` for the boundary condition.

This is a clean, deterministic model. The paper's energy expression omits
demagnetization. We also leave out heating, thermal fluctuations and random
pinning. The caption of Fig. 3 and the Methods give different anisotropy
strengths for the defects and the spatial realization is unknown. This
setup cannot predict a depinning threshold.

## 2. Run the pulse and recovery

Start from a checkout with the Docker development environment configured,
an NVIDIA GPU and `FULLMAG_SCRIPT_OUTPUT_DIRECTORY=examples` in the main
checkout's `.env`. Use a free loopback port. From the repository root in WSL,
run the default 150 mT pilot with the following commands.

```bash
just docker-dev "$PWD" 3497 "" required
mkdir examples/fege_pulse
cp examples/skyrmion_fege.py examples/fege_pulse/pulse.py
just docker-dev-script examples/fege_pulse/pulse.py "$PWD" 3497
```

The study first relaxes the seed with overdamped LLG and spin transfer disabled.
Discard this preparation interval. The relaxed state starts the `pulse` stage
at $t=0$. The `free` stage inherits its magnetization. Only the Zhang–Li
torque switches off. The applied field remains on throughout.

```{literalinclude} ../../../examples/skyrmion_fege.py
:language: python
:start-after: Relax at zero current
```

For each comparison, copy the study into a **fresh subdirectory** of `examples/`
and edit the defaults at the top of the copy. Pass that filename to
`just docker-dev-script`. This keeps each script next to its own Zarr result.
Source capture inventories the directory. A previous Zarr result can make
it too large. The launcher reads the script in the backend container, so variables set
only in the host shell may have no effect.

| Run | `PROFILE` | `CURRENT` in A/m² | `FIELD_T` in T |
|---|---|---:|---:|
| Fig. 3c pilot | `"pilot"` | `5.7e10` | `0.150` |
| Experimental field | `"pilot"` | `8.69e10` | `0.234` |
| Drift control | same as the driven run | `0` | same as the driven run |
| Mesh check | `"paper"` | same as the driven run | same as the driven run |

Let the box define the grid. Specifying an extra manual universe here
can expand the analytic seed into a dense array in every stage and exceed
the limit for script capture.

For the longer recovery test at 150 mT, set `FREE = 120e-9` and
`SAMPLE_PERIOD = 0.5e-9` in a fresh pilot copy. Keep the 5 ns pulse.

The pilot saves a field every 0.1 ns. The 2 nm mesh saves one every
0.5 ns to limit storage. Compare positions at matching times. The coarser
sampling can miss a short velocity peak.

(fege-analysis)=
## 3. Turn magnetization frames into a trajectory

Run the analysis in a Python environment with this checkout's
`fullmag-py` dependencies, including NumPy and Zarr. Wait for both dynamic
stages to finish.

For **Control Room**, use the result directory of this run. The default
Docker session wrote `/state/runs/projects/scene_document.zarr` inside the
backend. In WSL, the host path for a managed development worktree follows
`<storage>/runtimes/<worktree-id>/docker-volume-dev/<instance>/runs/projects/scene_document.zarr`.
Use the worktree and instance that own the active backend. With several runs
in that folder, pass just the matching `run-live-…` subdirectory. It must
contain both the pulse and recovery. Do not select only one stage's
`main.zarr`. For example, with a copy of the single-run folder in the
repository root, use

```bash
PYTHONPATH=packages/fullmag-py/src python3 examples/analyze_skyrmion_fege.py scene_document.zarr
```

Open the resulting `scene_document.skyrmion.json` in Analyze Studio.
For **the terminal example** in section 2 the command is

```bash
PYTHONPATH=packages/fullmag-py/src python3 examples/analyze_skyrmion_fege.py examples/fege_pulse/pulse.zarr
```

The script writes `examples/fege_pulse/pulse.skyrmion.json`. It processes one
field at a time and selects the middle $xy$ plane by default. To check for
bending through the thickness, repeat with `--layer 0` and the last layer
(29 or 74). An explicit layer adds its index to the report filename.

To regenerate the two plots and all the slider frames from the **default
5 nm pilot**, put both analysis and figure scripts in the same folder and
install Matplotlib in your analysis environment. Use a fresh output directory.

```bash
PYTHONPATH=packages/fullmag-py/src python3 examples/plot_skyrmion_fege.py examples/fege_pulse/pulse.zarr fege_figures
```

The {download}`run manifest <../_static/tutorials/skyrmion-fege/runs.json>`
lists run identifiers, layers and SHA-256 digests of the study copies and reports.
The published pilot used the filename `fig3_5.py`. Renaming a study also changes
the report's source name and hence its digest.

In Control Room, select **Analyze Studio → Skyrmion report → Open report**
and choose the JSON file. The report opens locally. The underlying Zarr
fields stay on disk.

![Choose Skyrmion report under Open a source and click Open report](../_static/tutorials/skyrmion-fege/analysis.png)

With the downloadable pilot report, expect **151 samples**, **layer 15**
and **0 tracking gaps**. Select the tabs above the chart to change the
observable. Expand **Sample data table** for individual values.

**Charge.** A down core in an up background has $Q$ near $-1$ with
these axes. A free edge can shift the value away from an integer. A resolved
$|Q|<0.5$ or a sign reversal ends tracking.

![Charge over the pulse and recovery in Analyze Studio](../_static/tutorials/skyrmion-fege/charge.png)

**x–y trajectory.** Follow the turn as the current stops. The core continues
to move left while returning towards the centre of the track.

![The path of the core in the middle layer](../_static/tutorials/skyrmion-fege/trajectory.png)

**Position.** Coordinates start at the lower grid corner. At 5 ns the core
is at approximately (463.70, 46.51) nm. At 15 ns it is at (431.77, 47.12) nm.

![Two coordinates versus time](../_static/tutorials/skyrmion-fege/position.png)

**Displacement.** Subtracting the initial position gives a negative change
in x. The distance along electron flow is positive, 36.30 nm at switch-off
and 68.23 nm at the last sample.

![Displacement relative to the relaxed state](../_static/tutorials/skyrmion-fege/displacement.png)

**Velocity.** Each point uses the actual interval between adjacent valid
samples. A missing position breaks the curve. Inspect the sample table to
distinguish an invalid vector from a poorly resolved wall.

![Velocity components during the pulse and recovery](../_static/tutorials/skyrmion-fege/velocity.png)

**Energy.** Compare the whole track's magnetic energy at the same times.
Current can do work during the pulse. After switch-off, damping should lower
the energy towards a plateau. Missing values are gaps. Joule heating is
outside this observable.

![Total magnetic energy recorded during both stages](../_static/tutorials/skyrmion-fege/energy.png)

```{raw} html
<section id="fege-frames" class="fm-doc-fig" aria-label="Inspect the simulated skyrmion" hidden>
  <div class="fm-doc-fig__header">
    <strong class="fm-doc-fig__title">Middle layer · 150 mT</strong>
    <span class="fm-doc-fig__badge" data-stage></span>
  </div>
  <canvas width="70" height="20" style="display:block;width:100%;image-rendering:pixelated"
    role="img" aria-label="Out-of-plane magnetization from 300 to 650 nm. Orange marks the down core on a blue background."></canvas>
  <div class="fm-doc-fig__controls">
    <label class="fm-doc-fig__slider-group" style="flex:1 1 14rem">
      Time <input id="fege-time" type="range" min="0" step="1" style="flex:1">
    </label>
    <div class="fm-doc-fig__toolbar">
      <button class="fm-doc-fig__btn" type="button">0 ns</button>
      <button class="fm-doc-fig__btn" type="button">5 ns</button>
      <button class="fm-doc-fig__btn" type="button">15 ns</button>
    </div>
  </div>
  <output class="fm-doc-fig__footer" for="fege-time" aria-label="Time, displacement, charge and energy change"></output>
</section>
<script defer src="../_static/tutorials/skyrmion-fege/frames.js"></script>
```

### Save the study and reopen the analysis

With the FeGe simulation still open, select **x–y trajectory**. Expand
**Sample data table (151)** and click **Next**. The table now shows samples
51–100. Scroll below the table to save two copies.

![The sample table and both save actions in Analyze Studio](../_static/tutorials/skyrmion-fege/save.png)

#### Reopen the study with results

Choose **Save Workspace with Results…**. Close the simulation after the
download finishes. On **Home → Import**, choose the saved file. Look for
`manifest/session.json` and **1** saved run. Select **Check session archive**,
then **Import for viewing**.

![The session archive is ready to import for viewing](../_static/tutorials/skyrmion-fege/restore.png)

Fullmag returns to **Analyze Studio**. Scroll down to the report. The
**x–y trajectory** tab is selected and the table is open at samples
51–100. You can switch plots without reopening the JSON.

![Restored trajectory and second page of the sample table](../_static/tutorials/skyrmion-fege/restored-plot.png)

Select the **FeGe pulse** tab to inspect the final magnetization. In
**Telemetry**, check the time (15 ns) and total energy (−9.29522 × 10⁻¹⁶ J).
The saved session opens for viewing. Live telemetry charts can be empty
after import. Use the report for the time series. This operation does not
resume the solver.

![Final magnetization and energy after importing the saved session](../_static/tutorials/skyrmion-fege/after-import.png)

#### Reopen the study without results

Choose **Save without Results…** from the original study. In an empty
workspace, select **Home → Import → Choose file → Open project**. This
copy contains the editable model and remembers the report view. The
old samples are absent. Select **FeGe pulse → Compute** and generate a
new report from the new run. When you open that JSON, the trajectory
view returns. For the pilot, compare all 151 samples with the first run.

### What the tracker measures

The function `fullmag.analysis.track_skyrmion` splits each cell-centre
plaquette into two oriented triangles. For unit spins $a,b,c$, each
triangle contributes a signed solid angle

$$
\Omega=2\operatorname{atan2}\bigl(a\cdot(b\times c),\,
1+a\cdot b+b\cdot c+c\cdot a\bigr),\qquad
Q=\frac{\sum_i\Omega_i}{4\pi},\qquad
\mathbf R=\frac{\sum_i\Omega_i\mathbf r_i}{\sum_i\Omega_i}.
$$

Here $\mathbf r_i$ is the triangle centroid. This moment describes one
isolated core in a finite observation window. Inspect the magnetization
if another core appears, the wall touches the periodic seam or the texture
reaches a side. A split core can give a misleading centre. A spin pair
separated by 90° or more within a triangle marks an under-resolved frame.
Refine the mesh before using its position.

## 4. Compare the distances

Use $d(t)=x(0)-x(t)$ for distance along electron flow. The extra travel
is $d(15\,\mathrm{ns})-d(5\,\mathrm{ns})$. Check how much $x$ changes
in the last nanosecond before treating the final position as settled.
Divide the **settled distance by 5 ns** to estimate the experiment's
speed from one pulse. Dividing by 15 ns would count the waiting time.
One nanometre per nanosecond equals one metre per second.


### What the pilot shows

```{figure} ../_static/tutorials/skyrmion-fege/motion.png
:alt: The core keeps travelling after switch-off, the transverse shift relaxes, charge stays near minus one and energy decreases.

The blue interval is the 5 ns pulse at 57 GA/m². Energy changes are in zeptojoules (1 zJ = $10^{-21}$ J). All curves use the same
saved times. The charge axis magnifies fluctuations of a few parts per million.
```

| Elapsed time | $x$ (nm) | $y$ (nm) | $E-E(0)$ (zJ) |
|---:|---:|---:|---:|
| 0 ns | 500.00 | 50.00 | 0 |
| 5 ns | 463.70 | 46.51 | +24.51 |
| 15 ns | 431.77 | 47.12 | +16.66 |

In the {download}`zero-current control <../_static/tutorials/skyrmion-fege/control5.skyrmion.json>`
at 150 mT the centre moves by less than 0.001 nm over 15 ns. This checks
for drift in the relaxed state on this grid.

**At switch-off** the simulated shift along the track is 36.3 nm,
about 9% below the 40 nm in Fig. 3c. The transverse excursion is
3.49 nm compared with roughly 5 nm. The skyrmion then travels another
31.94 nm while moving back towards the midline. All 151 frames have
$-1.000031<Q<-1.000026$. The core remains intact.

**At 15 ns** the longitudinal shift is still changing by 2.92 nm in
the last nanosecond. The 68.23 nm distance is an intermediate value.
Comparing it directly with the paper's settled distance would underestimate
the free motion. The example uses a 2 nm shift in the last nanosecond as
a practical settling check.

The same displacement at switch-off is 36.13 nm in the bottom layer and
36.47 nm in the top layer. The middle layer is a useful representative
of this tube for longitudinal motion. Its negative-$m_z$ area at $t=0$
contains only 12 cells, or 300 nm². The corresponding equivalent-circle
diameter is about 20 nm. This is a grid-dependent measure of the reversed
core. Equating it to an 80 nm feature in a Lorentz image would require an
imaging model and a common definition of diameter.

### Extend the observation window

In the {download}`125 ns run <../_static/tutorials/skyrmion-fege/recovery5.skyrmion.json>`
at 150 mT and 57 GA/m² the displacement at switch-off remains 36.30 nm.
After another 120 ns it reaches 200.50 nm. The transverse offset has fallen
from 3.49 to 0.35 nm and the excess energy from 24.51 to 0.24 zJ. The last
nanosecond adds 0.35 nm.

The extra travel now amounts to **164.21 nm**, nearly twice the 85 nm
in Fig. 3c. The short run underestimates it, while the extended clean-track
simulation overshoots it. Pinning, spatial resolution and the initial state
can change the recovery. These runs cannot separate their contributions.

### Test the experimental field separately

Repeat at 234 mT and 86.9 GA/m². On the 5 nm mesh the skyrmion disappears
during preparation. Even the smallest $m_z$ in the middle plane is positive
(+0.837) at the start of the pulse. All 151 observations have $|Q|<2\times10^{-8}$.
The {download}`5 nm report <../_static/tutorials/skyrmion-fege/exp5_llg.skyrmion.json>`
therefore has **undefined velocity**.

On the {download}`2 nm mesh <../_static/tutorials/skyrmion-fege/exp2.skyrmion.json>`
the relaxed state has $Q=-0.9999997$. The reversed core occupies 32 cells in
layer 37. The core survives all 31 frames. The difference between meshes
rules out a claim of mesh convergence at 234 mT.

In the matching {download}`zero-current control at 2 nm <../_static/tutorials/skyrmion-fege/drift2.skyrmion.json>`
the centre drifts by less than 0.001 nm at the four saved times. To repeat
this check, use `PROFILE = "paper"`, `FIELD_T = 0.234`, `CURRENT = 0` and
`SAMPLE_PERIOD = 5e-9`. This sparse control checks the endpoints. Motion
between frames would go undetected.

With the current on, the same grid gives the following displacements.

| Elapsed time | Along electron flow (nm) | Transverse shift (nm) | $E-E(0)$ (zJ) |
|---:|---:|---:|---:|
| 5 ns | 47.34 | −5.53 | +16.52 |
| 15 ns | 62.01 | −5.25 | +14.91 |

The 15 ns observation gives **12.4 m/s** when divided by the 5 ns pulse
duration. This is 75% below the experimental estimate of 50 m/s and outside
our 20% comparison tolerance. The final nanosecond adds 1.44 nm. That passes
the 2 nm screening check, yet the core is still 5.25 nm off centre and keeps
moving at about 1.44 m/s. A longer observation is needed to establish a
plateau. Section 5 tests the longer window and compares a full current series with the experiment.

### Compare two currents at the same field

Keep the pilot mesh, 150 mT field and 120 ns recovery. In a separate copy
increase the current to `8.69e10`. Open the
{download}`higher-current report <../_static/tutorials/skyrmion-fege/recovery_high5.skyrmion.json>`
and compare the distances at the same times.

| Current (GA/m²) | $d(5\,\mathrm{ns})$ (nm) | $d(125\,\mathrm{ns})$ (nm) | Last ns (nm) | Distance per pulse duration (m/s) |
|---:|---:|---:|---:|---:|
| 57.0 | 36.30 | 200.50 | 0.35 | 40.10 |
| 86.9 | 55.38 | 305.74 | 0.54 | 61.15 |

The two-point slope of speed against current density is
$(61.15-40.10)/(29.9\times10^9)\simeq7.04\times10^{-10}\,\mathrm{m^3/(A\,s)}$.
This is about 12% below the magnitude in Fig. 2c. Both trajectories still
show a small drift. Two currents at 150 mT give a scale for the response.
They cannot establish linearity or replace the 234 mT comparison.

### Check the mobility scale

The slope of the flow regime in Fig. 2c is about
$8.0\times10^{-10}\,\mathrm{m^3/(A\,s)}$. For a rigid skyrmion moving
steadily along a clean track, the transverse velocity vanishes. The
longitudinal part of the Thiele equation then reduces to
$\alpha v_x=\beta u_x$. With the MuMax-compatible Zhang–Li operator
in this script, the long-wavelength drift gives

$$
\left|\frac{v_x}{J}\right|=
\frac{\beta}{\alpha}\,
\frac{P\mu_B}{e M_s(1+\beta^2)}
\simeq 8.29\times10^{-10}\,\mathrm{m^3/(A\,s)}.
$$

Here $e$ is the positive elementary charge and $\mu_B$ is the Bohr
magneton. This analytical estimate is about 4% above the published
slope. It assumes zero longitudinal pinning force. A straight line
through the origin would give 72 m/s at 86.9 GA/m². The experimental
point is about 50 m/s. A similar slope alone cannot establish agreement
with that point. To measure a comparable slope, fit several current densities in
the flow regime at the experimental field, check convergence in space and
time and repeat over pinning configurations.

(fege-validation)=
## 5. Compare Fullmag with the simulations and the experiment

Song et al. used [MicroMagnetic.jl](https://arxiv.org/abs/2406.16064) for
Fig. 3 and Supplementary Fig. 8. We used **Fullmag FDM on a GPU in
double precision** for the periodic track. The open-track test below
also includes **FEM on a GPU in double precision**. The MuMax3 name in the input selects a
Zhang–Li torque convention. No MuMax3 run is part of this comparison.

### Follow the core across a periodic boundary

At 234 mT we extended the observation to 125 ns. To reduce the cost, the
period along the track is 200 nm. The displacements on this track and the
1 µm reference differ by less than 0.001 nm at 5, 10 and 15 ns.
The core now crosses the end of the grid. The analysis places the cut
opposite the core and includes the plaquettes across the original seam.
Use `--unwrap-x` only for a single down core moving less than half the
period between frames. Coarser sampling can hide a crossing.

Run the following from the repository root with the same Docker setup as
in section 2. Change the port to match your workspace. The generator needs
`skyrmion_fege.py` beside it and creates a fresh directory for each case.

```bash
python3 examples/prepare_fege_validation.py long2
just docker-dev-script examples/fege_validation/long2/long2.py "$PWD" 3497
python3 examples/analyze_skyrmion_fege.py examples/fege_validation/long2/long2.zarr --unwrap-x
python3 examples/verify_fege_fields.py examples/fege_validation/long2/long2.zarr
```

Open the {download}`long track report <../_static/tutorials/skyrmion-fege/long2.skyrmion.json>`
in Analyze Studio. The core travels **181.34 nm** in 125 ns. It moves
21.54 nm during the final 25 ns and remains 3.06 nm off centre.
The ratio of 181.34 nm to the pulse duration gives 36.27 m/s. This value
still depends on the observation window.

To estimate the missing distance, use the clean-track model from
[Supplementary Note II](https://pmc-oa-opendata.s3.amazonaws.com/PMC11224351.1/41467_2024_49976_MOESM1_ESM.pdf).
Let $z=|y(t)-y(0)|$ denote the transverse offset. In a harmonic edge
potential the rigid core returns exponentially. With no longitudinal
pinning force the distance still to travel is proportional to $z$.

$$
z(t)=z(5)\exp[-(t-5)/\tau],\qquad
d(t)+s z(t)=d_\infty,\qquad s=\frac{|G|}{\alpha D_{xx}}.
$$

Times here are in ns. A fit of $d$ against $z$ and $\log z$ against time
using only the 5–15 ns samples of the 1 µm run predicted 182.39 nm at
125 ns. The error is 1.05 nm. A fit over 5–125 ns gives $\tau=204$ ns
and an extrapolated 348.54 nm, or 69.71 m/s. The fitted return time at
234 mT is much longer than the 24.5 ns quoted at **100 mT** in the
supplement. The extrapolation assumes a return to the original centreline.

### Compare with the authors' micromagnetic trajectory

Keep the 1 µm pilot at 150 mT and 57 GA/m². Place 1,000 single-cell
defects at least 15 nm apart in three dimensions, including across the
periodic boundary. The generator uses seed 2024. The paper does not give
the positions, density or size of the defects. Its Fig. 3 caption and
Methods differ by a factor of ten in anisotropy strength. We interpret
both as energy densities and test the same map at each strength.
To add $+Km_z^2$ set `Ku1 = -K` on those cells.

```{figure} ../_static/tutorials/skyrmion-fege/pinning.png
:alt: The weak-disorder trajectory peaks and reverses as in Song et al. Fig. 3c. The clean track keeps moving forward.
:width: 690px

One 5 ns pulse at 150 mT. Circles are readings of the published simulation.
Lines are Fullmag results with 5 nm cells. The paper used 2 nm cells.
```

| Longitudinal motion | Paper, Fig. 3c | Fullmag, clean | Fullmag, 20 kJ/m³ |
|---|---:|---:|---:|
| At switch-off | ≈40 nm | 36.30 nm | 35.11 nm |
| Maximum in the window | ≈150 nm | 200.50 nm | 153.49 nm |
| At 125 ns | ≈129 nm | 200.50 nm | 133.71 nm |
| Mean absolute error over 25 times | — | 31.41 nm | 10.24 nm |

Open the {download}`20 kJ/m³ report <../_static/tutorials/skyrmion-fege/pin20.skyrmion.json>`
and look for the reversal near 65 ns. The peak comes about 10 ns early.
The 3.42 nm transverse shift at switch-off falls short of the roughly
5 nm in the paper. This is a partial reproduction of the simulated path.
A single defect map cannot establish the disorder statistics of the device.


The stronger 200 kJ/m³ case needed longer relaxation. Its
{download}`converged run <../_static/tutorials/skyrmion-fege/pin200relaxed.skyrmion.json>`
ends 20.72 nm behind the starting position. Both runs preserve the core.
The anisotropy choice changes the direction of the net shift in this example.

### Check the same disorder against two more currents

Keep the weaker map, change the current to 9.5 and 38 GA/m², and record
150 ns. These are the two cases in Supplementary Fig. 8. We use 150 mT
as in the main simulation. Both trajectories disagree with the published
ones despite the agreement at 57 GA/m².

```{figure} ../_static/tutorials/skyrmion-fege/supplement.png
:alt: At low current Fullmag ends about 37 nm behind the starting point. At higher current it overshoots the published trajectory.
:width: 690px

Circles show the authors’ simulations at 5 ns intervals after switch-off.
The same defect map is used in both Fullmag runs.
```

| Current (GA/m²) | Fig. S8 at 150 ns (nm) | Fullmag at 150 ns (nm) | Mean absolute error, 10–150 ns (nm) |
|---:|---:|---:|---:|
| {download}`9.5 <../_static/tutorials/skyrmion-fege/s8a.skyrmion.json>` | ≈0 | −36.87 | 32.46 |
| {download}`38 <../_static/tutorials/skyrmion-fege/s8b.skyrmion.json>` | ≈36 | 78.85 | 45.60 |

The {download}`zero-current control <../_static/tutorials/skyrmion-fege/s8zero.skyrmion.json>`
drifts by at most 0.46 nm. Matching one trajectory does not identify a
unique arrangement of defects. The original map and a resolution study
at fixed physical defect volume would help distinguish these effects.

(fege-two-nm)=
### Repeat the three pulses with 2 nm cells

Open the {download}`57 GA/m² report <../_static/tutorials/skyrmion-fege/two-nm/fig3c.skyrmion.json>`
in **Analyze Studio**. Locate 5 ns, 65 ns and 125 ns in **Displacement**.
The chart uses $x(t)-x(0)$. Change the sign to get the distance along
electron flow. The core moves 39.30 nm during the pulse, reaches 158.10 nm
in the 65 ns frame and returns to 131.26 nm. In Fig. 3c the largest sampled
displacement is 150.4 nm at 75 ns. Comparing the final positions alone
would miss the early peak.

We kept the 1 µm periodic track, switched to $500 \times 50 \times 75$
cells and used the spin velocity in Supplementary Note I, Eq. 2.
The field is 150 mT, including our choice for both S8 cases. We placed
1,000 defect centres at least 15 nm apart in three dimensions. Each centre
and its 18 nearest face and edge neighbours occupy 152 nm³ in total.
The defect energy density is $+K m_z^2$ with $K = 20$ kJ/m³, so the
sampled Fullmag field uses `Ku1 = -20000.0` in J/m³. We took the value of $K$
from the Fig. 3 caption. The Methods give a value ten times as large.

**This is a calibrated map.** We screened random arrangements with a
rigid-core model using all three published simulation curves. We then used
the same map and the same relaxed magnetization for all three Fullmag runs.
The defect positions and volume in the original calculation are unknown.
Both the map and the current conversion changed from the 5 nm comparison.
These runs do not isolate the effect of cell size.

```{figure} ../_static/tutorials/skyrmion-fege/two-nm/trajectories.png
:alt: The low-current core returns towards its start. At 38 GA/m² it oscillates near 42 nm. At 57 GA/m² the peak precedes the published peak by 10 ns.
:width: 690px

The shaded band marks the 5 ns pulse. Open circles are readings from
the simulations by Song et al. Each line connects saved GPU fields.
The vertical scale changes between panels.
```

| Report, current (GA/m²) | Time (ns) | Fullmag at end (nm) | Song at end (nm) | Mean absolute error (nm) |
|---|---:|---:|---:|---:|
| {download}`9.5 <../_static/tutorials/skyrmion-fege/two-nm/s8a.skyrmion.json>` | 150 | 1.68 | 0.30 | 2.09 |
| {download}`38 <../_static/tutorials/skyrmion-fege/two-nm/s8b.skyrmion.json>` | 150 | 44.01 | 36.40 | 6.21 |
| {download}`57 <../_static/tutorials/skyrmion-fege/two-nm/fig3c.skyrmion.json>` | 125 | 131.26 | 129.30 | 6.42 |

We compared 29, 29 and 25 {download}`digitized points <../_static/tutorials/skyrmion-fege/two-nm/periodic.csv>`
at their original times. The mean absolute error over all 83 points is
4.83 nm. Fourteen individual errors exceed 10 nm. In the 38 GA/m² trace,
the oscillations from 35 to 150 ns have a fitted period of about 24 ns,
compared with 33 ns in S8b. In the 57 GA/m² case the transverse shift at
switch-off is 3.45 nm, below the roughly 5 nm in the paper.

To repeat the 57 GA/m² run, keep the same development session as in
section 2. The {download}`2 nm input generator <../../../examples/prepare_fege_2nm.py>`
belongs next to `prepare_fege_validation.py` and `skyrmion_fege.py`.
Allow several hours of GPU time and several GiB of free space per run.

```bash
python3 examples/prepare_fege_2nm.py --current-ga 57 --seed 2954 --shell 2 --k 20000 --shift 435
case_name=j570_map2954_r2_k20000_x435
study_path="examples/fege_gpu2/$case_name/$case_name"
just docker-dev-script "$study_path.py" "$PWD" 3497
PYTHONPATH=packages/fullmag-py/src python3 examples/analyze_skyrmion_fege.py "$study_path.zarr"
```

These three reports measure the signed moment in the original window.
The core stays far from the cut. For a second measurement that includes
the triangles across the periodic boundary, run the command below. It
writes a separate `.unwrapped.skyrmion.json` report.

```bash
PYTHONPATH=packages/fullmag-py/src python3 examples/analyze_skyrmion_fege.py "$study_path.zarr" --unwrap-x
```

Including the seam changes the displacement by at most 0.193 nm across
the 88 saved frames. The mean absolute error at the 83 published times
changes from 4.83 to 4.80 nm. Use the unwrapped coordinate whenever the
core can cross the end of the grid.

For the other two pulses, use `--current-ga 9.5` or `--current-ga 38`
and use the path printed by the generator. The prefix changes to `j95`
or `j380`. Each study starts with a fresh relaxation. The
{download}`execution records <../_static/tutorials/skyrmion-fege/two-nm/runs.json>`
include the requested and resolved GPU settings, input and report digests,
and the shared initial field digest. The completed 57 GA/m² repeat has a
`_rerun` suffix. Its script differs from the generated study only in that name.

#### Separate defect size from position

Keep the pulse at 38 GA/m². In **Analyze Studio**, open the 38 GA/m²
report above, then the {download}`smaller defects <../_static/tutorials/skyrmion-fege/two-nm/smaller.skyrmion.json>`
report. Compare the positions at 5 ns and 40 ns. With the same 1,000
centres on map 2954, removing the 12 edge neighbours from each defect
changes the distance by just 0.10 nm during the pulse. By 40 ns the
difference has grown to **42.04 nm**. The first core has turned back.
The second is still moving forwards.

```{figure} ../_static/tutorials/skyrmion-fege/two-nm/defects.png
:alt: The paths coincide during the pulse. After switch-off the core turns back for 19 cells on map 2954 and travels farther with smaller or relocated defects.
:width: 690px

The blue band marks the pulse. Diamonds show the authors’ S8b simulation.
The lower panel measures the change in defect energy relative to each
map’s own starting field. One zeptojoule (zJ) is $10^{-21}$ J.
```

| Map | Cells per defect | At 5 ns (nm) | At 40 ns (nm) | Mean absolute error (nm) |
|---|---:|---:|---:|---:|
| 2954 | 19 | 26.05 | 37.14 | 9.99 |
| 2954 | 7 | 26.15 | 79.18 | 23.85 |
| 2955 | 19 | 26.03 | 100.03 | 36.37 |
| 2955, step limit | 19 | 25.93 | 99.77 | 36.10 |

S8b gives 42.4 nm at 40 ns. The error here uses the seven readings
from 10 to 40 ns. The 6.21 nm error above uses all 29 readings to 150 ns.

**Move the defects.** Open the {download}`relaxed map 2955 report <../_static/tutorials/skyrmion-fege/two-nm/extended.skyrmion.json>`.
Keep 19 cells per defect and compare with map 2954. Changing the centres
alters the distance by only 0.02 nm at switch-off, then by **62.89 nm**
at 40 ns. For these two maps the difference develops mainly after the
pulse. It does not tell us where the defects were in the sample.

**Check the starting field.** The {download}`first run on map 2955 <../_static/tutorials/skyrmion-fege/two-nm/relocated.skyrmion.json>`
stopped at two million relaxation steps (160 ns). Its maximum
$|\mathbf m\times\mathbf B_\mathrm{eff}|$ was 16.15 µT, above the 10 µT target.
We kept this run in the last row only. Raising the step limit to eight
million let the same map reach 9.999992 µT after 4,421,792 steps
(353.74 ns). The starting position shifted by 1.54 nm. Measure the
distance from each run’s own starting position. The two distances differ
by at most 0.73 nm in the saved frames and by 0.25 nm at 40 ns.

From the extracted {download}`validation ZIP <../_static/tutorials/skyrmion-fege/fege-validation.zip>`,
run the following with NumPy and Matplotlib. The
{download}`analysis script <../../../examples/fege_defects.py>` checks the
{download}`trajectories and energies <../_static/tutorials/skyrmion-fege/two-nm/defects.csv>`
against the tracking reports and prints the initial torque for each run.

```bash
python3 fege_defects.py reports --plot defects.png
```

To generate the three controls in your checkout, use the commands below.
Run each resulting script as in the 57 GA/m² example. Keep the 150 mT
field, the 5 ns pulse and the same anisotropy in all four studies.

```bash
python3 examples/prepare_fege_2nm.py --current-ga 38 --seed 2954 --shell 1 --k 20000 --shift 435 --end-ns 40
python3 examples/prepare_fege_2nm.py --current-ga 38 --seed 2955 --shell 2 --k 20000 --shift 435 --end-ns 40
python3 examples/prepare_fege_2nm.py --current-ga 38 --seed 2955 --shell 2 --k 20000 --shift 435 --end-ns 40 --relax-steps 8000000
```

With Fullmag and Zarr installed, add `--zarr path/to/study.zarr` to
the analysis command to check your own 3D fields. Keep the original
input script beside the Zarr directory. The script compares the
{download}`input digests <../_static/tutorials/skyrmion-fege/two-nm/defects.json>`,
checks continuity at switch-off and recomputes the exchange, bulk DMI,
Zeeman and defect terms. Only their sum must decrease after switch-off.

(fege-solvers)=
### Compare FDM and FEM on an open segment

Opening both ends changes the motion. To compare the solvers, we used
a clean 200 × 100 × 150 nm segment, 150 mT and the same 57 GA/m² pulse.
The tested FEM version rejects periodic pairs with spin-transfer torque.
This short open track is a separate check. Compare the two solvers with
each other here. Use the periodic runs above for the paper.

FDM samples 375,000 cells. FEM uses 391,476 nodes at 2 nm axial spacing
and 2,250,000 linear tetrahedra. Both runs used GPU double precision
in strict mode. In FDM we set `degree = 0.7 * (1 + 0.1336**2)` for
`zl_mumax3_central_v1`. FEM uses `zhang_li.fullmag.v2` with
`zl_central_reference_v1` and `degree = 0.7`. Both yield a spin
velocity of 6.01449 m/s. The core speed changes during the pulse.

Open the {download}`FDM <../_static/tutorials/skyrmion-fege/two-nm/open_fdm.skyrmion.json>`
and {download}`FEM <../_static/tutorials/skyrmion-fege/two-nm/open_fem.skyrmion.json>`
reports. They use the full plane. Before switch-on the total charges are
−0.836 and −0.840. Positive contributions from the corners reduce the
magnitude of the denominator in the position formula. The apparent
displacements at 5 ns are 44.80 and 44.27 nm. This is a useful warning
when tracking a single core near open boundaries.

In the {download}`local and full-plane comparison <../_static/tutorials/skyrmion-fege/two-nm/open-track.csv>`
we also integrate just the triangles whose centroids lie within 32 nm
of the reversed core, located using weights $\max(-m_z,0)$.
We evaluate the linear FEM field at the FDM cell centres and normalize
the vectors before applying the same triangle rule on the middle plane.
The local charges stay close to −1.

At 5 ns, switch between the **32 nm disk** and the **full plane**.
The orange core stays in place. The cross moves because the measured
centre changes. The dashed line marks its starting x coordinate. The
circle shows the integration disk. Both maps span 200 × 100 nm, with
positive y pointing up. Energy changes refer to the entire sample.

```{raw} html
<link rel="stylesheet" href="../_static/tutorials/skyrmion-fege/two-nm/viewer.css">
<section class="fm-doc-fig" id="fege-pair" aria-label="Compare the FDM and FEM midplanes" hidden>
  <div class="fm-doc-fig__header">
    <strong class="fm-doc-fig__title">Open track · 57 GA/m²</strong>
    <span class="fm-doc-fig__badge" data-stage></span>
  </div>
  <div class="fm-doc-fig__controls">
    <label class="fm-doc-fig__slider-group">Time
      <input id="fege-pair-time" type="range" min="0" max="6" step="1" value="2" aria-label="Time after switch-on">
      <span data-time aria-hidden="true"></span>
    </label>
    <div class="fm-doc-fig__toolbar" role="group" aria-label="Integration region">
      <button class="fm-doc-fig__btn" data-region="local" type="button" aria-pressed="true">32 nm disk</button>
      <button class="fm-doc-fig__btn" data-region="plane" type="button" aria-pressed="false">Full plane</button>
    </div>
  </div>
  <div class="fege-pair-maps">
    <div data-solver="fdm">
      <div class="fege-pair-info"><strong>FDM</strong><span data-distance></span></div>
      <canvas width="600" height="300" role="img" aria-label="FDM magnetization"></canvas>
      <div class="fege-pair-info"><small data-charge></small><small data-energy></small></div>
    </div>
    <div data-solver="fem">
      <div class="fege-pair-info"><strong>FEM</strong><span data-distance></span></div>
      <canvas width="600" height="300" role="img" aria-label="FEM magnetization"></canvas>
      <div class="fege-pair-info"><small data-charge></small><small data-energy></small></div>
    </div>
  </div>
  <div class="fm-doc-fig__footer">
    <output for="fege-pair-time" aria-live="polite"></output>
    <span class="fege-pair-legend">m<sub>z</sub> −1 <span class="fege-pair-ramp"></span> +1</span>
  </div>
</section>
<script defer src="../_static/tutorials/skyrmion-fege/two-nm/viewer.js"></script>
```

| Time (ns) | Local FDM distance (nm) | Local FEM distance (nm) | Absolute difference (nm) |
|---:|---:|---:|---:|
| 5 | 37.449 | 37.154 | 0.295 |
| 10 | 28.758 | 27.810 | 0.948 |
| 12.5 | 16.327 | 15.265 | 1.061 |
| 15 | 3.229 | 2.117 | 1.113 |

The difference at switch-off is 0.79%. During the return it exceeds our
tolerance in the last two samples. We used the larger of 1 nm and 5% of
the FDM displacement at each time. The full-plane charge also missed
our target of $|Q+1| < 0.05$ from the start. The local measurement separates motion of the
core from the contribution of the corners. Spatial convergence remains
untested.

We also repeated FDM with the same initial field and halved the
maximum time step from 0.16 to 0.08 ps. The largest change in the core
position was 0.00037 nm across the {download}`seven saved pairs <../_static/tutorials/skyrmion-fege/two-nm/step.csv>`.
Their clocks differ by up to 0.049 ps. At 15 ns the two clocks agree and the
longitudinal difference between the two FDM runs was below $10^{-9}$ nm.
The FDM time step does not explain the 1.113 nm gap between solvers.

#### Recalculate the centres without a GPU

Extract the {download}`validation ZIP <../_static/tutorials/skyrmion-fege/fege-validation.zip>`.
Run this command inside the extracted folder with NumPy installed.

```bash
python3 fege_pair/measure.py reports/two-nm --time-step
```

The script integrates signed triangle areas on the unit sphere. It checks
both definitions of the centre against the CSV and prints the seven pairs.
The files `fdm.npz` and `fem.npz` in `reports/two-nm/fields/` contain the 14
original midplanes in double precision. Only the colours in the web viewer
use a lower precision.

The `--time-step` option also reads the seven fields in `halfdt.npz`.
It compares the starting midplanes, checks both clocks and recalculates
the displacements. Use the {download}`control report <../_static/tutorials/skyrmion-fege/two-nm/halfdt.skyrmion.json>`
for the full-plane charge and energy. The {download}`execution record <../_static/tutorials/skyrmion-fege/two-nm/time-step.json>`
includes the SHA-256 digest of the common 3D starting field.

#### Run the open track on a GPU

The input scripts are in `examples/fege_pair/` in the checkout.
Build the FEM mesh once with NumPy. Its SHA-256 must match the name of
the original mesh file. The file takes about 78 MiB. Keep the two solver
folders beside the generated `meshes/` directory.

```bash
python3 examples/fege_pair/build_mesh.py
case_name=open_fdm_200x100x150_h2
just docker-dev-script "examples/fege_pair/$case_name/$case_name.py" "$PWD" 3497
case_name=open_fem_200x100x150_h2
just docker-dev-script "examples/fege_pair/$case_name/$case_name.py" "$PWD" 3497
```

Use the development session and output directory from section 2. Wait
for each study to finish before starting the next. To repeat the
{download}`0.08 ps control <../../../examples/fege_pair/open_fdm_200x100x150_h2_halfdt/open_fdm_200x100x150_h2_halfdt.py>`,
use `case_name=open_fdm_200x100x150_h2_halfdt`.
The relaxation step stays at 0.08 ps in both FDM runs.

### Compare speeds at the experimental field

The drift velocity in Supplementary Note I, Eq. 2, uses $g=2$ here.
For that convention we pass `degree = 0.7 * (1 + 0.1336**2)` to the
MuMax-compatible operator. The physical polarization stays 0.7.
The conversion increases the 5 ns shift at 86.9 GA/m² from 47.34 to
48.18 nm. A separate two-step test compares the GPU change in each
cell against an independent Gilbert calculation. Its relative L₂ errors
are $3.29\times10^{-8}$ with current and $2.65\times10^{-7}$ without.

For each current we measured the centre of the reversed core through
the thickness with weight $\max(-m_z,0)$. We integrated
$\mathbf m\cdot(\partial_x\mathbf m\times\partial_y\mathbf m)$ and
$|\partial_x\mathbf m|^2$ on the initial grid for the ratio $|G|/D_{xx}$.
Adding $s z(5)$ to the measured shift then estimates the full clean-track
travel. This projection assumes rigid translation. The middle-plane
displacements below come directly from the topological tracking reports.

| Current (GA/m²) | 5 ns (nm) | 15 ns (nm) | Projected clean speed (m/s) |
|---:|---:|---:|---:|
| {download}`57.0 <../_static/tutorials/skyrmion-fege/song57.skyrmion.json>` | 31.57 | 41.13 | 46.42 |
| {download}`70.0 <../_static/tutorials/skyrmion-fege/song70.skyrmion.json>` | 38.79 | 50.64 | 56.67 |
| {download}`86.9 <../_static/tutorials/skyrmion-fege/song2.skyrmion.json>` | 48.18 | 63.15 | 70.62 |

```{figure} ../_static/tutorials/skyrmion-fege/validation.png
:alt: The disordered track passes 250 nm while the core is still moving. A negative speed offset brings the projected clean slope close to the high-current measurements.
:width: 690px

Panel A compares the original clean runs with a separate disordered run at
86.9 GA/m² using the converted torque convention. Panel B uses the
converted convention. Open circles set the offset, diamonds test it,
and the star comes from a fit to the 17 positions in Fig. 2a.
```

A line through the origin for the three projections gives
$8.12\times10^{-10}$ m³/(A·s), about 1.5% above the slope in Fig. 2c.
At 86.9 GA/m² the clean projection is **too fast**. To quantify that
difference we kept the slope fixed and fitted one constant offset
using 31 visible markers from 55 to below 78 GA/m² in Fig. 2b.

$$
v\;(\mathrm{m/s})=0.81204\,J\;(\mathrm{GA/m^2})-22.16.
$$

This calibrated flow model predicts **48.41 m/s** at 86.9 GA/m².
Across the seven visible points at or above 80 GA/m² the mean absolute
error is **3.30 m/s** and the largest relative error is 11.9%.
At 84.7 GA/m² the prediction is 46.62 m/s compared with 53.22 m/s from
the 16-pulse sequence in Fig. 2a. The split is retrospective. The offset absorbs
unmodelled effects and cannot identify the pinning force. Do not use
this line to predict the depinning threshold.

### Compare a sequence of pulses with the microscope images

Fig. 2a gives a direct check of the distance after **16 pulses** at
84.7 GA/m² and 234 mT. Mark the initial position as zero. Each new
image adds 5 ns of current-on time. Fit a straight line with a free
intercept to the 17 positions. The measured slope is **53.22 m/s**.

To estimate a whole series, we used the relaxed 3D field and the
recovery time from the `long2` Fullmag run in a **reduced model**.
The profile moves through a different pinning potential on each of ten
10 µm tracks. Between pulses it settles in the first well it can no
longer escape. The model keeps the core shape fixed. It omits thermal
noise, heating and sideways motion. The experiment was at 95 K.

```{figure} ../_static/tutorials/skyrmion-fege/pulse-train/pulses.png
:alt: The mean model trajectory ends about 0.28 micrometres below the last measured point. The predicted speed is already positive at 38 GA per square metre.
:width: 690px

A. Thin lines show the ten maps. The thick line shows their mean.
B. The shaded band measures variation across maps. Open circles are
readings from Fig. 2. A line between model points only guides the eye.
```

| Measurement at 84.7 GA/m² | Experiment | Reduced model |
|---|---:|---:|
| Speed fitted to the 17 positions | 53.22 m/s | 48.61 ± 2.43 m/s |
| Distance after 16 pulses | 4.152 µm | 3.868 µm |

The mean speed is 8.7% low. The ± value is one standard deviation
across the maps. The mean absolute position error over the 16
post-pulse images is 135 nm.

For Fig. 2b, the paper reports 15–30 pulses per series. We chose the
first 15 pulses of each model trajectory. We selected an effective
defect strength of 10 kJ/m³ on five other maps using 21 points below
70 GA/m². The split was retrospective. With this value held fixed,
the mean absolute speed error is 4.10 m/s over all 39 visible markers
and 4.25 m/s over the 18 markers at or above 70 GA/m². The 3D runs at
150 mT still use 20 kJ/m³.

At 86.9 GA/m² the model gives 48.66 m/s, close to the roughly
50 m/s quoted in the paper. It misses the reported onset of motion
near 42.4 GA/m².

#### Does a positive fitted speed mean that the core keeps moving?

At 38 GA/m² the core can travel for several pulses before it gets
trapped. Fit a line through the first 15 pulses and the mean slope
is positive. Extend the fit to 30 pulses and it drops by about a third.

| Current (GA/m²) | 15 pulses (m/s) | 30 pulses (m/s) | Maps with sustained motion |
|---:|---:|---:|---:|
| 38 | 5.29 | 3.60 | 0 of 10 |
| 42.4 | 8.28 | 4.68 | 0 of 10 |
| 57 | 26.57 | 21.62 | 1 of 10 |
| 84.7 | 48.75 | 47.93 | 10 of 10 |
| 86.9 | 48.66 | 48.79 | 10 of 10 |

The last column describes the **periodic model**. After each pulse,
record the well in which the core settles. When a well repeats, check
whether the core has crossed a full 10 µm period. At 38 GA/m² seven
maps end in a single well. The other three cycle between wells with
zero net displacement. At 57 GA/m² one trajectory takes 76 pulses
to reach its repeating pattern.

The 30-pulse fit raises the mean absolute error across the 39 markers
to 4.55 m/s. Keep the 16-pulse fit for the actual images in Fig. 2a.
The {download}`extended series <../_static/tutorials/skyrmion-fege/pulse-train/duration.csv>`
give the distance from the start after pulses 17–30, the number of
pulses before a cycle starts, its length and its net travel in periods.
These cycles depend on the assumed repetition of the same defects and
complete relaxation between pulses.

To check the fit, extract the validation ZIP and run the first command
below with NumPy. The second command repeats the reduced calculation
from the ten saved energy profiles at two time steps. It needs SciPy
and Matplotlib. Neither command starts a 3D solver.

```bash
python3 fege_pulse_train.py reports --duration
python3 fege_pulse_train.py reports --verify --plot pulses.png
```

### Does the simulated core stop at 250 nm?

The {download}`direct 234 mT run <../_static/tutorials/skyrmion-fege/prepared2.skyrmion.json>`
uses 200 single-cell defects on a 200 nm period, 2 nm cells and
200 kJ/m³. The seed starts near a local minimum of the static defect
energy. We translated the periodic map by six cells to put that minimum
under the seed. The relaxed state met the 10 µT torque criterion. A
15 ns zero-current interval then gave 0.25 nm of drift. The maximum
torque rose to 45 µT just before the pulse. The initial state still
evolved slightly.

The core travels 48.90 nm during the pulse, 198.08 nm by 125 ns and
273.18 nm by 245 ns. Dividing the last distance by 5 ns gives 54.64 m/s.
The last 60 ns add 32.50 nm, about 12% of the final reading. This fails
our 5% settling check. Passing through 250 nm does **not** establish a
steady displacement per pulse. The measured multi-pulse speed remains
unverified by direct simulation.

To repeat this run, substitute `prepared2` for `long2` in the commands
above. The report starts at current switch-on. The field checks include
the preceding drift interval. The manifest also retains two diagnostic
runs, `pin200` and `pinned2`, which missed the relaxation tolerance.

### Reproduce the comparison

{download}`Download the Python files and reports (.zip) <../_static/tutorials/skyrmion-fege/fege-validation.zip>`.
Extract the archive into a new directory. You can compare the saved
runs without a GPU. Run the following in that directory with NumPy and
Matplotlib installed.

```bash
python3 compare_skyrmion_fege.py reports
python3 plot_fege_validation.py reports .
```

{download}`Input generator <../../../examples/prepare_fege_validation.py>` ·
{download}`Field checks <../../../examples/verify_fege_fields.py>` ·
{download}`Digitizer <../../../examples/digitize_fege.py>` ·
{download}`Comparison <../../../examples/compare_skyrmion_fege.py>` ·
{download}`Plot script <../../../examples/plot_fege_validation.py>`

The {download}`figure readings <../_static/tutorials/skyrmion-fege/song-figures.json>`
come from [Song et al. (2024)](https://doi.org/10.1038/s41467-024-49976-6)
under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
Overlapping markers can hide observations. The plots use digitized
coordinates, with no reconstructed experimental error bars.
The {download}`run manifest <../_static/tutorials/skyrmion-fege/validation.json>`
records the inputs, run IDs, execution modes, checksums and field checks.
To export your own generated runs, pass `--export my_reports` to
`verify_fege_fields.py`. Use one folder for the series. The commands
below use the published reports in the checkout. They need NumPy for
the comparison and Matplotlib for the figures.

```bash
python3 examples/compare_skyrmion_fege.py
python3 examples/plot_fege_validation.py
```
