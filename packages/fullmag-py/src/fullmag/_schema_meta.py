"""Dependency-free parameter metadata and docstring inheritance helpers for ``dsl_schema.v1``."""

from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from typing import Any, TypeVar

_F = TypeVar("_F", bound=Callable[..., Any])


@dataclass(frozen=True)
class ParamMeta:
    """Declarative parameter metadata attached via PEP 593 ``typing.Annotated``."""

    unit: str | None = None
    min: float | None = None
    max: float | None = None
    exclusive_min: bool = False
    control: str | None = None
    group: str | None = None
    alias_of: str | None = None
    choices_ref: str | None = None
    scene_field: str | None = None

    def to_dict(self) -> dict[str, object]:
        out: dict[str, object] = {}
        if self.unit is not None:
            out["unit"] = self.unit
        if self.min is not None:
            out["min"] = self.min
        if self.max is not None:
            out["max"] = self.max
        if self.exclusive_min:
            out["exclusive_min"] = True
        if self.control is not None:
            out["control"] = self.control
        if self.group is not None:
            out["group"] = self.group
        if self.alias_of is not None:
            out["alias_of"] = self.alias_of
        if self.choices_ref is not None:
            out["choices_ref"] = self.choices_ref
        if self.scene_field is not None:
            out["scene_field"] = self.scene_field
        return out


def inherit_doc(source: Callable[..., Any]) -> Callable[[_F], _F]:
    """Copy docstring from ``source`` onto the decorated callable without altering runtime behavior."""

    def _decorator(target: _F) -> _F:
        source_doc = getattr(source, "__doc__", None)
        if not getattr(target, "__doc__", None) and source_doc:
            try:
                target.__doc__ = source_doc
            except (AttributeError, TypeError):
                pass
        return target

    return _decorator


__all__ = ["ParamMeta", "inherit_doc"]
