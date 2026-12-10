from __future__ import annotations

import argparse
import json
import os
import stat
import sys
import traceback
from pathlib import Path
from typing import Sequence

from fullmag._progress import emit_progress
from fullmag.model import BackendTarget, ExecutionMode, ExecutionPrecision
from fullmag.model.canonical import canonical_json_sha256
from fullmag.model._incomplete import IncompletePhysicsError
from fullmag.runtime.accepted_source_capture import read_material_catalog_stdin
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
    builder_overrides_from_scene_document,
)
from fullmag.runtime.scene_document_ir import (
    scene_document_to_execution_config,
    scene_document_to_problem_ir,
)
from fullmag.runtime.run_config_export import (
    RunConfigExportOptions as RunConfigExportOptions,
    _change_device_action_device as _change_device_action_device,
    _compact_stage_ir as _compact_stage_ir,
    _geometry_assets_semantically_equal as _geometry_assets_semantically_equal,
    _prepare_run_config_geometry_assets as _prepare_run_config_geometry_assets,
    _requires_analytic_fdm_transport_grid as _requires_analytic_fdm_transport_grid,
    export_run_config as export_run_config,
)
from fullmag.runtime.script_builder import (
    PinnedFemMeshSourceOutsideRoot,
    export_builder_draft,
    render_scene_document_as_script,
    rewrite_loaded_problem_script,
)


MAX_SOURCE_SNAPSHOT_BYTES = 1024 * 1024
MAX_SCENE_DOCUMENT_BYTES = 8 * 1024 * 1024
SCRIPT_LOAD_REJECTION_SCHEMA = "fullmag.script-load-rejection.v1"
MAX_SCRIPT_LOAD_REJECTION_MESSAGE_CHARS = 1024


class ScriptLoadRejected(Exception):
    """The selected script or its pinned mesh is invalid before admission."""

    def __init__(self, cause: Exception, script_path: Path) -> None:
        self.cause = cause
        self.script_path = script_path.resolve()
        super().__init__(f"{type(cause).__name__}: {cause}")

    def envelope(self) -> dict[str, object]:
        script_line = None
        for frame in traceback.extract_tb(self.cause.__traceback__):
            if Path(frame.filename).resolve() == self.script_path:
                script_line = frame.lineno
        message = str(self.cause).strip() or type(self.cause).__name__
        if len(message) > MAX_SCRIPT_LOAD_REJECTION_MESSAGE_CHARS:
            message = message[: MAX_SCRIPT_LOAD_REJECTION_MESSAGE_CHARS - 3] + "..."
        return {
            "schema": SCRIPT_LOAD_REJECTION_SCHEMA,
            "code": "script_load_failed",
            "error_type": type(self.cause).__name__,
            "message": message,
            "script_line": script_line,
        }


def _write_executed_problem_ir_identity(problem_ir: dict[str, object]) -> None:
    output = os.environ.get("FULLMAG_BENCH_EXECUTED_PROBLEM_IR_SHA256_FILE")
    if output is None:
        return
    problem_ir_sha256 = canonical_json_sha256(problem_ir)
    path = Path(output)
    temporary = path.with_name(f".{path.name}.{os.getpid()}.tmp")
    temporary.write_text(problem_ir_sha256 + "\n", encoding="ascii")
    os.replace(temporary, path)


def _benchmark_problem_ir_identity(problem_ir: dict[str, object]) -> dict[str, object]:
    """Remove launcher-only device resolution from benchmark identity bytes.

    CPU and GPU calibration runs deliberately resolve the same physical FEM
    problem through different execution devices.  The device override belongs
    to execution provenance, not to the canonical physical ProblemIR identity
    used to compare those runs.
    """

    # Copy only the dictionaries on the edited path: the result is hashed,
    # never mutated, and a deep copy of a production mesh IR costs tens of
    # seconds on every export.
    normalized = dict(problem_ir)
    problem_meta = normalized.get("problem_meta")
    if isinstance(problem_meta, dict):
        runtime_metadata = problem_meta.get("runtime_metadata")
        if isinstance(runtime_metadata, dict):
            runtime_metadata = dict(runtime_metadata)
            runtime_metadata.pop("runtime_device_override", None)
            normalized["problem_meta"] = {**problem_meta, "runtime_metadata": runtime_metadata}
    return normalized


def _write_json(value: object) -> None:
    # ``json.dumps`` uses the C encoder; streaming ``json.dump`` falls back to
    # the pure-Python encoder.  Both produce the same text.
    sys.stdout.write(json.dumps(value))
    sys.stdout.write("\n")


