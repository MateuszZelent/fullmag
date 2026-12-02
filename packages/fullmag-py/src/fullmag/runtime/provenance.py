"""Lightweight dual-provenance call-site recorder for Fullmag Python scripts (Plan C Task 2).

Uses ``contextvars.ContextVar`` + ``sys._getframe`` (audit-safe under
``accepted_source_capture.py``, zero external dependencies per ADR 0047) to capture
exact runtime call sites ``(scope, entity_id, field_path, file, f_lineno, callee_name,
line_ordinal, stack_class, user_stack, evaluated_value)`` aligned 1:1 with Rust's
``fullmag_script_cst::RuntimeCallSite``.

When no ``capture_provenance(...)`` context is active, all hooks take a single
``ContextVar.get() is None`` fast path with zero behavioral change to live mode.
"""

from __future__ import annotations

import ast
from collections.abc import Iterable, Iterator, Mapping, Sequence
from contextlib import contextmanager
from dataclasses import dataclass, field
import functools
import inspect
import math
import os
from pathlib import Path
import site
import sys
import sysconfig
from typing import Any, Callable, Literal, TypeVar

from fullmag.live import _hooks as _live_hooks

StackClass = Literal[
    "direct_module",
    "direct_build",
    "helper_indirected",
    "loop_or_comprehension",
]

_F = TypeVar("_F", bound=Callable[..., Any])

_FULLMAG_PKG_DIR = os.path.normcase(str(Path(__file__).resolve().parents[1]))


def _collect_stdlib_and_site_prefixes() -> tuple[str, ...]:
    raw_paths: list[str] = [
        sys.prefix,
        sys.base_prefix,
        sys.exec_prefix,
        sys.base_exec_prefix,
        os.path.dirname(os.__file__),
        *sysconfig.get_paths().values(),
    ]
    if hasattr(site, "getsitepackages"):
        try:
            raw_paths.extend(site.getsitepackages())
        except Exception:
            pass
    if hasattr(site, "getusersitepackages"):
        try:
            user_site = site.getusersitepackages()
            if isinstance(user_site, str):
                raw_paths.append(user_site)
            elif isinstance(user_site, (list, tuple)):
                raw_paths.extend(str(item) for item in user_site)
        except Exception:
            pass
    normalized: set[str] = set()
    for p in raw_paths:
        if not p:
            continue
        try:
            normalized.add(os.path.normcase(str(Path(p).resolve())))
        except OSError:
            normalized.add(os.path.normcase(str(p)))
    return tuple(sorted(normalized))


_STDLIB_AND_SITE_PREFIXES: tuple[str, ...] = _collect_stdlib_and_site_prefixes()
_SYSTEM_RUNTIME_PREFIXES: tuple[str, ...] = (
    (
        "/proc",
        "/sys",
        "/dev",
        "/etc",
        "/usr/lib",
        "/usr/lib64",
        "/usr/share",
        "/usr/include",
        "/lib",
        "/lib64",
    )
    if os.name == "posix"
    else ()
)
_BYTECODE_SUFFIXES = frozenset({".pyc", ".pyo"})
_AUDIT_HOOK_INSTALLED = False
_COMPREHENSION_CO_NAMES = frozenset({"<listcomp>", "<dictcomp>", "<setcomp>", "<genexpr>"})

_STAGE_REASSIGNABLE_CALLEES = frozenset(
    {
        "b_ext",
        "solver",
        "demag",
        "disable_demag",
        "exchange",
        "disable_exchange",
        "thermal_noise",
        "pbc",
        "device",
        "mode",
        "engine",
        "threads",
        "execution_profile",
        "tableautosave",
        "tableadd",
        "clear_outputs",
        "save",
    }
)
_STAGE_REASSIGNABLE_ATTRS = frozenset({"m", "alpha", "damping", "texture"})

_CALLABLE_HANDLE_CALLEE_NAMES: dict[str, str] = {
    "GeometryMeshHandle": "mesh",
    "StudyObjectsMeshDefaultsHandle": "defaults",
    "StudyUniverseHandle": "universe",
    "StudyAirboxHandle": "airbox",
    "StudyMeshHandle": "mesh",
}

