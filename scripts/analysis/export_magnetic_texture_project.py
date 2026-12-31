"""Export a compact active project to a new WSL file and verify its monitor source.

Only public loopback APIs are used. Opening is a runtime-free document operation.
No session is replaced, solved, saved in place, or deleted.
"""

from __future__ import annotations

import argparse
import ast
import base64
import hashlib
import io
import json
import math
import os
from pathlib import Path, PurePosixPath
import tempfile
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlencode
from urllib.request import ProxyHandler, Request, build_opener
import zipfile

MAX_ARCHIVE = 96 * 1024**2
MAX_EXPANDED = 256 * 1024**2
MAX_MEMBER = 64 * 1024**2


def decode_archive(value: str) -> bytes:
    if not isinstance(value, str) or not value or len(value) > (MAX_ARCHIVE * 4 // 3 + 8):
        raise ValueError("Missing or oversized archive")
    raw = base64.b64decode(value, validate=True)
    if len(raw) > MAX_ARCHIVE:
        raise ValueError("Archive exceeds the size limit")
    return raw


def json_member(archive: zipfile.ZipFile, name: str) -> dict:
    value = json.loads(archive.read(name))
    if not isinstance(value, dict):
        raise ValueError(f"{name} must be a JSON object")
    return value


def inspect_project(raw: bytes) -> tuple[bytes, dict, dict]:
    """Accept only a bounded, portable project document with no solver payloads."""
    if len(raw) > MAX_ARCHIVE:
        raise ValueError("Archive exceeds the size limit")
    with zipfile.ZipFile(io.BytesIO(raw)) as archive:
        infos = archive.infolist()
        names = {info.filename for info in infos}
        if len(names) != len(infos) or sum(info.file_size for info in infos) > MAX_EXPANDED:
            raise ValueError("Duplicate members or oversized expanded archive")
        for info in infos:
            path = PurePosixPath(info.filename)
            if (path.is_absolute() or ".." in path.parts or "\\" in info.filename
                or info.file_size > MAX_MEMBER):
                raise ValueError("Unsafe or oversized archive member")
        if archive.testzip() is not None:
            raise ValueError("Corrupt archive member")
        manifest = json_member(archive, "manifest/project.json")
        if manifest.get("format") != "fullmag.project.archive.v1":
            raise ValueError("Unsupported project archive format")
        source_path, scene_path = manifest.get("source"), manifest.get("scene")
        definition = manifest.get("definition")
        if (not isinstance(source_path, str) or not isinstance(scene_path, str)
            or not isinstance(definition, str) or not {source_path, scene_path, definition}.issubset(names)):
            raise ValueError("Project is missing its source, scene or definition")
        if manifest.get("assets"):
            raise ValueError("Embedded assets require a separately reviewed project open")
        opaque = manifest.get("opaque_documents", [])
        if not isinstance(opaque, list) or any(not isinstance(n, str) or
                n != "project/provenance.json" for n in opaque):
            raise ValueError("Unexpected opaque project documents")
        allowed = {"manifest/project.json", source_path, scene_path, definition, *opaque}
        if names != allowed or any(n.startswith(("objects/", "runs/", "solutions/")) for n in names):
            raise ValueError("Project contains unexpected or solver result payloads")
        scene = json_member(archive, scene_path)
        if scene.get("version") != "scene.v2":
            raise ValueError("Project does not contain a current scene document")
        return archive.read(source_path), scene, manifest


def literal(node: ast.AST, constants: dict) -> object:
    """Read simple authored literals without executing the project script."""
    if isinstance(node, ast.Constant):
        return node.value
    if isinstance(node, ast.Name) and node.id in constants:
        return constants[node.id]
    if isinstance(node, (ast.List, ast.Tuple)):
        return [literal(item, constants) for item in node.elts]
    if isinstance(node, ast.Dict):
        return {literal(k, constants): literal(v, constants) for k, v in zip(node.keys, node.values)}
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.USub, ast.UAdd)):
        value = literal(node.operand, constants)
        if isinstance(value, (int, float)):
            return -value if isinstance(node.op, ast.USub) else value
    if isinstance(node, ast.BinOp) and isinstance(node.op, (ast.Mult, ast.Div, ast.Add, ast.Sub)):
        a, b = literal(node.left, constants), literal(node.right, constants)
        if isinstance(a, (int, float)) and isinstance(b, (int, float)):
            if isinstance(node.op, ast.Mult):
                return a * b
            if isinstance(node.op, ast.Div):
                return a / b
            return a + b if isinstance(node.op, ast.Add) else a - b
    if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id in (
        "TextureSupportSpec", "TextureMonitorConfig",
    ) and not node.args and all(k.arg for k in node.keywords):
        return {k.arg: literal(k.value, constants) for k in node.keywords}
    raise ValueError("Monitor declaration contains an expression that cannot be checked statically")


