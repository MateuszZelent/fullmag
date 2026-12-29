"""Qualify spatial Ru IEC in strict FP64 on all four managed CLI lanes."""
from __future__ import annotations

import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
import tempfile

import numpy as np

import check_cli_c as c01

REPO = Path(__file__).resolve().parents[3]
DOCS = Path(__file__).resolve().parent
BINARY = Path(os.environ.get("FULLMAG_BIN", "/opt/fullmag/package/bin/fullmag-bin"))
# Reuse the qualified C01 model and its mesh recipe, including outside the container.
c01.REPO, c01.DOCS, c01.TABLE = REPO, DOCS, DOCS / "ru-py-2007.json"
ENGINES = c01.ENGINES
MODELS = ("table", "constant", "uniform_map", "varying_map", "stepped_map")


def thickness_map(model):
    """World XY covers the complete FDM box and the scaled FEM cone."""
    if model == "uniform_map":
        values = [[1e-9] * 3 for _ in range(3)]
    elif model == "varying_map":
        values = [[d * 1e-9 for d in row] for row in
                  ((0.60, 0.70, 0.95), (0.65, 0.78, 1.10), (0.72, 0.90, 1.28))]
    elif model == "stepped_map":
        values = [[d * 1e-9 for d in row] for row in ((0.65, 0.90), (0.78, 1.20))]
    else:
        raise ValueError(f"Unknown map model {model}")
    return {"version": "ru_thickness_map.v1",
            "interpolation": "piecewise_constant" if model == "stepped_map" else "bilinear",
            # Force an interior cut of the 2 nm FDM cells for the step test.
            "x_m": [-16e-9, 0.5e-9 if model == "stepped_map" else 0., 16e-9], "y_m": [-16e-9, 0., 16e-9], "values_m": values}


def script(engine, device, model, steps, mesh):
    if model in ("table", "constant"):
        return c01.script(engine, device, model, steps, mesh)
    if model == "zero":
        source = c01.script(engine, device, "constant", steps, mesh)
        j1, j2 = (-60. + 49. / 19.) * 1e-6, (-27. - 119. / 19.) * 1e-6
        old = f"J1={j1!r}, J2={j2!r}"
        assert old in source
        return source.replace(old, "J1=0.0, J2=0.0")
    source = c01.script(engine, device, "table", steps, mesh)
    law = json.loads(c01.TABLE.read_text(encoding="utf-8"))
    old = f"law={law!r}"
    assert source.count(old) == 1
    return source.replace(old, old + f", spacer_thickness_map={thickness_map(model)!r}")


def check_provenance(prov, lane, model, *, expected_engine=None):
    engine = lane.split("-")[0]
    assert prov["execution_engine"] == (expected_engine or ENGINES[lane]) and prov["precision"] == "double"
    assert not prov.get("resolved_fallback") and not prov.get("lossy_fallback_used")
    key = "iec12" if engine == "fdm" else "saf_ru_rkky"
    assert list(prov["iec_tables"]) == [key]
    volume = prov["iec_tables"][key]
    assert volume["material"] == "Ru"
    if model in ("constant", "zero"):
        assert not volume.get("table") and not volume.get("spatial")
        return None
    if model == "table":
        table = volume["table"]
        assert table["series_id"] == json.loads(c01.TABLE.read_text(encoding="utf-8"))["series_id"]
        return {"law_sha256": table["law_sha256"]}
    assert not volume.get("table")
    spatial = volume["spatial"]
    mapping = thickness_map(model)
    law = json.loads(c01.TABLE.read_text(encoding="utf-8"))
    assert spatial["version"] == mapping["version"] and spatial["interpolation"] == mapping["interpolation"]
    assert spatial["shape_yx"] == [len(mapping["values_m"]), len(mapping["values_m"][0])]
    # "Room temperature" in the source is textual. Never invent a kelvin setpoint.
    assert spatial.get("temperature_k") == law.get("temperature_k")
    expected = volume["pair_count"] * (6 if engine == "fem" else 1)
    assert spatial["sample_count"] == expected
    for field in ("series_id", "stack", "source", "conditions"):
        assert spatial[field] == law[field], (field, spatial[field], law[field])
    for field in ("law_sha256", "map_sha256", "samples_sha256"):
        assert len(bytes.fromhex(spatial[field])) == 32
    expected_sampling = "fdm_overlap_area_weighted" if model == "stepped_map" else "fdm_overlap_center"
    assert spatial["sampling"] == ("fem_dunavant6" if engine == "fem" else expected_sampling)
    assert spatial["sample_count"] > 0
    for field in ("thickness_range_m", "j1_range_j_per_m2", "j2_range_j_per_m2"):
        lo, hi = spatial[field]
        assert math.isfinite(lo) and math.isfinite(hi) and lo <= hi
        if model == "uniform_map":
            assert lo == hi or abs(hi - lo) < 1e-20
        else:
            assert hi > lo
    if model == "uniform_map":
        assert abs(spatial["thickness_range_m"][0] - 1e-9) < 1e-22
        expected = {"j1_range_j_per_m2": (-60. + 49. / 19.) * 1e-6,
                    "j2_range_j_per_m2": (-27. - 119. / 19.) * 1e-6}
        for field, value in expected.items():
            assert all(abs(v - value) < 1e-15 for v in spatial[field]), (field, spatial[field])
    return spatial


