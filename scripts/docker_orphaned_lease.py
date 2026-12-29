"""Report a stale ``/control/active`` lease and release it once it is orphaned.

``operation_script`` in ``docker_build_control`` is the only normal writer that
removes the marker. Docker restarts and removed containers can leave a marker
that no helper owns. This module names that marker early, and offers one
preview-first repair for the case where the helper and the service pair are
both gone. The repair removes only the exact marker: the original receipt,
terminal record and build log stay unchanged and keep their unknown outcome.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import json
from pathlib import Path
import re
import shlex
import subprocess
from typing import Any

from docker_build_control import (
    BuildControl, BuildControlError, bounded_capture, canonical, docker_capture,
)

PLAN_SCHEMA = "fullmag.docker-orphaned-lease-release-plan.v1"
RECEIPT_SCHEMA = "fullmag.docker-orphaned-lease-release.v1"
OPERATION_SCHEMA = "fullmag.docker-build-operation.v1"
JOURNAL = "orphaned-lease"
RECORDS = ("receipt.json", "terminal.json", "build.log")
TOKEN = re.compile(r"[0-9a-f]{32}\Z")
SHA = re.compile(r"[0-9a-f]{64}\Z")
PHASE = re.compile(r"[a-z][a-z0-9-]+\Z")
# BuildKit runs in the daemon, so an absent container does not end these builds.
BUILD_PHASES = frozenset(("toolchain", "image-dev", "image-backend"))
# All other work of these phases runs in containers of the group. Activation
# may have an accepted run and cache-retirement a partial deletion; both keep
# their own recovery and are never released here.
RELEASABLE_PHASES = BUILD_PHASES | {"development", "resume", "iteration", "verification"}

_RESUME_ROUTE = "worktree-finish <task> <owner> <purpose> completed {attempt}@<receipt-sha256>"
_LIVE_HELPER_ROUTES = {
    "toolchain": "docker-dev-reconcile-toolchain",
    "iteration": "docker-dev-reconcile-interrupted-idle",
    "activation": "docker-dev-reconcile-activation",
    "cache-retirement": _RESUME_ROUTE,
}
_STOPPED_PAIR_ROUTES = {
    "development": "docker-dev-reconcile-development",
    "resume": "docker-dev-reconcile-resume",
    "iteration": "docker-dev-reconcile-offline",
    "activation": "docker-dev-reconcile-offline",
    "verification": "docker-dev-reconcile-interrupted-verification",
}


class ActiveLeaseError(BuildControlError):
    """Another operation's durable marker blocks this control volume."""


