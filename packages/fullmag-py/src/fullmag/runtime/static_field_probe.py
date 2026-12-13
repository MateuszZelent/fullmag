"""Validate magnetic-volume averages reported by the static field runner."""

from __future__ import annotations

import json
import math
from collections.abc import Mapping
from pathlib import Path

MU_0 = 4.0e-7 * math.pi
B_FIELD_ALIASES = {
    "B_exch": "H_ex",
    "B_demag": "H_demag",
    "B_ext": "H_ext",
    "B_eff": "H_eff",
}


def canonical_probe_quantity(quantity: str) -> str:
    """Resolve a supported field name to the runner's SI quantity."""
    if isinstance(quantity, str):
        field = B_FIELD_ALIASES.get(quantity, quantity)
        if field in B_FIELD_ALIASES.values():
            return field
    raise ValueError(f"unsupported static field probe quantity {quantity!r}")


def validate_probe_marker(marker: object, until_seconds: object) -> str:
    """Validate a canonical probe after DSL aliases have been resolved."""
    if not isinstance(marker, Mapping) or set(marker) != {"quantity"}:
        raise ValueError("static_field_probe requires exactly one quantity")
    quantity = marker["quantity"]
    if not isinstance(quantity, str) or quantity not in B_FIELD_ALIASES.values():
        raise ValueError("static_field_probe requires a canonical H field quantity")
    if isinstance(until_seconds, bool) or until_seconds != 0.0:
        raise ValueError("static_field_probe requires a zero-duration run stage")
    return quantity


def stage_probe_quantity(stage: Mapping[str, object]) -> str | None:
    """Check the probe marker carried by an editable run stage."""
    if "static_field_probe" not in stage:
        return None
    if stage.get("kind") != "run" or stage.get("autosave") is not None:
        raise ValueError("static_field_probe requires a run stage without periodic autosave")
    until = stage.get("until_seconds")
    # Editor payloads keep numeric literals as text.
    return validate_probe_marker(
        stage["static_field_probe"], float(until) if isinstance(until, str) else until,
    )


def _number(value: object, key: str) -> float:
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        try:
            if math.isfinite(value):
                return float(value)
        except OverflowError:
            pass
    raise ValueError(f"static_field_probe.{key} must be a finite number")


def read_static_field_average(
    output_dir: str | Path, quantity: str, *, expected_time_s: float | None = None,
) -> tuple[float, float, float]:
    """Read one volume-weighted probe from a single stage directory.

    H fields are in A/m. Their B aliases are in T. A regular field snapshot
    cannot establish the magnetic volume and is never used as a substitute.
    """
    root = Path(output_dir)
    probe = None
    averages = None
    for path in (root / "metadata.json", root / "artifacts" / "metadata.json"):
        if not path.is_file():
            continue
        metadata = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(metadata, dict):
            raise ValueError(f"{path} must contain a metadata object")
        if "static_field_probe" not in metadata:
            continue
        record = metadata["static_field_probe"]
        if not isinstance(record, dict):
            raise ValueError(f"invalid static_field_probe in {path}")
        averages = parse_static_field_averages(record, quantity, expected_time_s=expected_time_s)
        if probe is not None and record != probe:
            raise ValueError(f"conflicting static_field_probe records in {root}")
        probe = record
    if averages is None:
        raise ValueError(f"no static_field_probe in {root}")
    return averages[quantity]


def parse_static_field_averages(
    probe: object, quantity: str, *, expected_time_s: float | None = None,
) -> dict[str, tuple[float, float, float]]:
    """Validate an already selected native record without reopening its files."""
    field = canonical_probe_quantity(quantity)
    if not isinstance(probe, Mapping) or probe.get("quantity") != field or probe.get("unit") != "A/m":
        raise ValueError(f"expected a static_field_probe for {field} in A/m")
    if type(probe.get("step")) is not int or probe["step"] != 0:
        raise ValueError("static_field_probe.step must be zero")
    time_s = _number(probe.get("time_s"), "time_s")
    if time_s < 0 or (expected_time_s is not None and time_s != expected_time_s):
        raise ValueError("static_field_probe.time_s does not match the stage origin")
    if _number(probe.get("magnetic_volume_m3"), "magnetic_volume_m3") <= 0:
        raise ValueError("static_field_probe.magnetic_volume_m3 must be positive")
    values = probe.get("average")
    if not isinstance(values, list) or len(values) != 3:
        raise ValueError("static_field_probe.average must have three components")
    x, y, z = (_number(value, "average") for value in values)
    alias = next(name for name, canonical in B_FIELD_ALIASES.items() if canonical == field)
    return {field: (x, y, z), alias: (MU_0 * x, MU_0 * y, MU_0 * z)}
