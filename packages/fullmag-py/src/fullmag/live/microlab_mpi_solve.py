"""Fullmag Problem to an authenticated CPU MPI solve.

The wire format is a materialization of the public Problem, not a second DSL.
"""
from __future__ import annotations

import math
import re
from typing import Any, Literal
from uuid import UUID

from .microlab_cpu_mpi import (
    _canonical, _plan, _send, _valid_node_count, _valid_rank_count, _valid_task,
)
from .microlab_pool import MicroLabPoolError
from .microlab_mpi_spatial import SCHEMA, lower_spatial, stage_model as _stage_model


def _uuid(value: str) -> bool:
    try:
        return isinstance(value, str) and str(UUID(value)) == value and UUID(value).int != 0
    except (ValueError, AttributeError, TypeError):
        return False


def _identity(request_id: str, reservation: dict[str, Any], solve_id: str) -> dict[str, Any]:
    try:
        hosts = reservation["allocated_hosts"]
        if (not _uuid(request_id) or not _uuid(solve_id) or not _valid_node_count(len(hosts))
                or not _valid_task(reservation, len(hosts))
                or not isinstance(reservation["slurm_job_id"], str)):
            raise ValueError("Invalid reservation identity")
        return dict(request_id=request_id, task_id=reservation["task_id"],
                    expected_attempt_id=reservation["attempt_id"],
                    expected_slurm_job_id=reservation["slurm_job_id"], solve_id=solve_id)
    except (KeyError, TypeError, ValueError) as exc:
        raise ValueError("Use a confirmed CPU MPI reservation and canonical UUIDs") from exc



def _layout(request_id: str, reservation: dict[str, Any], solve_id: str,
            confirmed_reservation: dict[str, Any] | None) -> tuple[dict[str, Any], int, int | None]:
    """Bind a worker to the topology in a previously confirmed reservation response.

    A saved active worker alone remains valid for the original API. It does
    not contain ranks_per_node, so exact rank validation requires the full
    confirmed response.
    """
    if confirmed_reservation is None:
        identity = _identity(request_id, reservation, solve_id)
        if reservation["status"] != "RUNNING":
            raise ValueError("A completed reservation requires its previously confirmed response")
        return identity, len(reservation["allocated_hosts"]), None
    try:
        reply = confirmed_reservation
        if (set(reply) != {"operation", "request_id", "spec", "duration_minutes",
                           "allocation_sha256", "reservations", "can_submit"}
                or reply["operation"] not in ("reserve_cpu_mpi", "status_cpu_mpi", "release_cpu_mpi")
                or reply["request_id"] != request_id or reply["can_submit"] is not False
                or type(reply["duration_minutes"]) is not int or not 1 <= reply["duration_minutes"] <= 10080):
            raise ValueError("Invalid reservation response")
        plan = _plan(reply["spec"])
        allocation = reply["spec"]["allocation"]
        nodes, ranks = allocation["nodes"], plan["budget"]["ranks"]
        tasks = reply["reservations"]
        jobs = [task["slurm_job_id"] for task in tasks if task["slurm_job_id"] is not None]
        if (reply["allocation_sha256"] != plan["allocation_sha256"] or not isinstance(tasks, list)
                or len(tasks) != reply["spec"]["max_workers"]
                or len({task["task_id"] for task in tasks}) != len(tasks)
                or len(set(jobs)) != len(jobs) or not all(_valid_task(task, nodes) for task in tasks)):
            raise ValueError("Invalid reservation response")
        saved = next(task for task in tasks if task["task_id"] == reservation["task_id"])
        if saved["status"] != "RUNNING":
            raise ValueError("Reservation was not confirmed while running")
        identity = _identity(request_id, saved, solve_id)
        if (not _valid_task(reservation, nodes)
                or reservation["attempt_id"] != saved["attempt_id"]
                or reservation["slurm_job_id"] != saved["slurm_job_id"]
                or (reservation["allocated_hosts"] and
                    (set(reservation["allocated_hosts"]) != set(saved["allocated_hosts"])
                     or reservation["control_host"] != saved["control_host"]))):
            raise ValueError("Reservation identity or placement changed")
        return identity, nodes, ranks
    except (KeyError, TypeError, ValueError, StopIteration, AttributeError) as exc:
        raise ValueError("Use the matching previously confirmed CPU MPI reservation response") from exc

def _number(x: Any, lo: float, hi: float) -> bool:
    return type(x) in (float, int) and math.isfinite(x) and lo <= x <= hi


