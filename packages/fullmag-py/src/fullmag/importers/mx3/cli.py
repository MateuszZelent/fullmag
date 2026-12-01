"""CLI for translating MuMax3 (.mx3) scripts and auditing API symbol coverage."""

from __future__ import annotations

import argparse
from collections import Counter
import json
from pathlib import Path
import re
import subprocess
import sys
from typing import Sequence

from . import translate_mx3_file
from .registry import API_REGISTRY, METHOD_REGISTRY, list_symbols

_GO_DECL_RE = re.compile(
    r"""
    (?:
        Decl(?:Func|Var|LValue|ROnly|Const|TVar)
        | New(?:ScalarParam|VectorParam|Excitation|ScalarExcitation|ScalarField|VectorField|ScalarValue|VectorValue)
        | w\.(?:Func|declare)
    )\(\s*"([^"]+)"\s*[,\)]
    """,
    re.VERBOSE,
)

_GO_MESH_COMPAT_RE = re.compile(
    r'DeclLValue\(\s*"(N|d|T|PBC)"\s*\+\s*suffix\b'
)


def _scan_go_sources_text(file_texts: list[tuple[str, str]]) -> set[str]:
    found: set[str] = set()
    has_source_directive = False
    for name, txt in file_texts:
        for match in _GO_DECL_RE.finditer(txt):
            sym = match.group(1)
            # Skip internal Go helper parameters such as _zero and _zeroMel
            if not sym.startswith("_"):
                found.add(sym)
        if name.endswith("mesh_compat.go"):
            for m in _GO_MESH_COMPAT_RE.finditer(txt):
                prefix = m.group(1)
                for suffix in ("x", "y", "z"):
                    found.add(f"{prefix}{suffix}")
        if name.endswith("call.go") and 'fname == "source"' in txt:
            has_source_directive = True
    if has_source_directive:
        found.add("source")
    return found


def _scan_mumax_repo(mumax_root: Path) -> dict[str, object]:
    head_files: list[tuple[str, str]] = []
    for sub in ("script", "engine"):
        sub_dir = mumax_root / sub
        if sub_dir.is_dir():
            for go_file in sorted(sub_dir.glob("*.go")):
                if go_file.name.endswith("_test.go"):
                    continue
                head_files.append((f"{sub}/{go_file.name}", go_file.read_text(encoding="utf-8", errors="replace")))

    head_symbols = _scan_go_sources_text(head_files)
    registry_keys = set(API_REGISTRY.keys())
    head_keys = {s if s == "source" else s.lower() for s in head_symbols}
    head_missing = sorted(head_keys - registry_keys)

    fork_symbols: set[str] = set()
    fork_missing: list[str] = []
    fork_checked = False
    try:
        ls_proc = subprocess.run(
            ["git", "-C", str(mumax_root), "ls-tree", "-r", "--name-only", "origin/master", "script", "engine"],
            capture_output=True,
            text=True,
            check=False,
            timeout=10,
        )
        if ls_proc.returncode == 0 and ls_proc.stdout.strip():
            fork_files: list[tuple[str, str]] = []
            go_paths = [
                p.strip()
                for p in ls_proc.stdout.splitlines()
                if p.strip().endswith(".go") and not p.strip().endswith("_test.go")
            ]
            # Batch read via git show for speed
            for gpath in go_paths:
                show_proc = subprocess.run(
                    ["git", "-C", str(mumax_root), "show", f"origin/master:{gpath}"],
                    capture_output=True,
                    text=True,
                    check=False,
                    timeout=10,
                )
                if show_proc.returncode == 0:
                    fork_files.append((gpath, show_proc.stdout))
            fork_symbols = _scan_go_sources_text(fork_files)
            fork_keys = {s if s == "source" else s.lower() for s in fork_symbols}
            fork_missing = sorted(fork_keys - registry_keys)
            fork_checked = True
    except (OSError, subprocess.SubprocessError):
        fork_checked = False

    return {
        "mumax_root": str(mumax_root),
        "head_symbol_count": len(head_symbols),
        "head_missing_from_registry": head_missing,
        "fork_checked": fork_checked,
        "fork_symbol_count": len(fork_symbols) if fork_checked else None,
        "fork_missing_from_registry": fork_missing if fork_checked else [],
    }


def _cmd_translate(args: argparse.Namespace) -> int:
    result = translate_mx3_file(
        args.file,
        study_name=args.study_name,
        include_fork_symbols=not bool(args.strict_upstream),
    )
    if args.output:
        out_path = Path(args.output)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(result.script, encoding="utf-8")
    if args.json:
        print(result.to_json())
    elif not args.output:
        sys.stdout.write(result.script)
    else:
        print(
            f"Translated {args.file} -> {args.output} "
            f"(ast_valid={result.ast_valid}, runnable={result.runnable}, "
            f"unsupported={len(result.unsupported)})"
        )
    return 0


