#!/usr/bin/env python3
"""Independence of the torque and energy stops in the native FEM minimizers.

Run inside the managed Docker DEV backend container:

    python3 examples/validation/fem_relax_stop_independence.py [cpu|gpu]

Either enabled relaxation criterion completes a stage on its own
(docs/physics/0580-canonical-relaxation-equilibrium-contract.md, section 3.4).
A film that starts along its field satisfies the torque tolerance and has no
representable lower energy, so the minimizer cannot take a step. Such a start
must converge with reason ``torque`` whether or not an energy tolerance is also
set. The controls stay above the torque tolerance, or set no torque tolerance,
and must never be reported as converged.

The exit status is nonzero when any case ends differently.
"""

from __future__ import annotations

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
FILM_SIZE_M = (40 * NM, 40 * NM, 5 * NM)
FILM_CELLS = (4, 4, 1)
# A film along its field leaves only round-off torque, far below this tolerance.
SATISFIED_TORQUE_APM = 50.0
# A 1e-10 rad tilt leaves a torque near 1e-5 A/m, far above this tolerance.
UNREACHABLE_TORQUE_APM = 1.0e-13
CONTROL_TILT_RAD = 1.0e-10
ENERGY_TOLERANCES_J = (None, 1.0e-20, 1.0e-28)
ALGORITHMS = ("projected_gradient_bb", "nonlinear_cg")
# Along x the tangent gradient is exactly zero. At 37 degrees round-off keeps
# it nonzero, so the minimizer reaches its line search.
FIELD_ANGLES_DEG = (0.0, 37.0)
# Along x the tilt is representable and relaxes away; at 37 degrees it does not.
CONTROL_ANGLE_DEG = 37.0
# Known ways in which a minimizer that cannot take a step stops with an error.
# A strict GPU run rejects the receipt of a stage that committed no step.
SOLVER_ERRORS = {
    "line search": "line_search_error",
    "minimizer receipt rejected": "gpu_receipt_rejected",
}


def find_cli_binary() -> str:
    for candidate in (
        os.environ.get("FULLMAG_BIN"),
        "/opt/fullmag/package/bin/fullmag-bin",
        shutil.which("fullmag-bin"),
    ):
        if candidate and Path(candidate).is_file():
            return str(candidate)
    raise RuntimeError("fullmag-bin not found; run inside the Docker DEV backend container")


