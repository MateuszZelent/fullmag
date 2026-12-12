#!/usr/bin/env python3
"""Generate structured `fullmagvalid/ci-report-v1` JSON reports from CI test commands.

Designed to run in GitHub Actions (and locally with Python 3 stdlib only, zero pip deps).
Parses Python `unittest -v` and Node `--test` TAP output into individual test cases,
preserves real commit SHA / run_id / run_attempt / job URL metadata, and optionally
uploads the report to a FullMagValid Hub if FULLMAGVALID_INGEST_URL + token are set.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any


UNITTEST_LINE_RE = re.compile(
    r"^(?P<name>[^\s]+)\s+\((?P<suite>[^)]+)\)\s+\.\.\.\s+(?P<status>ok|FAIL|ERROR|skipped)(?:\s+(?P<msg>.*))?$"
)
NODE_TAP_CASE_RE = re.compile(
    r"^\s*(?P<ok>ok|not ok)\s+\d+\s+-\s+(?P<name>.+?)\s*$"
)


def parse_test_cases(output: str, fallback_suite: str) -> list[dict[str, Any]]:
    cases: list[dict[str, Any]] = []
    seen: set[tuple[str, str]] = set()
    for raw_line in output.splitlines():
        line = raw_line.strip()
        if not line:
            continue
        m_py = UNITTEST_LINE_RE.match(line)
        if m_py:
            raw_status = m_py.group("status")
            status = {
                "ok": "passed",
                "FAIL": "failed",
                "ERROR": "error",
                "skipped": "skipped",
            }[raw_status]
            suite = m_py.group("suite").strip()
            name = m_py.group("name").strip()
            msg = (m_py.group("msg") or "").strip() or None
            key = (suite, name)
            if key not in seen:
                seen.add(key)
                cases.append(
                    {
                        "name": name,
                        "suite_name": suite,
                        "status": status,
                        "duration_ms": None,
                        "message": msg,
                    }
                )
            continue

        m_node = NODE_TAP_CASE_RE.match(raw_line)
        if m_node:
            status = "passed" if m_node.group("ok") == "ok" else "failed"
            name = m_node.group("name").strip()
            key = (fallback_suite, name)
            if key not in seen:
                seen.add(key)
                cases.append(
                    {
                        "name": name,
                        "suite_name": fallback_suite,
                        "status": status,
                        "duration_ms": None,
                        "message": None,
                    }
                )
    return cases


def infer_environment_id(runner_os: str | None) -> str:
    norm = (runner_os or "").strip().lower()
    if "win" in norm:
        return "env-github-windows"
    return "env-github-ubuntu"


def build_report(
    *,
    scenario_id: str,
    commit_sha: str,
    verdict: str,
    cases: list[dict[str, Any]],
    duration_ms: int,
    started_at: str,
    finished_at: str,
    env: dict[str, str],
    job_name: str | None = None,
    summary: str | None = None,
) -> dict[str, Any]:
    repo = env.get("GITHUB_REPOSITORY", "MateuszZelent/fullmag")
    server_url = env.get("GITHUB_SERVER_URL", "https://github.com").rstrip("/")
    run_id = env.get("GITHUB_RUN_ID", f"local-{int(time.time())}")
    run_attempt_raw = env.get("GITHUB_RUN_ATTEMPT", "1")
    try:
        run_attempt = max(1, int(run_attempt_raw))
    except ValueError:
        run_attempt = 1

    ref_name = (
        env.get("GITHUB_HEAD_REF")
        or env.get("GITHUB_REF_NAME")
        or None
    )
    pr_number: int | None = None
    ref_raw = env.get("GITHUB_REF", "")
    pr_match = re.match(r"^refs/pull/(\d+)/", ref_raw)
    if pr_match:
        pr_number = int(pr_match.group(1))
    elif env.get("FULLMAGVALID_PR_NUMBER", "").isdigit():
        pr_number = int(env["FULLMAGVALID_PR_NUMBER"])

    resolved_job_name = job_name or env.get("GITHUB_JOB") or scenario_id
    runner_os = env.get("RUNNER_OS") or ("Windows" if os.name == "nt" else "Linux")
    env_id = infer_environment_id(runner_os)
    job_url = (
        f"{server_url}/{repo}/actions/runs/{run_id}/attempts/{run_attempt}"
        if env.get("GITHUB_RUN_ID")
        else None
    )

    return {
        "schema_version": "fullmagvalid/ci-report-v1",
        "scenario_id": scenario_id,
        "provider": "github_actions" if env.get("GITHUB_ACTIONS") == "true" else "external",
        "repo": repo,
        "workflow": env.get("GITHUB_WORKFLOW") or None,
        "job_name": f"{resolved_job_name} ({runner_os.lower()})",
        "external_run_id": str(run_id),
        "external_run_attempt": run_attempt,
        "external_job_id": env.get("GITHUB_JOB") or None,
        "external_job_url": job_url,
        "external_pr_number": pr_number,
        "ref_name": ref_name,
        "commit_sha": commit_sha.strip().lower(),
        "worktree_state": "clean",
        "environment_id": env_id,
        "profile": "github-windows-latest" if env_id == "env-github-windows" else "github-ubuntu-latest",
        "verdict": verdict,
        "duration_ms": duration_ms,
        "requested_by": env.get("GITHUB_ACTOR") or "github-actions",
        "machine_id": env.get("RUNNER_NAME") or f"gh-{runner_os.lower()}",
        "cases": cases,
        "summary": summary,
        "started_at": started_at,
        "finished_at": finished_at,
    }


def resolve_git_head(cwd: Path) -> str:
    proc = subprocess.run(
        ["git", "rev-parse", "HEAD"],
        cwd=str(cwd),
        capture_output=True,
        text=True,
        check=False,
    )
    sha = proc.stdout.strip().lower()
    if re.fullmatch(r"[0-9a-f]{40}", sha) and sha != "0" * 40:
        return sha
    raise RuntimeError(
        "Unable to resolve a valid 40-char Git HEAD SHA; pass --commit-sha explicitly."
    )


def run_commands_and_collect(
    commands: list[str],
    cwd: Path,
    extra_env: dict[str, str] | None = None,
) -> tuple[int, list[dict[str, Any]], int, str, str]:
    started_at = dt.datetime.now(dt.timezone.utc).isoformat().replace("+00:00", "Z")
    t0 = time.monotonic()
    overall_rc = 0
    all_cases: list[dict[str, Any]] = []

    run_env = dict(os.environ)
    if extra_env:
        run_env.update(extra_env)

    for idx, cmd in enumerate(commands):
        step_t0 = time.monotonic()
        proc = subprocess.run(
            cmd,
            shell=True,
            cwd=str(cwd),
            env=run_env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            check=False,
        )
        step_ms = max(1, int((time.monotonic() - step_t0) * 1000))
        if proc.stdout:
            sys.stdout.write(proc.stdout)
            sys.stdout.flush()
        parsed = parse_test_cases(proc.stdout or "", fallback_suite=f"step_{idx + 1}")
        if parsed:
            all_cases.extend(parsed)
        else:
            all_cases.append(
                {
                    "name": cmd[:120],
                    "suite_name": f"step_{idx + 1}",
                    "status": "passed" if proc.returncode == 0 else "failed",
                    "duration_ms": step_ms,
                    "message": None if proc.returncode == 0 else f"Command exited with code {proc.returncode}",
                }
            )
        if proc.returncode != 0 and overall_rc == 0:
            overall_rc = proc.returncode

    duration_ms = max(1, int((time.monotonic() - t0) * 1000))
    finished_at = dt.datetime.now(dt.timezone.utc).isoformat().replace("+00:00", "Z")
    return overall_rc, all_cases, duration_ms, started_at, finished_at


def _open_url(req: urllib.request.Request, *, timeout: int) -> Any:
    host = (urllib.parse.urlsplit(req.full_url).hostname or "").lower()
    if host in ("127.0.0.1", "localhost", "::1"):
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        return opener.open(req, timeout=timeout)
    return urllib.request.urlopen(req, timeout=timeout)


def maybe_push_report(
    report: dict[str, Any],
    env: dict[str, str],
    *,
    require_ingest: bool = False,
    max_attempts: int = 3,
    retry_delay_s: float = 0.5,
) -> bool:
    must_succeed = require_ingest or env.get("FULLMAGVALID_REQUIRE_INGEST", "").strip().lower() in (
        "1",
        "true",
        "yes",
    )
    ingest_url = env.get("FULLMAGVALID_INGEST_URL", "").strip()
    if not ingest_url:
        hub_url = env.get("FULLMAGVALID_HUB_URL", "").strip().rstrip("/")
        if hub_url:
            ingest_url = f"{hub_url}/api/ingest/runs"
    ingest_token = (
        env.get("FULLMAGVALID_CI_INGEST_TOKEN", "").strip()
        or env.get("FULLMAGVALID_INGEST_TOKEN", "").strip()
    )
    if not ingest_url or not ingest_token:
        if must_succeed:
            sys.stderr.write(
                "[fullmagvalid-report] ERROR: FULLMAGVALID_HUB_URL (or FULLMAGVALID_INGEST_URL) and "
                "FULLMAGVALID_CI_INGEST_TOKEN are required when --require-ingest / FULLMAGVALID_REQUIRE_INGEST=1 is set.\n"
            )
            return False
        return True
    if not (ingest_url.startswith("https://") or ingest_url.startswith("http://")):
        sys.stderr.write(
            "[fullmagvalid-report] Refusing non-HTTP(S) FULLMAGVALID_INGEST_URL.\n"
        )
        return not must_succeed

    payload_bytes = json.dumps(report).encode("utf-8")
    attempts = max(1, int(max_attempts))
    for attempt_idx in range(attempts):
        req = urllib.request.Request(
            ingest_url,
            data=payload_bytes,
            headers={
                "Authorization": f"Bearer {ingest_token}",
                "Content-Type": "application/json",
                "Accept": "application/json",
                "User-Agent": "FullMagValid-CI-Reporter/1.1",
            },
            method="POST",
        )
        try:
            with _open_url(req, timeout=15) as resp:
                sys.stdout.write(
                    f"[fullmagvalid-report] Pushed report to {ingest_url} -> HTTP {resp.status}\n"
                )
                return True
        except urllib.error.HTTPError as http_err:
            transient = http_err.code in (429, 502, 503, 504)
            if transient and attempt_idx + 1 < attempts:
                time.sleep(retry_delay_s * (2**attempt_idx))
                continue
            detail = ""
            try:
                detail = http_err.read().decode("utf-8", errors="replace").strip()[:300]
            except Exception:  # noqa: BLE001
                detail = ""
            level = "ERROR" if must_succeed else "Non-fatal ingest push warning"
            sys.stderr.write(
                f"[fullmagvalid-report] {level}: HTTP {http_err.code} from {ingest_url}"
                + (f" ({detail})\n" if detail else "\n")
            )
            return not must_succeed
        except Exception as exc:  # noqa: BLE001
            if attempt_idx + 1 < attempts:
                time.sleep(retry_delay_s * (2**attempt_idx))
                continue
            level = "ERROR" if must_succeed else "Non-fatal ingest push warning"
            sys.stderr.write(f"[fullmagvalid-report] {level}: {exc}\n")
            return not must_succeed
    return not must_succeed


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Run CI commands and emit fullmagvalid/ci-report-v1 JSON.")
    parser.add_argument("--scenario-id", required=True)
    parser.add_argument("--output", required=True, help="Output JSON report path")
    parser.add_argument("--job-name", default=None)
    parser.add_argument("--commit-sha", default=None)
    parser.add_argument("--source-snapshot-sha256", default=None)
    parser.add_argument(
        "--require-ingest",
        action="store_true",
        help="Fail closed with non-zero exit code if pushing the report to FullMagValid Hub fails.",
    )
    parser.add_argument("--cwd", default=".")
    parser.add_argument("--cmd", action="append", required=True, help="Shell command to run (repeatable)")
    parser.add_argument("--env", action="append", default=[], help="Extra KEY=VALUE env for commands")
    args = parser.parse_args(argv)

    cwd = Path(args.cwd).resolve()
    extra_env: dict[str, str] = {}
    for item in args.env:
        if "=" in item:
            k, v = item.split("=", 1)
            extra_env[k.strip()] = v

    commit_sha = (args.commit_sha or "").strip().lower()
    if not commit_sha:
        commit_sha = resolve_git_head(cwd)
    if not re.fullmatch(r"[0-9a-f]{40}", commit_sha) or commit_sha == "0" * 40:
        raise ValueError(f"Invalid 40-char commit SHA: '{commit_sha}'")
    rc, cases, duration_ms, started_at, finished_at = run_commands_and_collect(
        args.cmd, cwd=cwd, extra_env=extra_env
    )
    verdict = "passed" if rc == 0 else "failed"
    passed_cnt = sum(1 for c in cases if c["status"] == "passed")
    failed_cnt = sum(1 for c in cases if c["status"] in ("failed", "error"))
    report = build_report(
        scenario_id=args.scenario_id,
        commit_sha=commit_sha,
        verdict=verdict,
        cases=cases,
        duration_ms=duration_ms,
        started_at=started_at,
        finished_at=finished_at,
        env=dict(os.environ),
        job_name=args.job_name,
        summary=f"{args.scenario_id}: {passed_cnt} passed, {failed_cnt} failed ({duration_ms} ms)",
    )

    if args.source_snapshot_sha256:
        report["source_snapshot_sha256"] = args.source_snapshot_sha256.strip().lower()

    out_path = Path(args.output)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    pushed_ok = maybe_push_report(report, dict(os.environ), require_ingest=bool(args.require_ingest))
    if rc == 0 and not pushed_ok:
        return 2
    return rc


if __name__ == "__main__":
    raise SystemExit(main())
