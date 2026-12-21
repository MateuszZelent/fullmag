"""Runtime command submission targets and completion handles (spec §4.4)."""
from __future__ import annotations

import time
import uuid
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any, Callable, Mapping, Optional
from urllib.parse import parse_qs

from .errors import CommandFailedError, CommandTimeoutError, FullmagConnectionError

if TYPE_CHECKING:
    from .client import Client

__all__ = ["CommandHandle", "Target", "new_intent_id"]

TERMINAL_STATUSES = frozenset({"completed", "rejected", "failed"})
SUCCESSFUL_COMPLETIONS = frozenset({"succeeded", "completed"})
_POLL_INITIAL_S = 0.05
_POLL_MAX_S = 1.0
# Recovery opens the accepted study and its run catalog. Keep it off the fast
# path, including when WebSocket invalidations wake the command waiter early.
_RECOVERY_INITIAL_S = 1.0
_RECOVERY_INTERVAL_S = 10.0
_COMPUTE_KINDS = frozenset({"solve", "run", "relax"})


def new_intent_id() -> str:
    """Return a fresh ``client_intent_id`` that makes resubmission idempotent."""
    return f"py-{uuid.uuid4().hex}"


class Target:
    """Factories for ``RuntimeCommandTarget`` values."""

    @staticmethod
    def study() -> dict[str, Any]:
        return {"kind": "study"}

    @staticmethod
    def run(run_id: Optional[str] = None) -> dict[str, Any]:
        return {"kind": "run"} if run_id is None else {"kind": "run", "run_id": run_id}

    @staticmethod
    def current_stage(stage_id: Optional[str] = None) -> dict[str, Any]:
        return {"kind": "current_stage"} if stage_id is None else {"kind": "current_stage", "stage_id": stage_id}

    @staticmethod
    def stage_index(index: int) -> dict[str, Any]:
        if index < 0:
            raise ValueError("stage index must be non-negative")
        return {"kind": "stage_index", "stage_index": int(index)}

    @staticmethod
    def stage_id(stage_id: str) -> dict[str, Any]:
        return {"kind": "stage_id", "stage_id": stage_id}

    @staticmethod
    def command(command_id: str) -> dict[str, Any]:
        return {"kind": "command_id", "command_id": command_id}


