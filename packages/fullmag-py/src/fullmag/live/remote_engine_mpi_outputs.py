"""Read the final magnetization in global ID order through MicroLab's binary plane."""
from __future__ import annotations

import hashlib
import io
import math
import re
from pathlib import Path

import numpy as np

from .microlab_cpu_mpi import _canonical, _valid_rank_count
from .microlab_mpi_solve import _lower, _reply, _uuid
from .microlab_mpi_spatial import SCHEMA
from .microlab_pool import MicroLabPool, MicroLabPoolError
from .remote_engine_mpi import _Checkpoint, _owner

_BLOCK = 4 * 1024**2
_RECORD = np.dtype([("id", "<u8"), ("m", "<f8", 3)])
_TRAJECTORY = "time_s,exchange_j,zeeman_j,demag_j,max_torque,max_unit_error,mx,my,mz"
_RESOURCES = "rank,solve_seconds,peak_rss_kib"


def _require(ok):
    if not ok:
        raise MicroLabPoolError("Missing or inconsistent verified MicroLab MPI output.")


def _expected(model):
    """FDM exports every cell. FEM exports only vertices touching magnetic elements."""
    fem = model["engine"] == "fem"
    if model["schema"] != SCHEMA:
        n = math.prod(k + int(fem) for k in model["cells"])
        return np.arange(n, dtype=np.uint64), np.ones(n, dtype=bool)
    if not fem:
        active = np.frombuffer(model.payload, dtype="<f8").reshape(-1,5)[:,1] > 0
        return np.arange(active.size, dtype=np.uint64), active
    tet = np.frombuffer(model.payload, offset=48*model["nvertices"],
                        dtype=[("ids","<u8",4),("a","<f8"),("ms","<f8")])
    ids = np.unique(tet["ids"][tet["ms"] > 0])
    return ids, np.ones(ids.size, dtype=bool)


def _files(send, task, prefix, ranks, count):
    names = {"trajectory.csv", "resources.csv", *(f"field-{i}.bin" for i in range(ranks))}
    found, cursor = {}, 0
    for _ in range(512):
        page = send(dict(operation="results", task_id=task, cursor=cursor))
        entries = page["files"]
        _require(page["operation"] == "results" and isinstance(entries, list) and len(entries) <= 512)
        for item in entries:
            path = item["path"]
            if not path.startswith(prefix):
                continue
            name = path[len(prefix):]
            size = item["size"]
            _require(name in names and name not in found and type(size) is int and size >= 0
                     and re.fullmatch(r"[a-f0-9]{64}", item["version"]))
            found[name] = item
        following = page.get("next_cursor")
        if following is None:
            break
        _require(type(following) is int and following == cursor + len(entries) and following > cursor)
        cursor = following
    else:
        raise MicroLabPoolError("Too many MPI result pages.")
    _require(found.keys() == names and 0 < found["resources.csv"]["size"] <= 4096
             and 0 < found["trajectory.csv"]["size"] <= 64 * 1024**2)
    sizes = [found[f"field-{i}.bin"]["size"] for i in range(ranks)]
    _require(sum(sizes) == count * _RECORD.itemsize and all(n % _RECORD.itemsize == 0 for n in sizes))
    return found


def _download(client, task, item):
    data = bytearray()
    for offset in range(0, item["size"], _BLOCK):
        response = client._require_transport().request(
            "POST", "/v2/platform/microlab/chunk", headers=client._headers(),
            json_body=dict(task_id=task, path=item["path"], version=item["version"], offset=offset),
            accept="application/octet-stream")
        _require(response.content_type == "application/octet-stream"
                 and len(response.body) == min(item["size"] - offset, _BLOCK))
        data.extend(response.body)
    _require(hashlib.sha256(data).hexdigest() == item["version"])
    return data


def _table(raw, header, rows):
    stream = io.BytesIO(raw)
    _require(stream.readline().rstrip() == header.encode("ascii"))
    values = np.loadtxt(stream, delimiter=",", ndmin=2, comments=None, max_rows=rows+1)
    _require(values.shape == (rows, len(header.split(","))) and np.isfinite(values).all())
    return values


