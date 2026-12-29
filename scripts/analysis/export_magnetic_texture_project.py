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


def inspect_archive(raw: bytes, *, compact: bool) -> tuple[bytes, dict]:
    """Inspect bounded ZIP data, including the source hash and compact payload."""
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
        if compact:
            required = {"manifest/session.json", "manifest/workspace.json", "manifest/export_profile.json",
                        "project/main.py", "project/current_live_snapshot.json"}
            if not required.issubset(names):
                raise ValueError("Compact session archive is missing required documents")
            session = json_member(archive, "manifest/session.json")
            profile = json_member(archive, "manifest/export_profile.json")
            workspace = json_member(archive, "manifest/workspace.json")
            if (session.get("profile") != "compact" or profile.get("profile") != "compact"
                or profile.get("include_fields") != "none" or profile.get("include_artifacts") != "none"):
                raise ValueError("Archive is not a compact, result-free export")
            if workspace.get("script_ref") != "project/main.py":
                raise ValueError("Unexpected source reference")
            if any(name.startswith(("objects/sha256/", "solutions/")) or
                   (name.startswith("runs/") and any(part in name for part in
                    ("/artifacts/", "/fields/", "/checkpoints/"))) for name in names):
                raise ValueError("Archive contains solver result payloads")
            # Opening embedded STL assets can materialize files in the server workspace.
            if any(name.startswith("project/assets/") for name in names):
                raise ValueError("Embedded assets require a separately reviewed project open")
            snapshot = json_member(archive, "project/current_live_snapshot.json")
            if (snapshot.get("live_state") is not None or snapshot.get("latest_fields") or
                snapshot.get("field_publication_bundles") or snapshot.get("scalar_rows") or
                snapshot.get("artifacts")):
                raise ValueError("Compact snapshot still contains solver results")
            script = archive.read("project/main.py")
            if workspace.get("script_sha256") != hashlib.sha256(script).hexdigest():
                raise ValueError("Script hash differs from the workspace manifest")
            return script, {"session_id": session.get("session_id"), "profile": "compact"}
        manifest = json_member(archive, "manifest/project.json")
        source_path = manifest.get("source")
        if not isinstance(source_path, str) or source_path not in names:
            raise ValueError("Opened project has no preserved Python source")
        return archive.read(source_path), {"project_format": manifest.get("format")}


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
        relevant = {"monitor_id", "stage_id", "support", "every_s", "storage", "config"}
        values = {k.arg: literal(k.value, constants) for k in node.keywords if k.arg in relevant}
        if not isinstance(values.get("monitor_id"), str):
            raise ValueError("Texture monitor must have a literal monitor_id")
        monitors.append(values)
    return monitors


def verify_monitors(source: bytes, live: list[dict], required: set[str]) -> list[str]:
    declared = monitor_declarations(source)
    if not live or not declared:
        raise ValueError("No verifiable live or archived texture monitors")
    live_ids = {m["monitor_id"] for m in live}
    if not required.issubset(live_ids):
        raise ValueError(f"Required live monitors missing: {sorted(required - live_ids)}")
    if len(declared) != len(live):
        raise ValueError("Archived and live monitor counts differ")
    for item in live:
        matches = [d for d in declared if d["monitor_id"] == item["monitor_id"]
                   and d.get("stage_id") == item.get("stage_id")]
        if len(matches) != 1:
            raise ValueError(f"Monitor {item['monitor_id']!r} is missing or ambiguous in archived source")
        declaration = matches[0]
        if "every_s" in declaration and not math.isclose(
            float(declaration["every_s"]), float(item["every_s"]), rel_tol=1e-10, abs_tol=0,
        ):
            raise ValueError("Monitor sampling interval differs")
        if "storage" in declaration and declaration["storage"] != item["storage_policy"]:
            raise ValueError("Monitor storage policy differs")
        support = declaration.get("support") or {}
        if not isinstance(support, dict):
            raise ValueError("Invalid archived monitor support")
        for key, value in support.items():
            actual = item.get("object_id") if key == "object_id" else item.get("support", {}).get(key)
            if value is not None and value != actual:
                raise ValueError(f"Monitor support differs for {key}")
        family = (declaration.get("config") or {}).get("texture_family")
        if family is not None and family != item.get("texture_family"):
            raise ValueError("Monitor texture family differs")
    return sorted(live_ids)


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
    verify_monitors(source, live, required)
    exported = api.request("/sessions/current/persistence/exports", body={"profile": "compact"}, scope=scope)
    if exported.get("session_id") != session["session_id"] or exported.get("profile") != "compact":
        raise ValueError("Export identity or profile differs")
    raw = decode_archive(exported["fms_base64"])
    archived_source, manifest = inspect_archive(raw, compact=True)
    if manifest["session_id"] != session["session_id"]:
        raise ValueError("Archive session identity differs")
    monitors = verify_monitors(archived_source, live, required)
    if archived_source != source:
        raise ValueError("Exported Python differs from the active canonical script; no file was published")
    opened = api.request("/persistence/projects/open", body={
        "display_name": output.name, "archive_base64": base64.b64encode(raw).decode("ascii"),
    })
    opened_raw = decode_archive(opened["archive_base64"])
    with zipfile.ZipFile(io.BytesIO(opened_raw)) as archive:
        is_project = "manifest/project.json" in archive.namelist()
    reopened_source, _ = inspect_archive(opened_raw, compact=not is_project)
    if reopened_source != archived_source:
        raise ValueError("Opening the project changed its Python source")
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
            "monitor_ids": monitors, "opened_project_id": opened.get("project_id"),
            "profile": "compact", "active_session_preserved": True}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, required=True, help="Local managed API port")
    parser.add_argument("--output", type=Path, required=True, help="New absolute .fms path on WSL")
    parser.add_argument("--monitor-id", action="append", required=True, help="Required authored monitor ID, repeatable")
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
