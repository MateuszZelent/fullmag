#!/usr/bin/env python3
"""Prepare three short CPU FDM experiments without starting the solver.

Each generated script uses its adjacent <stem>.zarr as its run directory.
The live monitor and field autosave deliberately use different intervals.
"""
from __future__ import annotations

import argparse
import ast
import json
import math
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
TEMPLATES = ROOT / "examples/magnetic_textures"
CASES = {
    "skyrmion_lattice_smoke": {
        "template": "skyrmion_lattice.py", "stage_id": "drift_and_phonons",
        "family": "lattice", "symmetry": "hexagonal", "periodic": True,
        "size_xy_m": [144e-9, 4 * 0.5 * 3**0.5 * 48e-9], "expected_cores": 12,
        "objects": {"b20_plate": None},
    },
    "vortex_array_smoke": {
        "template": "vortex_array.py", "stage_id": "ringdown",
        "family": "vortex", "symmetry": "square", "periodic": False,
        "size_xy_m": [192e-9, 192e-9], "expected_cores": 4,
        "objects": {"vortex_array": None},
        "disk_centers_m": {f"disk_{i}_{j}": [(i - 0.5) * 96e-9, (j - 0.5) * 96e-9, 40e-9]
                           for i in range(2) for j in range(2)},
    },
    "vortex_array_multimagnet_control": {
        "template": "vortex_array.py", "stage_id": "ringdown",
        "family": "vortex", "symmetry": "square", "periodic": False, "optional": True,
        "size_xy_m": [192e-9, 192e-9], "expected_cores": 4,
        "objects": {f"disk_{i}_{j}": [(i - 0.5) * 96e-9, (j - 0.5) * 96e-9, 40e-9]
                    for i in range(2) for j in range(2)},
    },
    "skyrmion_lattice_defect_smoke": {
        "template": "skyrmion_lattice.py", "stage_id": "drift_and_phonons",
        "family": "lattice", "symmetry": "hexagonal", "periodic": True,
        "optional": "lattice_defect",
        "size_xy_m": [144e-9, 4 * 0.5 * 3**0.5 * 48e-9],
        "expected_cores": 11, "objects": {"b20_plate": None},
        "lattice_constant_m": 48e-9, "expected_vacancy_m": [0.0, 0.0],
    },
    "pbc_crossing_smoke": {
        "template": "pbc_crossing.py", "stage_id": "cross_seam",
        "family": "skyrmion", "symmetry": None, "periodic": True,
        "size_xy_m": [64e-9, 64e-9], "expected_cores": 1,
        "objects": {"periodic_track": None},
    },
    "pbc_crossing_long": {
        "template": "pbc_crossing.py", "stage_id": "cross_seam",
        "family": "skyrmion", "symmetry": None, "periodic": True,
        "optional": "pbc_long", "duration_s": 512e-12, "field_period_s": 4e-12,
        "size_xy_m": [64e-9, 64e-9], "expected_cores": 1,
        "objects": {"periodic_track": None},
    },
}
def hexagonal_reference_sites() -> list[list[float]]:
    """Sites of the preset in its centered 3 by 4 rectangular periodic cell."""
    a = 48e-9
    lx, ly = 3 * a, 4 * (math.sqrt(3) / 2) * a
    return [
        [((col * a + row * a / 2 + lx / 2) % lx) - lx / 2,
         ((row * math.sqrt(3) * a / 2 + ly / 2) % ly) - ly / 2]
        for row in range(-2, 2) for col in range(3)
    ]


CASES["skyrmion_lattice_defect_smoke"]["reference_sites_m"] = hexagonal_reference_sites()

LIVE_PERIOD_S = 0.4e-12
FIELD_PERIOD_S = 0.8e-12
RUN_DURATION_S = 6.4e-12


def replace_once(text: str, old: str, new: str) -> str:
    if text.count(old) != 1:
        raise ValueError(f"Template changed at {old!r}")
    return text.replace(old, new, 1)