def compare_spatial(cpu, gpu):
    if cpu is None or gpu is None:
        assert cpu is gpu
        return
    for field in ("law_sha256", "map_sha256", "samples_sha256", "sample_count", "sampling"):
        assert cpu[field] == gpu[field], (field, cpu[field], gpu[field])


def run(lane, model, steps, mesh, *, cancellation=False):
    engine, device = lane.split("-")
    with tempfile.TemporaryDirectory(prefix="iec-c03-check-") as tmp:
        base = Path(tmp)
        f = base / "iec.py"
        source = script(engine, device, model, steps, mesh)
        if cancellation:
            assert engine == "fdm"
            j1, j2 = (-60. + 49. / 19.) * 1e-6, (-27. - 119. / 19.) * 1e-6
            cosine = -j1 / (2 * j2)
            assert -1 < cosine < 1
            direction = (math.sqrt(1 - cosine**2), cosine, 0.)
            assert "(0.8, 0.6, 0.0)" in source
            source = source.replace("(0.8, 0.6, 0.0)", repr(direction))
        f.write_text(source, encoding="utf-8")
        env = os.environ.copy()
        env.pop("FULLMAG_API_PORT", None)
        out = base / "iec.zarr"
        cp = subprocess.run([BINARY, f, "--headless", "--output-dir", out, "--workspace-root", base / "ws"],
                            env=env, cwd=base, text=True, capture_output=True, timeout=600)
        if cp.returncode:
            raise RuntimeError(f"{lane} {model} {steps}: {cp.stdout[-640:]} {cp.stderr[-1600:]}")
        stage = out / "artifacts"
        prov = json.loads((stage / "metadata.json").read_text())["execution_provenance"]
        spatial = check_provenance(prov, lane, model)
        final = json.loads((stage / "m_final.json").read_text())
        initial = json.loads((stage / "m_initial.json").read_text())
        assert final["step"] == steps and abs(final["time"] - steps * 1e-14) < 1e-24
        v0, v = (np.array(x["values"], dtype="<f8") for x in (initial, final))
        assert v0.shape == v.shape and v.ndim == 2 and v.shape[1] == 3
        assert np.isfinite(v).all() and np.isfinite(v0).all()
        if not cancellation:
            assert np.max(np.abs(v-v0)) > 1e-9
        item = {"lane": lane, "engine": ENGINES[lane], "precision": "double", "fallback": False,
                "time_s": final["time"], "steps": steps, "model": model, "cancellation": cancellation,
                "vectors": len(v), "spatial": spatial,
                "initial_sha256_le_f64": hashlib.sha256(v0.tobytes()).hexdigest(),
                "final_sha256_le_f64": hashlib.sha256(v.tobytes()).hexdigest()}
        return (v0, v), item


def delta(a, b):
    assert np.array_equal(a[0], b[0])
    return float(np.max(np.linalg.norm(a[1]-b[1], axis=1)))


def local_spread(a, b):
    """RMS variation of the change on the uniformly initialized lower layer."""
    assert np.array_equal(a[0], b[0])
    mask = np.linalg.norm(a[0] - np.array([0., 1., 0.]), axis=1) < 1e-10
    assert np.count_nonzero(mask) >= 3
    diff = (a[1] - b[1])[mask]
    return float(np.sqrt(np.mean(np.sum((diff - diff.mean(axis=0))**2, axis=1))))


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions")
    rows, states = [], {}
    with tempfile.TemporaryDirectory(prefix="iec-c03-parity-") as shared:
        mesh = Path(shared) / "ru.fullmag-mesh"
        for lane in ENGINES:
            engine, device = lane.split("-")
            for model in MODELS:
                pair, item = run(lane, model, 2, mesh)
                states[engine, device, model] = pair
                if device == "gpu":
                    error = delta(states[engine, "cpu", model], pair)
                    assert error <= 1e-8, (lane, model, error)
                    item["max_vector_delta_cpu_gpu"] = error
                    if model.endswith("_map"):
                        cpu = next(r for r in rows if r["lane"] == engine + "-cpu" and r["model"] == model)
                        compare_spatial(cpu["spatial"], item["spatial"])
                if model == "uniform_map":
                    for reference in ("table", "constant"):
                        error = delta(states[engine, device, reference], pair)
                        assert error <= 1e-8, (lane, model, reference, error)
                        item["max_vector_delta_" + reference] = error
                if model in ("varying_map", "stepped_map"):
                    uniform = states[engine, device, "uniform_map"]
                    error, spread = delta(uniform, pair), local_spread(pair, uniform)
                    # Require spatially resolved changes above FP64 parity tolerance.
                    assert error > 1e-8 and spread > 1e-8, (lane, model, error, spread)
                    item.update(max_vector_delta_uniform=error, local_delta_rms_spread=spread)
                rows.append(item)
                print("OK", lane, model, flush=True)
        for device in ("cpu", "gpu"):
            mapped, item = run(f"fdm-{device}", "uniform_map", 2, mesh, cancellation=True)
            zero, _ = run(f"fdm-{device}", "zero", 2, mesh, cancellation=True)
            error = delta(mapped, zero)
            assert error <= 1e-11, (device, error)
            item["max_vector_delta_zero_iec"] = error
            rows.append(item)
    print("PARITY_C03 " + json.dumps(rows, allow_nan=False))


if __name__ == "__main__":
    main()
