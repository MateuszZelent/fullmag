# FullMag

<a id="readme-top"></a>

<div align="center">
  <a href="https://fullmag.mzelent.pl/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/fullmag-logo-dark.svg" />
      <source media="(prefers-color-scheme: light)" srcset="docs/fullmag-logo-light.svg" />
      <img src="docs/fullmag-logo-dark.svg" alt="FullMag logo" width="160" />
    </picture>
  </a>

  <h2>Micromagnetic simulations in Python and Control Room</h2>

  <p>
    <a href="https://pypi.org/project/fullmag/"><img alt="PyPI fullmag" src="https://img.shields.io/badge/PyPI-pip_install_fullmag-3775A9?style=for-the-badge&amp;logo=pypi&amp;logoColor=white" /></a>
    <a href="https://docs.fullmag.mzelent.pl/"><img alt="Public Documentation" src="https://img.shields.io/badge/Docs-docs.fullmag.mzelent.pl-1E66F5?style=for-the-badge" /></a>
    <a href="https://docs.fullmag.mzelent.pl/acknowledgements/index.html"><img alt="EU Horizon Europe MSCA Grant 101208951 CNMA" src="https://img.shields.io/badge/EU_Horizon_Europe-MSCA_101208951_(CNMA)-003399?style=for-the-badge" /></a>
    <a href="https://doi.org/10.5281/zenodo.24697660"><img alt="DOI 10.5281/zenodo.24697660" src="https://img.shields.io/badge/DOI-10.5281%2Fzenodo.24697660-1682D4?style=for-the-badge" /></a>
    <a href="LICENSE"><img alt="License GPL-3.0-or-later" src="https://img.shields.io/badge/License-GPL--3.0--or--later-40A02B?style=for-the-badge" /></a>
  </p>

</div>

FullMag simulates how magnetization changes in space and time. Build a model in
Python or in the browser, relax it, then follow its dynamics or find its
resonant modes. Control Room displays the mesh, fields and spectra and can
export the model as an editable Python script.

