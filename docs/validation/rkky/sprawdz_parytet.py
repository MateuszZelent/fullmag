"""Compare all vectors from one and two RK4 steps in the managed Fullmag backend."""
import hashlib
import json
import re
import numpy as np
import os
from pathlib import Path
import subprocess
import tempfile

repo = Path("/opt/fullmag/source")
binary = Path("/opt/fullmag/package/bin/fullmag-bin")
docs = repo / "docs/validation/rkky"
text = (repo / "packages/fullmag-py/tests/test_mtj_m21_public_script_e2e.py").read_text()
cone = text[text.index("_R_BOT_M = "):text.index("def _resolve_fullmag_bin")]
results = []
states = {}
shared = tempfile.TemporaryDirectory(prefix="iec-parity-")
shared_mesh = Path(shared.name)/"ru.fullmag-mesh"
for lane, steps in [(name, n) for name in ("fdm-cpu", "fdm-gpu", "fem-cpu", "fem-gpu") for n in (1, 2)]:
    engine, device = lane.split("-")
    if engine == "fdm":
        snippet = (docs / "study_iec.py").read_text().split("study.couplings.interlayer_exchange(")[0]
        snippet = snippet.replace('study.device("cpu"', f'study.device("{device}"')
        snippet = snippet.replace('(0.0, -1.0, 0.0)', '(1.0, 0.0, 0.0)')
        snippet += """
study.geometry_object(fm.Box(20e-9,20e-9,1e-9).translate((0,0,2.5e-9)),
                      name="Ru", geometry_name="ru_volume", object_id="nm_id", type="conductor")
study.couplings.rkky(a.surface("top"), b.surface("bottom"), J1=-0.5e-3,
                     execution="iec_v1", spacer="nm_id", spacer_material="Ru",
                     spacer_thickness_m=1e-9, coupling_id="iec12")
study.solver(gamma=2.211e5, integrator="rk4", fix_dt=1e-14)
study.stages.add_run(until=2e-14)
study.stages.add_save_state(artifact_name="terminal.zarr",format="zarr",dataset="m")
"""
    elif engine == "fem":
        snippet = "from pathlib import Path\nimport fullmag as fm\n" + cone
        snippet += f"""
st, handles = _configure_coaxial_cone_study("rkky_ab", device="{device}", ru_layers=2)
st.mesh.save_or_load(Path({str(shared_mesh)!r}))
st.stages.add_run(until=2e-14)
st.stages.add_save_state(artifact_name="terminal.zarr",format="zarr",dataset="m")
"""
    snippet = snippet.replace("until=2e-14", f"until={steps}e-14")
    with tempfile.TemporaryDirectory(prefix="iec-check-") as tmp:
        base = Path(tmp)
        f = base / "iec.py"
        f.write_text(snippet)
        env = os.environ.copy()
        env.pop("FULLMAG_API_PORT", None)
        out = base / "out.zarr"

        cp = subprocess.run([binary, f, "--headless", "--output-dir", out, "--workspace-root", base / "ws"],
                            env=env, cwd=base, text=True, capture_output=True, timeout=600)
        if cp.returncode:
            print("FAILED", lane, cp.returncode, cp.stdout[-440:], cp.stderr[-1400:], flush=True)
            raise RuntimeError(f"Failed {lane} step {steps}")
        stage = out/"stages/stage_00_flat_run"
        prov = json.loads((stage/"metadata.json").read_text())["execution_provenance"]
        wanted = {"fdm-cpu":"cpu_reference_multilayer","fdm-gpu":"cuda_native_multilayer_convolution",
                  "fem-cpu":"fem_cpu_native","fem-gpu":"fem_native_gpu"}
        assert prov["execution_engine"] == wanted[lane] and prov["precision"] == "double"
        assert not prov.get("resolved_fallback") and not prov.get("lossy_fallback_used")
        final = json.loads((stage/"m_final.json").read_text())
        initial = json.loads((stage/"m_initial.json").read_text())
        assert final["step"] == steps and abs(final["time"] - steps * 1e-14) < 1e-24
        v0, v = (np.array(x["values"],dtype="<f8") for x in (initial,final))
        assert v0.shape == v.shape and v.ndim == 2 and v.shape[1] == 3
        assert np.isfinite(v).all() and np.isfinite(v0).all() and np.max(np.abs(v-v0)) > 1e-9
        states[engine,device,steps] = (v0,v)
        item = {"lane":lane,"engine":wanted[lane],"precision":"double","fallback":False,
                "time_s":final["time"], "steps":steps, "vectors":len(v),
                "initial_sha256_le_f64":hashlib.sha256(v0.tobytes()).hexdigest(),
                "final_sha256_le_f64":hashlib.sha256(v.tobytes()).hexdigest(),
                "E_final_J_printed":float(re.search(r"final_E_total: (\S+) J",cp.stdout).group(1))}
        if device == "gpu":
            base0, basev = states[engine,"cpu",steps]
            assert np.array_equal(base0, v0)
            item["max_vector_delta_cpu_gpu"] = float(np.max(np.linalg.norm(basev-v,axis=1)))
            assert item["max_vector_delta_cpu_gpu"] <= 1e-8, item
        results.append(item)
        print("OK",lane,steps,len(v),item.get("max_vector_delta_cpu_gpu"),flush=True)
shared.cleanup()
print("PARITY",json.dumps(results))
