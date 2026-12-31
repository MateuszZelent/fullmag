from __future__ import annotations

import argparse
import hashlib
import json
import os
import shlex
import subprocess
import sys
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[1]
MANIFEST_RELATIVE = Path("docs/specs/mtj-authoring-parameter-parity-v1.json")
REPORT_SCHEMA = "fullmag.mtj_authoring_parameter_parity.v1"


def _contains_forbidden_validated(value: object) -> bool:
    if isinstance(value, str):
        return value == "validated"
    if isinstance(value, dict):
        return any(_contains_forbidden_validated(item) for item in value.values())
    if isinstance(value, list):
        return any(_contains_forbidden_validated(item) for item in value)
    return False


def validate_report(report: dict[str, object]) -> None:
    required = {
        "schema_version",
        "status",
        "manifest_path",
        "manifest_sha256",
        "source_commit",
        "layers",
        "unsupported_cases",
        "qualification_boundary",
    }
    missing = required.difference(report)
    if missing:
        raise ValueError(f"report is missing required keys: {sorted(missing)}")
    if report["schema_version"] != REPORT_SCHEMA:
        raise ValueError("unexpected MTJ authoring parity report schema")
    if report["status"] not in {"pass", "fail"}:
        raise ValueError("report status must be pass or fail; validated is not an authoring status")
    if _contains_forbidden_validated(report):
        raise ValueError("MTJ authoring parity report must not claim validated")


