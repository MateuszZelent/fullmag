"""Client-context contract and MPI lifecycle checks without a PCSS connection."""
from types import SimpleNamespace
from uuid import UUID, uuid4

from test_remote_engine_mpi import client, compute
from fullmag.live import microlab_client_context as context


def test_context_is_bounded_and_event_identity_is_stable():
    instance, solve = str(uuid4()), str(uuid4())
    engine = SimpleNamespace(client_context={
        "client_instance_id": instance, "session_id": "session-1",
        "session_name": "Session", "model_name": "Model", "stage_id": "x" * 129,
        "unknown": "ignored",
    })
    task = dict(task_id=17, attempt_id="trial", slurm_job_id="12345")
    first = context._payload(engine, task, "run_requested", solve)
    assert first == context._payload(engine, task, "run_requested", solve)
    assert UUID(first["event_id"]).int
    assert first["context"] == dict(client_instance_id=instance, session_id="session-1",
                                     session_name="Session", model_name="Model", solve_id=solve)
    assert first["event_id"] != context._payload(engine, task, "attached")["event_id"]


def test_mpi_events_follow_mutations_and_do_not_poll(client):
    engine, queue, _ = client
    instance = str(uuid4())
    engine.client_context = dict(client_instance_id=instance, session_id="session", session_name="Session")
    original, events = queue.send, []

    def send(body):
        if body["operation"] == "client_context":
            events.append(body["payload"])
            return dict(operation="client_context")
        result = original(body)
        if body["operation"] == "catalog":
            result["client_context_protocol"] = 1
        return result

    queue.send = send
    compute(client)
    assert [event["event"] for event in events] == ["attached", "run_requested", "detached"]
    assert all(event["context"]["client_instance_id"] == instance for event in events)
    assert all(event["expected_attempt_id"] == "trial" for event in events)
    assert events[1]["context"]["solve_id"] == queue.solve["solve_id"]
    assert "solve_id" not in events[0]["context"]


def test_failed_context_delivery_reuses_event_and_does_not_raise(monkeypatch):
    engine = SimpleNamespace(_require_transport=lambda: SimpleNamespace(
        base_url="http://localhost:3283", token=None), _resolved_handle="handle",
        _client_context_supported=True, client_context={"client_instance_id": str(uuid4())})
    calls = []

    def fail(transport, handle, body, **kwargs):
        calls.append(body)
        raise TimeoutError()

    monkeypatch.setattr(context.MicroLabPool, "_send_queue_with_transport", fail)
    context.notify(engine, dict(task_id=17, attempt_id="trial"), "attached")
    assert len(calls) == 2 and calls[0] == calls[1]


def test_unsupported_protocol_sends_no_context(monkeypatch):
    engine = SimpleNamespace(_require_transport=lambda: SimpleNamespace(
        base_url="http://localhost:3283", token=None), _resolved_handle="handle")
    calls = []

    def send(transport, handle, body, **kwargs):
        calls.append(body)
        return {"operation": "catalog"}

    monkeypatch.setattr(context.MicroLabPool, "_send_queue_with_transport", send)
    context.notify(engine, dict(task_id=17, attempt_id="trial"), "attached")
    context.notify(engine, dict(task_id=17, attempt_id="trial"), "detached")
    assert calls == [{"operation": "catalog"}]
