#!/usr/bin/env python3
"""Independence of the torque and energy stops in the FDM CUDA minimizers.

Run inside the managed Docker DEV backend container:

    python3 examples/validation/fdm_gpu_relax_stop_independence.py

Either enabled relaxation criterion completes a stage on its own
(docs/physics/0580-canonical-relaxation-equilibrium-contract.md, section 3.4).
A start that already satisfies the torque tolerance has no representable lower
energy, so the line search cannot take a step. Such a start must converge with
reason ``torque`` whether or not an energy tolerance is also set. The controls
start above the torque tolerance and must never be reported as converged.

The exit status is nonzero when any case ends differently.
"""

from __future__ import annotations

import csv
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from typing import Any

_REPO_PY_SRC = Path(__file__).resolve().parents[2] / "packages/fullmag-py/src"
if _REPO_PY_SRC.is_dir():
    sys.path.insert(0, str(_REPO_PY_SRC))

import fullmag as fm  # noqa: E402

NM = 1.0e-9
# A saturated film leaves a torque near 1e-12 A/m, far below this tolerance.
SATISFIED_TORQUE_APM = 50.0
# A 1e-10 rad tilt leaves a torque above 1e-6 A/m, far above this tolerance.
UNREACHABLE_TORQUE_APM = 1.0e-9
CONTROL_TILT_RAD = 1.0e-10
ENERGY_TOLERANCES_J = (None, 1.0e-20, 1.0e-28)


def find_cli_binary() -> str:
    for candidate in (
        os.environ.get("FULLMAG_BIN"),
        "/opt/fullmag/package/bin/fullmag-bin",
        shutil.which("fullmag-bin"),
    ):
        if candidate and Path(candidate).is_file():
            return str(candidate)
    raise RuntimeError("fullmag-bin not found; run inside the Docker DEV backend container")


def in_plane(angle: float) -> tuple[float, float, float]:
    return math.cos(angle), math.sin(angle), 0.0


def add_relax(
    study: Any, algorithm: str, torque_apm: float, energy_j: float | None, max_steps: int = 200
) -> dict[str, Any]:
    energy = {} if energy_j is None else {"energy_tolerance": energy_j}
    study.stages.add_relax(
        stage_id="relax", algorithm=algorithm, tolA=torque_apm, max_steps=max_steps, **energy
    )
    return study.to_ir(stage_index=0, include_geometry_assets=False)


def single_layer_ir(
    algorithm: str, precision: str, tilt: float, torque_apm: float, energy_j: float | None,
    max_steps: int = 200,
) -> dict[str, Any]:
    """Film along a field at 37 degrees, so the field torque is only round-off."""
    fm.reset()
    study = fm.study("relax_stop_single_layer")
    study.engine("fdm")
    study.device("gpu", precision=precision)
    study.mode("strict")
    study.cell(4 * NM, 4 * NM, 5 * NM)
    film = study.geometry(fm.Box(64 * NM, 64 * NM, 5 * NM), name="film")
    film.Ms = 8.0e5
    film.Aex = 1.3e-11
    film.alpha = 0.5
    angle = math.radians(37.0)
    film.m = fm.texture.uniform(*in_plane(angle + tilt))
    study.exchange()
    study.disable_demag()
    study.b_ext(*(0.1 * component for component in in_plane(angle)))
    return add_relax(study, algorithm, torque_apm, energy_j, max_steps)