_MAX_EVAL_SEQ = 32
_MAX_EVAL_DICT = 32
_MAX_EVAL_STR = 512


def _norm_path(raw: str | Path) -> str:
    try:
        return os.path.normcase(str(Path(raw).resolve()))
    except OSError:
        return os.path.normcase(str(raw))


def _is_fullmag_internal_path(norm_file: str) -> bool:
    if not norm_file:
        return False
    if norm_file == _FULLMAG_PKG_DIR or norm_file.startswith(_FULLMAG_PKG_DIR + os.sep):
        return True
    fullmag_mod = sys.modules.get("fullmag")
    pkg_paths = getattr(fullmag_mod, "__path__", None) if fullmag_mod is not None else None
    if pkg_paths:
        for entry in pkg_paths:
            norm_entry = _norm_path(entry)
            if norm_file == norm_entry or norm_file.startswith(norm_entry + os.sep):
                return True
    return False


def _is_stdlib_or_site_path(norm_file: str) -> bool:
    if not norm_file:
        return False
    for prefix in _STDLIB_AND_SITE_PREFIXES:
        if norm_file == prefix or norm_file.startswith(prefix + os.sep):
            return True
    return False


def _is_system_non_user_path(norm_file: str) -> bool:
    if not norm_file:
        return False
    for prefix in _SYSTEM_RUNTIME_PREFIXES:
        if norm_file == prefix or norm_file.startswith(prefix + os.sep):
            return True
    return False


def _is_bytecode_path(path: Path) -> bool:
    if path.suffix.lower() in _BYTECODE_SUFFIXES:
        return True
    return "__pycache__" in path.parts


def _is_write_only_open(mode: object, flags: object) -> bool:
    if isinstance(mode, str) and mode:
        if "r" not in mode and "+" not in mode and any(ch in mode for ch in "wax"):
            return True
    if isinstance(flags, int):
        access_mask = os.O_WRONLY | os.O_RDWR
        if (flags & access_mask) == os.O_WRONLY:
            return True
    return False


def _provenance_audit_hook(event: str, args: tuple[Any, ...]) -> None:
    if event != "open" and event != "import":
        return
    recorder = _live_hooks._provenance_recorder.get()
    if recorder is None or recorder._audit_busy:
        return
    if event == "open":
        recorder.observe_open_event(args)
    else:
        recorder.observe_import_event(args)


def _ensure_dependency_audit_hook() -> None:
    global _AUDIT_HOOK_INSTALLED
    if _AUDIT_HOOK_INSTALLED:
        return
    sys.addaudithook(_provenance_audit_hook)
    _AUDIT_HOOK_INSTALLED = True


def _collect_loop_lines(source_path: Path, source_text: str | None) -> frozenset[int]:
    """Precompute 1-based line numbers inside loops or comprehensions via stdlib ast."""
    text = source_text
    if text is None:
        try:
            if source_path.is_file():
                text = source_path.read_text(encoding="utf-8-sig")
        except OSError:
            return frozenset()
    if not text:
        return frozenset()
    text = text.removeprefix("\ufeff")
    try:
        tree = ast.parse(text, filename=str(source_path))
    except SyntaxError:
        return frozenset()
    lines: set[int] = set()
    loop_nodes = (
        ast.For,
        ast.AsyncFor,
        ast.While,
        ast.ListComp,
        ast.SetComp,
        ast.DictComp,
        ast.GeneratorExp,
    )
    for node in ast.walk(tree):
        if isinstance(node, loop_nodes):
            start = getattr(node, "lineno", None)
            end = getattr(node, "end_lineno", None) or start
            if isinstance(start, int) and isinstance(end, int) and start > 0:
                lines.update(range(start, end + 1))
    return frozenset(lines)