def _read_source_snapshot(path_value: str | None) -> bytes | None:
    if path_value is None:
        return None
    path = Path(path_value)
    descriptor = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0) | getattr(os, "O_NONBLOCK", 0))
    try:
        metadata = os.fstat(descriptor)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > MAX_SOURCE_SNAPSHOT_BYTES:
            raise ValueError("captured source snapshot is not a bounded regular file")
        chunks: list[bytes] = []
        remaining = MAX_SOURCE_SNAPSHOT_BYTES + 1
        while remaining:
            chunk = os.read(descriptor, min(64 * 1024, remaining))
            if not chunk:
                break
            chunks.append(chunk)
            remaining -= len(chunk)
        source = b"".join(chunks)
    finally:
        os.close(descriptor)
    if len(source) > MAX_SOURCE_SNAPSHOT_BYTES:
        raise ValueError("captured source snapshot exceeds the 1 MiB limit")
    return source


def _load_script(args: argparse.Namespace, *, lightweight_assets: bool):
    return load_problem_from_script(
        Path(args.script),
        lightweight_assets=lightweight_assets,
        source_bytes=_read_source_snapshot(getattr(args, "source_snapshot", None)),
        material_catalog=getattr(args, "material_catalog", None),
        material_catalog_unavailable=getattr(args, "material_catalog_unavailable", False),
    )


def _read_bounded_scene_document(path_value: str) -> dict[str, object]:
    path = Path(path_value)
    with path.open("rb") as stream:
        raw = stream.read(MAX_SCENE_DOCUMENT_BYTES + 1)
    if len(raw) > MAX_SCENE_DOCUMENT_BYTES:
        raise ValueError("SceneDocument exceeds 8 MiB limit")
    value = json.loads(raw.decode("utf-8"))
    if not isinstance(value, dict):
        raise ValueError("SceneDocument must be a JSON object")
    return value