def monitor_declarations(source: bytes) -> list[dict]:
    tree = ast.parse(source.decode("utf-8"))
    constants = {}
    for stmt in tree.body:
        if isinstance(stmt, ast.Assign) and len(stmt.targets) == 1 and isinstance(stmt.targets[0], ast.Name):
            try:
                constants[stmt.targets[0].id] = literal(stmt.value, constants)
            except (ValueError, TypeError, ArithmeticError):
                constants.pop(stmt.targets[0].id, None)
    monitors = []
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call) or not isinstance(node.func, ast.Attribute):
            continue
        if node.func.attr != "add_textures":
            continue
        if node.args or any(k.arg is None for k in node.keywords):
            raise ValueError("Texture monitor must use explicit keyword arguments")
        relevant = {"monitor_id", "name", "stage_id", "object_id", "support", "every_s", "storage",
                    "config", "texture_family", "analysis_device"}
        values = {k.arg: literal(k.value, constants) for k in node.keywords if k.arg in relevant}
        if not isinstance(values.get("monitor_id"), str):
            raise ValueError("Texture monitor must have a literal monitor_id")
        monitors.append(values)
    return monitors


def scene_monitors(scene: dict) -> list[dict]:
    monitors = (scene.get("monitors") or {}).get("textures") or []
    if not isinstance(monitors, list) or any(not isinstance(m, dict) for m in monitors):
        raise ValueError("Invalid scene texture monitors")
    result = []
    for monitor in monitors:
        support = dict(monitor.get("support") or {})
        object_id = monitor.get("object_id") or support.pop("object_id", None)
        support.pop("object_id", None)
        config = monitor.get("config") or {}
        result.append({**monitor, "support": support, "object_id": object_id, "config": config,
                       "texture_family": monitor.get("texture_family") or config.get("texture_family", "auto")})
    return result


def verify_monitors(source: bytes, monitors: list[dict], required: set[str], *, subset: bool = False) -> list[str]:
    declared = monitor_declarations(source)
    if not declared or not monitors:
        raise ValueError("No verifiable authored texture monitors")
    ids = {m["monitor_id"] for m in monitors}
    if len(ids) != len(monitors) or not required.issubset(ids):
        raise ValueError(f"Duplicate or missing required monitors: {sorted(required - ids)}")
    if not subset and len(declared) != len(monitors):
        raise ValueError("Source and scene monitor counts differ")
    for item in monitors:
        matches = [d for d in declared if d["monitor_id"] == item["monitor_id"]
                   and d.get("stage_id") == item.get("stage_id")]
        if len(matches) != 1:
            raise ValueError(f"Monitor {item['monitor_id']!r} is missing or ambiguous in source")
        declaration = matches[0]
        # A subscription can have a presentation name different from the authored name.
        for key in (("analysis_device",) if subset else ("name", "analysis_device")):
            actual = item.get(key, item.get("requested_analysis_device"))
            if key in declaration and actual is not None and declaration[key] != actual:
                raise ValueError(f"Monitor {key} differs")
        if "every_s" in declaration and not math.isclose(
            float(declaration["every_s"]), float(item["every_s"]), rel_tol=1e-10, abs_tol=0,
        ):
            raise ValueError("Monitor sampling interval differs")
        if "storage" in declaration and declaration["storage"] != item["storage_policy"]:
            raise ValueError("Monitor storage policy differs")
        support = declaration.get("support") or {}
        if not isinstance(support, dict):
            raise ValueError("Invalid source monitor support")
        object_id = declaration.get("object_id") or support.get("object_id")
        if object_id is not None and object_id != item.get("object_id"):
            raise ValueError("Monitor object differs")
        for key, value in support.items():
            actual = item.get("object_id") if key == "object_id" else (item.get("support") or {}).get(key)
            if value is not None and value != actual:
                raise ValueError(f"Monitor support differs for {key}")
        config = declaration.get("config") or {}
        if not isinstance(config, dict):
            raise ValueError("Invalid source monitor configuration")
        family = declaration.get("texture_family") or config.get("texture_family")
        if family is not None and family != item.get("texture_family"):
            raise ValueError("Monitor texture family differs")
        if item.get("config") is not None:
            for key, value in config.items():
                if key in item["config"] and item["config"][key] != value:
                    raise ValueError(f"Monitor configuration differs for {key}")
    return sorted(ids)