def _to_json_value(value: object, *, _depth: int = 0) -> object:
    """Convert an arbitrary Python value into a compact, strict-JSON value or None."""
    if value is None or _depth > 3:
        return None
    if isinstance(value, bool):
        return value
    if isinstance(value, int):
        return value
    if isinstance(value, float):
        return value if math.isfinite(value) else None
    if isinstance(value, str):
        return value if len(value) <= _MAX_EVAL_STR else value[:_MAX_EVAL_STR]
    if isinstance(value, Path):
        return str(value)
    if isinstance(value, (tuple, list)):
        if len(value) > _MAX_EVAL_SEQ:
            return None
        out = []
        for item in value:
            converted = _to_json_value(item, _depth=_depth + 1)
            if converted is None and item is not None:
                return None
            out.append(converted)
        return out
    if isinstance(value, Mapping):
        if len(value) > _MAX_EVAL_DICT:
            return None
        out_dict: dict[str, object] = {}
        for k, v in value.items():
            if not isinstance(k, str):
                continue
            converted = _to_json_value(v, _depth=_depth + 1)
            if converted is not None or v is None:
                out_dict[k] = converted
        return out_dict or None

    # Compact semantic summaries for common Fullmag model values (e.g. UniformMagnetization)
    cls_name = type(value).__name__
    if cls_name == "UniformMagnetization" and hasattr(value, "value"):
        vec = _to_json_value(getattr(value, "value"), _depth=_depth + 1)
        if vec is not None:
            return {"kind": "uniform", "value": vec}
    if cls_name == "RandomMagnetization":
        return {"kind": "random", "seed": _to_json_value(getattr(value, "seed", None), _depth=_depth + 1)}
    if cls_name == "PresetTexture" and hasattr(value, "preset_kind"):
        return {"kind": "preset_texture", "preset_kind": str(getattr(value, "preset_kind"))}
    if hasattr(value, "value") and isinstance(getattr(value, "value"), (str, int, float, bool)):
        # Enum values
        return _to_json_value(getattr(value, "value"), _depth=_depth + 1)
    return None


@dataclass(slots=True)
class CallSiteRecord:
    """One runtime call-site provenance event matching Rust ``fullmag_script_cst::RuntimeCallSite``."""

    scope: str
    entity_id: str | None
    field_path: str
    file: str
    f_lineno: int
    callee_name: str
    line_ordinal: int
    stack_class: StackClass
    user_stack: list[tuple[str, int, str]] = field(default_factory=list)
    evaluated_value: object = None

    def to_dict(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "scope": self.scope,
            "field_path": self.field_path,
            "file": self.file,
            "f_lineno": int(self.f_lineno),
            "callee_name": self.callee_name,
            "line_ordinal": int(self.line_ordinal),
            "stack_class": self.stack_class,
        }
        if self.entity_id is not None:
            payload["entity_id"] = self.entity_id
        if self.user_stack:
            payload["user_stack"] = [
                [str(frame_file), int(frame_lineno), str(frame_fn)]
                for frame_file, frame_lineno, frame_fn in self.user_stack
            ]
        json_val = _to_json_value(self.evaluated_value)
        if json_val is not None:
            payload["evaluated_value"] = json_val
        return payload