def _run(
    label: str,
    command: list[str],
    *,
    cwd: Path = REPO_ROOT,
    env: dict[str, str] | None = None,
) -> dict[str, object]:
    merged_env = dict(os.environ)
    if env is not None:
        merged_env.update(env)
    process = subprocess.run(
        command,
        cwd=cwd,
        env=merged_env,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    output = process.stdout or ""
    return {
        "label": label,
        "status": "pass" if process.returncode == 0 else "fail",
        "exit_code": process.returncode,
        "command": " ".join(shlex.quote(part) for part in command),
        "output_tail": output[-5000:],
    }


def _layer(
    label: str,
    commands: list[tuple[list[str], Path, dict[str, str] | None]],
    *,
    skipped_reason: str | None = None,
    session=None,
) -> dict[str, object]:
    if skipped_reason is not None:
        return {"status": "pass", "skipped": True, "reason": skipped_reason, "checks": []}
    results = []
    for command, cwd, env in commands:
        if session is None:
            results.append(_run(label, command, cwd=cwd, env=env))
            continue
        container, *argv = command
        process = session.execute(container, argv, env=env)
        results.append({
            "label": label,
            "status": "pass" if process.returncode == 0 else "fail",
            "exit_code": process.returncode,
            "command": shlex.join(argv),
            "container_id": container,
            "output_tail": (process.stdout + process.stderr)[-5000:],
        })
    return {
        "status": "pass" if all(result["status"] == "pass" for result in results) else "fail",
        "checks": results,
    }


def run_gate(
    output_path: Path | None,
    *,
    skip_rust: bool = False,
    skip_ui: bool = False,
    allow_ci_cargo: bool = False,
    container_backend: str | None = None,
    container_frontend: str | None = None,
    session=None,
) -> dict[str, object]:
    if session is None and (container_backend or container_frontend):
        if not container_backend or (not skip_ui and not container_frontend):
            raise ValueError("Managed parity requires the backend and each requested frontend service")
        from docker_qualification import capture, qualification
        with qualification(REPO_ROOT, capture(REPO_ROOT), "mtj-parity",
                           container_backend, container_frontend) as selected:
            report = run_gate(None, skip_rust=skip_rust, skip_ui=skip_ui,
                              container_backend=selected.backend, container_frontend=selected.frontend,
                              session=selected)
            selected.finish(0 if report["status"] == "pass" else 1)
        _write_report(output_path, report)
        return report
    if session is not None and (container_backend != session.backend or container_frontend != session.frontend):
        raise ValueError("Parity service IDs differ from the original qualification")
    manifest_path = REPO_ROOT / MANIFEST_RELATIVE
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    manifest_digest = hashlib.sha256(manifest_path.read_bytes()).hexdigest()
    source_commit = subprocess.run(
        ["git", "rev-parse", "HEAD"],
        cwd=REPO_ROOT,
        text=True,
        stdout=subprocess.PIPE,
        check=True,
    ).stdout.strip()
    python_env = {"PYTHONPATH": str(REPO_ROOT / "packages/fullmag-py/src")}

    rust_cmds: list[tuple[list[str], Path, dict[str, str] | None]] = []
    if not skip_rust:
        if container_backend:
            rust_cmds = [
                ([container_backend, "cargo", "test", "--locked", "--lib", "-p", "fullmag-authoring", "mtj"], REPO_ROOT, None),
                ([container_backend, "cargo", "test", "--locked", "--lib", "-p", "fullmag-api", "mtj_authoring"], REPO_ROOT, None),
            ]
        elif allow_ci_cargo and os.environ.get("GITHUB_ACTIONS") == "true":
            rust_cmds = [
                (["cargo", "test", "--locked", "--lib", "-p", "fullmag-authoring", "mtj"], REPO_ROOT, None),
                (["cargo", "test", "--locked", "--lib", "-p", "fullmag-api", "mtj_authoring"], REPO_ROOT, None),
            ]
        else:
            raise ValueError("Refusing to invoke host cargo; pass --container-backend <name> or --skip-rust")

    ui_cmds: list[tuple[list[str], Path, dict[str, str] | None]] = []
    if not skip_ui:
        vitest_args = [
            "pnpm",
            "exec",
            "vitest",
            "run",
            "src/modules/inspector/panels/MtjAuthoringInspectorModel.test.ts",
        ]
        if container_frontend:
            ui_cmds = [
                ([container_frontend, *vitest_args], REPO_ROOT, None),
            ]
        elif os.environ.get("GITHUB_ACTIONS") == "true":
            ui_cmds = [(vitest_args, REPO_ROOT / "apps/control-room", None)]
        else:
            raise ValueError("Refusing to invoke host pnpm; pass --container-frontend and --container-backend or --skip-ui")

    python_cmds = (
        [([container_backend, "python3", "-B", "-m", "unittest", "packages.fullmag-py.tests.test_mtj_authoring_parameter_parity"],
          REPO_ROOT, {"PYTHONPATH": "/opt/fullmag/source/packages/fullmag-py/src"})]
        if container_backend
        else [([sys.executable, "-m", "unittest", "packages.fullmag-py.tests.test_mtj_authoring_parameter_parity"], REPO_ROOT, python_env)]
    )

    layers: dict[str, object] = {
        "manifest": _layer(
            "manifest",
            [([sys.executable, "-m", "unittest", "scripts.test_mtj_authoring_parameter_parity"], REPO_ROOT, python_env)],
        ),
        "python": _layer(
            "python",
            python_cmds,
            session=session,
        ),
        "rust": _layer(
            "rust",
            rust_cmds,
            session=session,
            skipped_reason="skipped by caller (--skip-rust)" if skip_rust else None,
        ),
        "ui": _layer(
            "ui",
            ui_cmds,
            session=session,
            skipped_reason="skipped by caller (--skip-ui)" if skip_ui else None,
        ),
    }

    all_pass = all(isinstance(v, dict) and v.get("status") == "pass" for v in layers.values())
    report: dict[str, object] = {
        "schema_version": REPORT_SCHEMA,
        "status": "pass" if all_pass else "fail",
        "manifest_path": str(MANIFEST_RELATIVE),
        "manifest_sha256": manifest_digest,
        "source_commit": source_commit,
        "layers": layers,
        "unsupported_cases": [
            {
                "id": case.get("id"),
                "request": case.get("request"),
                "error_class": case.get("error_class"),
                "fallback_forbidden": case.get("fallback_forbidden") is True,
            }
            for case in manifest.get("unsupported_cases", [])
        ],
        "qualification_boundary": {
            "authoring_parity": "pass" if all_pass else "fail",
            "physics": "not_qualified",
            "backend_capability_promotion": "forbidden",
            "notes": [
                "This gate checks MTJ authoring, IR/SceneDocument round-trip, and API/UI parity only.",
                "It does not promote physics qualification.",
            ],
        },
    }
    validate_report(report)
    _write_report(output_path, report)
    return report


def _write_report(output_path: Path | None, report: dict) -> None:
    if output_path is not None:
        output_path.parent.mkdir(parents=True, exist_ok=True)
        output_path.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--output",
        type=Path,
        default=Path(".fullmag/reports/mtj-authoring-parameter-parity/report.json"),
    )
    parser.add_argument("--skip-rust", action="store_true")
    parser.add_argument("--skip-ui", action="store_true")
    parser.add_argument("--allow-ci-cargo", action="store_true")
    parser.add_argument("--container-backend", default=None)
    parser.add_argument("--container-frontend", default=None)
    args = parser.parse_args()
    output_path = args.output if args.output.is_absolute() else REPO_ROOT / args.output
    try:
        report = run_gate(
            output_path,
            skip_rust=args.skip_rust,
            skip_ui=args.skip_ui,
            allow_ci_cargo=args.allow_ci_cargo,
            container_backend=args.container_backend,
            container_frontend=args.container_frontend,
        )
    except (OSError, RuntimeError, ValueError, subprocess.CalledProcessError, json.JSONDecodeError) as error:
        print(f"mtj authoring parity gate failed: {error}", file=sys.stderr)
        return 1
    print(f"mtj authoring parity: {report['status']}")
    print(f"report: {output_path}")
    return 0 if report["status"] == "pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