def portable_scene(scene: dict) -> dict:
    """Copy authoring data only and remove machine-specific output locations."""
    result = json.loads(json.dumps(scene, allow_nan=False))
    result.pop("scene_revision", None)
    # SceneResource always exposes analysis. SceneDocument omits the
    # empty state when serializing an editable project (ADR 0054).
    if result.get("analysis") in ({}, {"postprocessing_definitions": []}):
        del result["analysis"]
    if result.get("version") != "scene.v2" or not isinstance(result.get("study"), dict):
        raise ValueError("Current scene is not an editable scene.v2 document")
    assets = result.get("magnetization_assets") or []
    if not isinstance(assets, list):
        raise ValueError("Invalid authored magnetization assets")
    for asset in assets:
        if not isinstance(asset, dict) or asset.get("kind") not in {"uniform", "random", "preset_texture"}:
            raise ValueError("External or sampled magnetization assets cannot be exported portably")
        if any(asset.get(key) is not None for key in ("source_path", "source_format", "dataset", "sample_index")):
            raise ValueError("Magnetization assets must not reference external samples")
        if asset["kind"] == "preset_texture" and (
            not isinstance(asset.get("preset_kind"), str) or not isinstance(asset.get("preset_params"), dict)
        ):
            raise ValueError("A preset texture must contain its authored parameters")
        if asset["kind"] == "uniform" and (
            not isinstance(asset.get("value"), list) or len(asset["value"]) != 3 or
            not all(isinstance(v, (int, float)) and math.isfinite(v) for v in asset["value"])
        ):
            raise ValueError("Uniform magnetization must be an authored three-vector")
    if result.get("solved_antenna_drives"):
        raise ValueError("Solved antenna payloads require a separately reviewed export")

    def reject_external(value):
        if isinstance(value, dict):
            if any(key in value for key in ("source_path", "source_asset")):
                if any(value.get(key) for key in ("source_path", "source_asset")):
                    raise ValueError("External source assets cannot be exported portably")
            for child in value.values():
                reject_external(child)
        elif isinstance(value, list):
            for child in value:
                reject_external(child)

    # Output and scratch paths belong to the old execution, so replace them first.
    result["study"]["output_storage"] = {
        "output_dir": "magnetic_textures.zarr", "data_format": "zarr",
        "cleanup": "on_success", "existing_output": "timestamp",
    }
    result["study"]["wait_for_solve"] = True
    reject_external(result)
    return result


