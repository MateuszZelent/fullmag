"""Capture static MuMax3 demagnetizing-field averages at their evaluation sites."""

from __future__ import annotations

from collections import Counter
from dataclasses import dataclass
import math
import re
from typing import Any

from .interpreter_state import Mx3ModelState, StageEvent, StaticExpectation, UnsupportedItem
from .values import Mx3Config, Mx3Vector, SymbolicRuntimeValue


@dataclass
class _Component(SymbolicRuntimeValue):
    """Preserve the sampled state through variable assignment and vector indexing."""

    probe: int = 0


def _finite(value: Any) -> bool:
    try:
        return type(value) in (float, int) and math.isfinite(value)
    except OverflowError:
        return False


def _setup(state: Mx3ModelState) -> tuple[Any, ...]:
    g = state.globals_map
    return state.grid_size, state.cell_size, g["msat"], g["aex"], g["alpha"], g["enabledemag"]


def _valid_setup(state: Mx3ModelState) -> bool:
    grid, cell, ms, aex, alpha, enabled = _setup(state)
    volume = math.prod(cell) if cell else 0
    return bool(
        grid and all(_finite(n) and n > 0 for n in grid)
        and cell and all(c > 0 and _finite(c * n) for c, n in zip(cell, grid))
        and _finite(volume) and volume > 0
        and _finite(ms) and ms > 0 and _finite(aex) and aex >= 0
        and _finite(alpha) and alpha >= 0 and enabled is True
    )


# Match the MuMax3 oracle's short aliases only when they cannot collide with
# other labels or replace an existing FullMagValid result.
_RESERVED = re.compile(
    r"^ovf_|^(?:m[xyz]|m_norm|time_s|e_(?:total|anis?|ex(?:ch)?|demag|dmi|zeeman|ext)|"
    r"energy_ratio_R|dE[01]|E[12]_[01]|stages_executed|prototype|constructor|"
    r"toString|toLocaleString|valueOf|hasOwnProperty|isPrototypeOf|propertyIsEnumerable)$|_final$", re.I,
)


def _observable_keys(labels: list[str]) -> dict[str, str]:
    aliases = [re.sub(r"[^a-zA-Z0-9_]+", "_", label).strip("_") for label in labels]
    counts = Counter(aliases)
    return {
        label: label if label == alias and counts[alias] == 1 and not _RESERVED.search(label) else f"expect:{label}"
        for label, alias in zip(labels, aliases)
    }


class StaticDemagProbes:
    """Collect candidates without changing normal solver stages or evaluating a field."""

    def __init__(self) -> None:
        self.setup: tuple[Any, ...] | None = None
        self.current: int | None = None
        self.samples: list[tuple[int, Mx3Config]] = []
        self.bindings: list[tuple[int, str, _Component, float, float]] = []
        self.first_line = 0
        self.expect_count = 0
        self.issue: str | None = None

    def reset(self, state: Mx3ModelState) -> None:
        self.current = None
        if self.setup is None:
            self.setup = _setup(state)

    def average(self, state: Mx3ModelState, line: int) -> Mx3Vector:
        self.first_line = self.first_line or line
        config = state.m_initial
        if not (isinstance(config, Mx3Config) and config.kind == "Uniform"
                and not config.overlays and not config.transforms and any(config.args)
                and all(_finite(v) for v in config.args)):
            self.issue = "B_demag.Average() requires explicit, finite, nonzero uniform magnetization"
        elif not _valid_setup(state) or self.setup != _setup(state):
            self.issue = "static B_demag requires a fixed mesh, positive Msat, and enabled demagnetization"
        elif self.current is None:
            self.current = len(self.samples)
            self.samples.append((line, config))
        return Mx3Vector(*(
            _Component(f"b_demag.Average()[{axis}]", 1, "T", "scalar", comp_idx=axis, probe=self.current or 0)
            for axis in range(3)
        ))

    def expect(self, key: str, args: list[Any], line: int) -> None:
        self.expect_count += 1
        if key != "expect" or len(args) != 4 or not isinstance(args[1], _Component):
            return
        label, component, expected, tolerance = args
        if not (isinstance(label, str) and label.strip() and _finite(expected) and _finite(tolerance) and tolerance >= 0):
            self.issue = "static Expect requires a label, finite reference and non-negative finite tolerance"
            return
        self.bindings.append((line, label, component, expected, tolerance))

    def finish(self, state: Mx3ModelState) -> None:
        if not self.expect_count or not self.first_line:
            return
        labels = [label for _, label, *_ in self.bindings]
        reason = self.issue
        if not reason and state.stages:
            reason = "mixing static B_demag probes with other stages is unsupported"
        if not reason and (state.table_add or state.table_add_vars or state.table_autosave_period is not None
                           or state.auto_saves or state.auto_snapshots or state.solver_history
                           or state.one_shot_saves or state.one_shot_snapshots):
            reason = "static B_demag probes cannot apply solver or time-based output commands"
        if not reason and (self.setup != _setup(state) or any(state.pbc) or state.regions or state.geom_shape
                           or state.unsupported or state.blockers or state.m_in_shape_ops or state.m_set_cell_count
                           or state.assigned_vars - {"m", "msat", "aex", "alpha", "enabledemag"}):
            reason = "static B_demag requires an unchanged, non-periodic uniform box and material"
        if not reason and (len(self.bindings) != self.expect_count or len(set(labels)) != len(labels)):
            reason = "static probes require distinct labels and scalar Expect readings of B_demag.Average()"
        if reason:
            state.unsupported.append(UnsupportedItem(self.first_line, "B_demag.Average()", "B_demag", reason))
            state.blockers.append(reason)
            return

        # Have-arguments can refer to an earlier saved vector. Stages follow
        # measurement order while the reporting hook follows Expect order.
        used = {value.probe for _, _, value, _, _ in self.bindings}
        ids = {}
        for index, (line, config) in enumerate(self.samples):
            if index not in used:
                continue
            ids[index] = f"probe_{len(ids) + 1}"
            state.stages.append(StageEvent(
                kind="static_probe", line=line, duration_s=0.0,
                params_snapshot={**state.globals_map, "m_initial": config, "m_reassigned": True},
            ))
        keys = _observable_keys(labels)
        for line, label, value, expected, tolerance in self.bindings:
            state.static_expects.append(StaticExpectation(
                line, label, keys[label], ids[value.probe], value.comp_idx, expected, tolerance,
                direction=self.samples[value.probe][1].args,
            ))


def emit_static_observables(lines: list[str], expects: list[StaticExpectation]) -> None:
    """Report only measured B values in tesla. Expectations stay in the source harness."""
    lines.extend([
        "", "", "def compute_observables(results):",
        '    by_id = {stage["stage_id"]: stage for stage in results}',
        '    return {"observables": {',
    ])
    for item in expects:
        lines.append(
            f'        {item.observable_key!r}: by_id[{item.stage_id!r}]["field_averages"]["B_demag"]'
            f'[{item.component}],  # L{item.line}'
        )
    lines.append("    }}")
