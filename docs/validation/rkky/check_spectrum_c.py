"""FDM macrospin frequencies and FEM eigenmodes on a cone with two Ru mesh layers."""
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, "/opt/fullmag/source/docs/validation/rkky")
from check_cli_c import BINARY, script


def fdm_frequency(base, device, sign):
    """Linearize about parallel saturation. Track less than half a period without phase wrapping."""
    # Binary time steps avoid an extra fractional step at the final time.
    dt, steps, amplitude = 2.0**-44, 128, 5e-5
    x = math.sqrt(1 - amplitude**2)
    gamma = 28e9 * math.tau * (4e-7 * math.pi)
    bias = 0.3
    study = script("fdm", device, "table", steps, None).split("study.solver(")[0]
    study = study.replace("layer.alpha = 0.1", "layer.alpha = 0.0")
    study = study.replace("(0.0, 1.0, 0.0)", repr((x, amplitude, 0.)))
    study = study.replace("(0.8, 0.6, 0.0)", repr((x, sign * amplitude, 0.)))
    study += f"""
study.b_ext({bias}, 0.0, 0.0)
study.solver(gamma={gamma!r}, integrator="rk4", fix_dt={dt!r})
study.stages.add_run(until={steps * dt!r})
"""
    name = f"fdm-{device}-{sign}"
    path = base / (name + ".py")
    path.write_text(study, encoding="utf-8")
    out = base / (name + ".zarr")
    env = os.environ.copy()
    env.pop("FULLMAG_API_PORT", None)
    cp = subprocess.run([BINARY, path, "--headless", "--output-dir", out,
                         "--workspace-root", base / ("ws-" + name)], cwd=base,
                        capture_output=True, env=env, text=True, timeout=300)
    if cp.returncode:
        raise RuntimeError(f"{name}: {cp.stdout[-440:]} {cp.stderr[-1300:]}")
    m = json.loads((out / "artifacts/m_final.json").read_text())
    assert m["step"] == steps and abs(m["time"] - dt * steps) < 1e-23
    v = m["values"]
    assert len(v) == 200
    pairs = zip(v[:100], v[100:])
    assert all(abs(a[1]-sign*b[1]) + abs(a[2]-sign*b[2]) < 1e-7 for a, b in pairs)
    freq = abs(math.atan2(v[0][2], v[0][1])) / (math.tau * m["time"])
    j1, j2 = (-60 + 49/19)*1e-6, (-27 - 119/19)*1e-6
    expected = 28e9 * (bias + (1-sign) * (j1 + 2*j2) / (1e6 * 2e-9))
    assert abs(freq / expected - 1) < 0.005, (freq, expected)
    prov = json.loads((out / "artifacts/metadata.json").read_text())["execution_provenance"]
    assert prov["precision"] == "double" and not prov.get("resolved_fallback")
    assert prov["iec_tables"]["iec12"]["table"]["series_id"].startswith("belmeguenai-2007-")
    engine = "cpu_reference_multilayer" if device == "cpu" else "cuda_native_multilayer_convolution"
    assert prov["execution_engine"] == engine
    print("OK", name, freq, engine, flush=True)
    return {"device": device, "sign": sign, "frequency_hz": freq, "expected_hz": expected,
            "engine": engine, "precision": prov["precision"], "fallback": False}


def evaluate(base, device, model):
    mesh = base / "ru.fullmag-mesh"
    study = script("fem", device, model, 1, mesh).split("st.stages.add_run(")[0]
    study = study.replace("(0.8, 0.6, 0.0)", "(0.0, -1.0, 0.0)")
    study += """
st.save("spectrum")
st.stages.add_minimize(method="bb", max_steps=6000, tolA=0.1)
st.stages.add_eigenmodes(
    count=1, operator="full_2x2", include_demag=True, equilibrium_source="relax",
    normalization="unit_l2", damping_policy="ignore", k_vector=(0.0, 0.0, 0.0),
    bc="free", magnetostatic_bc="open_airbox_k0", target="nearest", target_frequency=6e8,
)
"""
    name = f"mode-{model}-{device}"
    path = base / (name + ".py")
    path.write_text(study, encoding="utf-8")
    out = base / (name + ".zarr")
    env = os.environ.copy()
    env.pop("FULLMAG_API_PORT", None)
    cp = subprocess.run([BINARY, path, "--headless", "--output-dir", out,
                         "--workspace-root", base / ("ws-" + name)], cwd=base,
                        capture_output=True, env=env, text=True, timeout=600)
    if cp.returncode:
        raise RuntimeError(f"{name}: {cp.stdout[-440:]} {cp.stderr[-1300:]}")
    spectrum, = (out / "artifacts/frequency_domain/generations").glob("*/eigen/spectrum.v2.json")
    record = json.loads(spectrum.read_text())["samples"][0]["modes"][0]
    freq = float(record["frequency_hz"])
    assert math.isfinite(freq) and freq > 0
    data = json.loads((spectrum.parents[1] / "metadata.json").read_text())
    prov = data["execution_provenance"]
    resolution = prov["execution_resolution"]
    resolved = resolution["resolved_execution"]
    assert resolved["backend"] == "fem" and resolved["device"] == device
    assert not resolution["fallback_occurred"] and not prov.get("resolved_fallback")
    assert prov["precision"] == "double"
    if model == "table":
        assert prov["iec_tables"]["saf_ru_rkky"]["table"]["series_id"].startswith("belmeguenai-2007-")
    else:
        volume = prov["iec_tables"]["saf_ru_rkky"]
        assert volume["material"] == "Ru"
        assert not volume.get("table") and not volume.get("spatial")
    diag = json.loads((spectrum.parent / "diagnostics/solver.v1.json").read_text())
    if device == "gpu":
        assert prov["execution_engine"] == "fem_eigen_native_gpu"
        assert diag["execution_lane"] == "production_gpu"
    item = {"device": device, "model": model, "frequency_hz": freq, "fallback": False,
            "engine": prov["execution_engine"], "precision": prov.get("precision"),
            "lane": diag.get("execution_lane"), "law": prov.get("iec_tables")}
    print("OK", name, freq, prov["execution_engine"], flush=True)
    return item


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions")
    with tempfile.TemporaryDirectory(prefix="iec-c-mode-") as tmp:
        base = Path(tmp)
        fdm = [fdm_frequency(base, device, sign) for device in ("cpu", "gpu") for sign in (1, -1)]
        for i in (0, 1):
            assert abs(fdm[i]["frequency_hz"] / fdm[i+2]["frequency_hz"] - 1) < 1e-6
        rows = [evaluate(base, device, model) for device in ("cpu", "gpu") for model in ("table", "constant")]
        for i, j in ((0, 1), (2, 3), (0, 2), (1, 3)):
            error = abs(rows[i]["frequency_hz"] - rows[j]["frequency_hz"]) / rows[i]["frequency_hz"]
            assert error < 1e-4, (i, j, error)
        print("SPECTRUM", json.dumps({"fdm": fdm, "fem": rows}, allow_nan=False))


if __name__ == "__main__":
    main()
