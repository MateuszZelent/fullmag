"""Lumped external circuit, bias-tee, and series-rectenna MTJ circuit model.

Matches ``docs/physics/1030-mtj-lumped-external-circuit-bias-tee-and-rectenna-coupling.md``
and ``docs/specs/mtj-dynamics-runtime-contract-v1.md`` §3.4.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Mapping

from fullmag._validation import (
    require_finite,
    require_non_empty,
    require_non_negative,
    require_positive,
)

_CIRCUIT_TOPOLOGIES = frozenset(
    {"four_terminal", "two_terminal_with_field_line", "series_rectenna"}
)


def _normalize_optional_mapping_or_ir(value: object, name: str) -> dict[str, object] | None:
    if value is None:
        return None
    to_ir = getattr(value, "to_ir", None)
    if callable(to_ir):
        payload = to_ir()
        if not isinstance(payload, dict):
            raise TypeError(f"{name}.to_ir() must return a dict")
        return dict(payload)
    if isinstance(value, Mapping):
        return {str(k): v for k, v in value.items()}
    if isinstance(value, str):
        return {"drive_id": require_non_empty(value, name)}
    raise TypeError(f"{name} must be an authoring object with to_ir(), a mapping, a drive_id str, or None")


@dataclass(frozen=True, slots=True)
class ExternalCircuit:
    """Lumped external electrical circuit coupled to one ``TunnelBarrierInterface``."""

    topology: str
    tunnel_barrier_id: str | None = None
    tunnel_barrier: object | None = None
    top_terminal_id: str = "top"
    bottom_terminal_id: str = "bottom"
    z0: float = 50.0
    r_series: float = 0.0
    r_shunt: float | None = None
    c_pad: float = 0.0
    l_field_line: float = 0.0
    bias_tee_c: float | None = None
    bias_tee_l: float | None = None
    r_load: float | None = None
    dc_bias_current: float = 0.0
    dc_bias_voltage: float | None = None
    dc_envelope: object | None = None
    rf_power_dbm: float | None = None
    rf_frequency_hz: float | None = None
    rf_phase_rad: float = 0.0
    field_line_drive: object | None = None
    id: str | None = None
    enabled: bool = True
    _resolved_id: str = field(init=False, repr=False, compare=False)
    _resolved_barrier_id: str | None = field(init=False, repr=False, compare=False)
    _dc_envelope_ir: dict[str, object] | None = field(init=False, repr=False, compare=False)
    _field_line_drive_ir: dict[str, object] | None = field(init=False, repr=False, compare=False)

    def __post_init__(self) -> None:
        topology = require_non_empty(str(self.topology), "topology").strip().lower()
        if topology not in _CIRCUIT_TOPOLOGIES:
            raise ValueError(
                f"topology must be one of {sorted(_CIRCUIT_TOPOLOGIES)!r}, got {self.topology!r}"
            )
        barrier_id: str | None = None
        if self.tunnel_barrier_id is not None:
            barrier_id = require_non_empty(str(self.tunnel_barrier_id), "tunnel_barrier_id")
        if self.tunnel_barrier is not None:
            obj_id = getattr(self.tunnel_barrier, "id", None)
            if not isinstance(obj_id, str) or not obj_id.strip():
                raise TypeError("tunnel_barrier must be a TunnelBarrierInterface with non-empty id")
            if barrier_id is not None and barrier_id != obj_id:
                raise ValueError(
                    f"tunnel_barrier_id={barrier_id!r} conflicts with tunnel_barrier.id={obj_id!r}"
                )
            barrier_id = obj_id.strip()

        top_terminal_id = require_non_empty(str(self.top_terminal_id), "top_terminal_id")
        bottom_terminal_id = require_non_empty(str(self.bottom_terminal_id), "bottom_terminal_id")
        z0 = require_positive(float(self.z0), "z0")
        r_series = require_non_negative(float(self.r_series), "r_series")
        r_shunt = (
            require_positive(float(self.r_shunt), "r_shunt")
            if self.r_shunt is not None
            else None
        )
        c_pad = require_non_negative(float(self.c_pad), "c_pad")
        l_field_line = require_non_negative(float(self.l_field_line), "l_field_line")
        if topology != "series_rectenna" and l_field_line != 0.0:
            raise ValueError("l_field_line must be 0.0 unless topology == 'series_rectenna'")

        bias_tee_c = (
            require_positive(float(self.bias_tee_c), "bias_tee_c")
            if self.bias_tee_c is not None
            else None
        )
        bias_tee_l = (
            require_positive(float(self.bias_tee_l), "bias_tee_l")
            if self.bias_tee_l is not None
            else None
        )
        if (bias_tee_c is None) != (bias_tee_l is None):
            raise ValueError("bias_tee_c and bias_tee_l must both be set or both be None")

        r_load = (
            require_positive(float(self.r_load), "r_load")
            if self.r_load is not None
            else None
        )
        dc_bias_current = require_finite(float(self.dc_bias_current), "dc_bias_current")
        dc_bias_voltage = (
            require_finite(float(self.dc_bias_voltage), "dc_bias_voltage")
            if self.dc_bias_voltage is not None
            else None
        )
        if dc_bias_voltage is not None and dc_bias_current != 0.0:
            raise ValueError(
                "dc_bias_current (when nonzero) is mutually exclusive with non-None dc_bias_voltage"
            )

        rf_power_dbm: float | None = None
        if self.rf_power_dbm is not None:
            rf_power_dbm = require_finite(float(self.rf_power_dbm), "rf_power_dbm")
            if rf_power_dbm < -120.0 or rf_power_dbm > 30.0:
                raise ValueError("rf_power_dbm must be in [-120.0, 30.0]")
        rf_frequency_hz = (
            require_non_negative(float(self.rf_frequency_hz), "rf_frequency_hz")
            if self.rf_frequency_hz is not None
            else None
        )
        if rf_power_dbm is not None and (rf_frequency_hz is None or rf_frequency_hz <= 0.0):
            raise ValueError("rf_frequency_hz > 0 is required whenever rf_power_dbm is set")
        rf_phase_rad = require_finite(float(self.rf_phase_rad), "rf_phase_rad")

        dc_envelope_ir = _normalize_optional_mapping_or_ir(self.dc_envelope, "dc_envelope")
        field_line_drive_ir = _normalize_optional_mapping_or_ir(
            self.field_line_drive, "field_line_drive"
        )
        if topology == "four_terminal" and field_line_drive_ir is not None:
            raise ValueError("field_line_drive is forbidden when topology == 'four_terminal'")
        if topology == "series_rectenna" and field_line_drive_ir is None:
            raise ValueError("field_line_drive is required when topology == 'series_rectenna'")
        if topology == "series_rectenna" and isinstance(field_line_drive_ir, Mapping):
            if field_line_drive_ir.get("envelope") is not None or field_line_drive_ir.get("waveform") is not None:
                raise ValueError(
                    "series_rectenna field_line_drive must not specify an independent TimeEnvelope"
                )
        if not isinstance(self.enabled, bool):
            raise TypeError("enabled must be bool")

        resolved_id = (
            require_non_empty(self.id, "id")
            if self.id is not None
            else f"circuit:{topology}"
        )
        object.__setattr__(self, "topology", topology)
        object.__setattr__(self, "tunnel_barrier_id", barrier_id)
        object.__setattr__(self, "top_terminal_id", top_terminal_id)
        object.__setattr__(self, "bottom_terminal_id", bottom_terminal_id)
        object.__setattr__(self, "z0", z0)
        object.__setattr__(self, "r_series", r_series)
        object.__setattr__(self, "r_shunt", r_shunt)
        object.__setattr__(self, "c_pad", c_pad)
        object.__setattr__(self, "l_field_line", l_field_line)
        object.__setattr__(self, "bias_tee_c", bias_tee_c)
        object.__setattr__(self, "bias_tee_l", bias_tee_l)
        object.__setattr__(self, "r_load", r_load)
        object.__setattr__(self, "dc_bias_current", dc_bias_current)
        object.__setattr__(self, "dc_bias_voltage", dc_bias_voltage)
        object.__setattr__(self, "rf_power_dbm", rf_power_dbm)
        object.__setattr__(self, "rf_frequency_hz", rf_frequency_hz)
        object.__setattr__(self, "rf_phase_rad", rf_phase_rad)
        object.__setattr__(self, "id", resolved_id)
        object.__setattr__(self, "_resolved_id", resolved_id)
        object.__setattr__(self, "_resolved_barrier_id", barrier_id)
        object.__setattr__(self, "_dc_envelope_ir", dc_envelope_ir)
        object.__setattr__(self, "_field_line_drive_ir", field_line_drive_ir)

    def to_ir(self, *, default_tunnel_barrier_id: str | None = None) -> dict[str, object]:
        barrier_id = self._resolved_barrier_id or default_tunnel_barrier_id or ""
        return {
            "id": self._resolved_id,
            "schema_version": "mtj_external_circuit.v1",
            "topology": self.topology,
            "tunnel_barrier_id": barrier_id,
            "top_terminal_id": self.top_terminal_id,
            "bottom_terminal_id": self.bottom_terminal_id,
            "z0": self.z0,
            "r_series": self.r_series,
            "r_shunt": self.r_shunt,
            "c_pad": self.c_pad,
            "l_field_line": self.l_field_line,
            "bias_tee_c": self.bias_tee_c,
            "bias_tee_l": self.bias_tee_l,
            "r_load": self.r_load,
            "dc_bias_current": self.dc_bias_current,
            "dc_bias_voltage": self.dc_bias_voltage,
            "dc_envelope": self._dc_envelope_ir,
            "rf_power_dbm": self.rf_power_dbm,
            "rf_frequency_hz": self.rf_frequency_hz,
            "rf_phase_rad": self.rf_phase_rad,
            "field_line_drive": self._field_line_drive_ir,
            "enabled": bool(self.enabled),
        }
