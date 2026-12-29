"""Plan independent, headless Shared Runner inputs for a pinned Fullmag image."""
from __future__ import annotations

import math
from copy import deepcopy
from dataclasses import dataclass
from typing import Any, Iterator

from fullmag.runtime.static_field_probe import canonical_probe_quantity

_STATIC = {"mesh", "compute_fields", "compute_energies"}
_METADATA = {"kind", "stage_id", "entrypoint_kind", "enabled", "label"}
_LIMIT = 128


@dataclass(frozen=True)
class SharedPoint:
    """One independent submission. Retain the index even for repeated values."""

    scene: dict[str, Any]
    operation: str
    index: int = 0
    parameter: str | None = None
    value: float | None = None


def _replace(scene: dict, stage: dict) -> None:
    study = scene["study"]
    study["stages"] = [stage]
    if study.get("study_pipeline") is not None:
        node = study["study_pipeline"]["nodes"][0]
        node.update(stage_kind=stage["kind"], payload=deepcopy(stage))
        if "kind" in node:
            node["kind"] = stage["kind"]
        if "entrypoint_kind" in node:
            node["entrypoint_kind"] = stage["entrypoint_kind"]


def _static(scene: dict, stage: dict) -> None:
    kind = stage["kind"]
    allowed = {"quantity"} if kind == "compute_fields" else set()
    if stage.keys() - _METADATA - allowed:
        raise ValueError(f"unsupported {kind} options")
    quantity = canonical_probe_quantity(stage.get("quantity", "H_eff"))
    study = scene["study"]
    # The native zero-duration observation initializes the requested grid,
    # calculates StepStats (including energy terms), and does not advance LLG.
    table = study.get("table_autosave") or {}
    quantities = list(table.get("quantities") or ["step", "t"])
    if kind == "compute_energies" and "e_total" not in {q.lower() for q in quantities}:
        quantities.append("e_total")
    study["table_autosave"] = {
        "kind": "table_autosave", "sample_period_s": 1e-12, "table_id": "default",
        **table, "quantities": quantities,
    }
    _replace(scene, dict(kind="run", stage_id=stage["stage_id"], entrypoint_kind="flat_run",
                         until_seconds=0.0, static_field_probe={"quantity": quantity}))


def _sweep(scene: dict, stage: dict) -> Iterator[SharedPoint]:
    if stage.keys() - _METADATA - {"parameter", "values", "material_id", "stage"}:
        raise ValueError("unsupported parameter_sweep options")
    parameter = stage.get("parameter")
    values = stage.get("values")
    if parameter not in ("alpha", "Ms", "Aex", "Dind", "Dbulk"):
        raise ValueError("expected a scalar material parameter")
    if not isinstance(values, list) or not 1 <= len(values) <= _LIMIT:
        raise ValueError("expected 1 to 128 independent sweep points")
    for value in values:
        if type(value) not in (int, float) or not math.isfinite(value):
            raise ValueError("expected a finite scalar sweep value")
        if (parameter in ("alpha", "Aex") and value < 0) or (parameter == "Ms" and value <= 0):
            raise ValueError("invalid material parameter range")
    materials = scene["materials"]
    selected = [i for i, m in enumerate(materials)
                if "material_id" not in stage or m["id"] == stage["material_id"]]
    if len(selected) != 1:
        raise ValueError("sweep requires one unambiguous material")
    target = selected[0]
    inner = stage.get("stage", {"kind": "compute_energies"})
    if not isinstance(inner, dict) or inner.get("kind") not in (*_STATIC, "run", "relax"):
        raise ValueError("expected an independent static, Run or Relax stage")
    if inner.get("enabled", True) is not True:
        raise ValueError("disabled sweep body")
    for index, value in enumerate(values):
        point = deepcopy(scene)
        point["materials"][target]["properties"][parameter] = value
        body = deepcopy(inner)
        body["stage_id"] = stage["stage_id"]
        body["entrypoint_kind"] = "flat_" + body["kind"]
        if body["kind"] in _STATIC:
            _static(point, body)
        else:
            _replace(point, body)
        yield SharedPoint(point, "parameter_sweep", index, parameter, value)


def prepare_shared_study(scene: dict[str, Any]) -> Iterator[SharedPoint]:
    """Freeze a scene and expand standalone operations before hashing or submitting.

    Each returned scene uses the existing runner wire format. Never carry the
    final state of a sweep point over to the next independent point.
    """
    frozen = deepcopy(scene)
    study = frozen["study"]
    stages = study.get("stages", [])
    nodes = (study.get("study_pipeline") or {}).get("nodes", [])
    special = _STATIC | {"parameter_sweep"}
    if not (any(a.get("kind") in special for a in stages)
            or any(n.get("stage_kind") in special for n in nodes)):
        yield SharedPoint(frozen, "study")
        return
    if len(stages) != 1 or len(nodes) > 1:
        raise ValueError("submit standalone operations separately from a study")
    stage = stages[0]
    if not stage.get("stage_id") or stage.get("enabled", True) is not True:
        raise ValueError("expected an enabled operation with a stable stage_id")
    if nodes:
        node = nodes[0]
        if (node.get("id") != stage["stage_id"] or node.get("stage_kind") != stage["kind"]
                or node.get("enabled", True) is not True or "children" in node
                or node.get("node_kind") not in ("primitive", "stage")
                or any(stage.get(k) != v for k, v in node.get("payload", {}).items())):
            raise ValueError("conflicting pipeline and flat operation")
    if stage["kind"] == "parameter_sweep":
        yield from _sweep(frozen, stage)
    else:
        _static(frozen, stage)
        yield SharedPoint(frozen, stage["kind"])