def replace_between(text: str, start: str, end: str, replacement: str) -> str:
    if text.count(start) != 1 or text.count(end) != 1:
        raise ValueError(f"Template changed between {start!r} and {end!r}")
    a = text.index(start)
    b = text.index(end, a)
    return text[:a] + replacement + text[b:]


def render(label: str, results_dir: Path | None = None, *, lattice_step_fs: int = 100) -> str:
    if lattice_step_fs not in (2, 100):
        raise ValueError("Lattice time step must be 2 or 100 fs")
    spec = CASES[label]
    text = (TEMPLATES / spec["template"]).read_text(encoding="utf-8")
    text = replace_once(text, "import os\n", "import os\nfrom pathlib import Path\n")
    study_line = re.search(r'^study = fm\.study\("[^"\n]+"\)$', text, re.M)
    if study_line is None:
        raise ValueError("Missing study declaration")
    output_expr = (repr(str(results_dir / f"{label}.zarr")) if results_dir is not None
                   else 'str(Path(__file__).resolve().with_suffix(".zarr"))')
    text = replace_once(text, study_line[0], f'study = fm.study("{label}")\n'
                        f'study.storage(output_dir={output_expr},\n'
                        '              data_format="zarr", existing_output="error")')
    text = text.replace('os.environ.get("FULLMAG_DEVICE", "auto")', '"cpu"')
    if spec["family"] == "lattice":
        for old, new in (
            ("LATTICE_CONSTANT_M = 80.0e-9", "LATTICE_CONSTANT_M = 48.0e-9"),
            ("NX_CELLS = 6", "NX_CELLS = 3"), ("NY_ROWS = 6", "NY_ROWS = 4"),
            ("THICKNESS_M = 4.0e-9", "THICKNESS_M = 2.0e-9"),
            ("CELL_M = (4.0e-9, SIZE_Y_M / round(SIZE_Y_M / 4.0e-9), 4.0e-9)",
             "CELL_M = (2.0e-9, SIZE_Y_M / round(SIZE_Y_M / 2.0e-9), 2.0e-9)"),
            ('float(os.environ.get("FULLMAG_SKX_LATTICE_CURRENT_A_M2", "3.5e10"))', "3.5e10"),
            ('float(os.environ.get("FULLMAG_SKX_LATTICE_DURATION_S", "4.0e-9"))', str(RUN_DURATION_S)),
            ('float(os.environ.get("FULLMAG_SKX_LATTICE_SAMPLE_S", "25.0e-12"))', str(FIELD_PERIOD_S)),
            ("radius=22.0e-9", "radius=12.0e-9"), ("wall_width=8.0e-9", "wall_width=4.0e-9"),
            ("crystal.Dbulk = 0.583e-3", "crystal.Dbulk = 0.8e-3"),
            ("max_steps=60_000", "max_steps=500"),
        ):
            text = replace_once(text, old, new)
        if label == "skyrmion_lattice_defect_smoke":
            # The lattice preset has a site at the origin. Reset only that
            # site's magnetization and apply a local anisotropy in the same disk.
            text = replace_once(text,
                'fm.Cylinder(radius=24.0e-9, height=THICKNESS_M, name="defect_cyl")',
                'fm.Cylinder(radius=20.0e-9, height=THICKNESS_M, name="defect_cyl")')
            text = replace_once(text, '        "periodic_axes": [True, True],',
                                '        "periodic_axes": [True, True],\n'
                                '        "suppressed_site_m": [0.0, 0.0],\n'
                                '        "expected_initial_cores": 11,')
        else:
            text = replace_between(text, "defect = crystal.add_region(", "study.spin_torque(", "")
    elif spec["family"] == "vortex":
        for old, new in (
            ("DISK_RADIUS_M = 80.0e-9", "DISK_RADIUS_M = 40.0e-9"),
            ("DISK_THICKNESS_M = 10.0e-9", "DISK_THICKNESS_M = 8.0e-9"),
            ("PITCH_M = 200.0e-9", "PITCH_M = 96.0e-9"),
            ("CELL_M = (4.0e-9, 4.0e-9, 5.0e-9)", "CELL_M = (2.0e-9, 2.0e-9, 4.0e-9)"),
            ("PULSE_DURATION_S = 0.5e-9", "PULSE_DURATION_S = 3.2e-12"),
            ('float(os.environ.get("FULLMAG_VORTEX_ARRAY_RINGDOWN_S", "8.0e-9"))', str(RUN_DURATION_S)),
            ('float(os.environ.get("FULLMAG_VORTEX_ARRAY_SAMPLE_S", "25.0e-12"))', str(FIELD_PERIOD_S)),
            ("UNIVERSE_XY_M = 2.0 * PITCH_M + 2.0 * DISK_RADIUS_M + 40.0e-9",
             "UNIVERSE_XY_M = PITCH_M + 2.0 * DISK_RADIUS_M + 16.0e-9"),
            ("core_radius=10.0e-9", "core_radius=5.0e-9"), ("max_steps=50_000", "max_steps=500"),
        ):
            text = replace_once(text, old, new)
    else:
        for old, new in (
            ("LENGTH_M = 320.0e-9", "LENGTH_M = 64.0e-9"),
            ("WIDTH_M = 160.0e-9", "WIDTH_M = 64.0e-9"),
            ("THICKNESS_M = 4.0e-9", "THICKNESS_M = 2.0e-9"),
            ("CELL_M = (4.0e-9, 4.0e-9, 4.0e-9)", "CELL_M = (2.0e-9, 2.0e-9, 2.0e-9)"),
            ('float(os.environ.get("FULLMAG_PBC_CROSSING_CURRENT_A_M2", "-8.0e10"))', "-8.0e10"),
            ('float(os.environ.get("FULLMAG_PBC_CROSSING_DURATION_S", "4.0e-9"))',
             str(spec.get("duration_s", RUN_DURATION_S))),
            ('float(os.environ.get("FULLMAG_PBC_CROSSING_SAMPLE_S", "40.0e-12"))',
             str(spec.get("field_period_s", FIELD_PERIOD_S))),
            ("max_steps=40_000", "max_steps=500"),
        ):
            text = replace_once(text, old, new)
        # A periodic lattice preset wraps the seed across the seam on both sides.
        text = replace_between(text, "film.m =", "study.spin_torque(", '''film.m = (
    fm.texture.skyrmion_lattice(
        lattice_constant=64.0e-9, radius=12.0e-9, wall_width=4.0e-9,
        lattice="square", kind="bloch", chirality=1, core_polarity=-1,
    ).with_mapping(space="world", projection="object_local").translate(31.0e-9, 0.0, 0.0)
)

''')
        text = text.replace('"initial_seed_x_m": 110.0e-9', '"initial_seed_x_m": 31.0e-9')
        text = replace_once(text,
            "# Seed near +x seam (+110 nm in [-160 nm, +160 nm]) so +x drift wraps across +160 nm -> -160 nm",
            "# Place the periodic seed near the positive x seam.")
    settle = """study.stages.add_run(6.4e-12, stage_id="settle_probe").autosave(
    fm.StageAutosave(
        target="main", format="zarr", layout="continuous",
        table=fm.TableAutosave(t_sampl=8.0e-13, quantities=("t", "mx", "my", "mz", "e_total")),
        fields=(fm.FieldAutosave("m", every=8.0e-13),),
    )
)

"""
    if spec["family"] == "vortex":
        marker = "study.stages.add_run(PULSE_DURATION_S"
    elif spec["family"] == "lattice":
        marker = 'study.stages.set_spin_torque_enabled(\n    module_id="lattice_drift_stt", enabled=True'
    else:
        marker = 'study.stages.set_spin_torque_enabled(\n    module_id="pbc_advection_stt", enabled=True'
    text = replace_once(text, marker, settle + marker)
    text, count = re.subn(r"study\.solver\(\n.*?\n\)", '''study.solver(
    integrator="rk4", fix_dt=1.0e-13, gamma=221_100.0,
)''', text, count=1, flags=re.S)
    if count != 1:
        raise ValueError("Missing solver declaration")
    text, count = re.subn(r"every_s=SAMPLE_PERIOD_S", f"every_s={LIVE_PERIOD_S!r}", text)
    if not count:
        raise ValueError("Missing texture monitor")
    if spec["family"] == "vortex":
        # Explicit declarations allow the held-run verifier to inspect each monitor.
        monitors = ""
        for object_id in spec["objects"]:
            monitors += f'''study.monitors.add_textures(
    monitor_id="{object_id}-textures",
    name="{object_id}_textures",
    stage_id="ringdown",
    support=TextureSupportSpec(plane="xy", slice_mode="midplane", object_id="{object_id}"),
    every_s={LIVE_PERIOD_S!r},
    storage="tracks",
    config=TextureMonitorConfig(texture_family="vortex", max_cores=1),
    analysis_device="cpu",
)

'''
        text = replace_between(text, "# Track each physical disk independently during ringdown.",
                               "study.stages.add_relax(", monitors)
    if label == "vortex_array_smoke":
        # FDM executes one magnet. The union gives it four disconnected disks on one grid.
        text = replace_between(text, "disk_manifest: list", "study.solver(", '''disk_centers = {
    f"disk_{i}_{j}": ((i - 0.5) * PITCH_M, (j - 0.5) * PITCH_M)
    for i in range(2) for j in range(2)
}
disk_shapes = {
    key: fm.Cylinder(radius=DISK_RADIUS_M, height=DISK_THICKNESS_M, name=f"{key}_shape").translate((cx, cy, 0.0))
    for key, (cx, cy) in disk_centers.items()
}
shape = next(iter(disk_shapes.values()))
for index, part in enumerate(list(disk_shapes.values())[1:]):
    shape = shape.union(part, name=f"disk_union_{index}")

film = study.geometry(shape, name="vortex_array", object_id="vortex_array")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.01
film.m = fm.texture.uniform(0.0, 0.0, 1.0)
for key, (cx, cy) in disk_centers.items():
    i, j = (int(v) for v in key.split("_")[1:])
    polarity = 1 if (i + j) % 2 == 0 else -1
    region = film.add_region(key, disk_shapes[key], region_id=key, priority=10)
    region.texture = (
        fm.texture.vortex(circulation=1, core_polarity=polarity, core_radius=5.0e-9)
        .with_mapping(space="world", projection="object_local").translate(cx, cy, 0.0)
    )

study.field_drives.add(
    fm.RegionalFieldDrive(
        id="inplane_kick_pulse", name="In-plane gyration excitation pulse",
        target=fm.FieldTarget.object("vortex_array"), amplitude_B_T=8.0e-3,
        direction=(1.0, 0.0, 0.0), spatial_profile=fm.UniformFieldProfile(),
        waveform=fm.Constant(), time_origin="stage_local",
        activation=fm.DriveActivation.stage_ids(["kick"]),
    )
)

''')
        text = replace_once(text,
            '"pitch_m": PITCH_M,\n        "disk_radius_m": DISK_RADIUS_M,\n        "disks": disk_manifest,',
            '"pitch_m": PITCH_M,\n        "disk_radius_m": DISK_RADIUS_M,\n        "disk_centers": disk_centers,')
        text = replace_once(text,
            'config=TextureMonitorConfig(texture_family="vortex", max_cores=1)',
            'config=TextureMonitorConfig(texture_family="vortex", max_cores=4)')
    # Replace the template description with the scope of this shorter experiment.
    doc_end = text.index(chr(34) * 3, 3) + 3
    descriptions = {
        "skyrmion_lattice_smoke": "Short periodic hexagonal lattice smoke experiment.",
        "skyrmion_lattice_defect_smoke": "Periodic hexagonal lattice with a locally suppressed central site.",
        "vortex_array_smoke": "Short four-disk vortex-array smoke experiment on one FDM magnet.",
        "vortex_array_multimagnet_control": "Optional multiple-magnet control, unsupported by single-grid FDM.",
        "pbc_crossing_smoke": "Short periodic-seam skyrmion smoke experiment.",
        "pbc_crossing_long": "Extended periodic-seam skyrmion crossing attempt.",
    }
    text = (chr(34) * 3 + descriptions[label]
            + " Inspect the settling stage before interpreting motion or order."
            + chr(34) * 3 + text[doc_end:])
    text = text.replace("import os\n", "")
    text += "\n# Hold the solve until live subscriptions are ready.\nstudy.interactive(True)\nstudy.wait_for_solve(True)\n"
    if spec["family"] == "lattice" and lattice_step_fs == 2:
        text = replace_once(text, "fix_dt=1.0e-13", "fix_dt=2.0e-15")
    ast.parse(text, filename=f"{label}.py")
    return text


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path)
    parser.add_argument("--results-dir", type=Path,
                        help="Absolute result root visible to the solver and API")
    parser.add_argument("--include-multimagnet-control", action="store_true",
                        help="Also generate the multi-magnet control, which single-grid FDM cannot execute")
    parser.add_argument("--lattice-step-fs", type=int, choices=(2, 100), default=100,
                        help="Lattice RK4 step in fs. Use 2 for the recorded live/replay comparison.")
    parser.add_argument("--include-lattice-defect", action="store_true",
                        help="Also generate the single-vacancy hexagonal lattice")
    parser.add_argument("--include-pbc-long", action="store_true",
                        help="Also generate the 512 ps periodic crossing attempt")
    parser.add_argument("--only", action="append", choices=CASES, metavar="CASE",
                        help="Generate only this case; repeat to select multiple cases")
    args = parser.parse_args()
    if args.only and (args.include_multimagnet_control or args.include_lattice_defect or args.include_pbc_long):
        parser.error("--only cannot be combined with --include-* flags")
    directory = args.output_dir.expanduser().absolute()
    results_dir = args.results_dir.expanduser() if args.results_dir is not None else None
    if (".." in directory.parts or
            (results_dir is not None and (not results_dir.is_absolute() or ".." in results_dir.parts))):
        parser.error("Result directory must be absolute and paths must not contain '..'")
    directory.mkdir(parents=True, exist_ok=True)
    enabled = {"lattice_defect": args.include_lattice_defect, "pbc_long": args.include_pbc_long}
    selected = {
        label: case for label, case in CASES.items()
        if not case.get("optional")
        or (case["optional"] is True and args.include_multimagnet_control)
        or enabled.get(case["optional"], False)
    }
    if args.only:
        selected = {label: CASES[label] for label in dict.fromkeys(args.only)}
    outputs = {directory / f"{label}.py": render(label, results_dir, lattice_step_fs=args.lattice_step_fs)
               for label in selected}
    manifest_name = "magnetic_array_smoke_selected.json" if args.only else "magnetic_array_smoke.json"
    outputs[directory / manifest_name] = json.dumps({
        "schema": "fullmag.magnetic_array_smoke.v1", "cases": selected,
        "lattice_step_fs": args.lattice_step_fs,
        "live_period_s": LIVE_PERIOD_S, "field_period_s": FIELD_PERIOD_S,
        "run_duration_s": RUN_DURATION_S,
        "results_dir": str(results_dir) if results_dir is not None else None,
        "qualification": "Short smoke runs do not establish equilibrium or a seam crossing.",
    }, indent=2, allow_nan=False) + "\n"
    result_paths = [(results_dir / f"{label}.zarr") if results_dir is not None
                    else (directory / f"{label}.zarr") for label in selected]
    if any(p.exists() for p in [*outputs, *result_paths]):
        parser.error("A script, manifest, or result directory already exists")
    for path, content in outputs.items():
        with path.open("x", encoding="utf-8") as handle:
            handle.write(content)
        print(path)


if __name__ == "__main__":
    main()
