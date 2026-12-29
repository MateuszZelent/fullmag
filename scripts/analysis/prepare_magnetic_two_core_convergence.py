#!/usr/bin/env python3
"""Prepare four strict CPU FDM two-core runs. This script never starts a solver."""
from __future__ import annotations

import argparse
import ast
import hashlib
import json
import math
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
TEMPLATE = ROOT / "examples/magnetic_textures/qualification/two_cores_cpu_live.py"
SCHEMA = "fullmag.magnetic_two_core_solver_series.v1"
SAMPLE_S = 2e-12
STAGE = "drive_opposing"
OBJECT = "nanotrack"
# Spatial lanes share the smaller timestep. The fourth lane isolates time error.
CASES = {
    "h4_dt025": (4e-9, 0.025e-12),
    "h2_dt025": (2e-9, 0.025e-12),
    "h1_dt025": (1e-9, 0.025e-12),
    "h2_dt050": (2e-9, 0.050e-12),
}
MU0 = 4e-7 * math.pi
AEX = 15e-12
MS = 580e3
ALPHA = 0.10
GAMMA = 221_100.0  # m/(A s), matching the source model


def exchange_rk4_bound(h: float, dt: float) -> dict:
    """Exchange-only spectral bound for an XY grid with one Z cell."""
    if not all(math.isfinite(x) and x > 0 for x in (h, dt)):
        raise ValueError("Cell size and timestep must be positive finite SI values")
    lam = 8.0 / h**2  # 4/hx² + 4/hy²; one cell through the thickness
    omega = GAMMA * (2 * AEX / (MU0 * MS)) * lam / (1 + ALPHA**2)
    z = complex(-ALPHA, 1) * omega * dt
    amplification = abs(1 + z + z**2 / 2 + z**3 / 6 + z**4 / 24)
    return {"lambda_bound_m_minus_2": lam, "abs_dt_eigenvalue": abs(z),
            "rk4_amplification_at_bound": amplification,
            "exchange_bound_passed": abs(z) < 0.8 * 2 * math.sqrt(2) and amplification <= 1,
            "scope": "exchange-only linearized estimate; other fields and boundaries require runtime checks"}


def validate_cases(duration_s: float) -> None:
    if duration_s not in (20e-12, 40e-12):
        raise ValueError("Choose 20 or 40 ps")
    for h, dt in CASES.values():
        for extent in (160e-9, 80e-9):
            if not math.isclose(round(extent / h) * h, extent, rel_tol=1e-12):
                raise ValueError("Cell size must divide the physical domain")
        for interval in (SAMPLE_S, duration_s):
            if not math.isclose(round(interval / dt) * dt, interval, rel_tol=1e-12):
                raise ValueError("Sampling and duration must be integer multiples of dt")
        if not exchange_rk4_bound(h, dt)["exchange_bound_passed"]:
            raise ValueError("Exchange-only RK4 stability estimate failed")


def replace_once(text: str, old: str, new: str) -> str:
    if text.count(old) != 1:
        raise ValueError(f"Source template changed at {old!r}")
    return text.replace(old, new, 1)


