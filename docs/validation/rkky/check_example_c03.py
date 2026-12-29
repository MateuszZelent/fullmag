"""Run the shipped C03 example and reconstruct its sampled ranges independently."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

import numpy as np


if not __debug__:
    raise RuntimeError("Enable assertions to check the example")
root = Path(__file__).resolve().parents[3]
example = root / "examples" / "rkky_ru_map.py"
binary = os.environ.get("FULLMAG_BIN", "/opt/fullmag/package/bin/fullmag-bin")
env = os.environ.copy()
env.pop("FULLMAG_API_PORT", None)
with tempfile.TemporaryDirectory(prefix="iec-c03-public-") as tmp:
    base = Path(tmp)
    out = base / "example.zarr"
    cp = subprocess.run([binary, example, "--headless", "--output-dir", out,
                         "--workspace-root", base / "ws"], env=env, cwd=base,
                        capture_output=True, text=True, timeout=300)
    if cp.returncode:
        raise RuntimeError(cp.stderr[-1200:])
    stage = out / "artifacts"
    prov = json.loads((stage / "metadata.json").read_text())["execution_provenance"]
    final = json.loads((stage / "m_final.json").read_text())
    assert prov["execution_engine"] == "cpu_reference_multilayer"
    assert prov["precision"] == "double" and not prov.get("resolved_fallback")
    assert not prov.get("lossy_fallback_used")
    assert final["step"] == 1000 and abs(final["time"] - 1e-11) < 1e-23
    vectors = np.array(final["values"])
    assert vectors.shape == (32, 3) and np.isfinite(vectors).all()
    assert np.max(np.abs(np.linalg.norm(vectors, axis=1) - 1)) < 1e-12
    assert np.ptp(vectors[:16, 2]) > 1e-5
    volume = prov["iec_tables"]["iec_ru"]
    spatial = volume["spatial"]
    assert abs(volume["thickness_m"] - 1e-9) < 1e-22
    assert spatial["sample_count"] == 16 and spatial["shape_yx"] == [2, 3]
    assert spatial["sampling"] == "fdm_overlap_center"
    # Independent reference, in nm. The upper row differs from the lower by 0.12 nm.
    xy = np.array([-7.5, -2.5, 2.5, 7.5])
    d = (np.interp(xy, [-10., 0., 10.], [.52, .84, 1.18])
         + ((xy+10.)/20. * .12)[:, None]) * 1e-9
    points = json.loads((Path(__file__).parent / "ru-py-2007.json").read_text())["points"]
    xp = [r["d_m"] for r in points]
    j1, j2 = [np.interp(d, xp, [r[key] for r in points]) for key in ("j1", "j2")]
    for field, a, tol in [("thickness_range_m", d, 1e-23), ("j1_range_j_per_m2", j1, 1e-17),
                          ("j2_range_j_per_m2", j2, 1e-17)]:
        np.testing.assert_allclose(spatial[field], [a.min(), a.max()], atol=tol, rtol=0.)
    print("EXAMPLE_C03 " + json.dumps({
        "script": example.name, "engine": prov["execution_engine"], "precision": prov["precision"],
        "fallback": False, "step": final["step"], "time": final["time"], "spatial": spatial,
        "reference_d_m": d.tolist(), "reference_j1_j_m2": j1.tolist(),
        "reference_j2_j_m2": j2.tolist(), "m_final": vectors.tolist()
    }, allow_nan=False))
