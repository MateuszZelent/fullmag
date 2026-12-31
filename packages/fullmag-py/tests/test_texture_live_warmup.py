"""The persistent worker loads its required assignment library before waiting."""
import io
import sys

import pytest

from fullmag.analysis.textures import live, tracking


@pytest.mark.skipif(sys.platform == "win32", reason="Worker uses POSIX resource limits")
def test_serve_preloads_assignment_before_accepting_requests(monkeypatch, tmp_path):
    import resource

    calls = []
    monkeypatch.setattr(resource, "getrlimit", lambda _: (1024, 1024))
    monkeypatch.setattr(resource, "setrlimit", lambda *args: calls.append("limit"))
    monkeypatch.setattr(tracking, "_require_scipy_linear_sum_assignment",
                        lambda: calls.append("scipy"))
    monkeypatch.setattr(live, "_process_file", lambda *args: calls.append("request"))
    monkeypatch.setattr(sys, "stdin", io.StringIO("process\n"))
    monkeypatch.setattr(sys, "stdout", io.StringIO())
    live._serve(tmp_path, 1024)
    assert calls == ["limit", "scipy", "request"]


@pytest.mark.skipif(sys.platform == "win32", reason="Worker uses POSIX resource limits")
def test_missing_assignment_dependency_fails_before_first_request(monkeypatch, tmp_path):
    import resource

    calls = []
    monkeypatch.setattr(resource, "getrlimit", lambda _: (1024, 1024))
    monkeypatch.setattr(resource, "setrlimit", lambda *args: None)

    def missing():
        raise ModuleNotFoundError("scipy")

    monkeypatch.setattr(tracking, "_require_scipy_linear_sum_assignment", missing)
    monkeypatch.setattr(live, "_process_file", lambda *args: calls.append("request"))
    monkeypatch.setattr(sys, "stdin", io.StringIO("process\n"))
    with pytest.raises(ModuleNotFoundError, match="scipy"):
        live._serve(tmp_path, 1024)
    assert calls == []