class ProvenanceRecorder:
    """In-memory call-site provenance recorder bound via ``ContextVar`` during script load."""

    def __init__(
        self,
        source_path: str | Path,
        *,
        source_text: str | None = None,
        excluded_paths: Iterable[str | Path] = (),
    ) -> None:
        self.source_path = Path(source_path).resolve()
        self._raw_source_str = str(source_path)
        self._resolved_source_str = str(self.source_path)
        self._norm_source_path = _norm_path(self.source_path)
        self._norm_raw_source = os.path.normcase(self._raw_source_str)
        self._loop_lines = _collect_loop_lines(self.source_path, source_text)

        excluded_norm: set[str] = {self._norm_source_path, self._norm_raw_source}
        for raw_excluded in excluded_paths:
            if not raw_excluded:
                continue
            excluded_norm.add(os.path.normcase(str(raw_excluded)))
            excluded_norm.add(_norm_path(raw_excluded))
        self._excluded_norm_paths: frozenset[str] = frozenset(excluded_norm)

        self.records: list[CallSiteRecord] = []
        self.runtime_dependencies: list[str] = []
        self._observed_dependency_paths: set[str] = set()
        self._observed_import_names: set[str] = set()
        self._initial_modules: frozenset[str] = frozenset(sys.modules.keys())
        self._audit_busy: bool = False

        self._scope_stack: list[str] = ["base"]
        self._line_ordinals: dict[tuple[str, int], int] = {}
        self._recording_depth: int = 0
        self._seen_stage: bool = False
        self._pending_stage_records: list[CallSiteRecord] = []
        self._last_committed_stage_id: str | None = None
        self._stage_kind_counts: dict[str, int] = {}

        # Temporary id(obj) side-table for multiline geometry chains and `def build() -> Problem`.
        # Cleared deterministically in capture_provenance's finally block.
        self._object_origins: dict[int, list[CallSiteRecord]] = {}
        self._object_refs: dict[int, object] = {}

    def _record_dependency_path(self, raw_path: object) -> None:
        if not isinstance(raw_path, (str, bytes, os.PathLike)):
            return
        try:
            decoded = os.fsdecode(raw_path)
        except Exception:
            return
        if not decoded or decoded.startswith("<"):
            return
        try:
            resolved = Path(decoded).resolve()
        except OSError:
            return
        if _is_bytecode_path(resolved):
            return
        norm = os.path.normcase(str(resolved))
        if (
            norm in self._excluded_norm_paths
            or _is_fullmag_internal_path(norm)
            or _is_stdlib_or_site_path(norm)
            or _is_system_non_user_path(norm)
        ):
            return
        try:
            if not resolved.is_file():
                return
        except OSError:
            return
        self._observed_dependency_paths.add(str(resolved))

    def observe_open_event(self, args: tuple[Any, ...]) -> None:
        if len(args) < 3:
            return
        resource, mode, flags = args[0], args[1], args[2]
        if not isinstance(resource, (str, bytes, os.PathLike)):
            return
        if _is_write_only_open(mode, flags):
            return
        self._audit_busy = True
        try:
            self._record_dependency_path(resource)
        except Exception:
            pass
        finally:
            self._audit_busy = False

    def observe_import_event(self, args: tuple[Any, ...]) -> None:
        if not args:
            return
        self._audit_busy = True
        try:
            mod_name = args[0]
            if isinstance(mod_name, str) and mod_name:
                self._observed_import_names.add(mod_name)
                if "." in mod_name:
                    parts = mod_name.split(".")
                    for idx in range(1, len(parts)):
                        self._observed_import_names.add(".".join(parts[:idx]))
            if len(args) > 1 and args[1]:
                self._record_dependency_path(args[1])
        except Exception:
            pass
        finally:
            self._audit_busy = False

    def finalize_runtime_dependencies(self) -> list[str]:
        """Return sorted, deduplicated absolute resolved paths of local runtime dependencies."""
        prev_busy = self._audit_busy
        self._audit_busy = True
        try:
            candidate_modules = (set(sys.modules.keys()) - self._initial_modules) | self._observed_import_names
            for mod_name in candidate_modules:
                mod = sys.modules.get(mod_name)
                if mod is None:
                    continue
                mod_file = getattr(mod, "__file__", None)
                if mod_file:
                    self._record_dependency_path(mod_file)
                spec = getattr(mod, "__spec__", None)
                origin = getattr(spec, "origin", None) if spec is not None else None
                if isinstance(origin, str) and origin not in {"built-in", "frozen"}:
                    self._record_dependency_path(origin)
            self.runtime_dependencies = sorted(self._observed_dependency_paths)
            return list(self.runtime_dependencies)
        finally:
            self._audit_busy = prev_busy

    @property
    def current_scope(self) -> str:
        return self._scope_stack[-1]

    @contextmanager
    def stage_scope(self, stage_id: str) -> Iterator[None]:
        self._scope_stack.append(f"stage:{stage_id}")
        try:
            yield
        finally:
            self._scope_stack.pop()

    def allocate_fallback_stage_id(self, kind: str) -> str:
        normalized = kind.strip() or "stage"
        count = self._stage_kind_counts.get(normalized, 0) + 1
        self._stage_kind_counts[normalized] = count
        return f"{normalized}-{count}"

    def commit_stage(self, stage_id: str) -> None:
        """Bind pending inter-stage mutations retroactively to ``stage:<stage_id>``."""
        target_scope = f"stage:{stage_id}"
        for pending in self._pending_stage_records:
            pending.scope = target_scope
        self._pending_stage_records.clear()
        self._seen_stage = True
        self._last_committed_stage_id = stage_id

    def consume_last_committed_stage_id(self) -> str | None:
        stage_id = self._last_committed_stage_id
        self._last_committed_stage_id = None
        return stage_id

    def _matches_source_file(self, filename: str) -> bool:
        if not filename:
            return False
        if filename == self._resolved_source_str or filename == self._raw_source_str:
            return True
        norm = os.path.normcase(filename)
        if norm == self._norm_source_path or norm == self._norm_raw_source:
            return True
        try:
            return _norm_path(filename) == self._norm_source_path
        except Exception:
            return False

    def capture_user_stack(
        self,
        *,
        skip_frames: int = 1,
    ) -> tuple[str, int, StackClass, list[tuple[str, int, str]]] | None:
        """Walk CPython frames via ``sys._getframe`` and classify the user call site."""
        try:
            frame = sys._getframe(skip_frames)
        except ValueError:
            return None

        # Collect raw frames from innermost to outermost, locating all frames belonging
        # to the target user script and any user helper frames nested beneath them.
        chain: list[tuple[str, str, int, str, bool]] = []
        outermost_script_idx = -1
        current = frame
        while current is not None:
            code = current.f_code
            fname = code.co_filename
            norm_fname = os.path.normcase(fname)
            is_script = self._matches_source_file(fname)
            if is_script:
                outermost_script_idx = len(chain)
            chain.append((fname, norm_fname, int(current.f_lineno), code.co_name, is_script))
            current = current.f_back

        if outermost_script_idx < 0:
            return None

        user_frames: list[tuple[str, int, str]] = []
        user_norm_files: list[str] = []
        for fname, norm_fname, lineno, co_name, is_script in chain[: outermost_script_idx + 1]:
            if is_script:
                user_frames.append((fname, lineno, co_name))
                user_norm_files.append(norm_fname)
            elif (
                not _is_fullmag_internal_path(norm_fname)
                and not _is_stdlib_or_site_path(norm_fname)
                and not fname.startswith("<")
            ):
                # Include user helper frames imported from sibling user modules.
                user_frames.append((fname, lineno, co_name))
                user_norm_files.append(norm_fname)

        if not user_frames:
            return None

        inner_file, inner_lineno, inner_fn = user_frames[0]
        stack_class = self._classify_stack(user_frames, user_norm_files)
        return inner_file, inner_lineno, stack_class, user_frames

    def _classify_stack(
        self,
        user_frames: list[tuple[str, int, str]],
        user_norm_files: list[str],
    ) -> StackClass:
        # 1. Loop or comprehension anywhere in the user frame chain
        for (fname, lineno, co_name), norm_fname in zip(user_frames, user_norm_files):
            if co_name in _COMPREHENSION_CO_NAMES:
                return "loop_or_comprehension"
            if (
                (norm_fname == self._norm_source_path or self._matches_source_file(fname))
                and lineno in self._loop_lines
            ):
                return "loop_or_comprehension"

        # 2. Direct top-level module call
        if len(user_frames) == 1 and user_frames[0][2] == "<module>":
            return "direct_module"

        # 3. Direct call inside `def build():` (no intermediate helper functions)
        inner_fn = user_frames[0][2]
        if inner_fn == "build" and all(fn == "<module>" for _, _, fn in user_frames[1:]):
            return "direct_build"

        # 4. Helper-indirected call (user function / lambda / external helper)
        return "helper_indirected"

    def record_captured_site(
        self,
        captured: tuple[str, int, StackClass, list[tuple[str, int, str]]],
        *,
        callee_name: str,
        field_path: str,
        entity_id: str | None = None,
        scope: str | None = None,
        evaluated_value: object = None,
    ) -> CallSiteRecord:
        file_path, f_lineno, stack_class, user_stack = captured
        resolved_scope = scope if scope is not None else self.current_scope
        line_key = (file_path, f_lineno)
        ordinal = self._line_ordinals.get(line_key, 0)
        self._line_ordinals[line_key] = ordinal + 1

        record = CallSiteRecord(
            scope=resolved_scope,
            entity_id=entity_id,
            field_path=field_path,
            file=file_path,
            f_lineno=f_lineno,
            callee_name=callee_name,
            line_ordinal=ordinal,
            stack_class=stack_class,
            user_stack=user_stack,
            evaluated_value=_to_json_value(evaluated_value),
        )
        self.records.append(record)

        if self._seen_stage and resolved_scope == "base":
            if (
                callee_name in _STAGE_REASSIGNABLE_CALLEES
                or (
                    callee_name.startswith("__setattr__:")
                    and field_path in _STAGE_REASSIGNABLE_ATTRS
                )
            ):
                self._pending_stage_records.append(record)
        return record

    def register_object_origin(self, obj: object, record: CallSiteRecord) -> None:
        """Associate an authored model object's ``id(obj)`` with its CallSiteRecord until capture ends."""
        obj_id = id(obj)
        self._object_refs[obj_id] = obj
        self._object_origins.setdefault(obj_id, []).append(record)

    def _stamp_object_entity(self, obj: object, entity_id: str, visited: set[int]) -> None:
        if obj is None:
            return
        obj_id = id(obj)
        if obj_id in visited:
            return
        visited.add(obj_id)
        for rec in self._object_origins.get(obj_id, ()):
            if rec.entity_id is None:
                rec.entity_id = entity_id

    def bind_geometry_tree(self, geom: object, entity_id: str | None) -> None:
        """Stamp ``entity_id`` onto ``geom`` and every nested CSG/transform geometry child."""
        if geom is None or not entity_id:
            return
        visited: set[int] = set()
        stack = [geom]
        while stack:
            node = stack.pop()
            if node is None or id(node) in visited:
                continue
            self._stamp_object_entity(node, entity_id, visited)
            for attr in ("geometry", "child", "base", "tool", "a", "b", "left", "right"):
                child = getattr(node, attr, None)
                if child is not None and id(child) not in visited:
                    stack.append(child)
            children = getattr(node, "children", None)
            if isinstance(children, (list, tuple)):
                for child in children:
                    if child is not None and id(child) not in visited:
                        stack.append(child)

    def bind_problem_objects(self, problem: object) -> None:
        """Resolve ``entity_id`` on objects constructed inside ``def build() -> fm.Problem:``."""
        if problem is None:
            return
        visited: set[int] = set()
        magnets = getattr(problem, "magnets", ()) or ()
        for magnet in magnets:
            eid = getattr(magnet, "object_id", None) or getattr(magnet, "name", None)
            if not isinstance(eid, str) or not eid:
                continue
            self._stamp_object_entity(magnet, eid, visited)
            self.bind_geometry_tree(getattr(magnet, "geometry", None), eid)
            self._stamp_object_entity(getattr(magnet, "material", None), eid, visited)
            self._stamp_object_entity(getattr(magnet, "m0", None), eid, visited)
            for region in getattr(magnet, "object_regions", ()) or ():
                reg_id = getattr(region, "region_id", None) or eid
                if isinstance(reg_id, str) and reg_id:
                    self._stamp_object_entity(region, reg_id, visited)
                    self.bind_geometry_tree(getattr(region, "shape", None), reg_id)
            for assignment in getattr(magnet, "material_parameter_fields", ()) or ():
                self._stamp_object_entity(assignment, eid, visited)

        aux_ids = getattr(problem, "auxiliary_geometry_object_ids", None) or {}
        for aux_geom in getattr(problem, "auxiliary_geometries", ()) or ():
            gname = getattr(aux_geom, "geometry_name", None) or getattr(aux_geom, "name", None)
            eid = aux_ids.get(gname, gname) if isinstance(aux_ids, Mapping) else gname
            if isinstance(eid, str) and eid:
                self.bind_geometry_tree(aux_geom, eid)

    def clear_object_table(self) -> None:
        """Release all temporary ``id(obj)`` references immediately after script capture."""
        self._object_origins.clear()
        self._object_refs.clear()

    def to_list(self) -> list[dict[str, object]]:
        return [record.to_dict() for record in self.records]


