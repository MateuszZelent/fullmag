"""Managed MPI integration checks for spatial model v2.

The fixture uses only the standard library. Run through CTest in the CPU MPI
qualification image. --fixture-only checks fixture construction without MPI.
"""
import csv
import itertools
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile


def spin(x, y, z):
    angle = 0.17 * x + 0.11 * y - 0.07 * z
    mz = 0.2 + 0.03 * (x - y)
    r = math.sqrt(1 - mz * mz)
    return (r * math.cos(angle), r * math.sin(angle), mz)


def fixture(path, engine, method, case):
    analytic = case == "analytic"
    demag = case == "demag"
    dt = 3e-12 if analytic else 2.2e-14
    controls = (1e-9, 1e-8, 4e-15 if not analytic else 1e-17,
                1e-14 if not analytic else 1e-12, 0.9, 3.0, 0.2)
    if method == "rk4":
        controls = (0,) * 7
    alpha, gamma = 0.02, 221100
    field = (0, 0, 40000)
    if engine == "fdm":
        dims, spacing, nv, nt = (4, 4, 4), (3e-9,) * 3, 0, 0
        data = bytearray()
        initial = {}
        for z, y, x in itertools.product(range(4), repeat=3):
            active = 1 <= x <= 2 and 1 <= y <= 2 and 1 <= z <= 2
            m = spin(x, y, z) if active else (0, 0, 0)
            a = (0 if analytic else 1.3e-11 * (1 + x / 10)) if active else 0
            ms = 8e5 * (1 + y / 10) if active else 0
            data += struct.pack("<5d", a, ms, *m)
            initial[x + 4 * (y + 4 * z)] = m
    else:
        dims, spacing = (0, 0, 0), (0, 0, 0)
        coords = list(itertools.product(range(5), repeat=3))
        index = {p: i for i, p in enumerate(coords)}
        tets = []
        active_vertices = set()
        for x, y, z in itertools.product(range(4), repeat=3):
            active = 1 <= x <= 2 and 1 <= y <= 2 and 1 <= z <= 2
            for order in itertools.permutations(range(3)):
                p = [x, y, z]
                ids = [index[tuple(p)]]
                for axis in order:
                    p[axis] += 1
                    ids.append(index[tuple(p)])
                if active:
                    active_vertices.update(ids)
                a = (0 if analytic else 1.3e-11 * (1 + x / 10)) if active else 0
                ms = 8e5 * (1 + y / 10) if active else 0
                tets.append((*ids, a, ms))
        nv, nt = len(coords), len(tets)
        data = bytearray()
        initial = {}
        for i, xyz in enumerate(coords):
            m = spin(*xyz) if i in active_vertices else (0, 0, 0)
            data += struct.pack("<6d", *(v * 3e-9 for v in xyz), *m)
            if i in active_vertices:
                initial[i] = m
        for tet in tets:
            data += struct.pack("<4Q2d", *tet)
    header = ("fullmag.cpu_mpi.model.v2", engine, method, *dims, *spacing, 3, dt,
              alpha, gamma, *field, int(demag), *controls, nv, nt)
    (path / "input.txt").write_text(" ".join(map(str, header)) + "\n")
    (path / "model.bin").write_bytes(data)
    return initial, dt, alpha, gamma


def read_output(path, ranks):
    fields = {}
    for rank in range(ranks):
        data = (path / f"field-{rank}.bin").read_bytes()
        assert len(data) % 32 == 0
        for record in struct.iter_unpack("<Q3d", data):
            i, *m = record
            assert i not in fields and all(math.isfinite(x) for x in m)
            fields[i] = tuple(m)
    with (path / "trajectory.csv").open() as f:
        samples = [{k: float(v) for k, v in row.items()} for row in csv.DictReader(f)]
    assert len(samples) == 3 and all(math.isfinite(x) for row in samples for x in row.values())
    return fields, samples


def run(worker, launcher, flag, engine, method, case):
    with tempfile.TemporaryDirectory(prefix="fullmag-mpi-v2-") as tmp:
        base = Path(tmp)
        reference = None
        layouts = (1, 3, 5) if (engine, method, case) == ("fem", "rk45", "demag") else (1, 3)
        for ranks in layouts:
            path = base / str(ranks)
            path.mkdir()
            initial, dt, alpha, gamma = fixture(path, engine, method, case)
            env = dict(os.environ, OMPI_ALLOW_RUN_AS_ROOT="1",
                       OMPI_ALLOW_RUN_AS_ROOT_CONFIRM="1", OMP_NUM_THREADS="1")
            subprocess.run([launcher, flag, str(ranks), worker, str(ranks)],
                           cwd=path, env=env, check=True, timeout=120)
            fields, samples = read_output(path, ranks)
            assert fields.keys() == initial.keys(), (engine, method, case, ranks)
            assert all(math.isclose(s["time_s"], (i + 1) * dt, rel_tol=1e-14)
                       for i, s in enumerate(samples))
            for i, m in fields.items():
                assert abs(math.hypot(*m) - (1 if any(initial[i]) else 0)) < 1e-10
            if case == "analytic":
                # Exact Gilbert solution for a constant z-directed field.
                for i, m in fields.items():
                    x, y, z = initial[i]
                    if not (x or y or z):
                        continue
                    q = gamma * 40000 * (3 * dt) / (1 + alpha * alpha)
                    zz = math.tanh(math.atanh(z) + alpha * q)
                    phi = math.atan2(y, x) + q
                    r = math.sqrt(1 - zz * zz)
                    expected = (r * math.cos(phi), r * math.sin(phi), zz)
                    assert max(abs(a - b) for a, b in zip(m, expected)) < 1e-7
            if case == "demag":
                assert samples[-1]["demag_j"] > 0
            if reference is not None:
                ref_fields, ref_samples = reference
                assert fields.keys() == ref_fields.keys()
                for i in fields:
                    assert max(abs(a - b) for a, b in zip(fields[i], ref_fields[i])) < 2e-8
                for a, b in zip(samples, ref_samples):
                    for key in a:
                        tol = 1e-20 if key.endswith("_j") else 1e-7
                        assert math.isclose(a[key], b[key], rel_tol=2e-7, abs_tol=tol), (key, a, b)
            if reference is None:
                reference = fields, samples
        # Invalid data must fail collectively before any output is published.
        bad = base / "invalid"
        bad.mkdir()
        fixture(bad, engine, method, case)
        data = (bad / "model.bin").read_bytes()
        (bad / "model.bin").write_bytes(data[:-1])
        result = subprocess.run([launcher, flag, "3", worker, "3"], cwd=bad, env=env,
                                timeout=120, capture_output=True)
        assert result.returncode != 0 and not (bad / "trajectory.csv").exists()


if __name__ == "__main__":
    if sys.argv[1:] == ["--fixture-only"]:
        for engine, method, case in itertools.product(("fdm", "fem"), ("rk4", "rk45"),
                                                     ("analytic", "spatial", "demag")):
            with tempfile.TemporaryDirectory() as tmp:
                fixture(Path(tmp), engine, method, case)
        print("12 fixtures validated")
    else:
        run(*sys.argv[1:])