[Quick start](#quick-start) · [Eigenmodes and dispersion](#eigenmodes-and-dispersion) ·
[Python API](https://docs.fullmag.mzelent.pl/python-api/index.html) ·
[Tutorials](https://docs.fullmag.mzelent.pl/tutorials/index.html) ·
[Validation](https://docs.fullmag.mzelent.pl/validation/index.html)

[![Control Room with the model tree, viewport and inspector](public_docs/site/_static/images/ui/control-room-workspace-overview.png)](https://docs.fullmag.mzelent.pl/frontend/control-room/index.html)

## Quick start

If you have a [desktop archive](docs/guides/desktop-release.md), extract it
and open `bin\fullmag-ui.exe` on Windows or `./bin/fullmag-ui` on Linux.
Keep the other folders beside `bin`. The app uses its own Python interpreter.
Maintainers can [build and test both archives in GitHub Actions](docs/guides/desktop-release-maintainers.md).

The [Python package](https://pypi.org/project/fullmag/) lets you write and
inspect studies with Python 3.10 or later. To run a solver or open Control
Room, use a running FullMag instance or [start one locally](#docker-development-workspace).

```bash
python -m pip install fullmag
```

Try this in a fresh Python process. The script describes a Permalloy film
and requests relaxation on a finite-difference grid. The last line prints
`relaxation` so you can check the study before you run it.

```python
# %% Film
import fullmag as fm

study = fm.study("film")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(5e-9, 5e-9, 10e-9)
film = study.geometry(fm.Box(200e-9, 100e-9, 10e-9), name="film")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.1
film.m = fm.texture.uniform(1, 0.1, 0)

# %% Relaxation
study.exchange()
study.demag()
study.stages.add_relax(
    algorithm="projected_gradient_bb", tolT=1e-5, max_steps=2000
).tableautosave(every_steps=10, quantities=["step", "mx", "my", "mz", "E_total"])
print(study.to_ir()["study"]["kind"])
```

Save the script as `film.py` in the checkout to run it with
`just fullmag-dev-container film.py "$PWD"` after setup. In the results,
check why relaxation stopped. Reaching the step limit can leave the film
out of equilibrium.

## Numerical engines

| Start with | When you need | First example |
|---|---|---|
| Finite differences (FDM) | A regular grid for films, wires or multilayers, with FFT demagnetization | [Relax a film](https://docs.fullmag.mzelent.pl/getting-started/first-fdm-simulation.html) |
| Finite elements (FEM) | A mesh that follows curved boundaries, local refinement or a magnetic eigenmode calculation | [Mesh and relax the same film](https://docs.fullmag.mzelent.pl/getting-started/first-fem-simulation.html) |

Both engines have CPU and CUDA implementations. The available interactions,
precision and solvers depend on the mesh and study. FullMag records the
requested settings and the settings used for the run. An explicit GPU
request cannot silently switch to CPU. Check the
[solver guide](https://docs.fullmag.mzelent.pl/getting-started/choosing-a-solver.html)
and [capability matrix](docs/specs/capability-matrix-v0.md) for your case.

## Eigenmodes and dispersion

Use `study.stages.add_eigenmodes(...)` to find small oscillations around
an equilibrium. A wave-vector path gives the dispersion. A driven calculation
tells you which modes respond to a particular excitation.

| What you want to calculate | Stage or method | Example |
|---|---|---|
| Mode frequencies and profiles along a path | `add_eigenmodes` with `KPath` | [FEM strip tutorial](https://docs.fullmag.mzelent.pl/tutorials/eigensolve.html) |
| Spin-wave spectrum after a pulse | Time integration and FFT | [FDM waveguide](https://docs.fullmag.mzelent.pl/tutorials/control-room-spin-wave-dispersion.html) |
| Linear susceptibility | `add_frequency_response` | [Small RF drive](examples/fem_frequency_response_cpu_free_smoke.py) |
| Free oscillation at finite amplitude | `add_nonlinear_dispersion` | [Larmor orbit](examples/fem_conservative_larmor_orbit.py) |
| Nonlinear response as drive frequency varies | `add_nonlinear_frequency_response` | [Foldover curve](examples/fem_driven_frc_foldover.py) |
| Stability of an earlier periodic orbit | `add_floquet_stability` | [Three branches of a driven response](examples/fem_floquet_frc_stability.py) |
| Complex frequencies in a coupled film and substrate | `add_dispersive_nep` | [YIG on GGG](examples/fem_dispersive_nep_slab.py) |

The last four examples require **FEM CPU and double precision**. Use the
matching Python package and solver from this checkout for new stages.
For other studies, see [hysteresis](https://docs.fullmag.mzelent.pl/python-api/studies/hysteresis.html),
[spin transport in a magnetic tunnel junction](https://docs.fullmag.mzelent.pl/tutorials/vortex-mtj-inl-vpw34.html)
and [phonons and magnetoelastic coupling](https://docs.fullmag.mzelent.pl/examples/magnetoelastic/index.html).

| Mode profile | Spectrum |
|---|---|
| ![Spatial profile of an eigenmode](public_docs/site/_static/images/ui/viewport-3d-eigenmode-spatial-profile.png) | ![Dispersion and FMR spectrum](public_docs/site/_static/images/ui/charts-dispersion-and-fmr-spectrum.png) |

<a id="docker-development-workspace"></a>
<a id="quick-guide-working-with-the-containers-on-windows-and-wsl"></a>

## Quick guide — working with the containers on Windows and WSL

Install Git, Python, `just`, the Docker CLI and the Compose plugin.
On Linux or WSL with rootless Podman 6.1+, set `FULLMAG_CONTAINER_ENGINE=podman`
and `FULLMAG_PODMAN_SOCKET` to the local user socket in the main checkout's
`.env`. The `docker-*` recipes use that service through its compatibility API
and verify volume subpaths with the native Podman CLI. Keep the checkout
on the Linux filesystem. For Docker Desktop, enable WSL integration or use
PowerShell and the `desktop-linux` context on Windows.

```bash
git clone https://github.com/MateuszZelent/fullmag
cd fullmag
python3 -B scripts/setup_docker.py
python3 -B scripts/setup_docker.py --check
just docker-dev-toolchain
just docker-dev "$PWD"
```

In PowerShell use `python` in place of `python3`. The setup prompts for a
host directory for projects and results, and a local port. Run both `just`
commands from the same checkout. The first builds the dependency image.
The second starts the backend and Control Room. Open the URL it prints.

To try a short example in an empty workspace, run
`just docker-dev-script examples/fdm_cpu_relax_smoke.py "$PWD"`.
For local FEM mesh generation, install the matching Python extras with
`python -m pip install "./packages/fullmag-py[meshing]"`.
See [installation](https://docs.fullmag.mzelent.pl/getting-started/installation.html)
for more options.

For a read-only storage report use `just docker-storage-inventory fast all`.
Run `just docker-storage-inventory deep packages` to count hard-linked files
once per volume. See [storage and retention](docs/guides/shared-build-storage.md)
for the managed shutdown and close procedure.

## Inspect saved results

Open **Home → Analyze Studio** to compare runs or process a trajectory.
For a saved eigenmode spectrum, choose **Eigensolve** and select a mode
to see its field profile. The [analysis guide](https://docs.fullmag.mzelent.pl/frontend/visualization/charts-and-playback.html)
also covers time traces, hysteresis, FMR and dispersion.

The [start screen guide](https://docs.fullmag.mzelent.pl/frontend/control-room/start-screen.html)
explains how to import models, connect to a remote FullMag backend and
view your MicroLab sessions and tasks.

## Live Python

Use a regular Python shell or notebook to work with the current session.
Set `FULLMAG_URL` if your instance uses a different address from
`http://127.0.0.1:3197`. After a run, read the magnetization and export the model.

```python
import fullmag as fm

fm.connect()
try:
    field = fm.field("m")
    if field is not None:
        print(field.to_numpy().shape)
    script = fm.export_script()
finally:
    fm.disconnect()
```

The [live guide](https://docs.fullmag.mzelent.pl/getting-started/interactive-python.html)
shows how to edit the model, relax it and stop a run when a condition is met.
[Example scripts and notebooks](examples/live/) also cover field sweeps and monitoring.

## Explore the repository

| Directory | Contents |
|---|---|
| [packages/fullmag-py](packages/fullmag-py/) | Python model builders and live client |
| [apps/control-room](apps/control-room/) | Browser interface |
| [crates/fullmag-ir](crates/fullmag-ir/) and [crates/fullmag-plan](crates/fullmag-plan/) | Physical model (`ProblemIR`) and solver selection |
| [crates](crates/) and [backends](backends/) | Session API, runtime, native solvers and output |
| [testlab](testlab/) | FullMagValid, the team’s solver and UI validation platform |
| [tests/standard_problems](tests/standard_problems/) | Reference cases and comparisons |
| [public_docs/site](public_docs/site/) | Sphinx documentation, [physics](https://docs.fullmag.mzelent.pl/physics/index.html) and [numerical methods](https://docs.fullmag.mzelent.pl/numerical-methods/index.html) |

<!-- fullmag-version-dashboard:start -->
<a id="version-dashboard"></a>

## Version and compatibility dashboard

The badges below are generated from repository-owned manifests. They distinguish exact
toolchain pins from supported dependency ranges; `contract-guard` fails when this README
no longer matches the source files.

<p align="center">
  <strong>Continuous verification</strong><br />
  <a href="https://github.com/MateuszZelent/fullmag/actions/workflows/contract-guard.yml"><img alt="contract-guard" src="https://github.com/MateuszZelent/fullmag/actions/workflows/contract-guard.yml/badge.svg?branch=master" /></a>
  <a href="https://github.com/MateuszZelent/fullmag/actions/workflows/react-doctor.yml"><img alt="React Doctor" src="https://github.com/MateuszZelent/fullmag/actions/workflows/react-doctor.yml/badge.svg?branch=master" /></a>
  <a href="https://github.com/MateuszZelent/fullmag/actions/workflows/documentation.yml"><img alt="Public documentation" src="https://github.com/MateuszZelent/fullmag/actions/workflows/documentation.yml/badge.svg?branch=master" /></a>
</p>

<p align="center">
  <strong>Core toolchain</strong><br />
  <a href="Cargo.toml"><img alt="FullMag v0.1.0" src="https://img.shields.io/badge/FullMag-v0.1.0-2563EB?style=for-the-badge" /></a>
  <a href="packages/fullmag-py/pyproject.toml"><img alt="Python &gt;=3.10" src="https://img.shields.io/badge/Python-%3E%3D3.10-3776AB?style=for-the-badge&amp;logo=python&amp;logoColor=white" /></a>
  <a href=".node-version"><img alt="Node.js 24.18.0" src="https://img.shields.io/badge/Node.js-24.18.0-339933?style=for-the-badge&amp;logo=nodedotjs&amp;logoColor=white" /></a>
  <a href="rust-toolchain.toml"><img alt="Rust stable | edition 2021" src="https://img.shields.io/badge/Rust-stable%20%7C%20edition%202021-000000?style=for-the-badge&amp;logo=rust&amp;logoColor=white" /></a>
  <a href="docker/fem-gpu/Dockerfile"><img alt="CUDA 12.4.1" src="https://img.shields.io/badge/CUDA-12.4.1-76B900?style=for-the-badge&amp;logo=nvidia&amp;logoColor=white" /></a>
  <a href="docker/fem-gpu/Dockerfile"><img alt="CMake 3.30.5" src="https://img.shields.io/badge/CMake-3.30.5-064F8C?style=for-the-badge&amp;logo=cmake&amp;logoColor=white" /></a>
  <a href="docker/fem-gpu/Dockerfile"><img alt="pnpm 10.8.1" src="https://img.shields.io/badge/pnpm-10.8.1-F69220?style=for-the-badge&amp;logo=pnpm&amp;logoColor=white" /></a>
</p>

<p align="center">
  <strong>Scientific backends</strong><br />
  <a href="docker/fem-gpu/Dockerfile"><img alt="MFEM 4.10" src="https://img.shields.io/badge/MFEM-4.10-5B6EC4?style=for-the-badge" /></a>
  <a href="docker/fem-gpu/Dockerfile"><img alt="hypre 3.1.0" src="https://img.shields.io/badge/hypre-3.1.0-6B7280?style=for-the-badge" /></a>
  <a href="docker/fem-gpu/Dockerfile"><img alt="libCEED 0.12.0" src="https://img.shields.io/badge/libCEED-0.12.0-7C3AED?style=for-the-badge" /></a>
  <a href="Cargo.toml"><img alt="PyO3 0.29" src="https://img.shields.io/badge/PyO3-0.29-FFD43B?style=for-the-badge&amp;logo=rust&amp;logoColor=000000" /></a>
  <a href="packages/fullmag-py/pyproject.toml"><img alt="NumPy &gt;=1.24,&lt;3" src="https://img.shields.io/badge/NumPy-%3E%3D1.24%2C%3C3-013243?style=for-the-badge&amp;logo=numpy&amp;logoColor=white" /></a>
  <a href="packages/fullmag-py/pyproject.toml"><img alt="Gmsh &gt;=4.12,&lt;5" src="https://img.shields.io/badge/Gmsh-%3E%3D4.12%2C%3C5-5B6EC4?style=for-the-badge" /></a>
</p>

<p align="center">
  <strong>Control Room</strong><br />
  <a href="apps/control-room/package.json"><img alt="Next.js 16.4.6" src="https://img.shields.io/badge/Next.js-16.4.6-000000?style=for-the-badge&amp;logo=nextdotjs&amp;logoColor=white" /></a>
  <a href="apps/control-room/package.json"><img alt="React 19.3.1" src="https://img.shields.io/badge/React-19.3.1-20232A?style=for-the-badge&amp;logo=react&amp;logoColor=61DAFB" /></a>
  <a href="apps/control-room/package.json"><img alt="TypeScript npm:@typescript/typescript6@6.0.2" src="https://img.shields.io/badge/TypeScript-npm%3A%40typescript%2Ftypescript6%406.0.2-3178C6?style=for-the-badge&amp;logo=typescript&amp;logoColor=white" /></a>
  <a href="apps/control-room/package.json"><img alt="Three.js ^0.187.0" src="https://img.shields.io/badge/Three.js-%5E0.187.0-000000?style=for-the-badge&amp;logo=threedotjs&amp;logoColor=white" /></a>
  <a href="apps/control-room/package.json"><img alt="ECharts ^6.1.0" src="https://img.shields.io/badge/ECharts-%5E6.1.0-AA344D?style=for-the-badge&amp;logo=apacheecharts&amp;logoColor=white" /></a>
  <a href="Cargo.toml"><img alt="Tauri 2.11.1" src="https://img.shields.io/badge/Tauri-2.11.1-24C8DB?style=for-the-badge&amp;logo=tauri&amp;logoColor=000000" /></a>
</p>

<details>
<summary><strong>Version policy and sources of truth</strong></summary>

| Contract | Current manifest value | Source of truth | Policy |
|---|---|---|---|
| FullMag packages | `0.1.0` | `Cargo.toml`, `packages/fullmag-py/pyproject.toml`, `apps/control-room/package.json` | package versions must agree |
| Core toolchain | Python `>=3.10`; Node `24.18.0`; Rust `stable` / edition `2021` | `pyproject.toml`, `.node-version`, `rust-toolchain.toml`, `Cargo.toml` | compatibility range or pinned channel/version |
| Managed FEM/GPU bundle | CUDA `12.4.1`; CMake `3.30.5`; MFEM `4.10`; hypre `3.1.0`; libCEED `0.12.0` | `docker/fem-gpu/Dockerfile` | exact reproducible build pins |
| Python scientific API | NumPy `>=1.24,<3`; Zarr `>=2.18,<4`; h5py `>=3.9,<4`; Gmsh `>=4.12,<5` | `packages/fullmag-py/pyproject.toml` | declared compatibility ranges |
| Control Room direct stack | Next.js `16.4.6`; React `19.3.1`; TypeScript `npm:@typescript/typescript6@6.0.2`; Three.js `^0.187.0`; ECharts `^6.1.0` | `apps/control-room/package.json`, repository-root `pnpm-lock.yaml` | direct constraints; complete transitive resolution is pinned in the repository-root lockfile |
| Rust/Python and desktop bridge | PyO3 `0.29`; Tauri `2.11.1` | `Cargo.toml`, repository-root `Cargo.lock` | workspace dependency constraints and resolved dependencies |

Regenerate after changing a version source:

```bash
python3 scripts/update_readme_version_dashboard.py --write
```

</details>
<!-- fullmag-version-dashboard:end -->

## Scientific heritage and related micromagnetic packages

The projects below informed FullMag's conventions and benchmarks.
The [acknowledgements](https://docs.fullmag.mzelent.pl/acknowledgements/index.html)
include citations and details of the comparisons.

| Package | Contribution &amp; how it informs FullMag | Key citation |
|---|---|---|
| **[MuMax3](https://mumax.github.io/)** (`mumax³`) | Pioneering GPU finite-difference LLG engine, Newell FFT demagnetization, and analytical texture presets | A. Vansteenkiste et al., *AIP Advances* **4**, 107133 (2014), [doi:10.1063/1.4899186](https://doi.org/10.1063/1.4899186) |
| **[Amumax](https://github.com/MathieuMoalic/amumax)** | Python-oriented MuMax3 fork with Zarr (`pyzfn`) data bundles and browser WebUI enhancements | M. Moalic et al., <https://github.com/MathieuMoalic/amumax> |
| **[mumax⁺](https://github.com/mumax/plus)** (`mumax+`) | Extensible C++/CUDA/Python micromagnetic and multiphysics framework | L. Moreels et al., *npj Comput. Mater.* (2026), [doi:10.1038/s41524-025-01893-y](https://doi.org/10.1038/s41524-025-01893-y) |
| **[Boris Computational Spintronics](https://boris-spintronics.uk/)** | Multi-mesh micromagnetics, multilayered demagnetization convolution, and 3D spin transport (`STT`/`SOT`/`SHE`) | S. Lepadatu, *J. Appl. Phys.* **128**, 243902 (2020); *J. Appl. Phys.* **126**, 103903 (2019), [doi:10.1063/1.5116754](https://doi.org/10.1063/1.5116754); *Sci. Rep.* **7**, 12937 (2017); *J. Appl. Phys.* **134**, 163903 (2023), [doi:10.1063/5.0172657](https://doi.org/10.1063/5.0172657) |
| **[OOMMF](https://math.nist.gov/oommf/)** | NIST's reference finite-difference micromagnetics suite and `µMAG` standard benchmarks | M. J. Donahue and D. G. Porter, *OOMMF User's Guide, Version 1.0*, NISTIR 6376 (1999) |
| **[TetraX](https://www.tetrax.software/)** | Finite-element dynamic-matrix spin-wave dispersion ($\omega(k)$) and magnonic eigenmodes | L. Körber et al., *AIP Advances* **11**, 095006 (2021), [doi:10.1063/5.0054169](https://doi.org/10.1063/5.0054169); Rodare (2022), [doi:10.14278/rodare.1418](https://doi.org/10.14278/rodare.1418) |
| **[Tetmag](https://github.com/R-Hertel/tetmag)** | Conforming tetrahedral finite-element micromagnetics and open-boundary `FEM/BEM` magnetostatics | R. Hertel, <https://github.com/R-Hertel/tetmag> |
| **[NeuralMag](https://gitlab.com/neuralmag/neuralmag)** | Nodal finite-difference micromagnetics with symbolic/modular Python composition | C. Abert et al., *npj Comput. Mater.* **11**, 193 (2025), [doi:10.1038/s41524-025-01688-1](https://doi.org/10.1038/s41524-025-01688-1) |

Core scientific libraries used directly in FullMag's FEM, meshing, and spectral backends include
**MFEM** ([doi:10.1016/j.camwa.2020.06.009](https://doi.org/10.1016/j.camwa.2020.06.009)),
**Gmsh** ([doi:10.1002/nme.2579](https://doi.org/10.1002/nme.2579)), **hypre**, **libCEED**, and
**PETSc / SLEPc** (*ACM Trans. Math. Softw.* **31**, 351–362, 2005). Complete attributions,
algorithmic lineage, and BibTeX references appear on the
[Acknowledgements &amp; EU Grant page](https://docs.fullmag.mzelent.pl/acknowledgements/index.html).

## Contributing

Read [`AGENTS.md`](AGENTS.md) before changing the repository. A capability change should update the
relevant authoring API, `ProblemIR`, planner data, executable backend, tests, validation evidence,
and public documentation. Capability claims must name their backend, device, precision, mode,
solver, mesh, and workload scope.

## Citation and authors

Cite the original FullMag software in every publication that uses it, including work based on a fork.
Report the exact release or commit used. If you used a fork, also cite that fork and identify
your changes in the methods section. Include the installed `fullmag` Python package version
when applicable.

> M. Zelent, M. Gołębiewski, U. Makartsou, and P. Pirro (2026). *FullMag: a computational framework for reproducible finite-difference and finite-element micromagnetics* [Software]. Zenodo. https://doi.org/10.5281/zenodo.24697660

Download the [citation metadata](CITATION.cff) or use [classic BibTeX](CITATION.bib)
if your bibliography style does not support `@software`.

<details>
<summary><strong>BibTeX</strong></summary>

```bibtex
@software{fullmag_2026,
  author    = {Zelent, Mateusz and Gołębiewski, Mateusz and Makartsou, Uladzislau and Pirro, Philipp},
  title     = {{FullMag}: a computational framework for reproducible
               finite-difference and finite-element micromagnetics},
  year      = {2026},
  publisher = {Zenodo},
  doi       = {10.5281/zenodo.24697660},
  url       = {https://doi.org/10.5281/zenodo.24697660}
}
```

</details>

| Author | Affiliation |
|---|---|
| Dr Mateusz Zelent | Fachbereich Physik and Landesforschungszentrum OPTIMAS, RPTU Kaiserslautern-Landau, Germany |
| Dr Mateusz Gołębiewski | Faculty of Physics and Astronomy, Adam Mickiewicz University, Poznań, Poland |
| Uladzislau Makartsou | Faculty of Physics and Astronomy, Adam Mickiewicz University, Poznań, Poland |
| Prof. Philipp Pirro | Fachbereich Physik and Landesforschungszentrum OPTIMAS, RPTU Kaiserslautern-Landau, Germany |

Project coordination: **Mateusz Zelent, RPTU Kaiserslautern-Landau**.

## License

FullMag is free software under the GNU General Public License, version 3 or any later version
(`GPL-3.0-or-later`), with additional attribution terms under section 7(b) and (c).
You may fork and redistribute FullMag. When distributing a fork, preserve the original authors'
names and the FullMag DOI, mark the fork as modified and give the relevant date.

The Python distribution includes both the [GPL text](LICENSE) and the [attribution notice](NOTICE).
The scientific citation policy above is separate from the license conditions.

## Funding and EU grant acknowledgement

Mateusz Zelent acknowledges funding from the European Union's Horizon Europe programme under
HORIZON-MSCA-2024-PF-01, Marie Skłodowska-Curie Grant Agreement No. **101208951 (CNMA)** and the Poznan Supercomputing and Networking Center (Grant No. PL0095-01 and PL0095-02).

| Programme | Action | Grant Agreement | Project | Host Institution |
|---|---|---|---|---|
| European Union — **Horizon Europe** | Marie Skłodowska-Curie Actions (`HORIZON-MSCA-2024-PF-01`) | `101208951` | **CNMA** | Fachbereich Physik &amp; OPTIMAS, RPTU Kaiserslautern-Landau |

> [!NOTE]
> **European Union Disclaimer:** Funded by the European Union. Views and opinions expressed are
> however those of the author(s) only and do not necessarily reflect those of the European Union or
> the European Research Executive Agency (REA). Neither the European Union nor the granting
> authority can be held responsible for them. See also the public
> [Acknowledgements page](https://docs.fullmag.mzelent.pl/acknowledgements/index.html).

## Support for FullMag development

Mateusz Zelent thanks OpenAI for
[ChatGPT for Academic Researchers](https://openai.com/index/expanding-chatgpt-for-academic-researchers/),
Anthropic for the
[Claude team plan for scientists](https://www.anthropic.com/news/expanding-support-for-scientists),
and Google for access to Google Antigravity through
[Gemini for Science](https://ai.google/gemini-for-science/).
These tools helped him develop FullMag.
