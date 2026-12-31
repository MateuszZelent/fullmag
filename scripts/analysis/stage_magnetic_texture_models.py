#!/usr/bin/env python3
"""Stage only verified standalone magnetic qualification scripts for DEV capture."""
from __future__ import annotations

import argparse
import ast
import hashlib
import json
from pathlib import Path, PurePosixPath

from prepare_magnetic_waveguide_dispersion import render as render_dispersion
from prepare_magnetic_waveguide_smoke import (
    CASES, EXTRA_CASES, render as render_wave, validate_recipe, verify_dispersion_evidence,
)

DISPERSION = ("dispersion_pulse", "dispersion_baseline")
OUTPUT_ROOT = PurePosixPath("/opt/fullmag/script-output")


def validate_standalone(content: str, expected_output: PurePosixPath) -> None:
    """Check imports and explicit output without executing the model."""
    tree = ast.parse(content)
    storage = []
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            if any(alias.name not in ("fullmag", "os") for alias in node.names):
                raise ValueError("Model imports a non-standalone module")
        if isinstance(node, ast.ImportFrom):
            if node.level or node.module not in ("__future__", "fullmag.model.texture_monitor"):
                raise ValueError("Model imports a local or unsupported module")
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute):
            if isinstance(node.func.value, ast.Name) and node.func.value.id == "study" and node.func.attr == "storage":
                storage.append(node)
    if len(storage) != 1 or storage[0].args:
        raise ValueError("Model must explicitly declare one study.storage")
    keywords = {}
    for kw in storage[0].keywords:
        if kw.arg is None or kw.arg in keywords:
            raise ValueError("Storage arguments must be explicit")
        keywords[kw.arg] = ast.literal_eval(kw.value)
    if keywords != {"output_dir": str(expected_output), "data_format": "zarr", "existing_output": "error"}:
        raise ValueError("Model must preserve its explicit Zarr output and error-on-existing policy")


def stage_models(*, repo_root: Path, models_dir: Path, launch_dir: Path, results_dir: PurePosixPath,
                 device: str, kind: str, labels: list[str], dry_run: bool = False, recipe=None,
                 templates_dir: Path | None = None) -> list[dict]:
    """Copy only exact generated scripts, leaving all source and result trees untouched."""
    if recipe is not None:
        if kind != "waves":
            raise ValueError("A qualification recipe applies only to waves")
        recipe = validate_recipe(recipe)
    if device not in ("cpu", "gpu") or kind not in ("waves", "dispersion"):
        raise ValueError("Invalid device or model kind")
    if (not results_dir.is_absolute() or ".." in results_dir.parts
            or not results_dir.is_relative_to(OUTPUT_ROOT) or results_dir == OUTPUT_ROOT):
        raise ValueError("Results must be a named directory under /opt/fullmag/script-output")
    allowed = set(CASES) | set(EXTRA_CASES) if kind == "waves" else set(DISPERSION)
    if not labels or len(set(labels)) != len(labels) or not set(labels) <= allowed:
        raise ValueError("Labels must be unique generated model names for the selected kind")
    if launch_dir.is_symlink() or (launch_dir.exists() and not launch_dir.is_dir()):
        raise ValueError("Launch root must be a directory, not a symlink")
    if any(part.endswith(".zarr") for part in launch_dir.parts):
        raise ValueError("Launch directories must be outside Zarr stores")
    wave_template = (repo_root / "examples/magnetic_textures/waveguide_controls.py").read_text(encoding="utf-8")
    if templates_dir is not None and kind != "dispersion":
        raise ValueError("Calibration templates are used only for dispersion models")
    templates = templates_dir or repo_root / "examples/magnetic_textures/qualification/waves"
    pending, records = [], []
    for label in labels:
        source = models_dir / (label + ".py")
        destination = launch_dir / label / (label + ".py")
        if source.is_symlink() or not source.is_file():
            raise ValueError(f"{label}: expected a regular source script")
        if destination.parent.exists() or destination.parent.is_symlink():
            raise FileExistsError(f"Launch directory already exists: {destination.parent}")
        content = source.read_bytes()
        expected = (render_wave(wave_template, label, Path(str(results_dir)), device, recipe) if kind == "waves"
                    else render_dispersion(templates, label, Path(str(results_dir)), device))
        if content != expected.encode("utf-8"):
            raise ValueError(f"{label}: source differs from the current generated qualification model")
        output = results_dir / (label + ".zarr")
        validate_standalone(content.decode("utf-8"), output)
        pending.append((destination, content))
        records.append({"label": label, "source": str(source), "launch": str(destination),
                        "results": str(output), "source_sha256": hashlib.sha256(content).hexdigest()})
    if not dry_run:
        launch_dir.mkdir(parents=True, exist_ok=True)
        for destination, content in pending:
            destination.parent.mkdir(exist_ok=False)
            with destination.open("xb") as handle:
                handle.write(content)
    return records


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path, required=True)
    parser.add_argument("--models-dir", type=Path, required=True, help="Directory with generated <label>.py files")
    parser.add_argument("--launch-dir", type=Path, required=True, help="New per-model subdirectories are created here")
    parser.add_argument("--results-dir", type=PurePosixPath, required=True, help="Original solver-visible results root")
    parser.add_argument("--device", choices=("cpu", "gpu"), required=True)
    parser.add_argument("--kind", choices=("waves", "dispersion"), required=True)
    parser.add_argument("--labels", nargs="+", required=True)
    parser.add_argument("--recipe", type=Path, help="Frozen qualification recipe for a non-default wave series")
    parser.add_argument("--dispersion-evidence", type=Path, help="Exact report bound to the recipe")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--templates-dir", type=Path, help="W0/W1 models used to generate this calibration")
    args = parser.parse_args()
    if bool(args.recipe) != bool(args.dispersion_evidence):
        parser.error("--recipe and --dispersion-evidence must be supplied together")
    recipe = validate_recipe(json.loads(args.recipe.read_text())) if args.recipe else None
    if recipe is not None:
        verify_dispersion_evidence(recipe, args.dispersion_evidence)
    records = stage_models(repo_root=args.repo_root, models_dir=args.models_dir, launch_dir=args.launch_dir,
                           results_dir=args.results_dir, device=args.device, kind=args.kind, labels=args.labels,
                           dry_run=args.dry_run, recipe=recipe, templates_dir=args.templates_dir)
    print(json.dumps({"dry_run": args.dry_run, "models": records}, indent=2))


if __name__ == "__main__":
    main()
