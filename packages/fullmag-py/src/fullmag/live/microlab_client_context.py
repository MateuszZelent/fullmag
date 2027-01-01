"""Best-effort client context for authenticated MicroLab allocations."""
from __future__ import annotations

from contextlib import closing
from collections.abc import Mapping
import json
import os
from uuid import NAMESPACE_URL, UUID, uuid4, uuid5

from fullmag.client._transport import HttpTransport
from .microlab_pool import MicroLabPool


_instance = None
_instance_pid = None


def _instance_id():
    global _instance, _instance_pid
    if _instance_pid != os.getpid():
        _instance, _instance_pid = str(uuid4()), os.getpid()
    return _instance


def _context(client, solve_id=None):
    supplied = getattr(client, "_fullmag_client_context", None)
    if supplied is None:
        supplied = getattr(client, "client_context", None)
    supplied = supplied if isinstance(supplied, Mapping) else {}
    try:
        instance = str(UUID(str(supplied.get("client_instance_id", _instance_id()))))
        if UUID(instance).int == 0:
            raise ValueError()
    except (ValueError, TypeError, AttributeError):
        instance = _instance_id()
    context = {"client_instance_id": instance}
    for key in ("session_id", "session_name", "model_name", "client_version",
                "study_id", "run_id", "stage_id"):
        value = supplied.get(key)
        limit = 100 if key in ("session_name", "model_name", "client_version") else 128
        if isinstance(value, str) and 0 < len(value) <= limit and value.isprintable():
            context[key] = value
    if solve_id is not None:
        try:
            value = UUID(str(solve_id))
            if value.int:
                context["solve_id"] = str(value)
        except (ValueError, TypeError, AttributeError):
            pass
    return context


def _payload(client, task, event, solve_id=None):
    body = {"schema": "fullmag.client_context.v1", "task_id": task["task_id"],
            "expected_attempt_id": task["attempt_id"], "event": event,
            "context": _context(client, solve_id)}
    if task.get("slurm_job_id"):
        body["expected_slurm_job_id"] = task["slurm_job_id"]
    # The same immutable event retains its identifier across retries and recovery.
    body["event_id"] = str(uuid5(NAMESPACE_URL, json.dumps(body, sort_keys=True, separators=(",", ":"))))
    return body


def notify(client, task, event, solve_id=None):
    """Send only to the local Fullmag gateway. Failure must not affect Solve."""
    try:
        if event not in ("attached", "run_requested", "detached"):
            return
        transport = client._require_transport()
        handle = client._resolved_handle
        if not handle:
            return
        with closing(HttpTransport(transport.base_url, timeout=4, token=transport.token,
                                   retry_budget_s=0)) as once:
            if not hasattr(client, "_client_context_supported"):
                catalog = MicroLabPool._send_queue_with_transport(
                    once, handle, {"operation": "catalog"}, max_attempts=1)
                client._client_context_supported = (type(catalog.get("client_context_protocol")) is int
                                                   and catalog["client_context_protocol"] == 1)
        if not client._client_context_supported:
            return
        payload = _payload(client, task, event, solve_id)
        # A short, non-retrying connection prevents telemetry from inheriting
        # the long compute transport timeout. Replay uses the identical payload.
        with closing(HttpTransport(transport.base_url, timeout=4, token=transport.token,
                                   retry_budget_s=0)) as once:
            for attempt in range(2):
                try:
                    MicroLabPool._send_queue_with_transport(
                        once, handle, {"operation": "client_context", "payload": payload}, max_attempts=1)
                    break
                except Exception:
                    if attempt:
                        raise
    except Exception:
        # Context is optional and may be unsupported by an older gateway.
        return