@contextmanager
def capture_provenance(
    source_path: str | Path,
    *,
    source_text: str | None = None,
    excluded_paths: Iterable[str | Path] = (),
) -> Iterator[ProvenanceRecorder]:
    """Activate a ContextVar-scoped ``ProvenanceRecorder`` for the given script path."""
    _ensure_dependency_audit_hook()
    recorder = ProvenanceRecorder(
        source_path,
        source_text=source_text,
        excluded_paths=excluded_paths,
    )
    token = _live_hooks._provenance_recorder.set(recorder)
    try:
        yield recorder
    finally:
        recorder.finalize_runtime_dependencies()
        recorder.clear_object_table()
        _live_hooks._provenance_recorder.reset(token)


def _summarize_call_args(args: tuple[Any, ...], kwargs: dict[str, Any]) -> object:
    if len(args) == 1 and not kwargs:
        return _to_json_value(args[0])
    if args and not kwargs:
        return _to_json_value(list(args))
    if kwargs and not args:
        return _to_json_value(kwargs)
    if args and kwargs:
        summary: dict[str, object] = {}
        pos = _to_json_value(list(args))
        if pos is not None:
            summary["args"] = pos
        kw = _to_json_value(kwargs)
        if isinstance(kw, dict):
            summary.update(kw)
        return summary or None
    return None