def _model_valid(m: dict[str, Any]) -> bool:
    try:
        cells, spacing, m0, field = (m[k] for k in ("cells", "spacing_m", "m0", "field_a_m"))
        return (set(m) == {"schema", "engine", "cells", "spacing_m", "steps", "dt_s", "ms_a_m",
                           "aex_j_m", "alpha", "gamma0_m_a_s", "m0", "field_a_m", "demag"}
                and m["schema"] == "fullmag.cpu_mpi.box.v1" and m["engine"] in ("fdm", "fem")
                and all(isinstance(v, (tuple, list)) and len(v) == 3 for v in (cells, spacing, m0, field))
                and all(type(c) is int and 1 <= c <= 512 for c in cells)
                and math.prod(cells) <= (1048576 if m["engine"] == "fdm" else 131072)
                and all(_number(x, 1e-12, 1e-3) for x in spacing)
                and type(m["steps"]) is int and 1 <= m["steps"] <= 100000
                and _number(m["dt_s"], 1e-21, 1e-9)
                and _number(m["ms_a_m"], 0, 1e8) and m["ms_a_m"] > 0
                and _number(m["aex_j_m"], 0, 1e-6) and _number(m["alpha"], 0, 10)
                and _number(m["gamma0_m_a_s"], 0, 1e9) and m["gamma0_m_a_s"] > 0
                and all(_number(x, -1.0000000001, 1.0000000001) for x in m0)
                and abs(math.sqrt(sum(x*x for x in m0)) - 1) <= 1e-10
                and all(_number(x, -1e9, 1e9) for x in field) and type(m["demag"]) is bool)
    except (KeyError, TypeError, ValueError, OverflowError):
        return False