def verify_portable_source(source: bytes) -> None:
    text = source.decode("utf-8")
    tree = ast.parse(text)
    for node in ast.walk(tree):
        if isinstance(node, ast.Constant) and isinstance(node.value, str):
            value = node.value
            if (value.startswith(("/", "\\")) or
                (len(value) > 2 and value[1] == ":" and value[2] in "/\\")):
                raise ValueError("Generated source still contains an absolute path")
    if b"/opt/fullmag/script-output" in source:
        raise ValueError("Generated source contains a managed runtime path")
    # The canonical renderer may emit the workspace wait flag more than once.
    # Only direct calls on the study set its final workspace intent. Stage calls
    # and metadata must not be mistaken for that intent.
    calls = [stmt.value for stmt in tree.body if isinstance(stmt, ast.Expr)
             and isinstance(stmt.value, ast.Call) and isinstance(stmt.value.func, ast.Attribute)
             and isinstance(stmt.value.func.value, ast.Name) and stmt.value.func.value.id == "study"]
    storage = [node for node in calls if node.func.attr == "storage"]
    wait = [node for node in calls if node.func.attr == "wait_for_solve"]
    if len(storage) != 1 or not wait or any(len(node.args) != 1 or node.keywords for node in wait):
        raise ValueError("Generated source lacks an unambiguous storage or solve intent")
    settings = {kw.arg: literal(kw.value, {}) for kw in storage[0].keywords if kw.arg}
    if (storage[0].args or any(kw.arg is None for kw in storage[0].keywords)
        or settings.get("output_dir") != "magnetic_textures.zarr"
        or literal(wait[-1].args[0], {}) is not True):
        raise ValueError("Generated source does not preserve portable output and Solve intent")