def provenance_traced_function(
    function: _F | None = None,
    *,
    callee_name: str | None = None,
    field_path: str | None = None,
    register_result: bool = True,
) -> Any:
    """Trace a non-live function (e.g. ``fm.Sphere``, ``fm.texture.*``, ``fm.relax``) when recording."""

    def decorator(fn: _F) -> _F:
        if getattr(fn, "__fullmag_provenance_traced__", False):
            return fn
        resolved_callee = callee_name or fn.__name__
        resolved_field = field_path or resolved_callee

        @functools.wraps(fn)
        def wrapper(*args: Any, **kwargs: Any) -> Any:
            recorder = _live_hooks._provenance_recorder.get()
            if recorder is None or recorder._recording_depth > 0:
                return fn(*args, **kwargs)
            captured = recorder.capture_user_stack(skip_frames=2)
            recorder._recording_depth += 1
            try:
                result = fn(*args, **kwargs)
            finally:
                recorder._recording_depth -= 1
            if captured is not None:
                stage_id = recorder.consume_last_committed_stage_id()
                scope = f"stage:{stage_id}" if stage_id is not None else None
                entity_id = stage_id
                if entity_id is None:
                    entity_id = _live_hooks._infer_entity_id(
                        None, result, resolved_callee, args, kwargs
                    )
                rec = recorder.record_captured_site(
                    captured,
                    callee_name=resolved_callee,
                    field_path=resolved_field,
                    entity_id=entity_id,
                    scope=scope,
                    evaluated_value=_summarize_call_args(args, kwargs),
                )
                if register_result and result is not None:
                    recorder.register_object_origin(result, rec)
            return result

        wrapper.__fullmag_provenance_traced__ = True  # type: ignore[attr-defined]
        return wrapper  # type: ignore[return-value]

    if function is not None:
        return decorator(function)
    return decorator


