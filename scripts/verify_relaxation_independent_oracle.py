#!/usr/bin/env python3
"""Run the small independent oracle used by relaxation qualification.

The production lane deliberately invokes this file in a separate Python
process.  It does not reimplement the solver; it checks analytic macrospin
alignment, unit-length final spins, scalar/state consistency, and the stated
energy monotonicity condition against hashed runtime artifacts.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
from typing import Any, Mapping, Sequence


SCHEMA = "fullmag.relaxation.oracle_artifact.v1"
INPUT_SCHEMA = "fullmag.relaxation.oracle_input.v1"
IMPLEMENTATION = "scripts/verify_relaxation_independent_oracle.py"


class OracleError(RuntimeError):
    """The independent oracle could not prove a measurement."""


def require(condition: bool, message: str) -> None:
    if not condition:
        raise OracleError(message)


def canonical_bytes(value: Any) -> bytes:
    return json.dumps(
        value,
        ensure_ascii=False,
        sort_keys=True,
        separators=(",", ":"),
        allow_nan=False,
    ).encode("utf-8")


def sha256_bytes(value: bytes) -> str:
    return hashlib.sha256(value).hexdigest()


def sha256_file(path: Path) -> str:
    return sha256_bytes(path.read_bytes())


def load_json(path: Path, label: str) -> Mapping[str, Any]:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError) as error:
        raise OracleError(f"{label} is not valid JSON: {error}") from error
    require(isinstance(value, Mapping), f"{label} must be an object")
    return value


def safe_artifact(root: Path, raw: object, label: str) -> Path:
    require(isinstance(raw, str) and raw, f"{label} is missing")
    relative = Path(raw)
    require(not relative.is_absolute() and ".." not in relative.parts, f"{label} escaped artifact root")
    path = (root / relative).resolve()
    require(path.is_relative_to(root.resolve()), f"{label} escaped artifact root")
    require(path.is_file(), f"{label} does not exist: {raw}")
    return path


def finite(value: object) -> bool:
    return (
        isinstance(value, (int, float))
        and not isinstance(value, bool)
        and math.isfinite(float(value))
    )


def finite_mapping(value: object) -> bool:
    return isinstance(value, Mapping) and bool(value) and all(
        isinstance(item, (int, float))
        and not isinstance(item, bool)
        and math.isfinite(float(item))
        for item in value.values()
    )


def _fem_lumped_nodal_weights(
    final_state_path: Path,
    *,
    expected_nodes: int,
    active_mask: Sequence[bool] | None,
) -> list[float]:
    metadata_path = final_state_path.parent / "metadata.json"
    require(metadata_path.is_file(), "FEM final state is missing sibling metadata.json for volume weighting")
    metadata = load_json(metadata_path, "FEM sibling metadata")
    execution_plan = metadata.get("execution_plan")
    require(isinstance(execution_plan, Mapping), "FEM metadata execution_plan is missing")
    backend_plan = execution_plan.get("backend_plan")
    require(isinstance(backend_plan, Mapping), "FEM metadata backend_plan is missing")
    mesh = backend_plan.get("mesh")
    object_segments = backend_plan.get("object_segments")
    require(isinstance(mesh, Mapping), "FEM metadata mesh is missing")
    require(isinstance(object_segments, list) and object_segments, "FEM metadata object_segments are missing")

    nodes = mesh.get("nodes")
    cells = mesh.get("cells")
    require(isinstance(nodes, list) and len(nodes) == expected_nodes, "FEM metadata node count mismatch")
    require(isinstance(cells, Mapping), "FEM metadata cells are missing")
    offsets = cells.get("offsets")
    cell_nodes = cells.get("nodes")
    require(isinstance(offsets, list) and len(offsets) >= 2, "FEM metadata cell offsets are invalid")
    require(isinstance(cell_nodes, list) and cell_nodes, "FEM metadata cell nodes are invalid")

    weights = [0.0] * expected_nodes
    num_elements = len(offsets) - 1
    for segment in object_segments:
        require(isinstance(segment, Mapping), "FEM metadata object segment is invalid")
        if segment.get("object_id") == "__air__":
            continue
        start = segment.get("element_start")
        count = segment.get("element_count")
        require(
            isinstance(start, int)
            and not isinstance(start, bool)
            and isinstance(count, int)
            and not isinstance(count, bool)
            and start >= 0
            and count >= 0
            and start + count <= num_elements,
            "FEM metadata object segment element range is invalid",
        )
        for element in range(start, start + count):
            lo = offsets[element]
            hi = offsets[element + 1]
            require(
                isinstance(lo, int) and isinstance(hi, int) and 0 <= lo < hi <= len(cell_nodes),
                f"FEM metadata element {element} offset is invalid",
            )
            idx = cell_nodes[lo:hi]
            require(len(idx) == 4, f"FEM metadata element {element} is not a tetrahedron")
            p0, p1, p2, p3 = (nodes[i] for i in idx)
            ax, ay, az = float(p1[0]) - float(p0[0]), float(p1[1]) - float(p0[1]), float(p1[2]) - float(p0[2])
            bx, by, bz = float(p2[0]) - float(p0[0]), float(p2[1]) - float(p0[1]), float(p2[2]) - float(p0[2])
            cx, cy, cz = float(p3[0]) - float(p0[0]), float(p3[1]) - float(p0[1]), float(p3[2]) - float(p0[2])
            det = ax * (by * cz - bz * cy) - ay * (bx * cz - bz * cx) + az * (bx * cy - by * cx)
            volume = abs(det) / 6.0
            require(math.isfinite(volume) and volume >= 0.0, f"FEM metadata element {element} has invalid volume")
            nodal_weight = volume * 0.25
            for node_index in idx:
                weights[node_index] += nodal_weight

    total_weight = sum(weights)
    require(math.isfinite(total_weight) and total_weight > 0.0, "FEM magnetic domain volume must be positive")
    if active_mask is not None:
        require(
            [weight > 0.0 for weight in weights] == list(active_mask),
            "FEM active_node_mask does not match magnetic tetrahedral support",
        )
    return weights


def state_vectors(path: Path) -> tuple[list[list[float]], list[float] | None]:
    document = load_json(path, "final state")
    values = document.get("values")
    require(isinstance(values, list) and values, "final state values are missing")

    layout = document.get("layout")
    active_mask: list[bool] | None = None
    backend: str | None = None
    if isinstance(layout, Mapping):
        raw_backend = layout.get("backend")
        if isinstance(raw_backend, str):
            backend = raw_backend
        field_semantics = layout.get("field_semantics")
        if isinstance(field_semantics, Mapping) and "active_node_mask" in field_semantics:
            raw_mask = field_semantics.get("active_node_mask")
            require(
                isinstance(raw_mask, list)
                and len(raw_mask) == len(values)
                and all(isinstance(flag, bool) for flag in raw_mask),
                "final state active_node_mask is invalid",
            )
            require(any(raw_mask), "final state has no active magnetic nodes")
            active_mask = raw_mask

    vectors: list[list[float]] = []
    for index, value in enumerate(values):
        require(
            isinstance(value, list)
            and len(value) == 3
            and all(finite(component) for component in value),
            f"final state vector {index} is invalid",
        )
        vector = [float(component) for component in value]
        norm = math.sqrt(sum(component * component for component in vector))
        if active_mask is not None and not active_mask[index]:
            require(norm <= 1e-12, f"final state inactive node {index} is non-zero")
        else:
            require(abs(norm - 1.0) <= 5e-3, f"final state vector {index} is not unit length")
        vectors.append(vector)

    if backend == "fem":
        weights = _fem_lumped_nodal_weights(
            path,
            expected_nodes=len(vectors),
            active_mask=active_mask,
        )
        return vectors, weights
    if active_mask is not None:
        return [vector for vector, active in zip(vectors, active_mask) if active], None
    return vectors, None


def mean_vector(
    vectors: Sequence[Sequence[float]],
    weights: Sequence[float] | None = None,
) -> dict[str, float]:
    if weights is not None:
        require(len(weights) == len(vectors), "state weights length mismatch")
        total_weight = sum(weights)
        require(math.isfinite(total_weight) and total_weight > 0.0, "state weights must be positive")
        return {
            "mx": sum(weight * vector[0] for vector, weight in zip(vectors, weights)) / total_weight,
            "my": sum(weight * vector[1] for vector, weight in zip(vectors, weights)) / total_weight,
            "mz": sum(weight * vector[2] for vector, weight in zip(vectors, weights)) / total_weight,
        }
    count = float(len(vectors))
    return {
        "mx": sum(vector[0] for vector in vectors) / count,
        "my": sum(vector[1] for vector in vectors) / count,
        "mz": sum(vector[2] for vector in vectors) / count,
    }


def run(input_path: Path, output_path: Path, artifact_root: Path) -> None:
    input_document = load_json(input_path, "oracle input")
    require(input_document.get("schema_version") == INPUT_SCHEMA, "oracle input schema is invalid")
    algorithm = input_document.get("algorithm")
    lane = input_document.get("lane")
    precision = input_document.get("precision")
    workload = input_document.get("workload")
    oracle_identity = input_document.get("oracle")
    require(all(isinstance(value, str) and value for value in (algorithm, lane, precision, workload)), "oracle input identity is incomplete")
    require(
        isinstance(oracle_identity, Mapping)
        and isinstance(oracle_identity.get("kind"), str)
        and isinstance(oracle_identity.get("id"), str),
        "oracle input oracle identity is incomplete",
    )
    measurements = input_document.get("measurements")
    require(isinstance(measurements, list) and len(measurements) >= 6, "oracle input measurements are incomplete")

    comparisons: list[dict[str, Any]] = []
    for index, item in enumerate(measurements):
        require(isinstance(item, Mapping), f"measurement {index} is invalid")
        input_contract_path = safe_artifact(artifact_root, item.get("input_contract_path"), f"measurement {index} input contract")
        final_state_path = safe_artifact(artifact_root, item.get("final_state_path"), f"measurement {index} final state")
        input_contract_hash = item.get("input_contract_sha256")
        final_state_hash = item.get("final_state_sha256")
        require(isinstance(input_contract_hash, str) and len(input_contract_hash) == 64, f"measurement {index} input hash is invalid")
        require(isinstance(final_state_hash, str) and len(final_state_hash) == 64, f"measurement {index} state hash is invalid")
        require(sha256_file(input_contract_path) == input_contract_hash, f"measurement {index} input hash mismatch")
        require(sha256_file(final_state_path) == final_state_hash, f"measurement {index} state hash mismatch")
        contract = load_json(input_contract_path, f"measurement {index} input contract")
        contract_workload = contract.get("workload_id")
        require(
            isinstance(contract_workload, str) and contract_workload.endswith(f".{workload}"),
            f"measurement {index} workload binding is invalid",
        )

        result = item.get("result")
        require(isinstance(result, Mapping), f"measurement {index} result is missing")
        metrics = result.get("metrics")
        require(finite_mapping(metrics), f"measurement {index} metrics are invalid")
        assert isinstance(metrics, Mapping)
        vectors, weights = state_vectors(final_state_path)
        observed_state = mean_vector(vectors, weights)
        state_tolerance = 1e-4 if precision == "fp32" else 1e-8
        for component in ("mx", "my", "mz"):
            require(component in metrics and finite(metrics[component]), f"measurement {index} scalar {component} is missing")
            require(
                abs(float(metrics[component]) - observed_state[component]) <= state_tolerance,
                f"measurement {index} scalar/state mismatch for {component}",
            )

        if workload == "macrospin":
            reference = {"mz": 1.0}
            observed = {"mz": observed_state["mz"]}
            absolute_error = {"mz": abs(observed["mz"] - reference["mz"])}
            tolerance = {"mz": 1e-2}
            require(absolute_error["mz"] <= tolerance["mz"], f"measurement {index} macrospin alignment failed")
        elif workload == "exchange_demag":
            initial = item.get("initial_energy_j")
            final = metrics.get("energy_j")
            require(finite(initial) and finite(final), f"measurement {index} exchange-demag energies are invalid")
            tolerance_value = max(1e-30, abs(float(initial)) * 1e-10)
            increase = max(0.0, float(final) - float(initial))
            reference = {"initial_energy_j": float(initial)}
            observed = {"final_energy_j": float(final)}
            absolute_error = {"energy_increase_j": increase}
            tolerance = {"energy_increase_j": tolerance_value}
            require(increase <= tolerance_value, f"measurement {index} exchange-demag energy increased")
        else:
            raise OracleError(f"unsupported workload: {workload}")

        comparisons.append(
            {
                "input_contract_path": item["input_contract_path"],
                "input_contract_sha256": input_contract_hash,
                "final_state_path": item["final_state_path"],
                "final_state_sha256": final_state_hash,
                "reference": reference,
                "observed": observed,
                "state_observed": observed_state,
                "absolute_error": absolute_error,
                "tolerance": tolerance,
                "status": "passed",
            }
        )

    payload = {
        "schema_version": SCHEMA,
        "oracle": dict(oracle_identity),
        "status": "passed",
        "cell": {"algorithm": algorithm, "lane": lane, "precision": precision},
        "workload": workload,
        "measurement_count": len(comparisons),
        "independence": {
            "kind": "standalone_python_oracle",
            "implementation": IMPLEMENTATION,
            "implementation_sha256": sha256_file(Path(__file__).resolve()),
        },
        "input_path": str(input_path.resolve().relative_to(artifact_root.resolve()).as_posix()),
        "input_sha256": sha256_file(input_path),
        "comparisons": comparisons,
    }
    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_bytes(canonical_bytes(payload) + b"\n")


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--artifact-root", type=Path, required=True)
    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        run(args.input.resolve(), args.output.resolve(), args.artifact_root.resolve())
    except (OSError, OracleError, ValueError) as error:
        print(f"RELAXATION_ORACLE_BLOCKED: {error}")
        return 3
    print(f"RELAXATION_ORACLE_PASSED output={args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