def _read(client, problem, checkpoint, prepared, expected):
    if not checkpoint.is_dir():
        raise MicroLabPoolError("Select the completed Solve checkpoint.")
    ledger = _Checkpoint(checkpoint)
    request = ledger.read("solve-request.json") or ledger.read("request.json")
    identity = ledger.read("submission.json")
    saved = ledger.read("result.json")
    _require(request and identity and saved and saved["state"] == "succeeded"
             and request["owner"] == _owner(client, check_policy=False))
    rid, sid = request["request_id"], request["solve_id"]
    task = identity["task_id"]
    job, attempt = identity["expected_slurm_job_id"], identity["expected_attempt_id"]
    _require(_uuid(rid) and _uuid(sid) and rid == identity["request_id"] and sid == identity["solve_id"]
             and type(task) is int and task > 0 and re.fullmatch(r"[1-9][0-9]{0,18}", job)
             and re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", attempt)
             and set(identity) == {"request_id", "solve_id", "task_id", "expected_attempt_id", "expected_slurm_job_id"})
    engine, ranks = saved["engine"], saved["ranks"]
    _require(_valid_rank_count(saved["nodes"], ranks))
    if expected is not None:
        _require(_canonical(saved) == _canonical(expected))
    model = prepared if prepared is not None else _lower(problem, engine, saved["summary"]["steps"])
    _require(_canonical(model) == _canonical(request.get("intent", request)["model"]))

    def send(body):
        return MicroLabPool._send_queue_with_transport(
            client._require_transport(), client._resolved_handle, body, max_attempts=1)

    body = dict(operation="status_cpu_mpi_solve", **identity)
    live = _reply(send(body), dict(body, model=model), saved["nodes"], ranks)
    _require(_canonical(live) == _canonical(dict(saved, operation=body["operation"])))
    ids, active = _expected(model)
    prefix = f"mpi-v1/{rid}/{attempt}/{job}/{sid}/{engine}/"
    items = _files(send, task, prefix, ranks, ids.size)

    def download(name):
        return _download(client, task, items[name])

    points = np.empty(ids.size, dtype=_RECORD)
    cursor = 0
    for rank in range(ranks):
        part = np.frombuffer(download(f"field-{rank}.bin"), dtype=_RECORD)
        points[cursor:cursor+len(part)] = part
        cursor += len(part)
    points.sort(order="id")
    m = points["m"]
    _require(np.array_equal(ids, points["id"]) and np.isfinite(m).all()
             and not np.any(m[~active]) and np.all(np.abs(np.linalg.norm(m[active], axis=1)-1) <= 1e-8))
    resources = _table(download("resources.csv"), _RESOURCES, ranks)
    trajectory = _table(download("trajectory.csv"), _TRAJECTORY, model["steps"])
    summary = live["summary"]
    _require(np.array_equal(resources[:,0], np.arange(ranks)) and (resources[:,1:] > 0).all()
             and np.all(resources[:,2] == np.floor(resources[:,2]))
             and resources[:,2].max() == summary["peak_rss_kib"]
             and resources[:,1].max() == summary["solve_seconds"]
             and np.allclose(trajectory[:,0], model["dt_s"] * np.arange(1, model["steps"]+1), atol=0, rtol=1e-10)
             and np.all((trajectory[:,5] >= 0) & (trajectory[:,5] <= 1e-8))
             and np.all(np.linalg.norm(trajectory[:,6:], axis=1) <= 1.00000001)
             and trajectory[:,5].max() == summary["max_unit_error"]
             and np.array_equal(trajectory[-1,6:], summary["mean_m"])
             and math.fsum(trajectory[-1,1:4]) == summary["energy_j"])
    _require(request["owner"] == _owner(client, check_policy=False))
    return dict(ids=ids, m=m.copy(), trajectory=trajectory, resources=resources,
                trajectory_columns=_TRAJECTORY.split(","), resource_columns=_RESOURCES.split(","),
                model=dict(model), receipt=live, sha256={k:v["version"] for k,v in items.items()})


def fetch(client, problem, checkpoint: Path, *, prepared=None, expected=None):
    try:
        return _read(client, problem, checkpoint, prepared, expected)
    except (AttributeError, IndexError, KeyError, TypeError, ValueError, OverflowError) as error:
        raise MicroLabPoolError("Invalid MicroLab MPI result or local checkpoint.") from error