def _add_source_snapshot_argument(parser: argparse.ArgumentParser) -> None:
    parser.add_argument(
        "--source-snapshot",
        help="Read immutable script bytes from this bounded snapshot while preserving --script as its logical origin.",
    )


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="python -m fullmag.runtime.helper",
        description="Internal helper for Rust-hosted Fullmag script execution.",
    )
    subparsers = parser.add_subparsers(dest="command", required=True)

    check_syntax = subparsers.add_parser(
        "check-syntax",
        help="Validate that a Python script is syntactically correct without executing it.",
    )
    check_syntax.add_argument("--script", required=True, help="Path to Python script.")

    inspect_script = subparsers.add_parser(
        "inspect-script",
        help="Print static facts about a Python script as JSON. Never executes the script.",
    )
    inspect_script.add_argument("--script", required=True, help="Path to Python script.")

    export_ir = subparsers.add_parser("export-ir", help="Load a Python script and print canonical ProblemIR.")
    export_ir.add_argument("--script", required=True, help="Path to Python script.")
    _add_source_snapshot_argument(export_ir)
    export_ir.add_argument(
        "--backend",
        choices=[target.value for target in BackendTarget],
    )
    export_ir.add_argument(
        "--mode",
        choices=[mode.value for mode in ExecutionMode],
    )
    export_ir.add_argument(
        "--precision",
        choices=[precision.value for precision in ExecutionPrecision],
    )

    export_run_config = subparsers.add_parser(
        "export-run-config",
        help="Load a Python script and print canonical ProblemIR plus script-owned run defaults.",
    )
    export_run_config.add_argument("--script", required=True, help="Path to Python script.")
    _add_source_snapshot_argument(export_run_config)
    export_run_config.add_argument(
        "--backend",
        choices=[target.value for target in BackendTarget],
    )
    export_run_config.add_argument(
        "--mode",
        choices=[mode.value for mode in ExecutionMode],
    )
    export_run_config.add_argument(
        "--precision",
        choices=[precision.value for precision in ExecutionPrecision],
    )
    export_run_config.add_argument(
        "--runtime-device",
        choices=["cpu", "gpu"],
        help="Explicit execution-device override supplied by the managed runtime launcher.",
    )
    export_run_config.add_argument(
        "--skip-geometry-assets",
        action="store_true",
        help="Export a lightweight IR without materializing geometry assets.",
    )
    export_run_config.add_argument(
        "--runtime-flags-only",
        action="store_true",
        help=argparse.SUPPRESS,
    )

    rewrite_script = subparsers.add_parser(
        "rewrite-script",
        help="Render a canonical Python script from the model builder and optionally write it in place.",
    )
    rewrite_script.add_argument("--script", required=True, help="Path to Python script.")
    rewrite_script.add_argument(
        "--overrides-json",
        help="Path to a JSON file with UI-side builder overrides.",
    )
    rewrite_script.add_argument(
        "--write",
        action="store_true",
        help="Write the canonical script back to the original path (managed scripts only).",
    )
    rewrite_script.add_argument(
        "--output",
        help="Write the canonical script to this path and leave the source script untouched.",
    )

    export_builder = subparsers.add_parser(
        "export-builder-draft",
        help="Load a script and export session-local builder draft state for the control room.",
    )
    export_builder.add_argument("--script", required=True, help="Path to Python script.")

    export_scene = subparsers.add_parser(
        "export-scene-document",
        help="Load a script and export the canonical SceneDocument authoring state.",
    )
    export_scene.add_argument("--script", required=True, help="Path to Python script.")
    _add_source_snapshot_argument(export_scene)
    export_scene.add_argument(
        "--with-provenance",
        action="store_true",
        help="Capture lightweight call-site provenance trace and include it as provenance_trace in the exported JSON.",
    )

    rewrite_scene = subparsers.add_parser(
        "rewrite-scene-document",
        help="Render canonical Python from a SceneDocument and optionally write it in place.",
    )
    rewrite_scene.add_argument("--script", required=True, help="Path to Python script.")
    rewrite_scene.add_argument("--scene-json", required=True, help="Path to SceneDocument JSON.")
    rewrite_scene.add_argument(
        "--write",
        action="store_true",
        help="Write the canonical script back to the original path.",
    )

    render_scene = subparsers.add_parser(
        "render-scene-document",
        help="Render a canonical Python script from a complete SceneDocument without an input script.",
    )
    render_scene.add_argument("--scene-json", required=True, help="Path to SceneDocument JSON.")
    render_scene.add_argument("--output", required=True, help="Atomic output path for the Python script.")
    render_scene.add_argument("--source-preparation-assets-json", help="Resolved immutable source capture records supplied by the owner.")
    render_scene.add_argument(
        "--allow-incomplete",
        action="store_true",
        help="Report authoring-only scenes with incomplete physics without writing a script.",
    )

    export_scene_ir = subparsers.add_parser(
        "export-scene-ir",
        help="Lower a SceneDocument through the canonical Python DSL and print ProblemIR.",
    )
    export_scene_ir.add_argument("--scene-json", required=True, help="Path to SceneDocument JSON.")
    export_scene_ir.add_argument("--source-preparation-assets-json", help="Resolved immutable source capture records supplied by the owner.")
    export_scene_ir.add_argument("--backend", choices=[target.value for target in BackendTarget], required=True)
    export_scene_ir.add_argument("--device", choices=["auto", "cpu", "gpu"], required=True)
    export_scene_ir.add_argument("--precision", choices=[precision.value for precision in ExecutionPrecision], required=True)
    export_scene_ir.add_argument("--mode", choices=[mode.value for mode in ExecutionMode], required=True)
    export_scene_ir.add_argument("--asset-root", help="Project-owned root for resolving imported geometry sources.")

    export_scene_config = subparsers.add_parser(
        "export-scene-config",
        help="Lower a SceneDocument into canonical ProblemIR and ordered script stages.",
    )
    export_scene_config.add_argument("--scene-json", required=True, help="Path to SceneDocument JSON.")
    export_scene_config.add_argument("--source-preparation-assets-json", help="Resolved immutable source capture records supplied by the owner.")
    export_scene_config.add_argument("--backend", choices=[target.value for target in BackendTarget], required=True)
    export_scene_config.add_argument("--device", choices=["auto", "cpu", "gpu"], required=True)
    export_scene_config.add_argument("--precision", choices=[precision.value for precision in ExecutionPrecision], required=True)
    export_scene_config.add_argument("--mode", choices=[mode.value for mode in ExecutionMode], required=True)
    export_scene_config.add_argument("--asset-root", help="Project-owned root for resolving imported geometry sources.")
    export_scene_config.add_argument(
        "--materialize-geometry-assets", action="store_true",
        help="Execution-only: realize canonical geometry and antenna lead inputs without running a solver. Default export stays geometry-light.",
    )

    export_scene_config.add_argument(
        "--accepted-preparation-json",
        help=argparse.SUPPRESS,
    )

    estimate_airbox = subparsers.add_parser(
        "estimate-airbox",
        help="Estimate replacement airbox dimensions from a SceneDocument without solving the study.",
    )
    estimate_airbox.add_argument("--scene-json", required=True, help="Path to SceneDocument JSON.")
    estimate_airbox.add_argument("--include-mesh-proposal", action="store_true")
    estimate_airbox.add_argument(
        "--asset-source-root", type=Path, help="Directory for scene paths relative to the source script."
    )

    read_state = subparsers.add_parser(
        "read-magnetization-state",
        help="Load a magnetization state file and print canonical JSON values.",
    )
    read_state.add_argument("--path", required=True, help="Path to the input state file.")
    read_state.add_argument("--format", default="auto", help="Input format: auto, json, zarr, or h5.")
    read_state.add_argument("--dataset", help="Optional dataset path for zarr/h5 inputs.")
    read_state.add_argument("--sample", type=int, default=-1, help="Sample index for [T,N,3] inputs.")

    convert_state = subparsers.add_parser(
        "convert-magnetization-state",
        help="Convert a magnetization state file between supported formats.",
    )
    convert_state.add_argument("--input-path", required=True, help="Path to the input state file.")
    convert_state.add_argument("--output-path", required=True, help="Path to the output state file.")
    convert_state.add_argument("--input-format", default="auto", help="Input format: auto, json, zarr, or h5.")
    convert_state.add_argument("--output-format", default="auto", help="Output format: auto, json, zarr, or h5.")
    convert_state.add_argument("--input-dataset", help="Optional dataset path for zarr/h5 inputs.")
    convert_state.add_argument("--output-dataset", default="values", help="Dataset path for zarr/h5 outputs.")
    convert_state.add_argument("--sample", type=int, default=-1, help="Sample index for [T,N,3] inputs.")

    write_state_stream = subparsers.add_parser(
        "write-magnetization-state-f64le",
        help=argparse.SUPPRESS,
    )
    write_state_stream.add_argument("--output-path", required=True)
    write_state_stream.add_argument("--output-format", choices=("zarr", "h5"), required=True)
    write_state_stream.add_argument("--output-dataset", default="values")
    write_state_stream.add_argument("--vector-count", type=int, required=True)

    for authored in (export_ir, export_run_config, rewrite_script, export_builder, export_scene, rewrite_scene):
        authored.add_argument("--material-catalog-stdin", action="store_true", help=argparse.SUPPRESS)

    subparsers.add_parser(
        "ready-antennas",
        help="Print the ready antennas of fullmag.antennas (function, summary, arguments) as JSON.",
    )
    rebuild_antenna = subparsers.add_parser(
        "rebuild-ready-antenna",
        help="Call a ready antenna and print the mask terms it returns as JSON.",
    )
    rebuild_antenna.add_argument(
        "--function", required=True, help="Qualified name, for example fullmag.antennas.gaussian_k_source."
    )
    rebuild_antenna.add_argument("--arguments-json", required=True, help="JSON object of numeric arguments.")

    translate_mx3 = subparsers.add_parser(
        "translate-mx3",
        help="Translate a MuMax3 (.mx3) file into canonical Fullmag DSL Python and diagnostics JSON.",
    )
    translate_mx3.add_argument("--mx3", required=True, help="Path to the MuMax3 (.mx3) script file.")
    translate_mx3.add_argument(
        "--study-name",
        default=None,
        help="Optional Fullmag Study name (defaults to the input .mx3 filename stem).",
    )
    translate_mx3.add_argument(
        "--strict-upstream",
        action="store_true",
        help="Disallow MuMax3 fork/custom extensions not in upstream MuMax3.",
    )

    render_fragment = subparsers.add_parser(
        "render-domain-fragment",
        help="Render a single script_builder domain fragment as canonical Python and StatementIR JSON.",
    )
    render_fragment.add_argument(
        "--domain",
        required=True,
        help="Canonical script_builder domain name (e.g. geometry_materials, stages).",
    )
    render_fragment.add_argument(
        "--payload-json",
        required=True,
        help="Path to a JSON object file containing the domain payload, or '-' to read from stdin.",
    )
    render_fragment.add_argument(
        "--surface",
        choices=("study", "flat", "build_fn"),
        default="study",
        help="Target Fullmag Python authoring surface.",
    )
    render_fragment.add_argument(
        "--style-json",
        default=None,
        help="Optional path to a JSON file with StyleHints or Rust DetectedStyle fields, or '-' for stdin.",
    )

    export_dsl_schema = subparsers.add_parser(
        "export-dsl-schema",
        help="Export the single-source dsl_schema.v1 JSON catalog (stdout or --out file).",
    )
    export_dsl_schema.add_argument(
        "--out",
        default=None,
        help="Optional output path to write deterministic dsl_schema.v1.json atomically.",
    )
    return parser


