"""Post-processing observables and Stage 2 time-origin normalization for NIST muMAG SP4 (mumag-sp4).

Stage 1 (`stage_1_s_state`) performs zero-field relaxation to the equilibrium S-state, which in
Fullmag advances cumulative simulation time by `T_relax > 0`, whereas MuMax3 `Relax()` leaves
the clock at `t = 0` before `Run(1e-9)`. This hook normalizes `series.json` to Stage 2
(`stage_2_switch_h1`, `t in [0, 1e-9]`) and extracts the exact Stage 2 first `<mx(t)> = 0`
zero-crossing time `t_mx_zero_s` in pure Python stdlib.
"""

from __future__ import annotations

import math
from typing import Any


def _extract_step_float(step: Any, *names: str) -> float | None:
    if step is None:
        return None
    for name in names:
        val = step.get(name) if isinstance(step, dict) else getattr(step, name, None)
        if isinstance(val, bool) or val is None:
            continue
        try:
            fval = float(val)
        except (TypeError, ValueError):
            continue
        if math.isfinite(fval):
            return fval
    return None


def compute_observables(
    results: list[dict[str, Any]],
    script_globals: dict[str, Any] | None = None,
) -> dict[str, Any]:
    del script_globals
    if not results:
        raise ValueError("Expected at least one executed stage for mumag-sp4")

    s_state_stage: dict[str, Any] | None = None
    switch_stage: dict[str, Any] = results[-1]
    for st in results:
        sid = str(st.get("stage_id") or "")
        if sid == "stage_1_s_state":
            s_state_stage = st
        elif sid == "stage_2_switch_h1":
            switch_stage = st
    if s_state_stage is None and len(results) >= 2:
        s_state_stage = results[0]

    observables: dict[str, Any] = {}
    if s_state_stage is not None:
        s_steps = s_state_stage.get("steps") or getattr(s_state_stage.get("result"), "steps", None) or []
        if s_steps:
            last_s = s_steps[-1]
            for out_key, attr in (
                ("s_state_mx", "mx"),
                ("s_state_my", "my"),
                ("s_state_mz", "mz"),
            ):
                val = _extract_step_float(last_s, attr)
                if val is not None:
                    observables[out_key] = val

    sw_steps = switch_stage.get("steps") or getattr(switch_stage.get("result"), "steps", None) or []
    if not sw_steps:
        raise ValueError("Expected non-empty Stage 2 switching steps for mumag-sp4")

    raw_t0 = _extract_step_float(sw_steps[0], "time", "t") or 0.0
    relax_end_t = 0.0
    if s_state_stage is not None and s_state_stage is not switch_stage:
        s_steps = s_state_stage.get("steps") or getattr(s_state_stage.get("result"), "steps", None) or []
        if s_steps:
            relax_end_t = _extract_step_float(s_steps[-1], "time", "t") or 0.0

    # If Stage 2 steps carry cumulative timestamps [T_relax, T_relax + 1e-9], subtract Stage 2 origin;
    # if Stage 2 steps already use stage-local timestamps [0, 1e-9], preserve t_origin = 0.0.
    if relax_end_t > 0.0 and raw_t0 >= relax_end_t - 1.0e-15:
        t_origin = relax_end_t
    elif raw_t0 > 5.0e-11:
        t_origin = raw_t0
    else:
        t_origin = 0.0

    channel_specs: tuple[tuple[str, str, tuple[str, ...]], ...] = (
        ("e_total", "J", ("e_total", "E_total")),
        ("e_ani", "J", ("e_ani", "E_ani", "e_anis")),
        ("e_ex", "J", ("e_ex", "E_ex", "e_exch")),
        ("e_demag", "J", ("e_demag", "E_demag")),
        ("e_ext", "J", ("e_ext", "E_ext", "e_zeeman", "E_zeeman")),
        ("mx", "1", ("mx",)),
        ("my", "1", ("my",)),
        ("mz", "1", ("mz",)),
        ("max_dm_dt", "1/s", ("max_dm_dt",)),
        ("max_torque_T", "T", ("max_torque_T", "max_torque_t")),
        ("max_torque_Apm", "A/m", ("max_torque_Apm", "max_torque_apm")),
        ("max_h_eff", "A/m", ("max_h_eff",)),
        ("max_h_demag", "A/m", ("max_h_demag",)),
    )

    x_t: list[float] = []
    collected: dict[str, list[float | None]] = {name: [] for name, _, _ in channel_specs}
    m_norm_vals: list[float | None] = []

    for st in sw_steps:
        t_raw = _extract_step_float(st, "time", "t")
        if t_raw is None:
            continue
        t_local = max(0.0, t_raw - t_origin)
        if x_t and t_local <= x_t[-1]:
            continue
        x_t.append(t_local)
        for ch_name, _, attrs in channel_specs:
            collected[ch_name].append(_extract_step_float(st, *attrs))
        mx_v = collected["mx"][-1]
        my_v = collected["my"][-1]
        mz_v = collected["mz"][-1]
        if mx_v is not None and my_v is not None and mz_v is not None:
            m_norm_vals.append(math.sqrt(mx_v * mx_v + my_v * my_v + mz_v * mz_v))
        else:
            m_norm_vals.append(None)

    channels: dict[str, dict[str, Any]] = {}
    for ch_name, unit, _ in channel_specs:
        vals = collected[ch_name]
        if vals and all(v is not None and math.isfinite(v) for v in vals):
            channels[ch_name] = {
                "unit": unit,
                "values": [float(v) for v in vals if v is not None],
            }
    if m_norm_vals and all(v is not None and math.isfinite(v) for v in m_norm_vals):
        channels["m_norm"] = {
            "unit": "1",
            "values": [float(v) for v in m_norm_vals if v is not None],
        }

    mx_curve = channels.get("mx", {}).get("values", [])
    my_curve = channels.get("my", {}).get("values", [])
    n_pts = min(len(x_t), len(mx_curve))
    for idx in range(1, n_pts):
        t0, t1 = x_t[idx - 1], x_t[idx]
        v0, v1 = mx_curve[idx - 1], mx_curve[idx]
        if t1 > t0 and ((v0 > 0.0 and v1 <= 0.0) or (v0 < 0.0 and v1 >= 0.0)):
            denom = v0 - v1
            frac = (v0 / denom) if denom != 0.0 else 0.0
            crossing_s = t0 + frac * (t1 - t0)
            observables["t_mx_zero_s"] = crossing_s
            observables["mx_zero_crossing_s"] = crossing_s
            if len(my_curve) >= n_pts:
                observables["my_at_mx_zero"] = my_curve[idx - 1] + frac * (my_curve[idx] - my_curve[idx - 1])
            break

    series: dict[str, Any] = {
        "x_label": "t",
        "x_unit": "s",
        "x": x_t,
        "channels": channels,
    }
    return {
        "observables": observables,
        "series": series,
    }
