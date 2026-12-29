"""Check consistency of the fresh measurements created by run_llg_dev_contract."""

from __future__ import annotations

import hashlib
from pathlib import Path
import json

if __package__:
    from .compare_llg_rk45_measurements import compare, LANES
    from .validate_llg_rk45_algebra_bundle import strict_json, check_measurement_fields, run_receipt
else:
    from compare_llg_rk45_measurements import compare, LANES
    from validate_llg_rk45_algebra_bundle import strict_json, check_measurement_fields, run_receipt


def seal_measurements(directory: Path, snapshot: str, inputs: str, after: str, configuration: str) -> None:
    hashes, documents = {}, {}
    for backend, device, precision in LANES:
        for policy in ("fixed", "adaptive"):
            name = f"{backend}-{device}-{precision}-{policy}.json"
            raw = (directory / name).read_bytes()
            hashes[name] = hashlib.sha256(raw).hexdigest()
            doc = strict_json(raw)
            check_measurement_fields(doc, snapshot, inputs, configuration)
            documents[backend, device, precision, policy] = doc
    parity = strict_json((directory / "rk45-parity.json").read_bytes())
    expected = {"schema_version": "fullmag.llg_rk45_parity.v1", "status": "pass",
                "measurement_sha256": hashes, "comparisons": compare(documents)}
    if parity != expected:
        raise ValueError("parity report does not match all ten measurements")
    receipt = run_receipt(snapshot, inputs, after, hashes, parity, configuration)
    with (directory / "rk45-managed-run.json").open("x", encoding="utf-8") as file:
        json.dump(receipt, file, indent=2, sort_keys=True, allow_nan=False)
        file.write("\n")