def _cmd_batch(args: argparse.Namespace) -> int:
    files: list[Path] = []
    for raw in args.paths:
        p = Path(raw)
        if p.is_dir():
            files.extend(sorted(p.glob(args.glob)))
        elif p.exists():
            files.append(p)
        else:
            print(f"Path not found: {raw}", file=sys.stderr)
            return 2

    records: list[dict[str, object]] = []
    failed = 0
    for fpath in files:
        try:
            res = translate_mx3_file(fpath)
            ast_ok = res.ast_valid
            if args.verify_ast and not ast_ok:
                failed += 1
            records.append(
                {
                    "file": str(fpath),
                    "parse_ok": True,
                    "interpret_ok": True,
                    "ast_valid": ast_ok,
                    "runnable": res.runnable,
                    "unknown_symbols": res.unknown_symbols,
                    "unsupported_count": len(res.unsupported),
                    "harness_count": len(res.harness),
                    "blockers": res.blockers,
                }
            )
        except Exception as exc:
            failed += 1
            records.append(
                {
                    "file": str(fpath),
                    "parse_ok": False,
                    "interpret_ok": False,
                    "ast_valid": False,
                    "runnable": False,
                    "error": f"{type(exc).__name__}: {exc}",
                }
            )

    summary = {
        "total": len(records),
        "ast_valid": sum(1 for r in records if r.get("ast_valid")),
        "runnable": sum(1 for r in records if r.get("runnable")),
        "failed": failed,
        "results": records,
    }
    if args.json:
        print(json.dumps(summary, indent=2))
    else:
        print(
            f"Batch translated {summary['total']} file(s): "
            f"ast_valid={summary['ast_valid']}/{summary['total']}, "
            f"runnable={summary['runnable']}/{summary['total']}, "
            f"failed={failed}"
        )
    return 0 if failed == 0 else 1


def _cmd_api_coverage(args: argparse.Namespace) -> int:
    all_specs = list(API_REGISTRY.values())
    by_origin = Counter(s.origin for s in all_specs)
    by_status = Counter(s.mapping_status for s in all_specs)
    by_category = Counter(s.category for s in all_specs)

    payload: dict[str, object] = {
        "registry_total": len(all_specs),
        "upstream_3_12": by_origin.get("upstream_3_12", 0),
        "fork_origin_master": by_origin.get("fork_origin_master", 0),
        "exposed_types": len(METHOD_REGISTRY),
        "by_mapping_status": dict(sorted(by_status.items())),
        "by_category": dict(sorted(by_category.items())),
    }
    if args.mumax_root:
        payload["source_scan"] = _scan_mumax_repo(Path(args.mumax_root))

    if args.json:
        print(json.dumps(payload, indent=2))
    else:
        print(
            f"API_REGISTRY coverage: {payload['registry_total']} symbols "
            f"({payload['upstream_3_12']} upstream_3_12 + {payload['fork_origin_master']} fork_origin_master), "
            f"{payload['exposed_types']} exposed types"
        )
        print(f"By status: {dict(sorted(by_status.items()))}")
        if "source_scan" in payload:
            scan = payload["source_scan"]
            assert isinstance(scan, dict)
            print(
                f"Go source scan ({scan['mumax_root']}): "
                f"HEAD={scan['head_symbol_count']} (missing={len(scan['head_missing_from_registry'])}), "
                f"origin/master={scan['fork_symbol_count']} (missing={len(scan['fork_missing_from_registry'])})"
            )
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="fullmag-mx3",
        description="Translate MuMax3 (.mx3) scripts into canonical Fullmag Python DSL.",
    )
    subparsers = parser.add_subparsers(dest="command", required=True)

    p_tr = subparsers.add_parser("translate", help="Translate a single .mx3 file.")
    p_tr.add_argument("file", help="Input .mx3 script path.")
    p_tr.add_argument("--output", "-o", help="Write translated Python script to path.")
    p_tr.add_argument("--json", action="store_true", help="Print full JSON report.")
    p_tr.add_argument("--study-name", default=None, help="Study name in generated script.")
    p_tr.add_argument(
        "--strict-upstream",
        action="store_true",
        help="Treat MateuszZelent fork additions as unknown symbols.",
    )

    p_batch = subparsers.add_parser("batch", help="Batch-translate .mx3 files or directories.")
    p_batch.add_argument("paths", nargs="+", help="Files or directories to scan.")
    p_batch.add_argument("--glob", default="*.mx3", help="Glob pattern inside directories.")
    p_batch.add_argument("--json", action="store_true", help="Print full JSON summary.")
    p_batch.add_argument("--verify-ast", action="store_true", help="Fail if any output is not AST-valid.")

    p_cov = subparsers.add_parser("api-coverage", help="Report MuMax3 API symbol coverage.")
    p_cov.add_argument("--mumax-root", help="Optional path to external_solvers/3 checkout.")
    p_cov.add_argument("--json", action="store_true", help="Print JSON report.")

    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(list(argv) if argv is not None else None)
    if args.command == "translate":
        return _cmd_translate(args)
    if args.command == "batch":
        return _cmd_batch(args)
    if args.command == "api-coverage":
        return _cmd_api_coverage(args)
    parser.error(f"Unknown command: {args.command}")
    return 2


__all__ = ["build_parser", "main"]
