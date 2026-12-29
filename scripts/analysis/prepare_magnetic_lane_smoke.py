"""Prepare short, independent magnetic-texture solver checks without running them.

The scripts share one Néel seed, a fixed timestep and a physical sampling plane.
They exercise live and replay plumbing. The short runs do not establish drift,
equilibrium or convergence. Each lane explicitly requests its solver device.
"""
from __future__ import annotations

import argparse
import ast
import json
from pathlib import Path

LANES = {"fdm_gpu": ("fdm", "gpu"), "fem_cpu": ("fem", "cpu"), "fem_gpu": ("fem", "gpu")}
DT_S = 2.0e-15
STEPS = 8
SAMPLE_STEPS = 2


def render(lane: str, results_dir: Path) -> str:
    engine, device = LANES[lane]
    mesh = (
        "film.mesh.thin_film(maximum_element_size=4e-9, layers=2, "
        'topology="tetrahedral", order=1)\n'
        if engine == "fem" else
        "study.cell(3e-9, 3e-9, 3e-9)\n"
    )
    mesh_location = "after_geometry" if engine == "fem" else "before_geometry"
    study_name = f"magnetic_texture_lane_{lane}"
    monitor = f"magnetic-lane-{lane.replace('_', '-')}"
    source = f'''"""Short {engine.upper()} {device.upper()} texture plumbing check.

Generated from the two-core and FEM texture examples. One isolated Néel seed
is sampled through a single plane. No relaxation or convergence is claimed.
"""
import fullmag as fm
from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec

DT_S = {DT_S!r}
STEPS = {STEPS}
SAMPLE_STEPS = {SAMPLE_STEPS}
SIZE_M = (90e-9, 90e-9, 6e-9)

study = fm.study({study_name!r})
study.engine({engine!r})
study.device({device!r}, precision="double")
study.mode("strict")
study.storage(output_dir={str(results_dir / (lane + ".zarr"))!r}, data_format="zarr", existing_output="error")
study.universe(mode="manual", size=SIZE_M, center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
'''
    if mesh_location == "before_geometry":
        source += mesh
    source += '''
film = study.geometry(
    fm.Box(size=SIZE_M, name="film_shape"), name="film", object_id="film"
)
film.Ms = 580e3
film.Aex = 15e-12
film.alpha = 0.10
film.Ku1 = 0.80e6
film.anisU = (0.0, 0.0, 1.0)
film.Dind = 3e-3
film.m = fm.texture.neel_skyrmion(
    radius=13e-9, wall_width=4e-9, chirality=1, core_polarity=-1
).with_mapping(space="world", projection="object_local")
'''
    if mesh_location == "after_geometry":
        source += mesh
    source += f'''
study.disable_demag()
study.b_ext(0.01, 0.0, 0.05)
study.solver(integrator="rk4", fix_dt=DT_S, gamma=221_100.0)
study.monitors.add_textures(
    monitor_id={monitor!r}, name={monitor!r}, stage_id="dynamics",
    support=TextureSupportSpec(
        plane="xy", slice_mode="coordinate", slice_coordinate_m=-1.5e-9, object_id="film"
    ),
    every_s=SAMPLE_STEPS * DT_S,
    storage="replayable",
    config=TextureMonitorConfig(texture_family="skyrmion", max_cores=1),
    analysis_device="cpu",
)
study.stages.add_run(STEPS * DT_S, stage_id="dynamics").autosave(
    fm.StageAutosave(
        target="main", format="zarr", layout="continuous",
        table=fm.TableAutosave(t_sampl=SAMPLE_STEPS * DT_S, quantities=("t", "mx", "my", "mz", "e_total")),
        fields=(fm.FieldAutosave("m", every=SAMPLE_STEPS * DT_S),),
    )
)
'''
    ast.parse(source, filename=f"{lane}.py")
    return source


def manifest(results_dir: Path) -> dict:
    return {
        "notes": [
            "Run each generated script through the managed Fullmag solver.",
            "The FEM lanes request linear tetrahedral elements. Check the realized mesh before comparing.",
            "Compare accepted live source times and track identities with the saved magnetization frames.",
            "These short runs do not establish equilibrium, drift speed or scientific convergence.",
        ],
        "dt_s": DT_S, "steps": STEPS, "sample_period_s": DT_S * SAMPLE_STEPS,
        "lanes": {
            lane: {
                "engine": engine, "device": device, "analysis_device": "cpu",
                "monitor_id": f"magnetic-lane-{lane.replace('_', '-')}", "stage_id": "dynamics",
                "object_id": "film", "results_dir": str(results_dir / (lane + ".zarr")),
            }
            for lane, (engine, device) in LANES.items()
        },
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path, help="Directory for generated scripts and manifest")
    parser.add_argument("--results-dir", required=True, type=Path, help="Result directory visible to the solver and API")
    args = parser.parse_args()
    output_dir = args.output_dir.expanduser().absolute()
    results_dir = args.results_dir.expanduser().absolute()
    if ".." in output_dir.parts or ".." in results_dir.parts:
        parser.error("Paths must not contain '..'")
    files = {output_dir / f"{lane}.py": render(lane, results_dir) for lane in LANES}
    files[output_dir / "magnetic-lanes.json"] = json.dumps(manifest(results_dir), indent=2, allow_nan=False) + "\n"
    if any(path.exists() for path in files) or any((results_dir / (lane + ".zarr")).exists() for lane in LANES):
        parser.error("An output file or result directory already exists. Choose new directories.")
    output_dir.mkdir(parents=True, exist_ok=True)
    for path, content in files.items():
        with path.open("x", encoding="utf-8") as handle:
            handle.write(content)
        print(path)


if __name__ == "__main__":
    main()
