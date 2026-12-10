"""Verify the three published CPU/GPU H_demag comparisons from archive 20."""

import hashlib
import json
from pathlib import Path
import tarfile

import numpy as np


CASES = ("bilayer", "curved_shells", "perforated")
MANIFEST = "accepted_observables_stream.v1.json"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def select_runs(index, expected):
    rows = {}
    for case in CASES:
        run_ids = expected[case]["run_ids"]
        require(len(run_ids) == 2, f"{case}: expected a CPU and a GPU solver run")
        for device, run_id in zip(("cpu", "gpu"), run_ids):
            matches = [row for row in index if row["solver_run_id"] == run_id]
            require(len(matches) == 1, f"{case}/{device}: expected one index entry for {run_id}")
            row = matches[0]
            require(row["script"] == f"native/airbox_{case}_{device}.py",
                    f"{run_id}: script differs from the {case}/{device} comparison")
            require(row["folder"] == f"solver/{run_id}/", f"{run_id}: archive folder mismatch")
            rows[case, device] = row
    return rows


def read_pinned_members(archive_path, rows):
    wanted = {row["folder"] + name for row in rows
              for name in (MANIFEST, row["observables"]["H_demag"])}
    data = {}
    with tarfile.open(archive_path, "r|gz") as archive:
        for member in archive:
            if member.name in wanted:
                require(member.isfile() and member.name not in data,
                        f"Expected one regular archive member for {member.name}")
                with archive.extractfile(member) as source:
                    data[member.name] = source.read()
    missing = wanted - data.keys()
    require(not missing, f"Missing indexed archive members: {sorted(missing)}")
    return data


def load_field(row, data):
    run_id = row["solver_run_id"]
    prefix = row["folder"]
    spool = json.loads(data[prefix + MANIFEST])
    carrier = spool["capture"]["carrier"]
    layout = carrier["layout"]
    descriptor = layout["field_semantics"]["descriptor"]
    matches = [field for field in spool["fields"] if field["metadata"]["quantity_id"] == "H_demag"]
    require(len(matches) == 1, f"{run_id}: expected one H_demag field")
    field = matches[0]
    metadata = field["metadata"]
    require(metadata["layout"] == layout and metadata["carrier_id"] == "fem:local_nodes"
            and metadata["n_comp"] == 3 and descriptor["function_space"]["ordering"] == "by_node",
            f"{run_id}: expected a three-component FEM field in local node order")
    require(carrier["source_clock"] == row["source_clock"] and row["source_clock"]["accepted_step"] == 1,
            f"{run_id}: accepted clock differs from the index or the specified step")
    topology = row["topology"]
    require(descriptor["topology_id"] == topology
            and layout["topology_fingerprint"].removeprefix("sha256:") == topology.removeprefix("sha256:"),
            f"{run_id}: archived topology differs from the index")

    name = row["observables"]["H_demag"]
    blob = data[prefix + name]
    digest = hashlib.sha256(blob).hexdigest()
    require(field["file_name"] == name == f"accepted-observable-H_demag-{digest}.f64le"
            and field["values_sha256"] == digest, f"{run_id}: H_demag file or SHA-256 differs from the index")
    nodes = row["nodes"]
    require(nodes == layout["n_nodes"] == carrier["fem_local_node_map"]["node_count"]
            and field["value_count"] == 3 * nodes and len(blob) == 3 * nodes * 8,
            f"{run_id}: inconsistent H_demag node or component count")
    values = np.frombuffer(blob, dtype="<f8").reshape(nodes, 3)
    require(np.all(np.isfinite(values)), f"{run_id}: nonfinite H_demag")
    return carrier, values


def verify_case(case, rows, data, expected):
    cpu_carrier, cpu = load_field(rows[case, "cpu"], data)
    gpu_carrier, gpu = load_field(rows[case, "gpu"], data)
    semantics = cpu_carrier["layout"]["field_semantics"]
    require(semantics == gpu_carrier["layout"]["field_semantics"]
            and cpu_carrier["fem_local_node_map"] == gpu_carrier["fem_local_node_map"],
            f"{case}: field semantics or local node maps differ")
    require(cpu_carrier["source_clock"] == gpu_carrier["source_clock"] == expected["clock"],
            f"{case}: published and archived clocks differ")
    require(semantics["descriptor"]["topology_id"] == expected["topology"],
            f"{case}: published and archived topologies differ")
    mask = np.asarray(semantics["active_node_mask"])
    require(mask.shape == (len(cpu),) and mask.dtype == np.bool_ and np.any(mask),
            f"{case}: invalid active node mask")
    active = int(np.count_nonzero(mask))
    require(len(cpu) == expected["total_nodes"] and active == expected["magnetic_active_nodes"],
            f"{case}: published and archived node counts differ")

    delta = np.linalg.norm(cpu - gpu, axis=1)
    metrics = {
        "max_abs_delta_all_nodes_Apm": np.max(delta),
        "max_abs_delta_active_nodes_Apm": np.max(delta[mask]),
        "rms_delta_active_nodes_Apm": np.sqrt(np.mean(delta[mask] ** 2)),
    }
    for key, value in metrics.items():
        require(np.isclose(value, expected[key], rtol=1e-10, atol=0),
                f"{case}: {key} is {value}, expected {expected[key]}")
    print(case, len(cpu), active, *metrics.values())


def main():
    here = Path(__file__).parent
    index = json.loads((here / "indeks-pol.json").read_text())
    expected = json.loads((here / "porownanie-pol.json").read_text())
    rows = select_runs(index, expected)
    data = read_pinned_members(here / "20-pola-wezlowe-19-przebiegow.tar.gz", rows.values())
    for case in CASES:
        verify_case(case, rows, data, expected[case])
    print("Verified all three CPU/GPU pairs against the archived node fields.")


if __name__ == "__main__":
    main()
