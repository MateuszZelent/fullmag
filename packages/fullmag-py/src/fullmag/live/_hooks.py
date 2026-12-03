"""Synchronisation hooks of the live DSL mode (ADR 0068 D1, spec §5.2)
and opt-in call-site provenance recording (Plan C Task 2, ADR 0091).

Every public DSL entry point (module function, handle attribute assignment or
handle method) runs inside :func:`dsl_call`.  A shared depth counter makes the
outermost call the only one that synchronises, so ``fm.geometry(...)`` that
internally sets ten handle attributes still produces one transaction.

When ``_provenance_recorder.get()`` is ``None`` (the default in live mode and
normal script loading), the provenance path is a single ContextVar read with
zero overhead and zero behavioral change.
"""
from __future__ import annotations

import contextvars
import functools
import inspect
from typing import Any, Callable, Iterable, Optional, TypeVar

__all__ = [
    "_provenance_recorder",
    "bind_active_session",
    "dsl_call",
    "install_handle_hooks",
    "suppress_live_sync",
    "synced",
]

_F = TypeVar("_F", bound=Callable[..., Any])
_depth: contextvars.ContextVar[int] = contextvars.ContextVar("fullmag_live_dsl_depth", default=0)
_in_handle_init: contextvars.ContextVar[int] = contextvars.ContextVar(
    "fullmag_handle_init_depth", default=0
)
_provenance_recorder: contextvars.ContextVar[Optional[Any]] = contextvars.ContextVar(
    "fullmag_provenance_recorder", default=None
)

# Set by fullmag.live once imported; returns the active session or None.
_active_session: Optional[Callable[[], Any]] = None

_CALLABLE_HANDLE_CALLEE_NAMES: dict[str, str] = {
    "GeometryMeshHandle": "mesh",
    "StudyObjectsMeshDefaultsHandle": "defaults",
    "StudyUniverseHandle": "universe",
    "StudyAirboxHandle": "airbox",
    "StudyMeshHandle": "mesh",
}

_GEOMETRY_FACTORY_CALLEES = frozenset(
    {"geometry", "solid", "antenna_object", "geometry_object"}
)


def bind_active_session(resolver: Callable[[], Any]) -> None:
    global _active_session
    _active_session = resolver


def _infer_entity_id(
    receiver: Any,
    result: Any,
    callee_name: str,
    args: tuple[Any, ...],
    kwargs: dict[str, Any],
) -> str | None:
    """Best-effort immutable entity_id extraction from receiver, result, or kwargs."""
    for candidate in (result, receiver):
        if candidate is None:
            continue
        stage_id = getattr(candidate, "_stage_id", None)
        if isinstance(stage_id, str) and stage_id:
            return stage_id
        region_id = getattr(candidate, "region_id", None)
        if isinstance(region_id, str) and region_id:
            return region_id
        obj_id = getattr(candidate, "object_id", None)
        if isinstance(obj_id, str) and obj_id:
            return obj_id
        owner = getattr(candidate, "_owner", None)
        if owner is not None:
            owner_reg = getattr(owner, "region_id", None)
            if isinstance(owner_reg, str) and owner_reg:
                return owner_reg
            owner_oid = getattr(owner, "object_id", None) or getattr(owner, "_name", None)
            if isinstance(owner_oid, str) and owner_oid:
                return owner_oid
        name = getattr(candidate, "_name", None)
        if isinstance(name, str) and name:
            return name
        if type(candidate).__name__ == "Ferromagnet":
            mag_name = getattr(candidate, "name", None)
            if isinstance(mag_name, str) and mag_name:
                return mag_name

    for key in ("stage_id", "object_id", "region_id", "id"):
        val = kwargs.get(key)
        if isinstance(val, str) and val:
            return val
    if callee_name in _GEOMETRY_FACTORY_CALLEES:
        name_kw = kwargs.get("name")
        if isinstance(name_kw, str) and name_kw:
            return name_kw
    return None


def _summarize_call_value(args: tuple[Any, ...], kwargs: dict[str, Any]) -> object:
    if len(args) == 1 and not kwargs:
        return args[0]
    if args and not kwargs:
        return list(args)
    if kwargs and not args:
        return dict(kwargs)
    if args and kwargs:
        return {"args": list(args), **kwargs}
    return None


def _resolve_method_callee_and_field(
    receiver: Any,
    raw_name: str,
) -> tuple[str, str]:
    if raw_name == "__call__":
        cls_name = type(receiver).__name__
        friendly = _CALLABLE_HANDLE_CALLEE_NAMES.get(cls_name, raw_name)
        return friendly, friendly
    if type(receiver).__name__ == "GeometryMeshHandle":
        return raw_name, f"mesh.{raw_name}"
    if type(receiver).__name__ == "StudyUniverseHandle":
        return raw_name, f"universe.{raw_name}"
    if type(receiver).__name__ == "StudyAirboxHandle":
        return raw_name, f"airbox.{raw_name}"
    return raw_name, raw_name


class suppress_live_sync:
    """Increment DSL depth without triggering a live sync on exit (used during scene serialization)."""

    __slots__ = ("_token",)

    def __enter__(self) -> "suppress_live_sync":
        self._token = _depth.set(_depth.get() + 1)
        return self

    def __exit__(self, exc_type: object, exc: object, tb: object) -> None:
        _depth.reset(self._token)


