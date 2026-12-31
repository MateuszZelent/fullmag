#!/usr/bin/env python3
"""Prepare independent negative-x pulse and baseline scripts without running them."""
import argparse
import ast
import hashlib
from pathlib import Path, PurePosixPath

from prepare_magnetic_waveguide_dispersion import render as render_forward
from stage_magnetic_texture_models import validate_standalone

LABELS = ("dispersion_reverse_pulse", "dispersion_reverse_baseline")


def render_reverse(templates_dir: Path, label: str, results: Path, device: str) -> str:
    if label not in LABELS:
        raise ValueError("Invalid reverse dispersion label")
    original = "dispersion_pulse" if label == LABELS[0] else "dispersion_baseline"
    source = render_forward(templates_dir, original, results, device)

    def once(old, new):
        nonlocal source
        if source.count(old) != 1:
            raise ValueError(f"Forward template changed at {old!r}")
        source = source.replace(old, new, 1)

    once(f"LABEL = {original!r}", f"LABEL = {label!r}")
    once(str(results / (original + ".zarr")), str(results / (label + ".zarr")))
    once("SOURCE_SIGN = -1.0", "SOURCE_SIGN = 1.0")
    once('"upstream_probes_s_m": [-150.0e-9, -120.0e-9, -90.0e-9],\n'
         '        "downstream_probes_s_m": [90.0e-9, 120.0e-9, 150.0e-9],',
         '"upstream_probes_s_m": [90.0e-9, 120.0e-9, 150.0e-9],\n'
         '        "downstream_probes_s_m": [-150.0e-9, -120.0e-9, -90.0e-9],')
    once('"pulse_cutoff_hz": 120.0e9 if HAS_WAVE else 0.0,',
         '"pulse_cutoff_hz": 120.0e9 if HAS_WAVE else 0.0,\n        "dispersion_direction": "negative_x",')
    ast.parse(source, filename=label + ".py")
    validate_standalone(source, PurePosixPath(str(results)) / (label + ".zarr"))
    return source


def prepare(templates_dir: Path, output_dir: Path, launch_dir: Path | None, results: Path, device: str):
    """Write scripts exclusively. The launch tree contains no Zarr or helper files."""
    root = PurePosixPath(str(results))
    if (not root.is_absolute() or ".." in root.parts or
            not root.is_relative_to(PurePosixPath("/opt/fullmag/script-output"))
            or root == PurePosixPath("/opt/fullmag/script-output")):
        raise ValueError("Results must be a named directory under /opt/fullmag/script-output")
    if launch_dir is not None and (launch_dir.is_symlink() or any(p.endswith(".zarr") for p in launch_dir.parts)):
        raise ValueError("Launch root must be outside Zarr and cannot be a symlink")
    models = [(label, render_reverse(templates_dir, label, results, device)) for label in LABELS]
    for label, _ in models:
        if (output_dir / (label + ".py")).exists() or (launch_dir is not None and
            ((launch_dir / label).exists() or (launch_dir / label).is_symlink())):
            raise FileExistsError(f"Model or launch directory already exists: {label}")
    output_dir.mkdir(parents=True, exist_ok=True)
    records = []
    for label, content in models:
        model = output_dir / (label + ".py")
        with model.open("x", encoding="utf-8") as handle:
            handle.write(content)
        launch = None
        if launch_dir is not None:
            launch = launch_dir / label / (label + ".py")
            launch.parent.mkdir(parents=True, exist_ok=False)
            with launch.open("x", encoding="utf-8") as handle:
                handle.write(content)
        records.append({"label": label, "model": str(model), "launch": str(launch) if launch else None,
                        "sha256": hashlib.sha256(content.encode()).hexdigest()})
    return records


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--repo-root", type=Path)
    source.add_argument("--templates-dir", type=Path)
    parser.add_argument("--output-dir", type=Path, required=True, help="Directory holding the authored models")
    parser.add_argument("--launch-dir", type=Path, help="Optional isolated per-model DEV capture directories")
    parser.add_argument("--results-dir", type=Path, required=True, help="Solver-visible original result root")
    parser.add_argument("--device", choices=("cpu", "gpu"), required=True)
    args = parser.parse_args()
    templates = args.templates_dir or args.repo_root / "examples/magnetic_textures/qualification/waves"
    for record in prepare(templates, args.output_dir, args.launch_dir, args.results_dir, args.device):
        print(record)


if __name__ == "__main__":
    main()
