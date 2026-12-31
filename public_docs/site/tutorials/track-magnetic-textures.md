---
title: Track two skyrmions during a run and replay the result
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-track-magnetic-textures)=
# Track two skyrmions during a run and replay the result

The average position of a pair of skyrmions can stay at the center of the film
while both cores move. Here the left and right cores start 70 nm apart. Track
them separately to see how their separation changes over 320 ps.

## Open the example

Choose one starting point.

- Open {download}`the editable Control Room project <../_static/tutorials/magnetic-textures/two_cores_live.fms>`
  with **Open Project**. It contains the study, the initial state, the drives
  and a texture monitor. Choose a fresh output directory for the run.
- Load {download}`two_cores_cpu_live.py <../../../examples/magnetic_textures/two_cores_cpu_live.py>`
  if you want to change the model in Python. The script waits for Compute.

The example uses a 160 × 80 × 2 nm film, 2 nm cells and a fixed time step
of 0.1 ps. Both cores point along $-z$. Two circular regions receive opposite
8 mT fields along $x$. The **drive_opposing** stage records the full
magnetization every 20 ps. Those fields make it possible to measure the
positions again with different detection settings.

## Watch the two cores

1. From **Home**, open **Analyze Studio** with an empty tab and choose
   **Magnetic Textures**.
2. Select **Use current session** to open the analysis in your simulation
   workspace. In **Authored monitor**, choose the entry for `nanotrack`.
   Check that **Monitor ID** reads `two-cores-cpu-live-textures`.
3. Select **Start live**, switch to **3D** and start **Compute**.
   The solver advances 200 times between successive measurements.
4. Switch between **3D** and **Anlz** in this workspace. Follow the left core
   first, then select the other track. Keep the two identities separate
   when reading displacement.

In this run, the blue trace starts at −35 nm and the green trace starts
at +35 nm. Three points per trace are already visible after 40 ps.
The horizontal axis expands as the calculation proceeds.

```{figure} ../_static/tutorials/magnetic-textures/live-positions.png
:alt: Blue and green position traces for two skyrmions at zero, twenty and forty picoseconds.
:width: 100%

The live chart during Compute. Each short identifier belongs to one track.
```

Open the **XY** plane and check the same identifiers on the two core
markers. The highlighted ring follows your selection. Both cores have
negative polarity in this study.

```{figure} ../_static/tutorials/magnetic-textures/planar-tracks.png
:alt: XY field map with one labeled marker on each of the two cores and the right core selected.
:width: 332px

The planar view at the end of the run. The background shows the local
magnetization direction.
```

## Measure the stored fields again

After the run finishes, choose **Stop live**. Expand **Open a trajectory**,
set **Format** to **Zarr v2** and enter the directory visible to the Fullmag
server in **Trajectory path**. Select the `main.zarr` under the completed
`drive_opposing` attempt if several runs share the same directory.

Select **Open trajectory**, set **Object ID** to `nanotrack` and choose
**Load tracks**. Inspect the time column and the frame slider together.
Focus a sample row and press **Enter** to move the cursor to that time.
The 17 samples per core include both endpoints. A change of source may
assign new identifiers. Pair the tracks by their initial positions.

```{figure} ../_static/tutorials/magnetic-textures/two-tracks.png
:alt: Time chart with 17 positions per core, the event journal and controls for saving the selection.
:width: 100%

The replay includes the last point at 0.32 ns. The solid traces show
the $x$ coordinates. Both dashed $y$ traces stay close to zero at this scale.
```

| Time | Left core, $x$ | Right core, $x$ | Separation along $x$ |
| --- | ---: | ---: | ---: |
| 0 ps | −35.0000 nm | +35.0000 nm | 70.0000 nm |
| 320 ps | −34.1206 nm | +34.1206 nm | 68.2412 nm |

These values come from the double-precision CPU run. The separation along
$x$ decreases by about 1.76 nm. The $y$ coordinates at the end have opposing
signs and magnitudes near 0.057 nm. The cores also change shape. A displacement
over this short transient cannot establish a steady drift velocity.

## Read the report

Download the {download}`example PowerPoint report <../_static/tutorials/magnetic-textures/two-cores.pptx>`.
The first table identifies the two tracks. The horizontal and vertical
positions use separate axes, so the small movement across the track is
visible. The speaker notes record the method and source identifier.
In **Report**, select the active result and export a new presentation
to compare your own run.

## Check the numbers in Python

Download {download}`analyze_two_cores.py <../../../examples/magnetic_textures/analyze_two_cores.py>`.
Use the Python environment that provides Fullmag. Point the script at the
directory containing the recorded fields on the machine where Python runs.

```bash
python analyze_two_cores.py two_cores_cpu_live.zarr --csv pair.csv
```

The script uses the same object, plane and stage. It rejects missing samples
and split tracks. The 34 CSV rows give time in seconds, two coordinates in
meters and dimensionless local charge. Choose a new CSV name on a second run.

## What this example can tell you about spin waves

The two local fields are constant during the run. There is no independent
measurement of an incoming wave or an empty guide. Dividing the two core
displacements would give no information about transmission.

For a waveguide study, save the magnetization at several cross sections
before and after the texture. Measure a guide with the same excitation and
no texture, then repeat with the texture. Use the same trap in both runs if
you pin the texture. To isolate motion caused by the wave, compare the free
texture with an otherwise identical run without excitation. Check the arrival
time at the upstream probes before attributing a change of position to
the wave. See {doc}`control-room-spin-wave-dispersion` for the separate
measurement of the guide dispersion.