class dsl_call:
    """Context manager marking one DSL entry point; syncs when the outermost call exits cleanly."""

    __slots__ = ("_token",)

    def __enter__(self) -> "dsl_call":
        self._token = _depth.set(_depth.get() + 1)
        return self

    def __exit__(self, exc_type: object, exc: object, tb: object) -> None:
        depth = _depth.get()
        if depth != 1 or exc_type is not None or _active_session is None:
            _depth.reset(self._token)
            return
        try:
            session = _active_session()
            if session is not None:
                session.after_dsl_call()
        finally:
            _depth.reset(self._token)


def synced(function: _F, *, _is_method: bool = False) -> _F:
    """Wrap a DSL function so the live session synchronises after it returns."""
    if getattr(function, "__fullmag_live_synced__", False):
        return function
    raw_name = function.__name__

    @functools.wraps(function)
    def wrapper(*args: Any, **kwargs: Any) -> Any:
        recorder = _provenance_recorder.get()
        if recorder is None or recorder._recording_depth > 0:
            with dsl_call():
                return function(*args, **kwargs)

        captured = recorder.capture_user_stack(skip_frames=2)
        recorder._recording_depth += 1
        try:
            with dsl_call():
                result = function(*args, **kwargs)
        finally:
            recorder._recording_depth -= 1

        if captured is not None:
            receiver = args[0] if (_is_method and args) else None
            call_args = args[1:] if (_is_method and args) else args
            if receiver is not None:
                callee_name, field_path = _resolve_method_callee_and_field(receiver, raw_name)
            else:
                callee_name, field_path = raw_name, raw_name

            committed_stage_id = recorder.consume_last_committed_stage_id()
            stage_id_from_obj = (
                getattr(receiver, "_stage_id", None)
                or getattr(result, "_stage_id", None)
                or committed_stage_id
            )
            scope = f"stage:{stage_id_from_obj}" if isinstance(stage_id_from_obj, str) and stage_id_from_obj else None
            entity_id = _infer_entity_id(receiver, result, callee_name, call_args, kwargs)
            if entity_id is None and isinstance(stage_id_from_obj, str) and stage_id_from_obj:
                entity_id = stage_id_from_obj

            if callee_name in _GEOMETRY_FACTORY_CALLEES:
                shape_arg = (
                    call_args[0]
                    if call_args
                    else kwargs.get("shape", kwargs.get("geometry"))
                )
                if shape_arg is not None:
                    recorder.bind_geometry_tree(shape_arg, entity_id)
            elif callee_name == "add_region" and result is not None:
                reg_shape = getattr(result, "shape", None)
                reg_id = getattr(result, "region_id", None) or entity_id
                if reg_shape is not None and isinstance(reg_id, str) and reg_id:
                    recorder.bind_geometry_tree(reg_shape, reg_id)

            recorder.record_captured_site(
                captured,
                callee_name=callee_name,
                field_path=field_path,
                entity_id=entity_id,
                scope=scope,
                evaluated_value=_summarize_call_value(call_args, kwargs),
            )
        return result

    wrapper.__fullmag_live_synced__ = True  # type: ignore[attr-defined]
    return wrapper  # type: ignore[return-value]


def install_handle_hooks(classes: Iterable[type]) -> None:
    """Make public attribute assignment and public methods of handle classes synchronise."""
    for cls in classes:
        if cls.__dict__.get("__fullmag_live_hooks__"):
            continue
        original_setattr = cls.__setattr__

        def __setattr__(
            self: Any,
            name: str,
            value: Any,
            _original: Callable[..., None] = original_setattr,
        ) -> None:
            if name.startswith("_") or _in_handle_init.get() > 0:
                _original(self, name, value)
                return
            recorder = _provenance_recorder.get()
            if recorder is None or recorder._recording_depth > 0:
                with dsl_call():
                    _original(self, name, value)
                return

            captured = recorder.capture_user_stack(skip_frames=2)
            recorder._recording_depth += 1
            try:
                with dsl_call():
                    _original(self, name, value)
            finally:
                recorder._recording_depth -= 1

            if captured is not None:
                is_mat_proxy = type(self).__name__ == "ObjectRegionMaterialProxy"
                field_path = f"material.{name}" if is_mat_proxy else name
                entity_id = _infer_entity_id(self, None, f"__setattr__:{name}", (value,), {})
                stage_id = getattr(self, "_stage_id", None)
                scope = f"stage:{stage_id}" if isinstance(stage_id, str) and stage_id else None
                recorder.record_captured_site(
                    captured,
                    callee_name=f"__setattr__:{name}",
                    field_path=field_path,
                    entity_id=entity_id,
                    scope=scope,
                    evaluated_value=value,
                )

        cls.__setattr__ = __setattr__  # type: ignore[method-assign]

        original_init = cls.__dict__.get("__init__")
        if original_init is not None and inspect.isfunction(original_init):
            @functools.wraps(original_init)
            def _guarded_init(
                self: Any,
                *args: Any,
                _orig_init: Callable[..., Any] = original_init,
                **kwargs: Any,
            ) -> None:
                token = _in_handle_init.set(_in_handle_init.get() + 1)
                try:
                    _orig_init(self, *args, **kwargs)
                finally:
                    _in_handle_init.reset(token)

            cls.__init__ = _guarded_init  # type: ignore[method-assign]

        for name, member in list(cls.__dict__.items()):
            if name == "__call__" and inspect.isfunction(member):
                setattr(cls, name, synced(member, _is_method=True))
                continue
            if name.startswith("_") or not inspect.isfunction(member):
                continue
            setattr(cls, name, synced(member, _is_method=True))
        cls.__fullmag_live_hooks__ = True  # type: ignore[attr-defined]
