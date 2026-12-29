"""Prepare small, independent FDM waveguide controls without running a solver.

The generated models are short plumbing experiments. Their relaxation,
dispersion and steady-state qualifications must be checked from actual runs.
"""

from __future__ import annotations

import argparse
import ast
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TEMPLATE = ROOT / "examples/magnetic_textures/waveguide_controls.py"
CASES = {"w1_trap": ("W1", True), "w2": ("W2", False), "w3": ("W3", True), "w4": ("W4", False)}


def replace_once(text: str, old: str, new: str) -> str:
    if text.count(old) != 1:
        raise ValueError(f"Waveguide template changed at {old!r}")
    return text.replace(old, new, 1)


def render(template: str, label: str, output_root: Path) -> str:
    case, trap = CASES[label]
    start = template.index("VALID_CASES =")
    end = template.index("study = fm.study(")
    settings = f"""CASE = {case!r}
LABEL = {label!r}
HAS_SKYRMION = CASE in ("W2", "W3", "W4", "W5")
HAS_WAVE = CASE in ("W1", "W3", "W4", "W5")
HAS_PINNING_TRAP = {trap!r}
SOURCE_SIGN = -1.0
DRIVE_FREQ_HZ = 18.0e9
DRIVE_AMP_T = 1.5e-3
PROPAGATE_UNTIL_S = 0.4e-9
PROBE_SAMPLE_DT_S = 2.0e-12
LENGTH_M = 800.0e-9
WIDTH_M = 160.0e-9
THICKNESS_M = 2.0e-9
ABSORBER_M = 120.0e-9
CELL_M = (4.0e-9, 4.0e-9, 2.0e-9)

"""
    text = template[:start] + settings + template[end:]
    text = replace_once(text, 'study = fm.study(f"magnetic_textures_waveguide_{CASE.lower()}")',
                        'study = fm.study(f"magnetic_textures_waveguide_smoke_{LABEL}")\n'
                        + f'study.storage(output_dir={str(output_root / (label + ".zarr"))!r}, '
                        + 'data_format="zarr", existing_output="error")')
    text = replace_once(text, 'os.environ.get("FULLMAG_DEVICE", "auto")',
                        'os.environ.get("FULLMAG_DEVICE", "cpu")')
    text = replace_once(text, 'SOURCE_SIGN * 420.0e-9', 'SOURCE_SIGN * 210.0e-9')
    text = replace_once(text, '[-260.0e-9, -220.0e-9, -180.0e-9]',
                        '[-150.0e-9, -120.0e-9, -90.0e-9]')
    text = replace_once(text, '[180.0e-9, 220.0e-9, 260.0e-9]',
                        '[90.0e-9, 120.0e-9, 150.0e-9]')
    text = replace_once(text, 'max_steps=50_000', 'max_steps=2_000')
    text = replace_once(text, '"protocol_case": CASE,', '"protocol_case": CASE,\n        "smoke_label": LABEL,')
    doc_end = text.index(chr(34) * 3, 3) + 3
    text = (chr(34) * 3 + f"Small FDM waveguide smoke control {label}. "
            + "Relaxation and scattering are not qualified by this short run."
            + chr(34) * 3 + text[doc_end:])
    ast.parse(text, filename=f"{label}.py")
    return text


def source_for(root: Path, label: str, resolve: bool) -> dict:
    store = root / (label + ".zarr")
    if not resolve:
        # Managed runtime and the Python CLI can use different store layouts.
        # Resolve the actual stores after the runs before submitting.
        return {"kind": "artifact_path", "path": str(store / "stage_02_flat_run.zarr")}
    if not store.is_dir():
        raise FileNotFoundError(f"Missing completed result store: {store}")
    if (store / "stages").is_dir():
        return {"kind": "artifact_path", "path": str(store), "stage_id": "propagate"}
    matches = sorted(store.glob("stage_*_flat_run.zarr"))
    if len(matches) != 1:
        raise ValueError(f"Expected exactly one propagation store in {store}, found {matches}")
    return {"kind": "artifact_path", "path": str(matches[0])}


def requests(root: Path, resolve: bool) -> dict:
    # s is measured from the left edge, x = s - 400 nm.
    probes = {"left_s_m": [250e-9, 280e-9, 310e-9], "right_s_m": [490e-9, 520e-9, 550e-9],
              "transverse_samples": 40, "equilibrium_frame_index": 0, "reference_equilibrium_frame_index": 0,
              "component": "x", "full_grid_is_waveguide": True}
    guide = {"kind": "straight", "origin_m": [-400e-9, 0], "direction": [1, 0],
             "length_m": 800e-9, "width_m": 160e-9}

    def pair(src: str, ref: str, source_case: str, reference_case: str, trap: bool) -> dict:
        return {"operation": "waveguide", "object_id": "waveguide", "analysis_device": "cpu",
                "source": source_for(root, src, resolve), "reference_source": source_for(root, ref, resolve),
                "support": {"plane": "xy", "slice_mode": "midplane"},
                "parameters": {"waveguide": guide,
                               "protocol": {"source_case": source_case, "reference_case": reference_case,
                                            "reference_has_matching_pinning_trap": trap},
                               "waveguide_probes": probes}}

    return {
        "notes": [
            "Submit each request separately to POST /v2/analysis/textures/jobs.",
            "The W1 reference has the same pinning trap as W3.",
            "Verify frame 0 is an appropriate equilibrium and inspect track continuity before interpretation.",
            "Scattering requires independently calibrated dispersion and flux. None is assumed here.",
            "These short runs do not establish steady state, force attribution or scientific convergence.",
        ],
        "requests": {
            "w3_vs_w1_trap": pair("w3", "w1_trap", "W3", "W1_trap", True),
            "w4_vs_w2": pair("w4", "w2", "W4", "W2", False),
        },
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path, help="Directory for generated scripts and requests")
    parser.add_argument("--results-dir", required=True, type=Path, help="Absolute result root visible to the solver and API")
    parser.add_argument("--resolve-results", action="store_true", help="Write requests using existing stores without generating scripts")
    args = parser.parse_args()
    output_dir = args.output_dir.expanduser().absolute()
    results_dir = args.results_dir.expanduser().absolute()
    if ".." in output_dir.parts or ".." in results_dir.parts:
        parser.error("Paths must not contain '..'")
    output_dir.mkdir(parents=True, exist_ok=True)
    files = {}
    if not args.resolve_results:
        template = TEMPLATE.read_text(encoding="utf-8")
        files.update({output_dir / f"{label}.py": render(template, label, results_dir)
                      for label in CASES})
    request_file = output_dir / ("analysis-requests.resolved.json" if args.resolve_results else "analysis-requests.json")
    files[request_file] = json.dumps(requests(results_dir, args.resolve_results), indent=2, allow_nan=False) + "\n"
    if any(path.exists() for path in files):
        parser.error("An output file already exists. Choose a new output directory.")
    for path, content in files.items():
        with path.open("x", encoding="utf-8") as handle:
            handle.write(content)
        print(path)


if __name__ == "__main__":
    main()
