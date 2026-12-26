"""Measure FDM phase frequencies and FEM eigenmodes for spatial Ru IEC."""
from __future__ import annotations

import json
import math
import os
from pathlib import Path
import subprocess
import tempfile

import check_cli_c03 as c03


def execute(base, name, source, timeout):
    path = base / (name + ".py")
    path.write_text(source, encoding="utf-8")
    out = base / (name + ".zarr")
    env = os.environ.copy()
    env.pop("FULLMAG_API_PORT", None)
    cp = subprocess.run([c03.BINARY, path, "--headless", "--output-dir", out,
                         "--workspace-root", base / ("ws-" + name)], cwd=base,
                        capture_output=True, env=env, text=True, timeout=timeout)
    if cp.returncode:
        raise RuntimeError(f"{name}: {cp.stdout[-440:]} {cp.stderr[-1600:]}")
    return out


def fdm_frequency(base, device, model, sign):
    # Binary time steps avoid an extra fractional step at the final time.
    dt, steps, amplitude = 2.0**-44, 128, 5e-5
    x = math.sqrt(1 - amplitude**2)
    gamma = 28e9 * math.tau * (4e-7 * math.pi)
    bias = 0.3
    source = c03.script("fdm", device, model, steps, None).split("study.solver(")[0]
    source = source.replace("layer.alpha = 0.1", "layer.alpha = 0.0")
    assert "(0.0, 1.0, 0.0)" in source and "(0.8, 0.6, 0.0)" in source
    source = source.replace("(0.0, 1.0, 0.0)", repr((x, amplitude, 0.)))
    source = source.replace("(0.8, 0.6, 0.0)", repr((x, sign * amplitude, 0.)))
    source += f"""
study.b_ext({bias}, 0.0, 0.0)
study.solver(gamma={gamma!r}, integrator="rk4", fix_dt={dt!r})
study.stages.add_run(until={steps * dt!r})
"""
    name = f"fdm-{device}-{model}-{sign}"
    out = execute(base, name, source, 300)
    m = json.loads((out / "artifacts/m_final.json").read_text())
    assert m["step"] == steps and abs(m["time"] - dt * steps) < 1e-23
    v = m["values"]
    assert len(v) == 200 and all(math.isfinite(c) for row in v for c in row)
    # The two layers have the same local coupling profile and opposite or equal phase.
    assert all(abs(a[1]-sign*b[1]) + abs(a[2]-sign*b[2]) < 1e-7
               for a, b in zip(v[:100], v[100:]))
    # Average the complex transverse amplitude before extracting its phase.
    uy = sum(row[1] for row in v[:100]) / 100
    uz = sum(row[2] for row in v[:100]) / 100
    freq = abs(math.atan2(uz, uy)) / (math.tau * m["time"])
    assert math.isfinite(freq) and freq > 0
    expected = None
    if model in ("table", "constant", "uniform_map"):
        j1, j2 = (-60 + 49/19)*1e-6, (-27 - 119/19)*1e-6
        expected = 28e9 * (bias + (1-sign) * (j1 + 2*j2) / (1e6 * 2e-9))
        # Same finite-amplitude phase estimator and tolerance as C01.
        assert abs(freq / expected - 1) < 0.005, (freq, expected)
    prov = json.loads((out / "artifacts/metadata.json").read_text())["execution_provenance"]
    spatial = c03.check_provenance(prov, f"fdm-{device}", model)
    print("OK", name, freq, prov["execution_engine"], flush=True)
    return {"device": device, "model": model, "sign": sign, "frequency_hz": freq,
            "expected_hz": expected, "engine": prov["execution_engine"],
            "precision": prov["precision"], "fallback": False, "spatial": spatial}


