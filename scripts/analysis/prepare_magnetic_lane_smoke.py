"""Prepare short, independent magnetic-texture solver checks without running them.

The scripts share one Néel seed, a physical sampling plane and fixed-step RK4.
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
FILM_SIZE_M = (90e-9, 90e-9, 6e-9)
FEM_DOMAIN_SIZE_M = (120e-9, 120e-9, 18e-9)
SLICE_Z_M = -1.5e-9


def held_clock(engine: str) -> tuple[int, float]:
    # The short CUDA case can finish before the first live IPC round trip.
    # Retain five observations but keep the GPU busy long enough to verify them.
    return (80, DT_S) if engine == "fem" else (40_000, 2e-16)


def render(lane: str, results_dir: Path, *, held: bool = False) -> str:
    engine, device = LANES[lane]
    steps, dt_s = held_clock(engine) if held else (STEPS, DT_S)
    sample_steps = steps // 4 if held else SAMPLE_STEPS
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

DT_S = {dt_s!r}
STEPS = {steps}
SAMPLE_STEPS = {sample_steps}
FILM_SIZE_M = {FILM_SIZE_M!r}
DOMAIN_SIZE_M = {repr(FEM_DOMAIN_SIZE_M) if engine == "fem" else "FILM_SIZE_M"}
SLICE_Z_M = {SLICE_Z_M!r}

study = fm.study({study_name!r})
study.engine({engine!r})
study.device({device!r}, precision="double")
study.mode("strict")
study.storage(output_dir={str(results_dir / (lane + ".zarr"))!r}, data_format="zarr", existing_output="error")
study.universe(mode="manual", size=DOMAIN_SIZE_M, center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
'''
    if engine == "fem":
        # The shared FEM domain must strictly contain the film on every face.
        source += '''study.universe.mesh(
    maximum_element_size=12e-9, maximum_element_growth_rate=1.5, grading="geometric"
)
'''
    if mesh_location == "before_geometry":
        source += mesh
    source += '''
film = study.geometry(
    fm.Box(size=FILM_SIZE_M, name="film_shape"), name="film", object_id="film"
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
        plane="xy", slice_mode="coordinate", slice_coordinate_m=SLICE_Z_M, object_id="film"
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
    if held:
        source += "\n# Hold the solve until live subscriptions are ready.\nstudy.interactive(True)\nstudy.wait_for_solve(True)\n"
    ast.parse(source, filename=f"{lane}.py")
    return source


def manifest(results_dir: Path, *, held: bool = False) -> dict:
    result = {
        "notes": [
            "Run each generated script through the managed Fullmag solver.",
            "The FEM domain is 120 x 120 x 18 nm around a 90 x 90 x 6 nm film, centered at the origin.",
            "The xy slice is at z = -1.5 nm, spanning x and y from -45 to 45 nm.",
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
                "film_size_m": list(FILM_SIZE_M),
                "domain_size_m": list(FEM_DOMAIN_SIZE_M if engine == "fem" else FILM_SIZE_M),
                "slice_plane": "xy", "slice_coordinate_m": SLICE_Z_M,
                "slice_bounds_uv_m": [
                    -FILM_SIZE_M[0] / 2, FILM_SIZE_M[0] / 2,
                    -FILM_SIZE_M[1] / 2, FILM_SIZE_M[1] / 2,
                ],
            }
            for lane, (engine, device) in LANES.items()
        },
    }
    if held:
        result.pop("steps")
        result.pop("dt_s")
        result.pop("sample_period_s")
        result["held_for_solve"] = True
        for lane, (engine, _) in LANES.items():
            steps, dt_s = held_clock(engine)
            stride = steps // 4
            result["lanes"][lane].update(steps=steps, sample_steps=stride, dt_s=dt_s,
                                         sample_period_s=stride * dt_s, duration_s=steps * dt_s)
    return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path, help="Directory for generated scripts and manifest")
    parser.add_argument("--results-dir", required=True, type=Path, help="Result directory visible to the solver and API")
    parser.add_argument("--held", action="store_true", help="Hold Solve until live subscriptions are ready")
    args = parser.parse_args()
    output_dir = args.output_dir.expanduser().absolute()
    results_dir = args.results_dir.expanduser().absolute()
    if ".." in output_dir.parts or ".." in results_dir.parts:
        parser.error("Paths must not contain '..'")
    files = {output_dir / f"{lane}.py": render(lane, results_dir, held=args.held) for lane in LANES}
    metadata = manifest(results_dir, held=args.held)
    files[output_dir / "magnetic-lanes.json"] = json.dumps(metadata, indent=2, allow_nan=False) + "\n"
    if any(path.exists() for path in files) or any((results_dir / (lane + ".zarr")).exists() for lane in LANES):
        parser.error("An output file or result directory already exists. Choose new directories.")
    output_dir.mkdir(parents=True, exist_ok=True)
    for path, content in files.items():
        with path.open("x", encoding="utf-8") as handle:
            handle.write(content)
        print(path)


if __name__ == "__main__":
    main()
