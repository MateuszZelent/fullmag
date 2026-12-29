"""Prepare small, independent FDM waveguide controls without running a solver.

The generated models are short plumbing experiments. Their relaxation,
dispersion and steady-state qualifications must be checked from actual runs.
"""

from __future__ import annotations

import argparse
import ast
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
TEMPLATE = ROOT / "examples/magnetic_textures/waveguide_controls.py"
CASES = {
    "w0": ("W0", False), "w1": ("W1", False), "w1_trap": ("W1", True),
    "w2": ("W2", False), "w3": ("W3", True), "w4": ("W4", False), "w5": ("W5", False),
}
EXTRA_CASES = {"w1_reverse": ("W1", False)}


def replace_once(text: str, old: str, new: str) -> str:
    if text.count(old) != 1:
        raise ValueError(f"Waveguide template changed at {old!r}")
    return text.replace(old, new, 1)


def render(template: str, label: str, output_root: Path, device: str = "cpu") -> str:
    if device not in ("cpu", "gpu"):
        raise ValueError("Device must be cpu or gpu")
    case, trap = (CASES | EXTRA_CASES)[label]
    start = template.index("VALID_CASES =")
    end = template.index("study = fm.study(")
    settings = f"""CASE = {case!r}
LABEL = {label!r}
HAS_SKYRMION = CASE in ("W2", "W3", "W4", "W5")
HAS_WAVE = CASE in ("W1", "W3", "W4", "W5")
HAS_PINNING_TRAP = {trap!r}
SOURCE_SIGN = {1.0 if label in ("w5", "w1_reverse") else -1.0}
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
    text = replace_once(text, 'study.device(os.environ.get("FULLMAG_DEVICE", "auto"), precision="double")',
                        f'study.device("{device}", precision="double")')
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
    if label in ("w5", "w1_reverse"):
        text = replace_once(text,
                            '"upstream_probes_s_m": [-150.0e-9, -120.0e-9, -90.0e-9]',
                            '"upstream_probes_s_m": [90.0e-9, 120.0e-9, 150.0e-9]')
        text = replace_once(text,
                            '"downstream_probes_s_m": [90.0e-9, 120.0e-9, 150.0e-9]',
                            '"downstream_probes_s_m": [-150.0e-9, -120.0e-9, -90.0e-9]')
    ast.parse(text, filename=f"{label}.py")
    return text


def read_activation(directory: Path, label: str) -> dict:
    """Read the terminal DEV activation record for exactly one model."""
    record = json.loads((directory / f"{label}.json").read_text(encoding="utf-8"))
    if (record.get("schema") != "fullmag.docker-dev-run-script.v1"
            or record.get("status") != "completed" or record.get("outcome") != "completed"
            or record.get("state", "terminal") != "terminal"
            or record.get("exit_code", 0) != 0):
        raise ValueError(f"{label}: activation was not terminal and successful")
    if (not isinstance(record.get("source_sha256"), str)
            or not re.fullmatch(r"[0-9a-f]{64}", record["source_sha256"])
            or not isinstance(record.get("run_id"), str)
            or not re.fullmatch(r"run-live-[0-9a-f]{64}", record["run_id"])
            or not isinstance(record.get("attempt"), str)
            or not re.fullmatch(r"[0-9a-f]{32}", record["attempt"])
            or not isinstance(record.get("request_id"), str) or not record["request_id"]
            or not isinstance(record.get("session_id"), str) or not record["session_id"]):
        raise ValueError(f"{label}: invalid terminal activation identity")
    return record


def resolve_run(store: Path, activation: dict) -> Path:
    """Select a completed propagation store only within the attested run."""
    run_id = activation["run_id"]
    run_root = store / run_id
    if not run_root.is_dir():
        raise FileNotFoundError(f"Missing activated run: {run_root}")
    matches = []
    for attempt in sorted(run_root.glob("*-attempt-*")):
        index = re.fullmatch(r"[A-Za-z0-9_-]+-attempt-([1-9][0-9]*)", attempt.name)
        if not index or not (attempt / "main.zarr").is_dir():
            continue
        paths = [attempt / name for name in ("run.json", "fullmag-run.json", "output-storage.json")]
        if not all(path.is_file() for path in paths):
            continue
        run, fullmag, storage = [json.loads(path.read_text(encoding="utf-8")) for path in paths]
        resolved = run.get("resolved_output_storage") or {}
        saved = storage.get("resolved") or {}
        expected_run = f"{run_id}-{index.group(1)}"
        if (resolved.get("run_id") != expected_run or saved.get("run_id") != expected_run
                or fullmag.get("run_id") != expected_run or fullmag.get("status") != "completed"
                or storage.get("state") != "succeeded"
                or resolved.get("output_dir") != saved.get("output_dir")):
            continue
        output_path = Path(saved.get("output_dir", ""))
        if not output_path.is_absolute() or tuple(output_path.parts[-3:]) != (store.name, run_id, attempt.name):
            continue
        main = attempt / "main.zarr"
        manifests = list((main / "stages").glob("stage_*_propagate/manifest.json"))
        if len(manifests) != 1:
            continue
        stage = json.loads(manifests[0].read_text(encoding="utf-8"))
        if (stage.get("stage_id") == "propagate" and stage.get("complete") is True
                and isinstance(stage.get("field_sample_count"), int) and stage["field_sample_count"] >= 3):
            matches.append(main)
    if len(matches) != 1:
        raise ValueError(f"Expected one completed propagation store for {run_id}, found {matches}")
    return matches[0]


def source_for(root: Path, label: str, resolve: bool, activation_dir: Path | None = None) -> dict:
    store = root / (label + ".zarr")
    if not resolve:
        # Managed runtime and the Python CLI can use different store layouts.
        # Resolve the actual stores after the runs before submitting.
        return {"kind": "artifact_path", "path": str(store / "stage_02_flat_run.zarr")}
    if not store.is_dir():
        raise FileNotFoundError(f"Missing completed result store: {store}")
    if activation_dir is not None:
        activation = read_activation(activation_dir, label)
        return {"kind": "artifact_path", "path": str(resolve_run(store, activation)), "stage_id": "propagate"}
    if any(store.glob("run-live-*")):
        raise ValueError(f"{label}: --activation-dir is required for managed runs")
    if (store / "stages").is_dir():
        return {"kind": "artifact_path", "path": str(store), "stage_id": "propagate"}
    nested = store / "main.zarr"
    if (nested / "stages").is_dir():
        return {"kind": "artifact_path", "path": str(nested), "stage_id": "propagate"}
    matches = sorted(store.glob("stage_*_flat_run.zarr"))
    if len(matches) != 1:
        raise ValueError(f"Expected exactly one propagation store in {store}, found {matches}")
    return {"kind": "artifact_path", "path": str(matches[0])}


def requests(root: Path, resolve: bool, *, local_root: Path | None = None,
             activation_dir: Path | None = None, incident_controls: bool = False) -> dict:
    # s is measured from the left edge, x = s - 400 nm.
    probes = {"left_s_m": [250e-9, 280e-9, 310e-9], "right_s_m": [490e-9, 520e-9, 550e-9],
              "transverse_samples": 40, "equilibrium_frame_index": 0, "reference_equilibrium_frame_index": 0,
              "component": "x", "full_grid_is_waveguide": True}
    guide = {"kind": "straight", "origin_m": [-400e-9, 0], "direction": [1, 0],
             "length_m": 800e-9, "width_m": 160e-9}

    def selected_source(name: str) -> dict:
        local = local_root or root
        selected = source_for(local, name, resolve, activation_dir)
        relative = Path(selected["path"]).relative_to(local)
        return {**selected, "path": str(root / relative)}

    def pair(src: str, ref: str, source_case: str, reference_case: str, trap: bool) -> dict:
        return {"operation": "waveguide", "object_id": "waveguide", "analysis_device": "cpu",
                "source": selected_source(src), "reference_source": selected_source(ref),
                "support": {"plane": "xy", "slice_mode": "midplane"},
                "parameters": {"waveguide": guide,
                               "protocol": {"source_case": source_case, "reference_case": reference_case,
                                            "reference_has_matching_pinning_trap": trap},
                               "waveguide_probes": dict(probes)}}

    result = {
        "notes": [
            "Submit each request separately to POST /v2/analysis/textures/jobs.",
            "W1_trap has the same trap as W3. W1 and W0 have no trap.",
            "Verify frame 0 is an appropriate equilibrium and inspect track continuity before interpretation.",
            "Scattering requires independently calibrated dispersion and flux. None is assumed here.",
            "These short runs do not establish steady state, force attribution or scientific convergence.",
        ],
        "requests": {
            "w1_vs_w0": pair("w1", "w0", "W1", "W0", False),
            "w5_vs_w2": pair("w5", "w2", "W5", "W2", False),
            "w3_vs_w1_trap": pair("w3", "w1_trap", "W3", "W1_trap", True),
            "w4_vs_w2": pair("w4", "w2", "W4", "W2", False),
        },
    }
    if incident_controls:
        for key, direction, incident_label in (("w4_vs_w2", 1, "w1"), ("w5_vs_w2", -1, "w1_reverse")):
            params = result["requests"][key]["parameters"]
            params["protocol"]["incident_drive_direction"] = direction
            params["incident_sources"] = {"W1": selected_source(incident_label), "W0": selected_source("w0")}
            params["waveguide_probes"]["incident_equilibrium_frame_index"] = 0
            params["waveguide_probes"]["incident_baseline_equilibrium_frame_index"] = 0
    return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path, help="Directory for generated scripts and requests")
    parser.add_argument("--results-dir", required=True, type=Path, help="Absolute result root visible to the solver and API")
    parser.add_argument("--device", choices=("cpu", "gpu"), default="cpu",
                        help="Explicit solver device in the generated scripts")
    parser.add_argument("--only", choices=tuple(EXTRA_CASES), help="Generate only an additional standalone model")
    parser.add_argument("--with-incident-controls", action="store_true", help="Resolve W1/W0 controls, including reversed W1")
    parser.add_argument("--resolve-results", action="store_true", help="Write requests using existing stores without generating scripts")
    parser.add_argument("--local-results-dir", type=Path,
                        help="Host directory corresponding to --results-dir when resolving actual results")
    parser.add_argument("--activation-dir", type=Path,
                        help="Terminal DEV activation JSON files named <label>.json")
    args = parser.parse_args()
    if args.only and (args.resolve_results or args.with_incident_controls):
        parser.error("--only cannot be combined with request resolution")
    if args.with_incident_controls and not args.resolve_results:
        parser.error("--with-incident-controls requires --resolve-results")
    if (args.local_results_dir or args.activation_dir) and not args.resolve_results:
        parser.error("--local-results-dir and --activation-dir require --resolve-results")
    output_dir = args.output_dir.expanduser().absolute()
    results_dir = args.results_dir.expanduser().absolute()
    if ".." in output_dir.parts or ".." in results_dir.parts:
        parser.error("Paths must not contain '..'")
    output_dir.mkdir(parents=True, exist_ok=True)
    files = {}
    if not args.resolve_results:
        template = TEMPLATE.read_text(encoding="utf-8")
        files.update({output_dir / f"{label}.py": render(template, label, results_dir, args.device)
                      for label in ((args.only,) if args.only else CASES)})
    if not args.only:
        request_file = output_dir / ("analysis-requests.resolved.json" if args.resolve_results else "analysis-requests.json")
        files[request_file] = json.dumps(requests(results_dir, args.resolve_results, local_root=args.local_results_dir,
            activation_dir=args.activation_dir, incident_controls=args.with_incident_controls), indent=2, allow_nan=False) + "\n"
    if any(path.exists() for path in files):
        parser.error("An output file already exists. Choose a new output directory.")
    for path, content in files.items():
        with path.open("x", encoding="utf-8") as handle:
            handle.write(content)
        print(path)


if __name__ == "__main__":
    main()