def _sha(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


def _require(condition: object, message: str) -> None:
    if not condition:
        raise BuildControlError(message)


def _record_scan_script(token: str, root: str = "/control") -> str:
    """Print ``phase record sha256|-`` for each attempt directory of one token."""
    _require(TOKEN.fullmatch(token), "Invalid operation token")
    base = shlex.quote(root)
    return f'''for directory in {base}/*/attempts/{token}; do
    if test ! -e "$directory" && test ! -L "$directory"; then continue; fi
    test -d "$directory"; test "$(readlink -f -- "$directory")" = "$directory"
    phase="${{directory#{base}/}}"; phase="${{phase%%/*}}"
    for name in {" ".join(RECORDS)}; do
        file="$directory/$name"
        if test -e "$file" || test -L "$file"; then
            test ! -L "$file"; test -f "$file"; test "$(stat -c %h -- "$file")" = 1
            printf '%s %s %s\\n' "$phase" "$name" "$(sha256sum -- "$file" | cut -d' ' -f1)"
        else
            printf '%s %s -\\n' "$phase" "$name"
        fi
    done
done'''


def _parse_scan(raw: bytes) -> dict[str, dict[str, str | None]]:
    phases: dict[str, dict[str, str | None]] = {}
    for line in raw.decode("utf-8", "strict").splitlines():
        fields = line.split(" ")
        _require(len(fields) == 3 and PHASE.fullmatch(fields[0]) and fields[1] in RECORDS
                 and (fields[2] == "-" or SHA.fullmatch(fields[2])),
                 "Control attempt inventory is malformed")
        phases.setdefault(fields[0], {})[fields[1]] = None if fields[2] == "-" else fields[2]
    return phases


def read_active_lease(control) -> dict[str, Any] | None:
    """Read the marker and its attempt records through read-only mounts."""
    from docker_volume_offline_reconcile import _control_json, _control_raw, _read_only_control_args

    raw = _control_raw(control, "active", optional=True)
    if raw is None:
        return None
    lease: dict[str, Any] = {"attempt": None, "phase": None, "active_sha256": _sha(raw),
                             "records": {}, "receipt": None}
    token = raw[:-1].decode("ascii", "replace")
    if raw[-1:] != b"\n" or TOKEN.fullmatch(token) is None:
        return lease
    lease["attempt"] = token
    scanned = bounded_capture(_read_only_control_args(control, _record_scan_script(token)),
                              data=b"", timeout=90)
    _require(scanned.returncode == 0, "Cannot authenticate the attempt records of the active marker "
             + token + ": " + scanned.stderr.decode("utf-8", "replace")[-512:])
    phases = _parse_scan(scanned.stdout)
    if len(phases) != 1:
        return lease
    (phase, records), = phases.items()
    lease.update(phase=phase, records=records)
    if records["receipt.json"] is not None:
        receipt, receipt_raw = _control_json(control, f"{phase}/attempts/{token}/receipt.json")
        _require(_sha(receipt_raw) == records["receipt.json"],
                 "Operation receipt changed while the active marker was inspected")
        lease["receipt"] = receipt
    return lease


def _volume_consumers(control) -> dict[str, str]:
    """Return every container, stopped ones included, of the volume or the group."""
    found: dict[str, str] = {}
    for selector in ("volume=" + control.volume,
                     "label=com.docker.compose.project=" + control.project):
        listed = docker_capture("ps", "--all", "--no-trunc", "--filter", selector,
                                "--format", "{{.ID}}\t{{.Names}}", timeout=60).stdout
        for line in listed.decode("utf-8", "strict").splitlines():
            identifier, separator, name = line.partition("\t")
            _require(separator and SHA.fullmatch(identifier) and name,
                     "Control-volume consumer inventory is malformed")
            found[identifier] = name
    return found


def _helper_absence(attempt: str) -> str | None:
    from docker_volume_activation_reconcile import _probe_helper_absence
    return _probe_helper_absence("fullmag-control-" + attempt)


def _route(control, lease: dict[str, Any]) -> str:
    """Choose the one supported next step for the observed containers."""
    attempt, phase = lease["attempt"], lease["phase"]
    if attempt is None:
        return "The marker is not one exact operation token. No repair supports it; keep the volume."
    if _helper_absence(attempt) is None:
        route = _LIVE_HELPER_ROUTES.get(phase)
        text = (f"Its helper fullmag-control-{attempt} still exists, so the operation may still be running. "
                "Let it finish; never stop the helper through Docker.")
        if route is None:
            return text + (" If its client is gone, choose the recovery for its receipt in "
                           "docs/guides/docker-volume-development.md.")
        return text + f" If its client is gone, the matching repair is: just {route.format(attempt=attempt)}"
    release = "just docker-dev-reconcile-orphaned-lease " + shlex.join(
        [str(control.identity["source_root"]), attempt])
    consumers = sorted(_volume_consumers(control).values())
    if consumers:
        names = ", ".join(consumers)
        route = _STOPPED_PAIR_ROUTES.get(phase)
        if route is not None:
            return f"Its helper is gone; containers remain ({names}). Keep them and use: just {route}"
        if phase in RELEASABLE_PHASES:
            return (f"Its helper is gone; containers remain ({names}). No repair uses them for this phase. "
                    "When you are closing this worktree, stop and remove exactly these containers "
                    f"without --force, then preview: {release}")
    elif phase in RELEASABLE_PHASES:
        return f"Its helper and all group containers are gone. Preview the repair with: {release}"
    if phase == "cache-retirement":
        return ("Its helper is gone. Retry with: just " + _RESUME_ROUTE.format(attempt=attempt)
                + "; if that is refused, keep the volume and escalate.")
    return "No supported repair covers this state; keep the volume and escalate."


def active_lease_error(control, *, allowed_attempt: str | None = None) -> ActiveLeaseError | None:
    """Describe an existing marker, or return ``None`` when none blocks."""
    lease = read_active_lease(control)
    if lease is None or (allowed_attempt is not None and lease["attempt"] == allowed_attempt):
        return None
    state = (lease["receipt"] or {}).get("state", "no receipt")
    return ActiveLeaseError(
        f"Control lease marker /control/active exists in {control.volume}: "
        f"attempt {lease['attempt'] or 'unreadable'}, phase {lease['phase'] or 'unknown'}, "
        f"receipt state {state}. {_route(control, lease)}"
    )


def require_no_active_lease(layout, *, helper_image=None, retirement_resume=None) -> None:
    """Fail before a worktree close changes anything; the caller proved the volume exists."""
    from docker_compose_identity import compose_project_identity
    from docker_worktree_finish import control_helper_image

    identity = compose_project_identity(layout)
    control = BuildControl(identity, control_helper_image(identity, helper_image))
    # A pinned retirement resume reconciles exactly its own interrupted lease.
    allowed = retirement_resume.partition("@")[0] if retirement_resume else None
    error = active_lease_error(control, allowed_attempt=allowed)
    if error is not None:
        raise error


def _assert_no_running_build() -> None:
    observed = docker_capture("buildx", "history", "ls", "--filter", "status=running",
                              "--no-trunc", "--format", "json", timeout=60, allow_failure=True)
    _require(observed.returncode == 0,
             "Cannot prove that no BuildKit build is running; the marker is retained")
    _require(not observed.stdout.strip(),
             "A BuildKit build is running and may belong to this attempt; retry after it ends")


def _external_proof(control, attempt: str, phase: str, *, allowed_container: str | None = None) -> dict[str, Any]:
    absence = _helper_absence(attempt)
    _require(absence is not None, f"Original helper fullmag-control-{attempt} still exists; the marker is retained")
    consumers = _volume_consumers(control)
    if allowed_container is not None:
        _require(consumers.pop(allowed_container, None) is not None,
                 "The repair helper is not an observed control-volume consumer")
    _require(not consumers, "Containers still use the control volume or group: "
             + ", ".join(sorted(consumers.values())) + "; the marker is retained")
    if phase in BUILD_PHASES:
        _assert_no_running_build()
    engine = docker_capture("info", "--format", "{{.ID}}", timeout=60).stdout.decode("utf-8").strip()
    _require(engine, "Docker engine identity is unavailable")
    return {"engine_id": engine, "helper_absence_sha256": absence}


def build_plan(control, attempt: str) -> dict[str, Any]:
    """Pin one orphaned marker and everything that authorizes its removal."""
    _require(TOKEN.fullmatch(attempt), "The attempt must be 32 lowercase hexadecimal characters")
    lease = read_active_lease(control)
    _require(lease is not None, "There is no active marker to release")
    _require(lease["attempt"] == attempt, "The active marker belongs to a different attempt")
    phase = lease["phase"]
    _require(phase is not None, "The attempt does not have exactly one operation phase; the marker is retained")
    _require(phase in RELEASABLE_PHASES, f"Phase {phase} has no orphaned-lease release; the marker is retained")
    receipt = lease["receipt"]
    if receipt is not None:
        expected = {"schema": OPERATION_SCHEMA, "phase": phase, "attempt": attempt,
                    "compose_project": control.project, "control_volume": control.volume,
                    "helper_container": "fullmag-control-" + attempt}
        if control.namespace:
            expected["control_namespace"] = control.namespace
        _require(all(receipt.get(key) == value for key, value in expected.items()),
                 "Operation receipt does not belong to this marker and group; the marker is retained")
    root = f"{phase}/attempts/{attempt}/"
    return {
        "schema": PLAN_SCHEMA, "attempt": attempt, "phase": phase,
        "receipt_state": None if receipt is None else receipt.get("state"),
        "compose_project": control.project, "control_volume": control.volume,
        "control_namespace": control.namespace, "source_worktree_id": control.identity["worktree_id"],
        "active_sha256": lease["active_sha256"],
        "pins": {root + name: digest for name, digest in lease["records"].items()},
        **_external_proof(control, attempt, phase),
    }


def _release_script(plan: dict[str, Any], *, root: str = "/control", lock: str | None = None) -> str:
    """Remove the pinned marker under operation.lock; safe to repeat after a crash."""
    plan_raw = canonical(plan) + b"\n"
    plan_sha = _sha(canonical(plan))
    attempt = plan["attempt"]
    _require(TOKEN.fullmatch(attempt) and SHA.fullmatch(plan["active_sha256"]), "Invalid release plan")
    receipt_raw = canonical({
        "schema": RECEIPT_SCHEMA, "state": "released", "attempt": attempt, "phase": plan["phase"],
        "plan_sha256": plan_sha, "original_outcome": "unknown-retained", "removed": "active",
    }) + b"\n"
    q = shlex.quote
    active, journal = q(root + "/active"), f"{root}/{JOURNAL}/{attempt}/{plan_sha}"
    lock = q(lock or root + "/operation.lock")
    pins = []
    for relative, digest in sorted(plan["pins"].items()):
        path = q(root + "/" + relative)
        if digest is None:
            pins.append(f"    test ! -L {path}; test ! -e {path}")
        else:
            _require(SHA.fullmatch(digest), "Invalid release pin")
            pins.append(f"    matches {path} {digest}")
    publish_plan = f"publish {q(journal + '/plan.json')} {base64.b64encode(plan_raw).decode()} {_sha(plan_raw)}"
    publish_receipt = f"publish {q(journal + '/receipt.json')} {base64.b64encode(receipt_raw).decode()} {_sha(receipt_raw)}"
    # The namespace alias of operation.lock is a hard link, so its link count is not checked.
    return f'''set -euo pipefail
umask 027
matches() {{
    test ! -L "$1"; test -f "$1"; test "$(stat -c %h -- "$1")" = 1
    test "$(sha256sum -- "$1" | cut -d' ' -f1)" = "$2"
}}
verify_pins() {{
{chr(10).join(pins)}
}}
publish() {{
    local parent="${{1%/*}}" temporary
    if test -e "$1" || test -L "$1"; then matches "$1" "$3"; return; fi
    temporary="$(mktemp "$parent/.publish.XXXXXXXX")"
    printf '%s' "$2" | base64 -d > "$temporary"
    matches "$temporary" "$3"
    sync "$temporary"; mv -T -- "$temporary" "$1"; sync "$parent"
}}
test ! -L {lock}; test -f {lock}
exec 9<{lock}
flock -n 9 || {{ echo LOCK-BUSY; exit 74; }}
test "$(stat -Lc %d:%i /proc/self/fd/9)" = "$(stat -Lc %d:%i {lock})"
verify_pins
if test -e {active} || test -L {active}; then
    matches {active} {plan["active_sha256"]}
else
    matches {q(journal + "/plan.json")} {_sha(plan_raw)}
fi
echo LOCKED
IFS= read -r command || exit 71
test "$command" = COMMIT
verify_pins
if test -e {active} || test -L {active}; then
    matches {active} {plan["active_sha256"]}
    mkdir -p {q(journal)}
    test "$(readlink -f -- {q(journal)})" = {q(journal)}
    {publish_plan}
    matches {active} {plan["active_sha256"]}
    rm -- {active}
    sync {q(root)}
fi
{publish_receipt}
verify_pins
echo RELEASED'''


def _published_plan(control, attempt: str, plan_sha: str) -> dict[str, Any] | None:
    """Return the plan of an earlier apply that already removed this marker."""
    from docker_volume_offline_reconcile import _control_json, _control_raw

    if _control_raw(control, "active", optional=True) is not None:
        return None
    plan, _ = _control_json(control, f"{JOURNAL}/{attempt}/{plan_sha}/plan.json", optional=True)
    if plan is not None:
        _require(_sha(canonical(plan)) == plan_sha and plan.get("attempt") == attempt
                 and plan.get("control_volume") == control.volume,
                 "The recorded release plan differs from the reviewed plan")
    return plan


def release(control, attempt: str, expected_plan_sha256: str) -> dict[str, Any]:
    _require(TOKEN.fullmatch(attempt), "The attempt must be 32 lowercase hexadecimal characters")
    _require(isinstance(expected_plan_sha256, str) and SHA.fullmatch(expected_plan_sha256),
             "Apply requires the exact plan SHA-256 from the preview")
    plan = _published_plan(control, attempt, expected_plan_sha256) or build_plan(control, attempt)
    _require(_sha(canonical(plan)) == expected_plan_sha256,
             "The observed state differs from the reviewed plan; run the preview again")
    script = _release_script(plan, lock="/registry/operation.lock" if control.namespace else None)
    name = "fullmag-orphaned-lease-" + attempt
    helper = subprocess.Popen(control.helper_args(script, name=name), stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        line = control._line(helper)
        _require(line == "LOCKED", "The operation lock or a pinned record is not free and unchanged: " + line)
        rows = json.loads(docker_capture("inspect", name, timeout=60).stdout)
        _require(isinstance(rows, list) and len(rows) == 1 and SHA.fullmatch(rows[0].get("Id", "")),
                 "The repair helper identity is ambiguous")
        proof = _external_proof(control, attempt, plan["phase"], allowed_container=rows[0]["Id"])
        _require(all(plan[key] == value for key, value in proof.items()),
                 "Docker state changed after the preview; the marker is retained")
        helper.stdin.write(b"COMMIT\n")
        helper.stdin.flush()
        line = control._line(helper)
        _require(line == "RELEASED", "The release was not confirmed; repeat the same apply: " + line)
    finally:
        # Without COMMIT, end of input makes the helper exit before any write.
        helper.stdin.close()
        code = helper.wait(timeout=60)
        helper.stdout.close()
    _require(code == 0, "The release helper did not finish cleanly; repeat the same apply")
    return {"state": "released", "attempt": attempt, "phase": plan["phase"],
            "plan_sha256": expected_plan_sha256,
            "receipt": "docker-volume://" + control.volume + "/" + control.subpath(
                f"{JOURNAL}/{attempt}/{expected_plan_sha256}/receipt.json")}


def main(argv: list[str] | None = None) -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", type=Path, required=True)
    parser.add_argument("--attempt", required=True)
    parser.add_argument("--helper-image", help="installed sha256 image ID for a checkout without Compose files")
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--expected-plan-sha256")
    args = parser.parse_args(argv)
    if args.apply != (args.expected_plan_sha256 is not None):
        parser.error("--apply and --expected-plan-sha256 are required together")
    from docker_dev import _compose_identity, _select_source
    from docker_worktree_finish import control_helper_image
    try:
        _, layout = _select_source(args.source_root, args.source_root)
        identity = _compose_identity(layout)
        control = BuildControl(identity, control_helper_image(identity, args.helper_image))
        if args.apply:
            result = release(control, args.attempt, args.expected_plan_sha256)
        else:
            plan = build_plan(control, args.attempt)
            result = {"state": "preview", "plan_sha256": _sha(canonical(plan)), "plan": plan}
    except (RuntimeError, ValueError, OSError, subprocess.SubprocessError) as error:
        parser.exit(1, f"orphaned-lease: {error}\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
