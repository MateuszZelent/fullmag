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
The high-current point in **Fig. 2b** is at a slightly different current.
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
plateau. The simulation reproduces the direction of motion and continued
travel after switch-off. It does not reproduce the measured speed.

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
