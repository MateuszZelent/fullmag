"""Submit or inspect a restricted CPU MPI solve on an existing MicroLab reservation."""
import argparse
import json
from pathlib import Path

import fullmag as fm


def box_problem(engine):
    hints = (fm.DiscretizationHints(fdm=fm.FDM(cell=(5e-9,) * 3)) if engine == "fdm" else
             fm.DiscretizationHints(fem=fm.FEM(order=1, maximum_element_size=5e-9)))
    return fm.Problem(
        name="cpu_mpi_box",
        magnets=[fm.Ferromagnet(
            name="body", geometry=fm.Box(name="body", size=(40e-9, 20e-9, 10e-9)),
            material=fm.Material(name="Py", Ms=800e3, A=13e-12, alpha=0.5),
            m0=fm.texture.uniform(1, 0, 0))],
        energy=[fm.Exchange(), fm.Zeeman(B=(0, 0, 0.001)),
                fm.Demag() if engine == "fdm" else fm.Demag(model="airbox", variant="dirichlet")],
        study=fm.TimeEvolution(dynamics=fm.LLG(fixed_timestep=1e-13, integrator="rk4"), outputs=[]),
        discretization=hints,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("submit", "status"))
    parser.add_argument("request_id", help="reservation UUID")
    parser.add_argument("task_id", type=int, help="reserved worker task ID")
    parser.add_argument("solve_id", help="persist this UUID before submitting")
    parser.add_argument("--engine", choices=("fdm", "fem"), default="fdm")
    parser.add_argument("--reservation-snapshot", type=Path, required=True,
                        help="Trusted local copy of the confirmed reservation response")
    args = parser.parse_args()
    if args.action == "submit":
        current = fm.microlab_cpu_mpi_status(args.request_id)
        worker = next((w for w in current["reservations"] if w["task_id"] == args.task_id), None)
        if worker is None or worker["status"] != "RUNNING" or not worker["allocated_hosts"]:
            parser.error("task_id must identify a running worker with confirmed hosts")
        # Save before submission so a timeout or reservation expiry remains recoverable.
        with args.reservation_snapshot.open("x", encoding="utf-8") as f:
            json.dump(current, f, indent=2, allow_nan=False)
            f.write("\n")
        reply = fm.solve_microlab_cpu_mpi(
            args.request_id, reservation=worker, confirmed_reservation=current, solve_id=args.solve_id,
            problem=box_problem(args.engine), engine=args.engine, steps=10)
    else:
        with args.reservation_snapshot.open(encoding="utf-8") as f:
            confirmed = json.load(f)
        worker = next((w for w in confirmed["reservations"] if w["task_id"] == args.task_id), None)
        if worker is None:
            parser.error("task_id is not part of the saved reservation")
        reply = fm.microlab_cpu_mpi_solve_status(
            args.request_id, reservation=worker, confirmed_reservation=confirmed, solve_id=args.solve_id)
    print(json.dumps(reply, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