class LoopbackAPI:
    def __init__(self, port: int):
        if not 1 <= port <= 65535:
            raise ValueError("Invalid API port")
        self.base = f"http://127.0.0.1:{port}/v2"
        self.opener = build_opener(ProxyHandler({}))

    def request(self, path: str, *, body: dict | None = None, scope: str | None = None) -> dict:
        headers = {"Accept": "application/json", "Cache-Control": "no-store"}
        if scope:
            headers["x-fullmag-session-scope"] = scope
        data = None
        if body is not None:
            data = json.dumps(body, allow_nan=False).encode()
            headers["Content-Type"] = "application/json"
        request = Request(self.base + path, data=data, headers=headers)
        try:
            with self.opener.open(request, timeout=120) as response:
                raw = response.read(MAX_ARCHIVE * 4 // 3 + 8 * 1024**2)
                if response.read(1):
                    raise ValueError("API response exceeds size limit")
                return json.loads(raw)
        except (HTTPError, URLError) as error:
            raise RuntimeError(f"API request {path} failed: {error}") from error


def identity(api: LoopbackAPI) -> dict:
    session = api.request("/sessions/current/status")["session"]
    return {key: session[key] for key in ("session_id", "session_epoch", "request_scope_epoch")}


def scope_header(session: dict) -> str:
    return urlencode({"session": session["session_id"], "epoch": session["session_epoch"],
                      "request_scope_epoch": session["request_scope_epoch"]}, quote_via=quote)


def monitor_snapshot(api: LoopbackAPI, session: dict, scope: str) -> tuple[int, int, list[dict]]:
    value = api.request("/sessions/current/analysis/textures", scope=scope)
    # The request fence is numeric. LiveStatus has a separate scientific
    # epoch, carried in the scope header. Compare each to its own baseline.
    if value["session_id"] != session["session_id"] or type(value.get("session_epoch")) is not int:
        raise ValueError("Live monitor session changed")
    return value["session_epoch"], value["scene_revision"], value["monitors"]


def stable_monitors(monitors: list[dict]) -> list[dict]:
    keys = ("monitor_id", "stage_id", "object_id", "support", "every_s", "storage_policy", "texture_family")
    return sorted(({key: m.get(key) for key in keys} for m in monitors),
                  key=lambda m: (m["monitor_id"], m.get("stage_id") or ""))


def write_new_file(path: Path, raw: bytes) -> None:
    if not path.is_absolute() or path.suffix.lower() != ".fms" or not path.parent.is_dir():
        raise ValueError("Output must be an absolute .fms path in an existing WSL directory")
    if path.exists() or path.is_symlink():
        raise FileExistsError(path)
    fd, temp = tempfile.mkstemp(prefix=".magnetic-texture-export-", dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(raw)
            stream.flush()
            os.fsync(stream.fileno())
        # Atomic publication without replacing an existing file.
        os.link(temp, path)
    finally:
        os.unlink(temp)


def export_project(api: LoopbackAPI, output: Path, required: set[str]) -> dict:
    if output.exists() or output.is_symlink():
        raise FileExistsError(output)
    session = identity(api)
    scope = scope_header(session)
    fence, revision, live = monitor_snapshot(api, session, scope)
    script = api.request("/sessions/current/model/script", scope=scope)
    source = script["source"].encode("utf-8")
    if script.get("source_sha256") != hashlib.sha256(source).hexdigest():
        raise ValueError("Current script hash is missing or invalid")
    scene = api.request("/sessions/current/model/scene", scope=scope)
    if scene.get("revision") != revision:
        raise ValueError("Scene revision differs from monitor snapshot")
    authored = scene_monitors(scene)
    monitors = verify_monitors(source, authored, required)
    live_ids = verify_monitors(source, live, set(), subset=True) if live else []
    if live and not set(live_ids).issubset(monitors):
        raise ValueError("Live monitors are not present in the authored scene")
    portable = portable_scene(scene)
    # These bytes belong to a new, memory-only project. No session export is requested.
    created = api.request("/persistence/projects", body={"name": "Magnetic texture tutorial"})
    updated = api.request("/persistence/projects/authoring", body={
        "display_name": output.name,
        "archive_base64": created["archive_base64"],
        "expected_project_id": created["project_id"],
        "expected_revision": created["revision"],
        "scene_document": portable,
    })
    if updated.get("project_id") != created["project_id"]:
        raise ValueError("Project authoring changed its identity")
    raw = decode_archive(updated["archive_base64"])
    generated, archived_scene, _ = inspect_project(raw)
    verify_portable_source(generated)
    verify_monitors(generated, scene_monitors(archived_scene), set(monitors))
    if (archived_scene.get("study") or {}).get("output_storage") != portable["study"]["output_storage"] or not (
            archived_scene.get("study") or {}).get("wait_for_solve"):
        raise ValueError("Portable study settings were not preserved")
    if archived_scene != portable:
        raise ValueError("Project authoring changed the scene document")
    opened = api.request("/persistence/projects/open", body={
        "display_name": output.name, "archive_base64": base64.b64encode(raw).decode("ascii"),
    })
    if opened.get("project_id") != created["project_id"] or (opened.get("mode") or {}).get("kind") != "read_write":
        raise ValueError("Opened project identity or write mode differs")
    if not isinstance(opened.get("authoring_scene_document"), dict):
        raise ValueError("Opened project is not eligible for editable authoring")
    opened_raw = decode_archive(opened["archive_base64"])
    reopened_source, reopened_scene, _ = inspect_project(opened_raw)
    if reopened_source != generated or reopened_scene != archived_scene:
        raise ValueError("Opening the project changed its source or scene")
    after_session = identity(api)
    after_fence, after_revision, after_live = monitor_snapshot(api, after_session, scope_header(after_session))
    after_script = api.request("/sessions/current/model/script", scope=scope_header(after_session))
    if (after_session != session or after_fence != fence or after_revision != revision or
        stable_monitors(after_live) != stable_monitors(live) or
        after_script.get("source_sha256") != script["source_sha256"] or
        after_script.get("script_revision") != script.get("script_revision")):
        raise ValueError("Active session or authoring changed during export; no file was published")
    write_new_file(output, raw)
    return {"path": str(output), "sha256": hashlib.sha256(raw).hexdigest(), "bytes": len(raw),
            "session_id": session["session_id"], "scene_revision": revision,
            "monitor_ids": monitors, "live_monitor_ids": live_ids,
            "live_verified": bool(live), "verification": "authored_scene_and_source",
            "opened_project_id": opened.get("project_id"), "profile": "authoring",
            "active_session_preserved": True}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, required=True, help="Local managed API port")
    parser.add_argument("--output", type=Path, required=True, help="New absolute .fms path on WSL")
    parser.add_argument("--monitor-id", action="append", default=[], help="Required authored monitor ID, repeatable")
    args = parser.parse_args()
    if os.name != "posix":
        parser.error("Run this utility on WSL to write the archive to the host filesystem")
    if not args.output.is_absolute() or args.output.suffix.lower() != ".fms":
        parser.error("--output must be an absolute .fms path")
    try:
        result = export_project(LoopbackAPI(args.port), args.output, set(args.monitor_id))
    except (ValueError, RuntimeError, OSError, KeyError, TypeError, SyntaxError, zipfile.BadZipFile) as error:
        parser.exit(1, f"Export failed: {error}\n")
    print(json.dumps(result, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