def _fits_partition(model: dict[str, Any], ranks: int) -> bool:
    nx, ny, nz = model["cells"]
    if model["engine"] == "fem":
        return (model["ntets"] if model["schema"] == SCHEMA else nx * ny * nz) >= ranks
    # FDM partitions only X and Y. Each process must own a nonempty tile.
    return any(ranks % px == 0 and ranks // px <= ny for px in range(1, min(nx, ranks) + 1))


def _lower(problem: Any, engine: str, steps: int, *, force_spatial: bool = False) -> dict[str, Any]:
    # Only a canonical Problem is accepted; never execute or upload a script.
    from fullmag.init.preset_eval_v2 import evaluate_preset_texture_v2
    from fullmag.model.problem import BackendTarget, ParallelExecutionPolicy, Problem
    from fullmag.world import StudyBuilder, _state
    if isinstance(problem, StudyBuilder):
        if _state._has_sweep_nodes or _state._active_sweep_stack:
            raise ValueError("A sweep needs a separate MPI solve per point.")
        stages = _state._declared_stages
        if stages:
            stage = stages[0]
            if (len(stages) != 1 or stage.entrypoint_kind != "flat_run" or stage.action is not None
                    or stage.magnetization_assignments or stage.output_every_seconds is not None
                    or stage.table_autosave is not None or stage.autosave is not None):
                raise ValueError("CPU MPI requires one time evolution without additional outputs or actions.")
            # Freeze exactly what add_run captured, including fields and solver controls.
            model = _lower(problem.to_problem(stage_index=0), engine, steps)
            duration = stage.default_until_seconds
            if (duration is None or not math.isfinite(duration)
                    or not math.isclose(steps * model["dt_s"], duration, rel_tol=1e-12)):
                raise ValueError("Step count and sample interval must match the declared run duration.")
            return model
        problem = problem.to_problem()
    if not isinstance(problem, Problem):
        raise TypeError("problem must be a Fullmag Problem or StudyBuilder")
    if engine not in ("fdm", "fem") or type(steps) is not int:
        raise ValueError("Select fdm or fem and an integer step count")
    r = problem.runtime
    if (r.backend_target.value not in ("auto", engine) or r.device_target.value not in ("auto", "cpu")
            or r.gpu_count or r.device_index is not None or r.execution_precision.value != "double"
            or r.execution_mode.value != "strict"):
        raise ValueError("CPU MPI requires a strict double precision CPU problem without custom runtime metadata")
    if r.cpu_threads is not None or r.parallel_execution != ParallelExecutionPolicy():
        raise ValueError("CPU MPI thread and worker settings must come from the reservation")
    if engine == "fem":
        from .microlab_mpi_fem import validate_fem_space
        validate_fem_space(problem)
    metadata = problem.runtime_metadata
    if "mesh_workflow" in metadata:
        # A linear inherited mesh default may repeat the canonical FEM hints.
        # Reject build operations, custom regions and any unrepresented policy.
        fem = getattr(problem.discretization, "fem", None)
        if engine != "fem" or fem is None or fem.order != 1 or fem.mesh is not None:
            raise ValueError("Unsupported MPI mesh workflow.")
        h = fem.maximum_element_size
        expected = dict(explicit_mesh_api=True, build_requested=False, build_target="mesh",
                        fem=dict(order=1, hmax=h, mesh=None), operations=[],
                        mesh_options=dict(maximum_element_size=h),
                        default_mesh=dict(hmax=h, maximum_element_size=h, order=1),
                        per_geometry=[dict(geometry=m.name, mode="inherit") for m in problem.magnets])
        if metadata.get("study_universe") is not None:
            expected.update(build_target="domain", domain_mesh_mode="generated_shared_domain_mesh")
        if _canonical(metadata["mesh_workflow"]) != _canonical(expected):
            raise ValueError("The mesh workflow must match the inherited linear FEM grid.")
        metadata = {k: v for k, v in metadata.items() if k != "mesh_workflow"}
    if (set(metadata) - {"interactive_session_requested", "script_api_surface", "authored_demag_realization", "study_universe"}
            or metadata.get("interactive_session_requested", False) is not False
            or metadata.get("script_api_surface", "study") != "study"):
        raise ValueError("Custom runtime metadata is not supported")
    # Validate the physics before constructing any spatial assets. Legacy box
    # requests retain their byte-identical descriptor and worker implementation.
    ir = problem.to_ir(requested_backend=BackendTarget(engine), include_geometry_assets=False)
    allowed = {"ir_version", "problem_meta", "geometry", "regions", "materials", "magnets",
               "energy_terms", "study", "backend_policy", "validation_profile", "physics_graph"}
    if (ir.get("ir_version") != "0.3.0" or any(v not in (None, [], {}) for k,v in ir.items() if k not in allowed)
            or ir.get("physics_graph") != {"schema_version":"physics_graph.v1", "scene_revision":0, "modules":[], "edges":[]}
            or ir.get("validation_profile") != {"execution_mode":"strict"}):
        raise ValueError("Unsupported physics or ProblemIR version")
    try:
        geom, region, material, magnet = (ir["geometry"]["entries"], ir["regions"], ir["materials"], ir["magnets"])
        fem_hint = (ir["backend_policy"]["discretization_hints"] or {}).get("fem") or {}
        if (force_spatial or len(geom) != 1 or len(region) != 1 or len(material) != 1 or len(magnet) != 1
                or geom[0].get("kind") != "box"
                # An authored FEM airbox is part of the mesh, even around a box.
                or (engine == "fem" and metadata.get("study_universe") is not None)
                or (magnet[0].get("initial_magnetization") or {}).get("preset_kind") != "uniform"
                or ir["study"].get("dynamics", {}).get("integrator") == "rk45"
                or fem_hint.get("mesh") is not None
                or (engine == "fem" and set(fem_hint) != {"order", "hmax", "mesh"})
                or magnet[0].get("mesh_recipe") is not None):
            return lower_spatial(problem, ir, engine, steps)
        g, reg, mat, mag = geom[0], region[0], material[0], magnet[0]
        universe = metadata.get("study_universe")
        if universe is not None and (
            not isinstance(universe, dict) or set(universe) != {"mode", "size", "center", "padding", "airbox_hmax",
                "airbox_hmin", "airbox_growth_rate", "airbox_grading"}
            or universe["mode"] != "manual" or universe["size"] != g["size"]
            or universe["center"] != [0.,0.,0.] or universe["padding"] != [0.,0.,0.]
            or any(universe[k] is not None for k in ("airbox_hmax", "airbox_hmin", "airbox_growth_rate", "airbox_grading"))
        ):
            raise ValueError("Study universe must coincide with the box without padding or custom airbox")
        if (set(g) != {"name", "kind", "size"} or g["kind"] != "box"
                or reg != {"name": mag["region"], "geometry": g["name"]}
                or mag["material"] != mat["name"] or mag.get("mesh_recipe") is not None
                or mag.get("absorbing_boundary") is not None
                or any(v is not None for k,v in mat.items() if k not in
                       {"name", "saturation_magnetisation", "exchange_stiffness", "damping"})):
            raise ValueError("Only one homogeneous box without extra material terms is supported")
        tex = mag["initial_magnetization"]
        if (tex.get("kind") != "preset_texture" or tex.get("preset_kind") != "uniform"
                or tex.get("preset_version") != 2 or set(tex["preset_params"]) != {"direction"}
                or tex.get("mapping") != {"space":"object", "projection":"object_local", "clamp_mode":"none"}
                or tex.get("texture_transform") != {"translation":[0.,0.,0.], "rotation_quat":[0.,0.,0.,1.],
                      "scale":[1.,1.,1.], "pivot":[0.,0.,0.], "rotate_vectors":True}):
            raise ValueError("Only untransformed uniform magnetization is supported")
        # A uniform preset specifies a direction. Evaluate it exactly as in the local model.
        m0 = evaluate_preset_texture_v2("uniform", tex["preset_params"], [(0., 0., 0.)]).values[0]
        terms = ir["energy_terms"]
        kinds = [t["kind"] for t in terms]
        if (len(set(kinds)) != len(kinds) or "exchange" not in kinds
                or any(k not in ("exchange", "zeeman", "demag") for k in kinds)):
            raise ValueError("Only exchange, static Zeeman and optional demag are supported")
        by_kind = {t["kind"]: t for t in terms}
        if (by_kind["exchange"] != {"kind":"exchange"}
                or ("zeeman" in by_kind and set(by_kind["zeeman"]) != {"kind", "B"})):
            raise ValueError("Unsupported energy configuration")
        if "demag" in by_kind:
            d = by_kind["demag"]
            expected = "auto" if engine == "fdm" else "poisson_dirichlet"
            if d != {"kind":"demag", "realization":expected}:
                raise ValueError(f"{engine} requires demag realization {expected}")
        study = ir["study"]
        dyn = study["dynamics"]
        if (set(study) != {"kind", "dynamics", "sampling"} or study["kind"] != "time_evolution"
                or study["sampling"] != {"outputs": []} or set(dyn) != {"kind", "gyromagnetic_ratio", "integrator", "fixed_timestep"}
                or dyn["kind"] != "llg" or dyn["integrator"] != "rk4" or dyn["fixed_timestep"] is None):
            raise ValueError("Only fixed timestep LLG RK4 without output requests is supported")
        policy = ir["backend_policy"]
        if policy["requested_backend"] != engine or policy["execution_precision"] != "double":
            raise ValueError("Incompatible execution policy")
        hints = policy["discretization_hints"]
        if engine == "fdm":
            grid = hints["fdm"]
            if hints["fem"] is not None or hints["hybrid"] is not None or set(grid) != {"cell", "default_cell"} or grid["cell"] != grid["default_cell"]:
                raise ValueError("An explicit uniform FDM grid is required")
            spacing = grid["cell"]
        else:
            grid = hints["fem"]
            if (hints["fdm"] is not None or hints["hybrid"] is not None
                    or set(grid) != {"order", "hmax", "mesh"} or grid["order"] != 1 or grid["mesh"] is not None):
                raise ValueError("FEM requires linear elements and an automatic regular box grid")
            spacing = [grid["hmax"]] * 3
        ratios = [size / h for size,h in zip(g["size"], spacing)]
        if any(not math.isfinite(x) or abs(x-round(x)) > 1e-10 * max(1., abs(x)) for x in ratios):
            raise ValueError("Box dimensions must be exact multiples of the grid spacing")
        b = by_kind.get("zeeman", {}).get("B", [0.,0.,0.])
        result = dict(schema="fullmag.cpu_mpi.box.v1", engine=engine, cells=[round(x) for x in ratios],
                      spacing_m=spacing, steps=steps, dt_s=dyn["fixed_timestep"],
                      ms_a_m=mat["saturation_magnetisation"], aex_j_m=mat["exchange_stiffness"],
                      alpha=mat["damping"], gamma0_m_a_s=dyn["gyromagnetic_ratio"],
                      m0=list(m0), field_a_m=[x/(4e-7*math.pi) for x in b],
                      demag="demag" in by_kind)
        if not _model_valid(result):
            raise ValueError("Model exceeds CPU MPI v1 limits")
        return result
    except (KeyError, TypeError, ZeroDivisionError, OverflowError) as exc:
        raise ValueError("Unsupported CPU MPI ProblemIR") from exc


def export_microlab_cpu_mpi_problem(problem: Any, *, engine: Literal["fdm", "fem"], steps: int) -> str:
    """Return the canonical descriptor. Spatial binary data travels separately via Compute.

    The output contains only the validated model. It carries no reservation,
    request, solve identity, commands or filesystem paths.
    """
    return _canonical(_lower(problem, engine, steps)).decode("utf-8")


def _reply(reply: Any, body: dict[str, Any], nodes: int, ranks: int | None = None) -> dict[str, Any]:
    identity = {k: body[k] for k in ("request_id", "task_id", "expected_attempt_id", "expected_slurm_job_id", "solve_id")}
    try:
        s = reply["summary"]
        valid = (set(reply) == set(identity) | {"operation", "engine", "state", "nodes", "ranks", "summary"}
                 and type(reply["task_id"]) is int
                 and all(reply[k] == v for k,v in identity.items()) and reply["operation"] == body["operation"]
                 and reply["engine"] in ("fdm", "fem") and reply["state"] in ("running", "succeeded", "failed")
                 and type(reply["nodes"]) is int and reply["nodes"] == nodes
                 and _valid_rank_count(reply["nodes"], reply["ranks"])
                 and (ranks is None or reply["ranks"] == ranks)
                 and (s is not None) == (reply["state"] == "succeeded")
                 and ("model" not in body or reply["engine"] == body["model"]["engine"]))
        if valid and s is not None:
            valid = (set(s) == {"steps", "time_s", "solve_seconds", "peak_rss_kib", "energy_j", "mean_m", "max_unit_error"}
                     and type(s["steps"]) is int and 1 <= s["steps"] <= 100000
                     and _number(s["time_s"], 1e-21, float("inf")) and _number(s["solve_seconds"], 0, float("inf"))
                     and type(s["peak_rss_kib"]) is int and s["peak_rss_kib"] > 0
                     and type(s["energy_j"]) in (int, float) and math.isfinite(s["energy_j"])
                     and isinstance(s["mean_m"], list) and len(s["mean_m"]) == 3
                     and all(_number(x, -1.000001, 1.000001) for x in s["mean_m"])
                     and _number(s["max_unit_error"], 0, float("inf")))
            if valid and "model" in body:
                m = body["model"]
                valid = s["steps"] == m["steps"] and math.isclose(s["time_s"], m["steps"]*m["dt_s"], rel_tol=1e-9, abs_tol=1e-30)
    except (KeyError, TypeError, ValueError, OverflowError):
        valid = False
    if not valid:
        raise MicroLabPoolError("MicroLab returned an incompatible CPU MPI solve")
    return reply


def solve_microlab_cpu_mpi(request_id: str, *, reservation: dict[str, Any], solve_id: str,
                          problem: Any, engine: Literal["fdm", "fem"], steps: int,
                          confirmed_reservation: dict[str, Any] | None = None,
                          local_api_url: str | None = None, local_api_token: str | None = None,
                          session_handle: str | None = None) -> dict[str, Any]:
    """Submit one restricted solve to a confirmed reservation. Persist solve_id first.

    On timeout use microlab_cpu_mpi_solve_status with the same identity; do not
    submit a new UUID until the previous outcome is known.
    """
    # A new solve always requires a currently confirmed worker placement.
    _identity(request_id, reservation, solve_id)
    identity, nodes, ranks = _layout(request_id, reservation, solve_id, confirmed_reservation)
    if reservation["status"] != "RUNNING":
        raise ValueError("The CPU MPI reservation must be running")
    model = _lower(problem, engine, steps)
    # Legacy worker records do not specify ranks per host. Reject only if no
    # supported layout fits, leaving the exact check to the reservation owner.
    layouts = (ranks,) if ranks is not None else tuple(
        r for r in (nodes, 2 * nodes) if _valid_rank_count(nodes, r)
    )
    if not any(_fits_partition(model, count) for count in layouts):
        raise ValueError(f"{engine.upper()} grid cannot be partitioned across the reserved MPI ranks")
    if model["schema"] == SCHEMA:
        def send(q):
            return _send(q, local_api_url, local_api_token, session_handle)
        if send({"operation": "catalog"}).get("cpu_mpi_model_v2_enabled") is not True:
            raise MicroLabPoolError("MicroLab has not verified the spatial CPU MPI worker.")
        _stage_model(send, identity, model)
    body = dict(operation="solve_cpu_mpi", **identity, model=model)
    return _reply(_send(body, local_api_url, local_api_token, session_handle), body, nodes, ranks)


def microlab_cpu_mpi_solve_status(request_id: str, *, reservation: dict[str, Any], solve_id: str,
                                  confirmed_reservation: dict[str, Any] | None = None,
                                  local_api_url: str | None = None, local_api_token: str | None = None,
                                  session_handle: str | None = None) -> dict[str, Any]:
    """Read a solve using its identity and, after release, its confirmed snapshot.

    Persist the full response from status_cpu_mpi while the worker is RUNNING
    with acknowledged hosts. It also binds the exact rank count to the reply.
    The original active-worker-only calling form remains supported.
    """
    identity, nodes, ranks = _layout(request_id, reservation, solve_id, confirmed_reservation)
    body = dict(operation="status_cpu_mpi_solve", **identity)
    return _reply(_send(body, local_api_url, local_api_token, session_handle), body, nodes, ranks)