def _read_source_preparation_assets(path):
    if path is None:
        return None
    from fullmag.runtime.antenna_source_preparation import MAX_ASSET_BYTES, _pairs
    with Path(path).open("rb") as stream:
        payload = stream.read(MAX_ASSET_BYTES + 1)
    if not payload or len(payload) > MAX_ASSET_BYTES:
        raise ValueError("source preparation capture handoff exceeds 8 MiB")
    records = json.loads(payload, object_pairs_hook=_pairs)
    if not isinstance(records, dict):
        raise ValueError("source preparation capture handoff requires an asset ID map")
    return records


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(list(argv) if argv is not None else None)
    if getattr(args, "material_catalog_stdin", False):
        args.material_catalog = read_material_catalog_stdin()
        args.material_catalog_unavailable = args.material_catalog is None

    if args.command == "check-syntax":
        import importlib.util

        script_path = Path(args.script)
        source = importlib.util.decode_source(script_path.read_bytes())
        compile(source, str(script_path), "exec")
        print(json.dumps({"status": "ok", "script": str(script_path.resolve())}))
        return 0

    if args.command == "inspect-script":
        from fullmag.runtime.script_inspect import inspect_script as _inspect_script

        _write_json(_inspect_script(args.script))
        return 0

    if args.command == "estimate-airbox":
        from fullmag.runtime.airbox_estimate import estimate_airbox_from_scene

        try:
            scene_document = _read_bounded_scene_document(args.scene_json)
            result = estimate_airbox_from_scene(
                scene_document,
                source_root=args.asset_source_root or Path(args.scene_json).resolve().parent,
                include_mesh_proposal=args.include_mesh_proposal,
            )
        except Exception as error:
            message = str(error).strip() or type(error).__name__
            _write_json({"message": message})
            return 3
        _write_json(result)
        return 0

    if args.command == "ready-antennas":
        from fullmag.antennas import registry_ir

        _write_json(registry_ir())
        return 0
    if args.command == "translate-mx3":
        from fullmag.importers.mx3 import translate_mx3_file

        result = translate_mx3_file(
            args.mx3,
            study_name=args.study_name,
            include_fork_symbols=not args.strict_upstream,
        )
        _write_json(result.to_dict())
        return 0

    if args.command == "rebuild-ready-antenna":
        from fullmag.antennas import rebuild_terms_ir

        try:
            arguments = json.loads(args.arguments_json)
            if not isinstance(arguments, dict):
                raise ValueError("arguments must be a JSON object of numbers")
            terms = rebuild_terms_ir(args.function, arguments)
        except (TypeError, ValueError) as error:
            # A rejected call (unknown antenna or argument, bad value): exit 3 with the reason.
            _write_json({"schema": "fullmag.ready-antenna-rejection.v1", "message": str(error)})
            return 3
        _write_json({"terms": terms})
        return 0

    if args.command == "render-domain-fragment":
        from fullmag.runtime.script_builder.render import render_domain_fragment_payload
        from fullmag.runtime.script_builder.statement_ir import StyleHints

        max_fragment_input_bytes = 8 * 1024 * 1024

        def _read_bounded_json_object(source_spec: str, label: str) -> dict[str, object]:
            if source_spec == "-":
                text = sys.stdin.read(max_fragment_input_bytes + 1)
                if len(text.encode("utf-8")) > max_fragment_input_bytes:
                    raise ValueError(f"{label} exceeds 8 MiB limit")
            else:
                with Path(source_spec).open("rb") as stream:
                    raw = stream.read(max_fragment_input_bytes + 1)
                if len(raw) > max_fragment_input_bytes:
                    raise ValueError(f"{label} exceeds 8 MiB limit")
                text = raw.decode("utf-8")
            parsed = json.loads(text)
            if not isinstance(parsed, dict):
                raise ValueError(f"{label} must be a JSON object")
            return parsed

        try:
            if args.payload_json == "-" and args.style_json == "-":
                raise ValueError("cannot read both --payload-json and --style-json from stdin")
            payload_obj = _read_bounded_json_object(args.payload_json, "payload JSON")
            style_hints = (
                StyleHints.from_mapping(_read_bounded_json_object(args.style_json, "style JSON"))
                if args.style_json is not None
                else None
            )
            result = render_domain_fragment_payload(
                args.domain,
                payload_obj,
                surface=args.surface,
                style=style_hints,
            )
        except (OSError, UnicodeDecodeError, json.JSONDecodeError, TypeError, ValueError) as error:
            _write_json(
                {
                    "schema": "fullmag.domain-fragment-rejection.v1",
                    "domain": args.domain,
                    "surface": args.surface,
                    "message": str(error),
                }
            )
            return 3
        _write_json(result)
        return 0

    if args.command == "export-dsl-schema":
        from fullmag.runtime.dsl_schema import (
            build_dsl_schema_v1,
            serialize_dsl_schema_v1,
            write_dsl_schema_v1_snapshot,
        )

        if args.out:
            out_path, schema = write_dsl_schema_v1_snapshot(Path(args.out))
            _write_json(
                {
                    "schema_version": schema["schema_version"],
                    "schema_sha256": schema["schema_sha256"],
                    "out": str(out_path.resolve()),
                }
            )
            return 0
        sys.stdout.write(serialize_dsl_schema_v1(build_dsl_schema_v1()))
        return 0

    if args.command in {"export-scene-ir", "export-scene-config"}:
        emit_progress("Lowering SceneDocument through the canonical Python DSL")
        scene_document = json.loads(Path(args.scene_json).read_text(encoding="utf-8"))
        source_preparation_assets = _read_source_preparation_assets(args.source_preparation_assets_json)
        source_preparation_kwargs = (
            {"source_preparation_assets": source_preparation_assets}
            if source_preparation_assets is not None
            else {}
        )
        if args.command == "export-scene-config":
            accepted_preparation = None
            if args.accepted_preparation_json:
                with Path(args.accepted_preparation_json).open("rb") as handoff:
                    payload = handoff.read(8 * 1024 * 1024 + 1)
                if len(payload) > 8 * 1024 * 1024:
                    raise ValueError("bound preparation handoff exceeds 8 MiB")
                accepted_preparation = json.loads(payload)
            execution_config = scene_document_to_execution_config(
                scene_document,
                requested_backend=args.backend,
                requested_device=args.device,
                requested_precision=args.precision,
                requested_mode=args.mode,
                source_root=args.asset_root,
                materialize_geometry_assets=args.materialize_geometry_assets,
                _accepted_preparation=accepted_preparation,
                **source_preparation_kwargs,
            )
            _write_json(execution_config)
            emit_progress("SceneDocument execution config export completed")
        else:
            problem_ir = scene_document_to_problem_ir(
                scene_document,
                requested_backend=args.backend,
                requested_device=args.device,
                requested_precision=args.precision,
                requested_mode=args.mode,
                source_root=args.asset_root,
                **source_preparation_kwargs,
            )
            _write_json(problem_ir)
            emit_progress("SceneDocument ProblemIR export completed")
        return 0

    if args.command in {"export-ir", "export-run-config"}:
        emit_progress(f"Loading Python script {Path(args.script).name}")
        loaded = _load_script(
            args,
            lightweight_assets=getattr(args, "skip_geometry_assets", False),
        )
        if args.command == "export-run-config" and args.runtime_flags_only:
            # Startup needs authoring flags, before any solver-specific IR or
            # geometry realization. A pipeline base is not an executed stage.
            runtime_metadata = getattr(loaded.pipeline_base_problem(), "runtime_metadata", None)
            workspace_metadata = getattr(getattr(loaded, "workspace_problem", None), "runtime_metadata", None)
            # Workspace capture forces interactive=True for incomplete models,
            # so its synthetic interactive flag must not override the authored
            # stage snapshot. wait_for_solve can be declared after that stage.
            if isinstance(runtime_metadata, dict) and isinstance(workspace_metadata, dict) and "wait_for_solve" in workspace_metadata:
                runtime_metadata = {**runtime_metadata, "wait_for_solve": workspace_metadata["wait_for_solve"]}
            runtime_flags = {
                key: runtime_metadata[key]
                for key in ("interactive_session_requested", "wait_for_solve")
                if key in runtime_metadata
            } if isinstance(runtime_metadata, dict) else runtime_metadata
            _write_json({"ir": {"problem_meta": {"runtime_metadata": runtime_flags}}})
            emit_progress("Runtime flags exported")
            return 0
        runtime_device_override = getattr(args, "runtime_device", None)
        if loaded.has_declared_execution_profile():
            # A global FEM-first/FDM-first device hint can contradict a
            # different per-stage profile. Those requests are materialized
            # by the Rust resolver from each stage's backend-specific env.
            runtime_device_override = None
        asset_cache = loaded.problem.geometry_asset_cache
        requested_backend = BackendTarget(args.backend) if args.backend is not None else None
        execution_mode = ExecutionMode(args.mode) if args.mode is not None else None
        execution_precision = (
            ExecutionPrecision(args.precision) if args.precision is not None else None
        )
        emit_progress("Building ProblemIR and realizing geometry assets")
        ir = loaded.to_ir(
            requested_backend=requested_backend,
            execution_mode=execution_mode,
            execution_precision=execution_precision,
            asset_cache=asset_cache,
            include_geometry_assets=not getattr(args, "skip_geometry_assets", False),
            runtime_device_override=runtime_device_override,
            _copy_cached_geometry_assets=False,
        )
        _write_executed_problem_ir_identity(_benchmark_problem_ir_identity(ir))
        if args.command == "export-ir":
            _write_json(ir)
            return 0
        _write_json(
            export_run_config(
                loaded,
                ir,
                options=RunConfigExportOptions(
                    requested_backend=requested_backend,
                    execution_mode=execution_mode,
                    execution_precision=execution_precision,
                    runtime_device_override=runtime_device_override,
                    include_geometry_assets=not getattr(args, "skip_geometry_assets", False),
                    source_root=loaded.source_path.parent,
                    source_stem=loaded.source_path.stem,
                ),
            )
        )
        emit_progress("Run configuration exported")
        return 0

    if args.command == "rewrite-script":
        emit_progress(f"Loading Python script {Path(args.script).name}")
        loaded = _load_script(args, lightweight_assets=True)
        overrides = None
        if args.overrides_json:
            overrides = json.loads(Path(args.overrides_json).read_text(encoding="utf-8"))
        emit_progress("Rendering canonical Python from model builder")
        print(
            json.dumps(
                rewrite_loaded_problem_script(
                    loaded,
                    overrides=overrides,
                    write=bool(args.write),
                    output_path=Path(args.output) if args.output else None,
                )
            )
        )
        emit_progress("Canonical script rewrite completed")
        return 0

    if args.command == "export-builder-draft":
        emit_progress(f"Loading Python script {Path(args.script).name}")
        loaded = _load_script(args, lightweight_assets=True)
        print(json.dumps(export_builder_draft(loaded)))
        emit_progress("Builder draft exported")
        return 0

    if args.command == "export-scene-document":
        emit_progress(f"Loading Python script {Path(args.script).name}")
        source_snapshot = getattr(args, "source_snapshot", None)
        source_bytes = _read_source_snapshot(source_snapshot)
        with_provenance = bool(getattr(args, "with_provenance", False))
        excluded_dependency_paths = (source_snapshot,) if source_snapshot else ()
        try:
            loaded = load_problem_from_script(
                Path(args.script),
                lightweight_assets=True,
                source_bytes=source_bytes,
                material_catalog=getattr(args, "material_catalog", None),
                material_catalog_unavailable=getattr(args, "material_catalog_unavailable", False),
                capture_provenance=with_provenance,
                excluded_dependency_paths=excluded_dependency_paths,
            )
        except Exception as error:
            # The script itself failed for these exact bytes; the caller has
            # changed nothing yet.  The snapshot read above and the export
            # below retain their own error classification.
            raise ScriptLoadRejected(error, Path(args.script)) from error
        try:
            draft = export_builder_draft(loaded)
        except PinnedFemMeshSourceOutsideRoot as error:
            raise ScriptLoadRejected(error, Path(args.script)) from error
        scene_payload = build_scene_document_from_builder(draft)
        if with_provenance:
            scene_payload = dict(scene_payload)
            scene_payload["provenance_trace"] = [
                record.to_dict() for record in getattr(loaded, "provenance_trace", ())
            ]
            scene_payload["runtime_dependencies"] = list(
                getattr(loaded, "runtime_dependencies", ())
            )
        print(json.dumps(scene_payload))
        emit_progress("Scene document exported")
        return 0

    if args.command == "rewrite-scene-document":
        emit_progress(f"Loading Python script {Path(args.script).name}")
        loaded = _load_script(args, lightweight_assets=True)
        scene_document = json.loads(Path(args.scene_json).read_text(encoding="utf-8"))
        source_root = Path(args.script).resolve().parent
        _ = build_builder_from_scene_document(scene_document, source_root=source_root)
        emit_progress("Rendering canonical Python from SceneDocument")
        print(
            json.dumps(
                rewrite_loaded_problem_script(
                    loaded,
                    overrides=builder_overrides_from_scene_document(
                        scene_document, source_root=source_root
                    ),
                    write=bool(args.write),
                )
            )
        )
        emit_progress("SceneDocument rewrite completed")
        return 0

    if args.command == "render-scene-document":
        scene_document = json.loads(Path(args.scene_json).read_text(encoding="utf-8"))
        emit_progress("Rendering canonical Python from SceneDocument")
        output_path = Path(args.output)
        try:
            source = render_scene_document_as_script(scene_document,
                source_preparation_assets=_read_source_preparation_assets(args.source_preparation_assets_json))
        except IncompletePhysicsError:
            if not args.allow_incomplete:
                raise
            print(
                json.dumps(
                    {
                        "script_path": str(output_path.resolve()),
                        "source_kind": "scene_document",
                        "entrypoint_kind": "flat_workspace",
                        "written": False,
                        "bytes_written": 0,
                    }
                )
            )
            emit_progress("SceneDocument physics is incomplete; no script written")
            return 0
        output_path.parent.mkdir(parents=True, exist_ok=True)
        temporary_path = output_path.with_name(
            f".{output_path.name}.{os.getpid()}.tmp"
        )
        source_bytes = source.encode("utf-8")
        temporary_path.write_bytes(source_bytes)
        os.replace(temporary_path, output_path)
        print(
            json.dumps(
                {
                    "script_path": str(output_path.resolve()),
                    "source_kind": "scene_document",
                    "entrypoint_kind": "flat_workspace",
                    "written": True,
                    "bytes_written": len(source_bytes),
                }
            )
        )
        emit_progress("SceneDocument script rendered")
        return 0

    if args.command == "read-magnetization-state":
        from fullmag.init import load_magnetization

        state = load_magnetization(
            args.path,
            format=args.format,
            dataset=args.dataset,
            sample=args.sample,
        )
        print(
            json.dumps(
                {
                    "path": str(Path(args.path).resolve()),
                    "format": state.source_format or args.format,
                    "dataset": state.dataset,
                    "sample_index": state.sample_index,
                    "vector_count": len(state.values),
                    "values": [list(vector) for vector in state.values],
                }
            )
        )
        return 0

    if args.command == "convert-magnetization-state":
        from fullmag.init import convert_magnetization_state, load_magnetization

        output_path = convert_magnetization_state(
            args.input_path,
            args.output_path,
            input_format=args.input_format,
            output_format=args.output_format,
            input_dataset=args.input_dataset,
            output_dataset=args.output_dataset,
            sample=args.sample,
        )
        state = load_magnetization(
            output_path,
            format=args.output_format,
            dataset=args.output_dataset if args.output_format in {"zarr", "h5"} else None,
            sample=-1,
        )
        print(
            json.dumps(
                {
                    "output_path": str(Path(output_path).resolve()),
                    "format": state.source_format or args.output_format,
                    "dataset": state.dataset,
                    "vector_count": len(state.values),
                }
            )
        )
        return 0

    if args.command == "write-magnetization-state-f64le":
        from fullmag.init.state_io import save_magnetization_from_f64le_stream

        output_path = save_magnetization_from_f64le_stream(
            args.output_path,
            sys.stdin.buffer,
            vector_count=args.vector_count,
            format=args.output_format,
            dataset=args.output_dataset,
        )
        print(
            json.dumps(
                {
                    "output_path": str(Path(output_path).resolve()),
                    "format": args.output_format,
                    "dataset": args.output_dataset,
                    "vector_count": args.vector_count,
                }
            )
        )
        return 0

    parser.error(f"Unsupported helper command: {args.command}")
    return 2


def _run_cli(argv: Sequence[str] | None = None) -> int:
    arguments = list(sys.argv[1:] if argv is None else argv)
    try:
        return main(arguments)
    except ScriptLoadRejected as rejection:
        traceback.print_exception(
            type(rejection.cause), rejection.cause, rejection.cause.__traceback__
        )
        # The envelope is the last stdout line, after anything the script printed.
        print()
        print(json.dumps(rejection.envelope()))
        return 2
    except IncompletePhysicsError:
        if arguments[:1] != ["render-scene-document"]:
            raise
        # This typed refusal occurs before the renderer publishes any source.
        # Other helper failures retain their original unknown outcome.
        print(json.dumps({
            "schema": "fullmag.scene-render-rejection.v1",
            "code": "incomplete_physics",
        }))
        return 2


if __name__ == "__main__":  # pragma: no cover
    raise SystemExit(_run_cli())
