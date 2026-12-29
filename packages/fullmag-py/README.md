# fullmag

Use `fullmag` to write micromagnetic studies in Python or control a running
[FullMag](https://github.com/MateuszZelent/fullmag) session. You can define a
model and inspect its `ProblemIR` locally. The native FDM and FEM solvers and
the browser interface run separately.

[Installation](https://docs.fullmag.mzelent.pl/getting-started/installation.html) ·
[Python API](https://docs.fullmag.mzelent.pl/python-api/index.html) ·
[Live examples](https://github.com/MateuszZelent/fullmag/tree/master/examples/live)

![FullMag Control Room Workspace Overview](https://raw.githubusercontent.com/MateuszZelent/fullmag/master/public_docs/site/_static/images/ui/control-room-workspace-overview.png)

## Installation

Use Python 3.10 or newer. Install with `python -m pip install fullmag` or
`uv add fullmag` in a uv project. Choose extras for the tasks you need.

| Extra | Adds | Use for |
| --- | --- | --- |
| `meshing` | `gmsh`, `manifold3d`, `meshio`, `scipy`, `trimesh` | FEM geometry and conformal mesh authoring |
| `figures` | `Pillow` | Image-based textures and figures |
| `jupyter` | `ipython`, `matplotlib` | Notebooks and `fullmag.live.jupyter.monitor()` |

```bash
pip install "fullmag[meshing,figures,jupyter]"
```

## Write a study

This film relaxes before a 1 ns time integration. Running the code in ordinary
Python prints `time_evolution`, the final stage in the model. To calculate
the trajectory, save the script inside a configured checkout and run it
with `just fullmag-dev-container film.py "$PWD"`.

```python
import fullmag as fm

study = fm.study("permalloy_film")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(5e-9, 5e-9, 10e-9)

film = study.geometry(fm.Box((200e-9, 100e-9, 10e-9), name="film"), name="film")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1, 0.1, 0)

study.exchange()
study.demag()
study.solver(fix_dt=1e-13)
study.stages.add_relax(algorithm="llg_overdamped", dt=1e-13, tolT=1e-5, max_steps=2_000)
study.tableautosave(50e-12, quantities=["step", "t", "mx", "my", "mz"])
study.stages.add_run(1e-9)
print(study.to_ir()["study"]["kind"])
```

## Find resonances

For small oscillations around equilibrium, use `study.stages.add_eigenmodes`.
For the response to a particular RF field, use `add_frequency_response`.
The [FEM eigensolve tutorial](https://docs.fullmag.mzelent.pl/tutorials/eigensolve.html)
shows how to save mode profiles and plot dispersion.

The current source checkout also includes `add_nonlinear_dispersion` for free
periodic motion, `add_nonlinear_frequency_response` for driven motion,
`add_floquet_stability` for perturbations and `add_dispersive_nep` for
frequency-dependent coupling to an elastic substrate. These stages require a
matching FEM CPU runtime in double precision.

## Shared CPU studies

Prepare each independent input with `fullmag.live.prepare_shared_study`.
Use a step-based table schedule for relaxation. For FEM eigenmodes,
supply a certified equilibrium or run a compatible relaxation first.
A Gamma FFT response requires an enabled global uniform drive and
a time trace. Pass `stage_id` to `add_hysteresis_sweep` to preserve the
identity of the corresponding pipeline node.

The native FEM CPU build supports frequency response with PETSc and SLEPc.
The CPU image also needs oneMKL for PARDISO workflows. A zero-duration FEM
probe writes the resolved topology to `results.zarr/artifacts/mesh/fem_mesh.json`.
Before acknowledging a delivery, call `fullmag.live.verify_shared_delivery`
and check the expected artifacts for the requested operation.

## Published material versions

In a managed script, assign a published version with
`film.material = fm.materials.yig.kuswik` if that key exists in your instance.
To load a script that uses a catalog key from standalone Python, bind a snapshot
from the same instance.

```python
import fullmag as fm
from fullmag.client import Client

with Client("http://127.0.0.1:3197") as client, client.bind_material_catalog():
    loaded = fm.load_problem_from_script("film.py")
```

Archived versions resolve by key. Assigning a version preserves the geometry's
DMI activation and leaves its coefficients editable. Canonical export embeds
the effective coefficients and source snapshot for offline replay.

## Control a running session

Start [Control Room](https://docs.fullmag.mzelent.pl/getting-started/installation.html)
and use an empty session. Run this in a Python shell or notebook. `fm.connect()`
uses `FULLMAG_URL` or the default `http://127.0.0.1:3197`.

```python
import fullmag as fm

fm.connect()
try:
    fm.engine("fdm")
    fm.device("cpu", precision="double")
    fm.cell(5e-9, 5e-9, 10e-9)
    fm.solver(fix_dt=1e-13)
    layer = fm.geometry(fm.Box(200e-9, 100e-9, 10e-9), name="layer")
    layer.Ms = 800e3
    layer.Aex = 13e-12
    layer.alpha = 0.5
    layer.m = fm.texture.uniform(1, 1, 0)
    result = fm.relax(dt=1e-13, tolT=1e-4, max_steps=1_000)
    print(result.status)
    field = fm.field("m")
    if field is not None:
        print(field.as_grid().shape)
finally:
    fm.disconnect()
```

The FDM array has shape `(nz, ny, nx, 3)`. The last axis holds the three
magnetization components. The [live guide](https://docs.fullmag.mzelent.pl/getting-started/interactive-python.html)
covers transactions, tables, sweeps and exporting a script.

## Isolated authoring contexts

When a process authors more than one document concurrently, bind each document to its own
`ExecutionContext`:

```python
import fullmag as fm

with fm.execution_context():
    study_a = fm.study("document-a")
    body_a = fm.geometry(fm.Box(100e-9, 100e-9, 5e-9, name="body-a"), name="body-a")

with fm.ExecutionContext():
    study_b = fm.study("document-b")
    body_b = fm.geometry(fm.Box(100e-9, 100e-9, 5e-9, name="body-b"), name="body-b")
```

`ExecutionContext` owns the mutable flat authoring state and restores the previous binding on exit,
including exception paths. Entering a context does not build a mesh or start a solver.

## Citing FullMag

Cite [FullMag on Zenodo](https://doi.org/10.5281/zenodo.24697660) in every publication that
uses this package or a fork. Include the package version and the solver release or commit.
If you used a fork, cite it alongside the original FullMag software.
[Full reference and BibTeX](https://docs.fullmag.mzelent.pl/acknowledgements/index.html#how-to-cite-fullmag)

## License and attribution

FullMag uses GPL-3.0-or-later with additional terms under section 7(b) and (c).
When distributing a fork, preserve the original author attribution and DOI, mark your
changes and give the relevant date. The package includes the [GPL](https://github.com/MateuszZelent/fullmag/blob/master/LICENSE)
and the [attribution terms](https://github.com/MateuszZelent/fullmag/blob/master/NOTICE).
The scientific citation policy is separate from these license conditions.

## Acknowledgements, EU Funding &amp; Scientific Heritage

Mateusz Zelent acknowledges funding from the European Union's Horizon Europe programme under
**HORIZON-MSCA-2024-PF-01**, Marie Skłodowska-Curie Grant Agreement No. **101208951 (CNMA)**
(hosted at Fachbereich Physik and Landesforschungszentrum OPTIMAS, RPTU Kaiserslautern-Landau).

FullMag's workflow, numerical abstractions, and cross-validation benchmarks draw inspiration from
the open-source micromagnetics community, including **MuMax3** ([doi:10.1063/1.4899186](https://doi.org/10.1063/1.4899186)),
**Amumax** (<https://github.com/MathieuMoalic/amumax>),
**mumax⁺** ([doi:10.1038/s41524-025-01893-y](https://doi.org/10.1038/s41524-025-01893-y)),
**Boris Computational Spintronics** (*J. Appl. Phys.* **128**, 243902, 2020),
**OOMMF** (NISTIR 6376, 1999),
**TetraX** ([doi:10.1063/5.0054169](https://doi.org/10.1063/5.0054169); [doi:10.14278/rodare.1418](https://doi.org/10.14278/rodare.1418)),
**Tetmag** (<https://github.com/R-Hertel/tetmag>), and
**NeuralMag** ([doi:10.1038/s41524-025-01688-1](https://doi.org/10.1038/s41524-025-01688-1)).

For full institutional attributions, literature references, and citation instructions, see the
[Acknowledgements &amp; EU Grant page](https://docs.fullmag.mzelent.pl/acknowledgements/index.html).
