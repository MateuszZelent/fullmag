---
title: Installation
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-getting-started-installation)=
# Installation

## Choose what to install

- **Write a model or use a running instance.** Install the Python package.
- **Run simulations locally or open your own Control Room.** Set up the
  repository with Docker. The containers include the solver toolchain.
- **Use a stage added on the development branch.** Install Python from the
  same checkout as the solver so that both understand the same study.

## Install Python support

Use Python 3.10 or later in a virtual environment. Install
[FullMag from PyPI](https://pypi.org/project/fullmag/) with pip.

```console
python -m pip install fullmag
```

In a uv project, use `uv add fullmag`. To add optional features, select the
extras you need, for example `python -m pip install "fullmag[meshing,jupyter]"`.

| Extra | Use it for |
|---|---|
| `meshing` | Building FEM meshes locally with Gmsh and handling imported geometry |
| `figures` | Reading images for textures |
| `jupyter` | Plotting live data in a notebook |

The wheel includes the Python API and the live client. The native solvers
run separately. To connect to an existing instance, go to {doc}`interactive-python`.

## Run locally with Docker

You need Git, Python, `just` and Docker with a Linux engine. In WSL2, enable
Docker Desktop integration and keep both the checkout and your project storage
on a Linux filesystem such as ext4. For a Windows checkout, use PowerShell
with the `desktop-linux` context.

### 1. Get the code

```console
git clone https://github.com/MateuszZelent/fullmag
cd fullmag
```

If you want to run the Python examples outside Docker with the API from this
checkout, install it in your virtual environment.

```console
python -m pip install "./packages/fullmag-py[meshing,jupyter]"
```

### 2. Choose storage and a port

In Linux or WSL, run the setup wizard from the main checkout. In PowerShell,
use `python` in place of `python3`.

```console
python3 -B scripts/setup_docker.py
python3 -B scripts/setup_docker.py --check
```

The wizard saves your storage directory (`FULLMAG_PROJECT_STORAGE_ROOT`),
checkout and local port in `.env`. Linked worktrees share this configuration.
The check leaves it unchanged. Sessions, projects and results stay in host
storage. Docker manages the build cache.

### 3. Start Control Room

Run both commands from the checkout you want to use.

```console
just docker-dev-toolchain
just docker-dev "$PWD"
```

The first command prepares the dependency image. The second starts two
services. The backend builds the solver if needed and serves the API.
The frontend serves Control Room. Open the URL printed by the launcher.
If you run several checkouts, give each a different free port, for example
`just docker-dev "$PWD" 3198`.

### 4. Check the installation

In an empty running workspace, try the short CPU example.

```console
just docker-dev-script examples/fdm_cpu_relax_smoke.py "$PWD"
```

If the services are stopped, `just fullmag-dev-container examples/fdm_cpu_relax_smoke.py "$PWD"`
starts them and waits for the script to finish. Supply the same port as a
third argument if you selected one explicitly.

Check the run status and scalar table. The example stops after at most four
steps. Use {doc}`first-fdm-simulation` for a longer relaxation, or
{doc}`first-fem-simulation` to build a mesh and inspect the air region.

## Source-code index

- `packages/fullmag-py/pyproject.toml` — `[project]`, `[project.optional-dependencies]`: Python
  requirement and `[meshing]`, `[figures]`, `[jupyter]` extras.
- `justfile` — `docker-dev-toolchain`, `docker-dev`, `docker-dev-script`, `fullmag-dev-container`:
  managed Docker Compose DEV launcher recipes.
- `scripts/setup_docker.py` — interactive/check setup wizard for `.env` storage and port bindings.
- `scripts/docker_dev.py` and `scripts/bootstrap_docker_toolchain.py` — Docker Compose group
  bootstrap, mount/storage preflight, backend build/start, and script execution.
- `scripts/fullmag_storage.py` — `resolve_layout`: project/worktree/storage identity and path
  validation.