def multilayer_ir(
    tilt: float, torque_apm: float, energy_j: float | None, max_steps: int = 200
) -> dict[str, Any]:
    """Two XY-periodic films along their easy axis with multilayer demag."""
    fm.reset()
    cell = (2.5 * NM,) * 3
    side = 20 * NM
    study = fm.study("relax_stop_multilayer")
    study.engine("fdm")
    study.device("gpu", precision="double")
    study.mode("strict")
    study.universe(
        mode="manual", size=(side, side, 20 * NM), center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0)
    )
    study.cell(*cell)
    for name, z in (("bottom", -5 * NM), ("top", 5 * NM)):
        layer = study.geometry(
            fm.Box(size=(side, side, 5 * NM)).translate((0.0, 0.0, z)), name=name
        )
        layer.Ms = 8.0e5
        layer.Aex = 1.3e-11
        layer.Ku1 = 1.0e6
        layer.anisU = (1.0, 0.0, 0.0)
        layer.alpha = 0.5
        layer.mesh(cell_size=cell)
        layer.m = fm.texture.uniform(*in_plane(tilt))
    study.exchange()
    study.fdm(
        default_cell=cell,
        demag=fm.FDMDemag(
            strategy="multilayer_convolution",
            mode="three_d",
            common_cell_size=cell,
            fft_backend="cufft",
        ),
    )
    study.demag()
    study.pbc(x=True, y=True, demag="truncated_images", images=(4, 4, 0))
    return add_relax(study, "projected_gradient_bb", torque_apm, energy_j, max_steps)


def run(
    ir: dict[str, Any], *, minimum_initial_torque_apm: float | None = None
) -> dict[str, Any]:
    """Stage completion, or the solver error when the run stops with one."""
    with tempfile.TemporaryDirectory(prefix="relax_stop_") as directory:
        problem = Path(directory) / "problem.json"
        output = Path(directory) / "out"
        problem.write_text(json.dumps(ir), encoding="utf-8")
        process = subprocess.run(
            [find_cli_binary(), "run-problem-json-direct", str(problem),
             "--until", "1e-9", "--output-dir", str(output)],
            capture_output=True, text=True, check=False,
        )
        if process.returncode != 0:
            text = process.stderr + process.stdout
            if "line search" not in text:
                raise RuntimeError(f"unexpected failure ({process.returncode}):\n{text}")
            return {"converged": False, "reason": "line_search_error"}
        metadata = json.loads((output / "metadata.json").read_text(encoding="utf-8"))
        if minimum_initial_torque_apm is not None:
            with (output / "scalars.csv").open(newline="", encoding="utf-8") as scalars:
                initial = next(csv.DictReader(scalars))
            torque = float(initial["max_torque_Apm"])
            if not math.isfinite(torque) or torque <= minimum_initial_torque_apm:
                raise RuntimeError(
                    f"control initial torque {torque} A/m does not exceed "
                    f"{minimum_initial_torque_apm} A/m"
                )
    engine = (metadata.get("execution_provenance") or {}).get("execution_engine")
    if "cuda" not in str(engine).lower():
        raise RuntimeError(f"the CUDA lane did not execute: {engine}")
    return metadata["completion"]


def main() -> int:
    lanes = [
        (f"single layer {algorithm} {precision}",
         lambda *case, a=algorithm, p=precision: single_layer_ir(a, p, *case))
        for algorithm in ("projected_gradient_bb", "nonlinear_cg")
        for precision in ("double", "single")
    ]
    lanes.append(("multilayer projected_gradient_bb double", multilayer_ir))

    failures = 0
    for lane, build in lanes:
        for energy_j in ENERGY_TOLERANCES_J:
            completion = run(build(0.0, SATISFIED_TORQUE_APM, energy_j))
            ok = completion["converged"] and completion["reason"] == "torque"
            failures += not ok
            print(f"{'PASS' if ok else 'FAIL'} {lane}, satisfied torque, energy={energy_j}: "
                  f"converged={completion['converged']} reason={completion['reason']}", flush=True)
        # An FP32 spin does not resolve the control tilt.
        if lane.endswith(" single"):
            continue
        # Disable the independent energy stop and limit the control to one
        # accepted step, so an energy plateau cannot legitimately end this run.
        completion = run(
            build(CONTROL_TILT_RAD, UNREACHABLE_TORQUE_APM, None, 1),
            minimum_initial_torque_apm=UNREACHABLE_TORQUE_APM,
        )
        ok = not completion["converged"]
        failures += not ok
        print(f"{'PASS' if ok else 'FAIL'} {lane}, torque above tolerance: "
              f"converged={completion['converged']} reason={completion['reason']}", flush=True)
    print(f"failures: {failures}")
    return int(failures > 0)


if __name__ == "__main__":
    raise SystemExit(main())
