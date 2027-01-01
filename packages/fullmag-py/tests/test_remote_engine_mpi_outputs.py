"""Completed CPU MPI fields must be complete, ordered and bound to the original Solve."""
import hashlib
import math
from types import SimpleNamespace

import numpy as np
import pytest

from fullmag.client._transport import HttpResponse, HttpTransport
from fullmag.live.microlab_pool import MicroLabPoolError, SESSION_HEADER
import test_remote_engine_mpi as fixtures
from test_remote_engine_mpi import compute, problem

client = fixtures.client


def publish(client, monkeypatch, lane, fault=None, mode='pcss_per_compute'):
    engine, queue, run = client
    if mode == "pcss_per_compute":
        r = compute(client, lane=lane)
    else:
        from test_remote_engine_mpi_session import set_reserved_duration
        set_reserved_duration(client)
        with engine.mpi_reservation(mode=mode, checkpoint=run.parent / "lease", duration="30m") as session:
            r = session.compute(problem(lane), engine=lane, steps=40, result="summary", checkpoint=run,
                                timeout_s=2, poll_interval_s=.01)
    prefix = f"mpi-v1/{r['request_id']}/trial/12345/{r['solve_id']}/{lane}/"
    count = math.prod(n + int(lane == "fem") for n in queue.solve["model"]["cells"])
    fields = np.zeros(count, dtype=[("id", "<u8"), ("m", "<f8", 3)])
    fields["id"] = np.arange(count)
    fields["m"][:, 0] = 1.
    if fault == "duplicate":
        fields["id"][0] = 1
    if fault == "norm":
        fields["m"][0,0] = .8
    raw = {f"field-{i}.bin": fields[i::5].tobytes() for i in range(5)}
    raw["resources.csv"] = ("rank,solve_seconds,peak_rss_kib\n" +
                            "".join(f"{i},17,12000\n" for i in range(5))).encode()
    raw["trajectory.csv"] = (
        "time_s,exchange_j,zeeman_j,demag_j,max_torque,max_unit_error,mx,my,mz\n"
        + "".join(f"{i*2e-14},1e-18,0,0,0,1e-15,1,0,0\n" for i in range(1,41))).encode()
    if fault == "time":
        raw["trajectory.csv"] = raw["trajectory.csv"].replace(b"2e-14,", b"1e-14,", 1)
    if fault == "missing":
        del raw["field-3.bin"]
    files = [dict(path=prefix+k, size=len(b), version=hashlib.sha256(b).hexdigest()) for k,b in raw.items()]
    if fault == "path":
        files[0]["path"] = prefix + "../input.txt"
    original = HttpTransport.request

    def request(self, method, path, *, headers, json_body=None, **kw):
        assert headers == {SESSION_HEADER:"local-handle"}
        if path == "/v2/platform/microlab/chunk":
            assert method == "POST" and json_body["task_id"] == 17 and json_body["path"].startswith(prefix)
            chunk = raw[json_body["path"][len(prefix):]]
            if fault == "corrupt":
                chunk = b"!" + chunk[1:]
            return HttpResponse(200, {"content-type": "application/octet-stream"}, chunk)
        if json_body and json_body.get("operation") == "results":
            assert method == "POST" and path == "/v2/platform/microlab/queue"
            k = json_body["cursor"]
            return SimpleNamespace(json=lambda: dict(operation="results", files=files[k:k+3],
                                                      next_cursor=k+3 if k+3 < len(files) else None))
        return original(self, method, path, headers=headers, json_body=json_body)
    monkeypatch.setattr(HttpTransport, "request", request)
    return fields


@pytest.mark.parametrize("lane", ["fem", "fdm"])
@pytest.mark.parametrize("mode", ["pcss_per_compute", "pcss_runner", "pcss_reserved",
                                  "headless", "remote", "remote-controlled", "pool"])
def test_fetch_reorders_all_ranks_after_release(client, monkeypatch, lane, mode):
    expected = publish(client, monkeypatch, lane, mode=mode)
    engine, q, run = client
    data = engine.mpi_outputs(problem(lane), checkpoint=run)
    assert np.array_equal(data["ids"], expected["id"])
    assert np.array_equal(data["m"], expected["m"])
    assert data["trajectory"].shape == (40,9)
    assert data["resources"].shape == (5,3)
    assert q.calls.count("solve_cpu_mpi") == q.calls.count("release_cpu_mpi") == 1
    q.username = "other"
    with pytest.raises(MicroLabPoolError):
        engine.mpi_outputs(problem(lane), checkpoint=run)


@pytest.mark.parametrize("fault", ["missing", "corrupt", "path", "norm", "duplicate", "time"])
def test_fetch_rejects_incomplete_or_wrong_outputs(client, monkeypatch, fault):
    publish(client, monkeypatch, "fdm", fault)
    engine, q, run = client
    with pytest.raises(MicroLabPoolError):
        engine.mpi_outputs(problem("fdm"), checkpoint=run)
    assert q.calls.count("solve_cpu_mpi") == 1


def test_spatial_output_masks_match_the_original_mesh():
    from fullmag.live.microlab_mpi_solve import _lower
    from fullmag.live.remote_engine_mpi_outputs import _expected
    from fullmag.live.microlab_mpi_fem import _encode, _mesh_arrays
    from fullmag.live.microlab_mpi_spatial import SpatialModel, SCHEMA
    from test_microlab_mpi_spatial import cylinder
    from test_microlab_mpi_fem import grid_mesh

    ids, active = _expected(_lower(cylinder(), "fdm", 1))
    assert np.array_equal(ids, np.arange(32))
    assert active.sum() == 24 and not active[0]
    mesh = grid_mesh(air=True)
    nodes, tets, markers = _mesh_arrays(mesh.to_ir("study_domain"))
    magnetic = markers > 0
    expected = np.unique(tets[magnetic])
    vectors = np.zeros((len(nodes),3))
    vectors[expected,0] = 1.
    grid, payload = _encode(nodes, tets, magnetic * 1e-11, magnetic * 800e3, vectors, demag=True)
    ids, active = _expected(SpatialModel(dict(**grid, schema=SCHEMA, engine="fem"), payload))
    assert 0 < ids.size < len(nodes) and np.array_equal(ids, expected) and active.all()
