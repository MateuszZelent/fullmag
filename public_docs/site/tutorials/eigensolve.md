---
title: Find spin-wave modes with FEM
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: examples/fem_eigenmodes_dispersion_k_path.py
---

(public-docs-tutorials-eigensolve)=
# Find spin-wave modes with FEM

Which frequencies can a magnet support? An eigensolve finds small oscillations
around an equilibrium. Each mode has a frequency and a spatial profile. To see
how the frequencies change with wave vector, repeat the solve along a path in
reciprocal space.

If you want to know how strongly an antenna excites a mode, use a
{doc}`driven response <../python-api/studies/frequency-response>` or a
{doc}`time-domain pulse <control-room-spin-wave-dispersion>`. A mode can be
missing from a measured spectrum when the drive or detector has little overlap
with its profile.

## Start with a periodic strip

Use the {doc}`source checkout and Docker setup <../getting-started/installation>`.
Save the following script as `strip_modes.py` in the checkout. It requests
two modes per wave vector on a deliberately coarse mesh. The magnetization
points along the 50 mT bias field. With exchange and this uniform field alone,
the supplied state is already in equilibrium.

```python
# %% Periodic cell
import fullmag as fm

study = fm.study("strip_modes")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="auto", size=(40e-9, 40e-9, 40e-9))
study.universe.mesh(maximum_element_size=40e-9)

strip = study.geometry(fm.Box(40e-9, 20e-9, 10e-9), name="strip")
strip.Ms = 800e3
strip.Aex = 13e-12
strip.alpha = 0.02
strip.m = fm.texture.uniform(1, 0, 0)
strip.mesh(maximum_element_size=40e-9, order=1)
study.exchange()
study.disable_demag()
study.pbc(x=True)
study.build_domain_mesh()
study.b_ext(0.05, 0.0, 0.0)

# %% Sample both propagation directions
study.save("spectrum")
study.save("dispersion")
study.save("mode", indices=(0,))
study.stages.add_eigenmodes(
    count=2,
    target="lowest",
    operator="full_2x2",
    equilibrium_source="provided",
    include_demag=False,
    damping_policy="ignore",
    normalization="unit_l2",
    bc=fm.FloquetBC(["x_faces"]),
    k_sampling=fm.KPath(
        points=[
            fm.KPoint("G", (0.0, 0.0, 0.0)),
            fm.KPoint("+k", (2e6, 0.0, 0.0)),
            fm.KPoint("G", (0.0, 0.0, 0.0)),
            fm.KPoint("-k", (-2e6, 0.0, 0.0)),
        ],
        samples_per_segment=[1, 1, 1],
    ),
)
```

Run the script from the checkout root.

```console
just fullmag-dev-container strip_modes.py "$PWD"
```

`study.pbc(x=True)` pairs the ends of the cell. The Floquet condition applies
the phase difference across those faces for each wave vector in radians per
metre. `G` denotes the zone centre ($k=0$). The two other samples are close
to the centre, well inside the Brillouin zone.

## Check the result

1. Open the **Results** for the eigenmodes stage. Check the number of converged
   modes and the residuals before reading the frequencies. `count=2` is a request.
2. Compare the two visits to `G`. For this exchange-only strip the frequencies
   should also agree at $+k$ and $-k$ within numerical accuracy. Use the same
   branch for both comparisons.
3. Inspect the first mode profile. `indices=(0,)` saves only that profile.
   To inspect both, use `indices=(0, 1)` and run again. The normalization sets
   the scale of the eigenvector. It cannot predict an RF signal amplitude.

For a real film, include the demagnetizing field consistently in the equilibrium
and mode calculations. Relax the magnet first and use `equilibrium_source="relax"`
when its equilibrium is unknown. Refine the mesh and increase the sampling density
before interpreting a gap or slope. The {doc}`magnonic crystal example <control-room-magnonic-crystal-fmr>` compares modes at $k=0$ with peaks from a pulse.

## Choose a spectral calculation

| Question | Python stage | Example in the checkout |
|---|---|---|
| Which small oscillations exist near equilibrium? | `add_eigenmodes` | [Dispersion along a path](https://github.com/MateuszZelent/fullmag/blob/master/examples/fem_eigenmodes_dispersion_k_path.py) |
| What is the linear response to an RF field? | `add_frequency_response` | [Susceptibility at 1 GHz](https://github.com/MateuszZelent/fullmag/blob/master/examples/fem_frequency_response_cpu_free_smoke.py) |
| How does {doc}`free precession <../numerical-methods/eigensolvers/nonlinear-orbits>` depend on cone angle? | `add_nonlinear_dispersion` | [Conservative Larmor orbit](https://github.com/MateuszZelent/fullmag/blob/master/examples/fem_conservative_larmor_orbit.py) |
| How does the {doc}`driven response <../numerical-methods/frequency-domain/nonlinear-frequency-response>` change with frequency? | `add_nonlinear_frequency_response` | [Foldover in a rotating field](https://github.com/MateuszZelent/fullmag/blob/master/examples/fem_driven_frc_foldover.py) |
| Is the {doc}`periodic orbit stable <../numerical-methods/eigensolvers/floquet-stability>`? | `add_floquet_stability` | [Stability along the driven curve](https://github.com/MateuszZelent/fullmag/blob/master/examples/fem_floquet_frc_stability.py) |
| Where are the {doc}`resonances of a magnet on an elastic substrate <../numerical-methods/frequency-domain/dispersive-nep>`? | `add_dispersive_nep` | [YIG film on GGG](https://github.com/MateuszZelent/fullmag/blob/master/examples/fem_dispersive_nep_slab.py) |

The last four linked examples use **FEM CPU in double precision**. Use the
Python package and runtime from the same checkout. The {doc}`periodic-orbit reference <../python-api/studies/nonlinear-orbits>` also describes GPU examples
for finite orbits, driven periodic cells and their stability. The dispersive
eigenproblem requires the CPU. These four stages do not support FDM. For
linear FEM modes, see {doc}`../validation/qualification-status`.

For the free orbit, set Gilbert damping to zero and give the frequency estimate
in **rad/s**. For the driven curve, keep damping and enter the sweep limits in
**Hz**. Several amplitudes can occur at the same frequency. A fold alone says
nothing conclusive about stability. Pass the earlier orbit's `stage_id` as
`orbit_stage_id` to analyse a specific branch. This Floquet analysis follows
perturbations in time. `FloquetBC` in the strip example sets a spatial phase.

For the Python arguments, see {doc}`linear modes <../python-api/studies/eigenmodes>`,
{doc}`nonlinear orbits and stability <../python-api/studies/nonlinear-orbits>`
and {doc}`the dispersive eigenproblem <../python-api/studies/dispersive-nep>`.
To check the strip calculation, compare the
{doc}`linearized equations <../numerical-methods/eigensolvers/linearized-llg>`
with the {doc}`exchange spin-wave tests <../validation/exchange-spin-waves/index>`.

## Source-code index

- `packages/fullmag-py/src/fullmag/world.py` — `StudyStagesBuilder` defines the six stage calls.
- `crates/fullmag-ir/src/study.rs` — `StudyIR` and `NonlinearOrbitRegimeIR` distinguish the spectral problems.
- `crates/fullmag-plan/src/lib.rs` — `plan` checks device, precision, damping and mesh constraints.
