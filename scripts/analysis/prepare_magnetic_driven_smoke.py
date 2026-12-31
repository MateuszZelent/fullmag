#!/usr/bin/env python3
"""Generate strict FDM/GPU time-domain controls for an isolated skyrmion.

These are short diagnostic runs. Execute each script separately through the
managed DEV launcher and retain its terminal activation receipt.
"""
from __future__ import annotations

import argparse
import ast
import hashlib
import json
from pathlib import Path

CASES = ("control", "drive_x", "drive_y")
MS_A_PER_M = 580_000.0
DURATION_S = 2e-9
SAMPLE_S = 2e-12
AMPLITUDE_B_T = 1e-3
# Keep the original unstable control reproducible, including its exact source bytes.
DMI_INPUTS = {3.0: "3e-3", 3.65: "3.65e-3"}
AMPLITUDES_MT = (1.0, 0.5)


def render(label: str, server_root: Path, *, dmi_mj_m2: float = 3.65, amplitude_b_mt: float = 1.0) -> str:
    if amplitude_b_mt not in AMPLITUDES_MT:
        raise ValueError("Unknown driven control amplitude")
    if dmi_mj_m2 not in DMI_INPUTS:
        raise ValueError("Unknown driven control DMI")
    if label not in CASES:
        raise ValueError(f"Unknown control {label}")
    if not server_root.is_absolute() or ".." in server_root.parts:
        raise ValueError("An absolute server results directory without '..' is required")
    direction = {"drive_x": (1.0, 0.0, 0.0), "drive_y": (0.0, 1.0, 0.0)}.get(label)
    drive = ""
    if direction is not None:
        drive = f'''
study.field_drives.add(
    fm.RegionalFieldDrive(
        id="probe-{label}", name="Weak in-plane probe",
        target=fm.FieldTarget.object("film"), amplitude_B_T={amplitude_b_mt * 1e-3!r},
        direction={direction!r}, spatial_profile=fm.UniformFieldProfile(),
        waveform=fm.PiecewiseLinear([(0.0, 0.0), (1e-11, 0.5), (2e-11, 1.0),
                                     (3e-11, 0.5), (4e-11, 0.0)]),
        time_origin="stage_local", activation=fm.DriveActivation.stage_ids(["response"]),
    )
)
'''
    fields = 'fm.FieldAutosave("m", every=SAMPLE_S)'
    if direction is not None:
        fields += ', fm.FieldAutosave("H_drive", every=SAMPLE_S)'
    source = f'''"""Isolated skyrmion weak-drive diagnostic {label}."""
import fullmag as fm

SAMPLE_S = {SAMPLE_S!r}
DURATION_S = {DURATION_S!r}
SIZE_M = (96e-9, 96e-9, 3e-9)

study = fm.study("magnetic_texture_driven_smoke_{label}")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.storage(output_dir={str(server_root / (label + ".zarr"))!r},
              data_format="zarr", existing_output="error")
study.universe(mode="manual", size=SIZE_M, center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.cell(3e-9, 3e-9, 3e-9)
film = study.geometry(fm.Box(size=SIZE_M, name="film_shape"), name="film", object_id="film")
film.Ms = {MS_A_PER_M!r}
film.Aex = 15e-12
film.alpha = 0.10
film.Ku1 = 0.80e6
film.anisU = (0.0, 0.0, 1.0)
film.Dind = {DMI_INPUTS[dmi_mj_m2]}
film.m = fm.texture.neel_skyrmion(radius=13e-9, wall_width=4e-9, chirality=1,
                                  core_polarity=-1).with_mapping(space="world", projection="object_local")
study.demag()
study.b_ext(0.0, 0.0, 0.05)
study.solver(integrator="rk4", fix_dt=1e-13, gamma=221_100.0)
{drive}
study.stages.add_relax(stage_id="relax", algorithm="llg_overdamped", dt=1e-13,
                       tolT=1e-5, max_steps=5000)
study.stages.add_run(DURATION_S, stage_id="response").autosave(
    fm.StageAutosave(target="main", format="zarr", layout="continuous",
                    table=fm.TableAutosave(t_sampl=SAMPLE_S, quantities=("t", "mx", "my", "mz")),
                    fields=({fields},))
)
'''
    ast.parse(source, filename=f"{label}.py")
    return source


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path, help="Host directory for generated scripts")
    parser.add_argument("--results-dir", required=True, type=Path, help="Absolute solver-visible output root")
    parser.add_argument("--dmi-mj-m2", type=float, choices=tuple(DMI_INPUTS), default=3.65)
    parser.add_argument("--amplitude-b-mt", type=float, choices=AMPLITUDES_MT, default=1.0)
    args = parser.parse_args()
    files = {args.output_dir / (label + ".py"): render(label, args.results_dir, dmi_mj_m2=args.dmi_mj_m2, amplitude_b_mt=args.amplitude_b_mt)
             for label in CASES}
    files[args.output_dir / "models.json"] = json.dumps({
        "schema": "fullmag.magnetic_driven_smoke_models.v1",
        "device": "fdm_gpu", "precision": "double", "mode": "strict",
        "drive_amplitude_B_T": args.amplitude_b_mt * 1e-3,
        "Dind_J_per_m2": args.dmi_mj_m2 * 1e-3, "Ms_A_per_m": MS_A_PER_M, "sample_s": SAMPLE_S, "duration_s": DURATION_S,
        "source_sha256": {label: hashlib.sha256(files[args.output_dir / (label + ".py")].encode()).hexdigest()
                          for label in CASES},
    }, indent=2, allow_nan=False) + "\n"
    if any(p.exists() for p in files):
        parser.error("Choose a directory without existing generated files")
    args.output_dir.mkdir(parents=True, exist_ok=True)
    for path, text in files.items():
        with path.open("x", encoding="utf-8") as file:
            file.write(text)
        print(path)


if __name__ == "__main__":
    main()