def provenance_traced_method(
    method: _F | None = None,
    *,
    callee_name: str | None = None,
    field_path: str | None = None,
    register_result: bool = True,
) -> Any:
    """Trace a non-live instance method (e.g. ``_GeometryOps.translate``) when recording."""

    def decorator(fn: _F) -> _F:
        if getattr(fn, "__fullmag_provenance_traced__", False):
            return fn
        resolved_callee = callee_name or fn.__name__
        resolved_field = field_path or resolved_callee

        @functools.wraps(fn)
        def wrapper(self: Any, *args: Any, **kwargs: Any) -> Any:
            recorder = _live_hooks._provenance_recorder.get()
            if recorder is None or recorder._recording_depth > 0:
                return fn(self, *args, **kwargs)
            captured = recorder.capture_user_stack(skip_frames=2)
            recorder._recording_depth += 1
            try:
                result = fn(self, *args, **kwargs)
            finally:
                recorder._recording_depth -= 1
            if captured is not None:
                entity_id = _live_hooks._infer_entity_id(
                    self, result, resolved_callee, args, kwargs
                )
                rec = recorder.record_captured_site(
                    captured,
                    callee_name=resolved_callee,
                    field_path=resolved_field,
                    entity_id=entity_id,
                    evaluated_value=_summarize_call_args(args, kwargs),
                )
                if register_result and result is not None:
                    recorder.register_object_origin(result, rec)
            return result

        wrapper.__fullmag_provenance_traced__ = True  # type: ignore[attr-defined]
        return wrapper  # type: ignore[return-value]

    if method is not None:
        return decorator(method)
    return decorator