def render(case: str, duration_s: float = 20e-12, results_dir: Path | None = None,
           *, template: str | None = None) -> str:
    validate_cases(duration_s)
    h, dt = CASES[case]
    text = TEMPLATE.read_text(encoding="utf-8") if template is None else template
    # The stability estimate is valid only for the material and integrator below.
    for declaration in (
        "LENGTH_M = 160.0e-9", "WIDTH_M = 80.0e-9", "THICKNESS_M = 2.0e-9",
        "track.Ms = 580.0e3", "track.Aex = 15.0e-12", "track.alpha = 0.10",
        'integrator="rk4"', "gamma=221_100.0",
    ):
        if text.count(declaration) != 1:
            raise ValueError(f"Source material or solver changed at {declaration!r}")
    text = text[text.index("from __future__ import annotations"):]
    text = '"""Short two-core solver refinement run. No convergence is assumed."""\n' + text
    text = replace_once(text, "import fullmag as fm\n", "from pathlib import Path\n\nimport fullmag as fm\n")
    text = replace_once(text, "study.interactive(True)\nstudy.wait_for_solve(True)\n", "")
    text = replace_once(text, 'study = fm.study("magnetic_textures_two_cores_cpu_live")',
                        f'study = fm.study("magnetic_two_core_{case}")')
    storage_lines = re.findall(r"^study\.storage\(.*\)$", text, re.M)
    if len(storage_lines) != 1:
        raise ValueError("Expected one storage declaration")
    output = (repr(str(results_dir / f"{case}.zarr")) if results_dir is not None
              else 'str(Path(__file__).resolve().with_suffix(".zarr"))')
    text = replace_once(text, storage_lines[0],
                        f'study.storage(output_dir={output}, data_format="zarr", existing_output="error")')
    text = replace_once(text, "CELL_M = (2.0e-9, 2.0e-9, 2.0e-9)", f"CELL_M = ({h!r}, {h!r}, 2.0e-9)")
    text = replace_once(text, "RUN_DURATION_S = 3200 * 1.0e-13", f"RUN_DURATION_S = {duration_s!r}")
    text = replace_once(text, "SAMPLE_PERIOD_S = 200 * 1.0e-13", f"SAMPLE_PERIOD_S = {SAMPLE_S!r}")
    text = replace_once(text, "fix_dt=1.0e-13", f"fix_dt={dt!r}")
    text = replace_once(text, '"scenario": "two_cores",',
                        f'"scenario": "two_cores",\n        "convergence_case": {case!r},')
    text = replace_once(text, 'monitor_id="two-cores-cpu-live-textures"',
                        f'monitor_id="two-cores-convergence-{case}"')
    text = replace_once(text, 'name="two_cores_cpu_live_textures"',
                        f'name="two_cores_convergence_{case}"')
    ast.parse(text, filename=f"{case}.py")
    return text


def prepare(directory: Path, duration_s: float = 20e-12, results_dir: Path | None = None) -> dict:
    validate_cases(duration_s)
    directory = directory.resolve()
    sources = {case: render(case, duration_s, results_dir) for case in CASES}
    files = [directory / f"{case}.py" for case in CASES] + [directory / "series.json"]
    if any(p.exists() or p.is_symlink() for p in files):
        raise FileExistsError("Use a new directory or remove the previous series explicitly")
    directory.mkdir(parents=True, exist_ok=True)
    manifest = {"schema": SCHEMA, "stage_id": STAGE, "object_id": OBJECT,
                "duration_s": duration_s, "sample_period_s": SAMPLE_S,
                "cases": {}, "notes": [
                    "No solver was started by this generator.",
                    "Region masks are rerasterized at each cell size; compare their physical overlap.",
                    "Exchange-only RK4 bound excludes demagnetization, DMI and anisotropy.",
                    "Wall time depends on CPU and FFT planning; the fine grid dominates cost.",
                ]}
    for case, (h, dt) in CASES.items():
        text = sources[case]
        manifest["cases"][case] = {
            "script": f"{case}.py", "sha256": hashlib.sha256(text.encode()).hexdigest(),
            "cell_m": [h, h, 2e-9], "dt_s": dt,
            "steps": round(duration_s / dt), "exchange_rk4": exchange_rk4_bound(h, dt),
            "cell_steps": round(160e-9 / h) * round(80e-9 / h) * round(duration_s / dt),
            "result": str(results_dir / f"{case}.zarr") if results_dir else f"{case}.zarr",
        }
    for case, text in sources.items():
        with (directory / f"{case}.py").open("x", encoding="utf-8", newline="\n") as out:
            out.write(text)
    with (directory / "series.json").open("x", encoding="utf-8") as out:
        json.dump(manifest, out, indent=2, allow_nan=False)
        out.write("\n")
    return manifest


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path, help="Directory for generated scripts and series.json")
    parser.add_argument("--results-dir", type=Path, help="Optional solver-visible output directory")
    parser.add_argument("--duration-ps", type=int, choices=(20, 40), default=20)
    args = parser.parse_args()
    manifest = prepare(args.output_dir, args.duration_ps * 1e-12, args.results_dir)
    print(json.dumps(manifest, indent=2, allow_nan=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