@dataclass
class CommandHandle:
    """A submitted command and any failure blocking its accepted preparation."""

    client: "Client"
    command_id: str
    kind: str
    client_intent_id: Optional[str] = None
    detail: Mapping[str, Any] = field(default_factory=dict)
    clock: Callable[[], float] = time.monotonic
    sleep: Callable[[float], None] = time.sleep
    preparation_failure: Optional[Mapping[str, Any]] = field(default=None, init=False)
    _submitted_binding: Optional[Mapping[str, Any]] = field(init=False, repr=False)
    _scope: Optional[str] = field(init=False, repr=False)

    def __post_init__(self) -> None:
        self._scope = getattr(self.client, "session_scope", None)
        self._submitted_binding = self.detail.get("execution_binding")

    @property
    def status(self) -> str:
        return str(self.detail.get("status") or "queued")

    @property
    def done(self) -> bool:
        return self.status in TERMINAL_STATUSES or self.preparation_failure is not None

    def refresh(self) -> Mapping[str, Any]:
        self.detail = self.client.commands.get(self.command_id)
        self.preparation_failure = None
        return self.detail

    def wait(self, timeout: Optional[float] = None, *, raise_on_failure: bool = True) -> Mapping[str, Any]:
        """Wait for a terminal command or a finalized preparation failure.

        A blocked Compute retains its server status (accepted) and exposes the
        matching stage notice in ``preparation_failure``. No retry is requested.
        Failures raise :class:`CommandFailedError` unless ``raise_on_failure``
        is false, in which case the original command detail is returned.
        Expiry of ``timeout`` raises :class:`CommandTimeoutError`.
        """
        start = self.clock()
        deadline = None if timeout is None else start + timeout
        next_probe = start + _RECOVERY_INITIAL_S
        delay = _POLL_INITIAL_S
        waiter = getattr(self.client, "command_waiter", None)
        while True:
            self.refresh()
            if self.done:
                break
            now = self.clock()
            if now >= next_probe and (deadline is None or now < deadline):
                self._check_preparation(deadline)
                if self.done:
                    break
                now = self.clock()
                next_probe = now + _RECOVERY_INTERVAL_S
            if deadline is not None and now >= deadline:
                raise CommandTimeoutError(self.command_id, self.kind, self.status, float(timeout or 0.0))
            pause = delay if deadline is None else min(delay, deadline - now)
            if waiter is not None:
                waiter(self.command_id, pause)
            else:
                self.sleep(pause)
            delay = min(delay * 2, _POLL_MAX_S)
        if raise_on_failure:
            self.raise_for_failure()
        return self.detail

    def _accepted_compute(self) -> Optional[tuple[str, Optional[str]]]:
        detail = self.detail
        if (
            self.status != "accepted" or self.kind not in _COMPUTE_KINDS
            or detail.get("command_id") != self.command_id or detail.get("kind") != self.kind
            or (self.client_intent_id and detail.get("client_intent_id") not in (None, self.client_intent_id))
            or self._scope != self.client.session_scope
        ):
            return None
        # The detail resource can default run_id to the current workspace run.
        # Require an immutable execution binding or an explicit run target.
        run_id = detail.get("run_id")
        if not _identifier(run_id):
            return None
        targets = [detail.get("target")]
        steps = [detail.get("stage_id")]
        bound = False
        for binding in (self._submitted_binding, detail.get("execution_binding")):
            if binding is None:
                continue
            if not isinstance(binding, Mapping) or binding.get("run_id") != run_id:
                return None
            bound = True
            steps.append(binding.get("step_id"))
            targets.append(binding.get("requested_target"))
        targeted = False
        for target in targets:
            if target is None:
                continue
            if not isinstance(target, Mapping) or target.get("run_id") not in (None, run_id):
                return None
            if target.get("kind") == "run" and target.get("run_id") == run_id:
                bound = True
            if target.get("kind") in {"stage_id", "stage_index", "current_stage"}:
                targeted = True
                steps.append(target.get("stage_id"))
        # Stage indices are not stage IDs. Require the server's resolved step
        # rather than guessing an ID or accepting a different stage in this run.
        step_id = next((value for value in steps if value is not None), None)
        if not bound or (targeted and step_id is None):
            return None
        if step_id is not None and (not _identifier(step_id) or any(v not in (None, step_id) for v in steps)):
            return None
        return run_id, step_id

    def _probe(self, operation: str, deadline: Optional[float]) -> Optional[Mapping[str, Any]]:
        # Optional evidence must not enter the ordinary transport retry loop
        # on a temporarily unavailable catalog or a changed workspace.
        timeout = min(getattr(self.client.transport, "timeout", 3.0), 3.0)
        if deadline is not None:
            timeout = min(timeout, deadline - self.clock())
            if timeout <= 0:
                return None
        try:
            response = self.client.call(
                operation, timeout=timeout, ok_statuses=(404, 409, 502, 503, 504),
            )
            resource = response.json() if response.status == 200 else None
        except (FullmagConnectionError, ValueError):
            return None
        return resource if isinstance(resource, Mapping) else None

    def _check_preparation(self, deadline: Optional[float]) -> None:
        identity = self._accepted_compute()
        if identity is None:
            return
        run_id, step_id = identity
        solver = self._probe("simulation_get_sessions_current_simulation_solver_status", deadline)
        if (
            not solver or solver.get("run_id") != run_id or solver.get("is_busy") is not False
            or solver.get("runtime_state") != "waiting_for_compute"
            or solver.get("can_accept_commands") is not True
        ):
            return
        recovery = self._probe("simulation_get_sessions_current_simulation_stage_recovery", deadline)
        if not recovery or recovery.get("run_id") != run_id or not _matches_scope(self._scope, recovery):
            return
        notice = recovery.get("notice")
        if (
            not isinstance(notice, Mapping) or notice.get("phase") != "preparation"
            or not all(_identifier(notice.get(key)) for key in ("failure_id", "stage_id", "message"))
            or (step_id is not None and notice["stage_id"] != step_id)
            or type(notice.get("catalog_revision")) is not int or notice["catalog_revision"] < 0
            or not isinstance(notice.get("can_retry"), bool)
        ):
            return
        # A concurrent start or completion wins over the previous snapshot.
        if deadline is not None and self.clock() >= deadline:
            return
        self.refresh()
        if self._accepted_compute() == identity:
            self.preparation_failure = notice

    def raise_for_failure(self) -> None:
        if self.preparation_failure is not None:
            raise CommandFailedError(
                self.command_id, self.kind, self.status, None, self.preparation_failure["message"],
                preparation_failure=self.preparation_failure,
            )
        completion = self.detail.get("completion_status")
        failed = self.status in {"rejected", "failed"} or (
            completion is not None and str(completion) not in SUCCESSFUL_COMPLETIONS
        )
        if failed:
            raise CommandFailedError(
                self.command_id,
                self.kind,
                self.status,
                None if completion is None else str(completion),
                _optional_str(self.detail.get("error")),
            )


def _identifier(value: Any) -> bool:
    return isinstance(value, str) and bool(value.strip())


def _matches_scope(scope: Optional[str], resource: Mapping[str, Any]) -> bool:
    fields = {"session": "session_id", "epoch": "session_epoch", "request_scope_epoch": "request_scope_epoch"}
    if not all(_identifier(resource.get(key)) for key in fields.values()):
        return False
    if scope is None:
        return True
    expected = parse_qs(scope, keep_blank_values=True)
    return all(expected.get(key) == [resource[field]] for key, field in fields.items())


def _optional_str(value: Any) -> Optional[str]:
    return None if value is None else str(value)