def fem_mode(base, device, model, mesh):
    source = c03.script("fem", device, model, 1, mesh).split("st.stages.add_run(")[0]
    assert "(0.8, 0.6, 0.0)" in source
    source = source.replace("(0.8, 0.6, 0.0)", "(0.0, -1.0, 0.0)")
    source += """
st.save("spectrum")
st.stages.add_minimize(method="bb", max_steps=6000, tolA=0.1)
st.stages.add_eigenmodes(
    count=1, operator="full_2x2", include_demag=True, equilibrium_source="relax",
    normalization="unit_l2", damping_policy="ignore", k_vector=(0.0, 0.0, 0.0),
    bc="free", magnetostatic_bc="open_airbox_k0", target="nearest", target_frequency=6e8,
)
"""
    name = f"mode-{model}-{device}"
    out = execute(base, name, source, 600)
    spectrum, = (out / "artifacts/frequency_domain/generations").glob("*/eigen/spectrum.v2.json")
    record = json.loads(spectrum.read_text())["samples"][0]["modes"][0]
    freq = float(record["frequency_hz"])
    assert math.isfinite(freq) and freq > 0
    prov = json.loads((spectrum.parents[1] / "metadata.json").read_text())["execution_provenance"]
    resolution = prov["execution_resolution"]
    resolved = resolution["resolved_execution"]
    assert resolved["backend"] == "fem" and resolved["device"] == device
    assert not resolution["fallback_occurred"] and not prov.get("resolved_fallback")
    assert not prov.get("lossy_fallback_used") and prov["precision"] == "double"
    assert prov["execution_engine"] == ("fem_eigen_native_gpu" if device == "gpu" else "fem_eigen_cpu_baseline")
    diag = json.loads((spectrum.parent / "diagnostics/solver.v1.json").read_text())
    if device == "gpu":
        assert diag["execution_lane"] == "production_gpu"
    spatial = c03.check_provenance(prov, "fem-" + device, model,
                                   expected_engine="fem_eigen_native_gpu" if device == "gpu"
                                   else "fem_eigen_cpu_baseline")
    print("OK", name, freq, prov["execution_engine"], flush=True)
    return {"device": device, "model": model, "frequency_hz": freq, "fallback": False,
            "engine": prov["execution_engine"], "precision": prov["precision"],
            "lane": diag.get("execution_lane"), "spatial": spatial}


def relative(a, b):
    return abs(a["frequency_hz"] - b["frequency_hz"]) / a["frequency_hz"]


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions")
    with tempfile.TemporaryDirectory(prefix="iec-c03-mode-") as tmp:
        base = Path(tmp)
        mesh = base / "ru.fullmag-mesh"
        fdm = {(device, model, sign): fdm_frequency(base, device, model, sign)
               for device in ("cpu", "gpu") for model in c03.MODELS for sign in (1, -1)}
        fem = {(device, model): fem_mode(base, device, model, mesh)
               for device in ("cpu", "gpu") for model in c03.MODELS}
        for model in c03.MODELS:
            for sign in (1, -1):
                error = relative(fdm["cpu", model, sign], fdm["gpu", model, sign])
                assert error < 1e-6, ("fdm", model, sign, error)
                if model.endswith("_map"):
                    c03.compare_spatial(fdm["cpu", model, sign]["spatial"], fdm["gpu", model, sign]["spatial"])
            error = relative(fem["cpu", model], fem["gpu", model])
            assert error < 1e-4, ("fem", model, error)
            if model.endswith("_map"):
                c03.compare_spatial(fem["cpu", model]["spatial"], fem["gpu", model]["spatial"])
        for device in ("cpu", "gpu"):
            for reference in ("table", "constant"):
                for sign in (1, -1):
                    error = relative(fdm[device, reference, sign], fdm[device, "uniform_map", sign])
                    assert error < 1e-6, ("fdm uniform", device, reference, sign, error)
                error = relative(fem[device, reference], fem[device, "uniform_map"])
                assert error < 1e-4, ("fem uniform", device, reference, error)
            for model in ("varying_map", "stepped_map"):
                # The anti-phase FDM measurement is sensitive to IEC; the in-phase one is a control.
                fdm_shift = relative(fdm[device, "uniform_map", -1], fdm[device, model, -1])
                fem_shift = relative(fem[device, "uniform_map"], fem[device, model])
                assert fdm_shift > 1e-4 and fem_shift > 1e-4, (device, model, fdm_shift, fem_shift)
                fdm[device, model, -1]["relative_shift_uniform"] = fdm_shift
                fem[device, model]["relative_shift_uniform"] = fem_shift
        print("SPECTRUM_C03 " + json.dumps({"fdm": list(fdm.values()), "fem": list(fem.values())}, allow_nan=False))


if __name__ == "__main__":
    main()
