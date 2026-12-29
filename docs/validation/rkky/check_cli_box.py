"""Run the public Ru Box examples on every strict FP64 engine."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

import numpy as np

from check_cli_c03 import BINARY, ENGINES, REPO, delta


def run(example, lane):
    solver, device = lane.split("-")
    original = REPO / "examples" / example
    source = original.read_text(encoding="utf-8")
    assert source.count('study.engine("fdm")') == source.count('study.device("cpu"') == 1
    source = source.replace('study.engine("fdm")', f'study.engine("{solver}")')
    source = source.replace('study.device("cpu"', f'study.device("{device}"')
    with tempfile.TemporaryDirectory(prefix="rkky-box-") as tmp:
        base = Path(tmp)
        f = base / "examples" / example
        f.parent.mkdir()
        f.write_text(source, encoding="utf-8")
        table = Path("docs/validation/rkky/ru-py-2007.json")
        (base / table).parent.mkdir(parents=True)
        shutil.copyfile(REPO / table, base / table)
        out = base / "example.zarr"
        env = os.environ.copy()
        env.pop("FULLMAG_API_PORT", None)
        cp = subprocess.run(
            [BINARY, f, "--headless", "--output-dir", out, "--workspace-root", base / "ws"],
            env=env,
            cwd=base,
            text=True,
            capture_output=True,
            timeout=600,
        )
        if cp.returncode:
            raise RuntimeError(f"{example} {lane}: {cp.stdout[-640:]} {cp.stderr[-1600:]}")
        stage = out / "artifacts"
        prov = json.loads((stage / "metadata.json").read_text())["execution_provenance"]
        final = json.loads((stage / "m_final.json").read_text())
        initial = json.loads((stage / "m_initial.json").read_text())
        volume = prov["iec_tables"]["iec_ru"]
        kind = "spatial" if example == "rkky_ru_map.py" else "table"
        assert volume["material"] == "Ru" and volume["pair_count"] > 0 and volume[kind]
        assert prov["execution_engine"] == ENGINES[lane] and prov["precision"] == "double"
        assert not prov.get("resolved_fallback") and not prov.get("lossy_fallback_used")
        assert final["step"] == 1000 and abs(final["time"] - 1e-11) < 1e-22
        v0, v = (np.array(x["values"], dtype="<f8") for x in (initial, final))
        assert v0.shape == v.shape and v.ndim == 2 and v.shape[1] == 3
        assert np.isfinite(v).all() and np.isfinite(v0).all() and np.max(np.abs(v - v0)) > 1e-9
        return (v0, v), {
            "example": example,
            "lane": lane,
            "engine": prov["execution_engine"],
            "precision": prov["precision"],
            "fallback": False,
            "time_s": final["time"],
            "steps": final["step"],
            "pair_count": volume["pair_count"],
            "model": kind,
            "original_sha256": hashlib.sha256(original.read_bytes()).hexdigest(),
            "script_sha256": hashlib.sha256(f.read_bytes()).hexdigest(),
            "initial_sha256_le_f64": hashlib.sha256(v0.tobytes()).hexdigest(),
            "final_sha256_le_f64": hashlib.sha256(v.tobytes()).hexdigest(),
        }


def main():
    records = []
    for example in ("rkky_ru.py", "rkky_ru_map.py"):
        for solver in ("fdm", "fem"):
            cpu, first = run(example, solver + "-cpu")
            gpu, second = run(example, solver + "-gpu")
            discrepancy = delta(cpu, gpu)
            assert discrepancy <= 1e-8, (example, solver, discrepancy)
            second["max_cpu_gpu_delta"] = discrepancy
            records.extend([first, second])
    print("PARITY_BOX", json.dumps(records, sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    main()