def provenance_traced_init(
    init_fn: _F | None = None,
    *,
    callee_name: str | None = None,
    field_path: str | None = None,
) -> Any:
    """Wrap a model class ``__init__`` to register ``id(self)`` without replacing the class."""

    def decorator(fn: _F) -> _F:
        if getattr(fn, "__fullmag_provenance_traced__", False):
            return fn

        @functools.wraps(fn)
        def wrapper(self: Any, *args: Any, **kwargs: Any) -> None:
            recorder = _live_hooks._provenance_recorder.get()
            if recorder is None or recorder._recording_depth > 0:
                fn(self, *args, **kwargs)
                return
            captured = recorder.capture_user_stack(skip_frames=2)
            resolved_callee = callee_name or type(self).__name__
            resolved_field = field_path or resolved_callee.lower()
            recorder._recording_depth += 1
            try:
                fn(self, *args, **kwargs)
            finally:
                recorder._recording_depth -= 1
            if captured is not None:
                entity_id = _live_hooks._infer_entity_id(
                    self, self, resolved_callee, args, kwargs
                )
                rec = recorder.record_captured_site(
                    captured,
                    callee_name=resolved_callee,
                    field_path=resolved_field,
                    entity_id=entity_id,
                    evaluated_value=_summarize_call_args(args, kwargs),
                )
                recorder.register_object_origin(self, rec)

        wrapper.__fullmag_provenance_traced__ = True  # type: ignore[attr-defined]
        return wrapper  # type: ignore[return-value]

    if init_fn is not None:
        return decorator(init_fn)
    return decorator


def install_provenance_constructor_hooks(
    class_specs: Sequence[tuple[type, str]],
) -> None:
    """Install provenance-only ``__init__`` hooks on model classes (preserving class identity & signatures)."""
    for cls, field_path in class_specs:
        orig_init = cls.__dict__.get("__init__")
        if orig_init is None or not inspect.isfunction(orig_init):
            continue
        if getattr(orig_init, "__fullmag_provenance_traced__", False):
            continue
        cls.__init__ = provenance_traced_init(  # type: ignore[method-assign]
            orig_init,
            callee_name=cls.__name__,
            field_path=field_path,
        )


def install_geometry_ops_provenance_hooks(geometry_ops_cls: type) -> None:
    """Install provenance-only hooks on ``_GeometryOps`` fluent methods (``.translate``, etc.)."""
    for method_name in (
        "translate",
        "rotate",
        "scale",
        "transform",
        "union",
        "subtract",
        "intersect",
        "xor",
        "slice_plane",
        "array_3d",
    ):
        member = geometry_ops_cls.__dict__.get(method_name)
        if member is None or not inspect.isfunction(member):
            continue
        if getattr(member, "__fullmag_provenance_traced__", False):
            continue
        setattr(
            geometry_ops_cls,
            method_name,
            provenance_traced_method(
                member,
                callee_name=method_name,
                field_path=f"geometry.{method_name}",
            ),
        )


__all__ = [
    "CallSiteRecord",
    "ProvenanceRecorder",
    "StackClass",
    "capture_provenance",
    "install_geometry_ops_provenance_hooks",
    "install_provenance_constructor_hooks",
    "provenance_traced_function",
    "provenance_traced_init",
    "provenance_traced_method",
]