def box_mesh_assets(geometry_name: str) -> dict[str, Any]:
    """Structured tetrahedral mesh of the film, six tetrahedra per block."""
    counts = FILM_CELLS
    nodes = [
        [size * (index / count - 0.5) for size, index, count in zip(FILM_SIZE_M, (i, j, k), counts)]
        for k in range(counts[2] + 1)
        for j in range(counts[1] + 1)
        for i in range(counts[0] + 1)
    ]

    def node(i: int, j: int, k: int) -> int:
        return i + (counts[0] + 1) * (j + (counts[1] + 1) * k)

    def volume(tet: list[int]) -> float:
        a, b, c = ([nodes[n][x] - nodes[tet[0]][x] for x in range(3)] for n in tet[1:])
        return (
            a[0] * (b[1] * c[2] - b[2] * c[1])
            - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0])
        )

    # Kuhn subdivision; bits 0, 1 and 2 of a corner are its x, y and z offsets.
    kuhn = ((0, 1, 3, 7), (0, 1, 5, 7), (0, 2, 3, 7), (0, 2, 6, 7), (0, 4, 5, 7), (0, 4, 6, 7))
    tets: list[list[int]] = []
    for k in range(counts[2]):
        for j in range(counts[1]):
            for i in range(counts[0]):
                for corners in kuhn:
                    tet = [node(i + (c & 1), j + (c >> 1 & 1), k + (c >> 2)) for c in corners]
                    if volume(tet) < 0.0:
                        tet[2], tet[3] = tet[3], tet[2]
                    tets.append(tet)

    faces: dict[tuple[int, ...], list[list[int]]] = {}
    for a, b, c, d in tets:
        # Outward faces of a positively oriented tetrahedron.
        for face in ([b, c, d], [a, d, c], [a, b, d], [a, c, b]):
            faces.setdefault(tuple(sorted(face)), []).append(face)
    boundary = [owners[0] for _, owners in sorted(faces.items()) if len(owners) == 1]

    def cells(kind: str, items: list[list[int]]) -> dict[str, Any]:
        width = len(items[0])
        return {
            "types": [kind] * len(items),
            "offsets": [width * n for n in range(len(items) + 1)],
            "nodes": [n for item in items for n in item],
            "global_ordinals": list(range(len(items))),
        }

    name = f"{geometry_name}_tet4"
    mesh = {
        "mesh_name": name,
        "nodes": nodes,
        "cells": cells("tet4", tets),
        "element_markers": [1] * len(tets),
        "facets": {**cells("tri3", boundary), "roles": ["exterior"] * len(boundary)},
        "boundary_markers": [1] * len(boundary),
    }
    return {
        "fem_mesh_assets": [
            {
                "geometry_name": geometry_name,
                "mesh_name": name,
                "mesh": mesh,
                "fe_order": 1,
                "hmax": max(size / count for size, count in zip(FILM_SIZE_M, counts)),
                "mesher": "structured_box",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }


def film_ir(
    device: str,
    algorithm: str,
    angle_deg: float,
    tilt: float,
    torque_apm: float | None,
    energy_j: float | None,
) -> dict[str, Any]:
    """Film magnetized along an in-plane field, plus an optional tilt."""
    fm.reset()
    study = fm.study("fem_relax_stop")
    study.engine("fem")
    study.device(device, precision="double")
    study.mode("strict")
    study.objects.mesh.defaults(hmax=10 * NM, order=1)
    film = study.geometry(fm.Box(*FILM_SIZE_M), name="film")
    film.Ms = 8.0e5
    film.Aex = 1.3e-11
    film.alpha = 0.5
    angle = math.radians(angle_deg)
    film.m = fm.texture.uniform(math.cos(angle + tilt), math.sin(angle + tilt), 0.0)
    study.exchange()
    study.disable_demag()
    study.b_ext(0.1 * math.cos(angle), 0.1 * math.sin(angle), 0.0)
    study.stages.add_relax(
        stage_id="relax",
        algorithm=algorithm,
        stop=fm.RelaxStop(
            torque_tolerance_apm=torque_apm, energy_tolerance_j=energy_j, max_steps=200
        ),
    )
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    ir["geometry_assets"] = box_mesh_assets(ir["geometry"]["entries"][0]["name"])
    return ir


def run(ir: dict[str, Any], device: str) -> dict[str, Any]:
    """Stage completion, or the solver error when the run stops with one."""
    with tempfile.TemporaryDirectory(prefix="fem_relax_stop_") as directory:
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
            for message, reason in SOLVER_ERRORS.items():
                if message in text:
                    return {"converged": False, "reason": reason}
            raise RuntimeError(f"unexpected failure ({process.returncode}):\n{text}")
        metadata = json.loads((output / "metadata.json").read_text(encoding="utf-8"))
    provenance = metadata.get("execution_provenance") or {}
    resolved = (provenance.get("execution_resolution") or {}).get("resolved_execution") or {}
    expected = ("cpu",) if device == "cpu" else ("gpu", "cuda")
    if resolved.get("backend") != "fem" or resolved.get("device") not in expected:
        raise RuntimeError(f"the FEM {device} lane did not execute: {provenance}")
    return metadata["completion"]


def main() -> int:
    devices = sys.argv[1:] or ["cpu", "gpu"]
    failures = 0

    def report(ok: bool, case: str, completion: dict[str, Any]) -> None:
        nonlocal failures
        failures += not ok
        print(
            f"{'PASS' if ok else 'FAIL'} {case}: converged={completion['converged']} "
            f"reason={completion['reason']} metric={completion.get('metric_name')} "
            f"value={completion.get('metric_value')}",
            flush=True,
        )

    for device in devices:
        for algorithm in ALGORITHMS:
            for angle in FIELD_ANGLES_DEG:
                lane = f"fem {device} {algorithm} field at {angle:g} deg"
                for energy_j in ENERGY_TOLERANCES_J:
                    done = run(
                        film_ir(device, algorithm, angle, 0.0, SATISFIED_TORQUE_APM, energy_j),
                        device,
                    )
                    report(
                        done["converged"] and done["reason"] == "torque",
                        f"{lane}, satisfied torque, energy={energy_j}",
                        done,
                    )
            for energy_j in ENERGY_TOLERANCES_J:
                done = run(
                    film_ir(device, algorithm, CONTROL_ANGLE_DEG, CONTROL_TILT_RAD,
                            UNREACHABLE_TORQUE_APM, energy_j),
                    device,
                )
                report(
                    not done["converged"],
                    f"fem {device} {algorithm}, torque above tolerance, energy={energy_j}",
                    done,
                )
            done = run(film_ir(device, algorithm, 0.0, 0.0, None, 1.0e-20), device)
            report(not done["converged"], f"fem {device} {algorithm}, energy tolerance only", done)
    print(f"failures: {failures}")
    return int(failures > 0)


if __name__ == "__main__":
    raise SystemExit(main())
