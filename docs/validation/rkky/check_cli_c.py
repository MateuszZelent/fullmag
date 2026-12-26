"""Compare tabulated and constant IEC in the managed Fullmag CLI on all four lanes."""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

import numpy as np


REPO = Path("/opt/fullmag/source")
BINARY = Path("/opt/fullmag/package/bin/fullmag-bin")
DOCS = REPO / "docs/validation/rkky"
TABLE = DOCS / "ru-py-2007.json"
ENGINES = {"fdm-cpu": "cpu_reference_multilayer", "fdm-gpu": "cuda_native_multilayer_convolution",
           "fem-cpu": "fem_cpu_native", "fem-gpu": "fem_native_gpu"}


def script(engine, device, model, steps, mesh):
    law = json.loads(TABLE.read_text(encoding="utf-8"))
    # Independent interpolation at 1.00 nm between 0.93 nm and 1.12 nm.
    j1 = (-60. + 7. * 7. / 19.) * 1e-6
    j2 = (-27. - 17. * 7. / 19.) * 1e-6
    coupling = f"law={law!r}" if model == "table" else f"J1={j1!r}, J2={j2!r}"
    if engine == "fdm":
        snippet = (DOCS / "study_iec.py").read_text(encoding="utf-8").split("study.couplings.interlayer_exchange(")[0]
        snippet = snippet.replace('study.device("cpu"', f'study.device("{device}"')
        snippet = snippet.replace('(0.0, -1.0, 0.0)', '(0.8, 0.6, 0.0)')
        snippet += f"""
study.geometry_object(fm.Box(20e-9,20e-9,1e-9).translate((0,0,2.5e-9)),
                      name="Ru", geometry_name="ru_volume", object_id="nm_id", type="conductor")
study.couplings.interlayer_exchange(a, b, {coupling}, surface_selector="auto_facing",
                     spacer="nm_id", spacer_material="Ru", spacer_thickness_m=1e-9, coupling_id="iec12")
study.solver(gamma=2.211e5, integrator="rk4", fix_dt=1e-14)
study.stages.add_run(until={steps}e-14)
"""
        return snippet
    text = (REPO / "packages/fullmag-py/tests/test_mtj_m21_public_script_e2e.py").read_text(encoding="utf-8")
    cone = text[text.index("_R_BOT_M = "):text.index("def _resolve_fullmag_bin")]
    cone = cone.replace("J1=-1.5e-3,\n        J2=0.0,", coupling + ",")
    cone = cone.replace("(0.0, -1.0, 0.0)", "(0.8, 0.6, 0.0)")
    assert coupling in cone and "(0.8, 0.6, 0.0)" in cone
    return "from pathlib import Path\nimport fullmag as fm\n" + cone + f"""
st, handles = _configure_coaxial_cone_study("rkky_c", device="{device}", ru_layers=2)
st.mesh.save_or_load(Path({str(mesh)!r}))
st.stages.add_run(until={steps}e-14)
"""


def run(lane, model, steps, mesh):
    engine, device = lane.split("-")
    with tempfile.TemporaryDirectory(prefix="iec-c-check-") as tmp:
        base = Path(tmp)
        f = base / "iec.py"
        f.write_text(script(engine, device, model, steps, mesh), encoding="utf-8")
        env = os.environ.copy()
        env.pop("FULLMAG_API_PORT", None)
        out = base / "iec.zarr"
        cp = subprocess.run([BINARY, f, "--headless", "--output-dir", out, "--workspace-root", base / "ws"],
                            env=env, cwd=base, text=True, capture_output=True, timeout=600)
        if cp.returncode:
            raise RuntimeError(f"{lane} {model} {steps}: {cp.stdout[-640:]} {cp.stderr[-1600:]}")
        stage = out / "artifacts"
        metadata = json.loads((stage / "metadata.json").read_text())
        prov = metadata["execution_provenance"]
        assert prov["execution_engine"] == ENGINES[lane] and prov["precision"] == "double"
        assert not prov.get("resolved_fallback") and not prov.get("lossy_fallback_used")
        law_sha256 = None
        if model == "table":
            key = "iec12" if engine == "fdm" else "saf_ru_rkky"
            assert list(prov["iec_tables"]) == [key]
            volume = prov["iec_tables"][key]
            assert volume["material"] == "Ru"
            table = volume["table"]
            law_sha256 = table["law_sha256"]
            assert len(bytes.fromhex(law_sha256)) == 32
            assert table["series_id"] == json.loads(TABLE.read_text())["series_id"]
            assert abs(table["j1_j_per_m2"] - (-60. + 49. / 19.) * 1e-6) < 1e-15
            assert abs(table["j2_j_per_m2"] - (-27. - 119. / 19.) * 1e-6) < 1e-15
        else:
            key = "iec12" if engine == "fdm" else "saf_ru_rkky"
            assert list(prov["iec_tables"]) == [key]
            volume = prov["iec_tables"][key]
            assert volume["material"] == "Ru"
            assert not volume.get("table") and not volume.get("spatial")
        final = json.loads((stage / "m_final.json").read_text())
        initial = json.loads((stage / "m_initial.json").read_text())
        assert final["step"] == steps and abs(final["time"] - steps * 1e-14) < 1e-24
        v0, v = (np.array(x["values"], dtype="<f8") for x in (initial, final))
        assert v0.shape == v.shape and v.ndim == 2 and v.shape[1] == 3
        assert np.isfinite(v).all() and np.isfinite(v0).all() and np.max(np.abs(v-v0)) > 1e-9
        return v0, v, {"lane": lane, "engine": ENGINES[lane], "precision": "double", "fallback": False,
                       "time_s": final["time"], "steps": steps, "model": model, "vectors": len(v),
                       "law_sha256": law_sha256,
                       "initial_sha256_le_f64": hashlib.sha256(v0.tobytes()).hexdigest(),
                       "final_sha256_le_f64": hashlib.sha256(v.tobytes()).hexdigest()}


def delta(a, b):
    assert np.array_equal(a[0], b[0])
    return float(np.max(np.linalg.norm(a[1]-b[1], axis=1)))


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions")
    results = []
    states = {}
    with tempfile.TemporaryDirectory(prefix="iec-c-parity-") as shared:
        mesh = Path(shared) / "ru.fullmag-mesh"
        for lane in ENGINES:
            engine, device = lane.split("-")
            for model, steps in [("table", 1), ("table", 2), ("constant", 2)]:
                initial, final, item = run(lane, model, steps, mesh)
                pair = (initial, final)
                states[engine, device, model, steps] = pair
                if device == "gpu":
                    error = delta(states[engine, "cpu", model, steps], pair)
                    assert error <= 1e-8, (lane, model, steps, error)
                    item["max_vector_delta_cpu_gpu"] = error
                if model == "constant":
                    error = delta(states[engine, device, "table", steps], pair)
                    assert error <= 1e-8, (lane, model, steps, error)
                    item["max_vector_delta_constant_table"] = error
                results.append(item)
                print("OK", lane, model, steps, len(final), flush=True)
    assert len({r["law_sha256"] for r in results if r["model"] == "table"}) == 1
    print("PARITY", json.dumps(results, allow_nan=False))


if __name__ == "__main__":
    main()
