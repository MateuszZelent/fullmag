"""Interpreted regressions for the Docker startup-script admission boundary."""
from __future__ import annotations

import hashlib
import io
from contextlib import nullcontext
import importlib.util
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import docker_startup_script as startup
import fullmag_docker_runtime as docker_runtime


def _solver_profile_wrapper() -> dict[str, object]:
    return {
        "schema_version": "accepted_solver_profile.v1",
        "config": {
            "enabled": True,
            "sample_every": 1,
            "sample_interval_wall_ms": 0,
            "max_samples": 128,
            "emit_engine_log": False,
            "persist_artifact": True,
        },
    }


def _cuda_trace_wrapper() -> dict[str, object]:
    return {
        "schema_version": "accepted_cuda_trace.v1",
        "max_bytes": 536870912,
        "max_duration_ms": 60000,
    }


def _canonical_sha256(value: object) -> str:
    payload = json.dumps(
        value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode("utf-8")
    return hashlib.sha256(payload).hexdigest()


class DockerStartupScriptTests(unittest.TestCase):
    def write_script(self, root: Path, relative: str = "models/scene.py") -> Path:
        path = root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("import fullmag as fm\nfm.interactive(True)\n", encoding="utf-8")
        return path

    def test_prepare_pins_relative_path_and_hash(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            script = self.write_script(root)
            authorization = startup.prepare(
                root,
                Path("models") / "scene.py",
                request_id="startup-test-1",
                source_commit="a" * 40,
            )
            self.assertEqual(authorization.source_relative, "models/scene.py")
            self.assertEqual(authorization.container_script_path, "/opt/fullmag/source/models/scene.py")
            self.assertEqual(
                authorization.source_sha256,
                hashlib.sha256(script.read_bytes()).hexdigest(),
            )
            request = startup.build_activation_request(authorization.as_dict())
            self.assertEqual(request["schema"], startup.REQUEST_SCHEMA)
            self.assertEqual(request["source"]["sha256"], authorization.source_sha256)
            self.assertTrue(request["execution"]["auto_study"])
            self.assertEqual(request["execution"]["wait_for_solve"], "script_metadata")
            self.assertFalse(request["execution"]["legacy_cli"])
            self.assertNotIn("solver_profile", request)
            self.assertNotIn("cuda_trace", request)
            self.assertNotIn("solver_profile", authorization.as_dict())
            self.assertNotIn("cuda_trace", authorization.as_dict())
            self.assertTrue(startup.STARTUP_ENDPOINT.startswith("/v1/internal/live/current/"))
            self.assertEqual(startup.MAX_SCRIPT_BYTES, 1024 * 1024)

    def test_solver_profile_opt_in_uses_the_exact_preset_wrapper(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.write_script(root)
            authorization = startup.prepare(
                root,
                "models/scene.py",
                request_id="startup-profile-opt-in",
                solver_profile=True,
            ).as_dict()

        expected = _solver_profile_wrapper()
        self.assertEqual(authorization["solver_profile"], expected)
        request = startup.build_activation_request(authorization)
        self.assertEqual(request["solver_profile"], expected)

        response = {
            "schema": startup.RESPONSE_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": authorization["request_id"],
            "source_sha256": authorization["source_sha256"],
            "status": "accepted",
            "session_id": "session-startup-profile",
            "run_id": "run-startup-profile",
            "step_ids": ["step-startup-profile"],
            "scene_revision": 1,
            "runtime_metadata": {"interactive": True, "wait_for_solve": False},
            "execution": {
                "mode": "canonical_live_v2",
                "auto_study": True,
                "interactive": "script_metadata",
                "wait_for_solve": "script_metadata",
                "legacy_cli": False,
            },
            "solver_profile_sha256": _canonical_sha256(expected),
        }
        self.assertEqual(startup.validate_activation_response(response, authorization), response)

    def test_cuda_trace_opt_in_uses_its_exact_wrapper_independently_of_solver_profile(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.write_script(root)
            authorization = startup.prepare(
                root,
                "models/scene.py",
                request_id="startup-cuda-trace-opt-in",
                solver_profile=True,
                cuda_trace=True,
            ).as_dict()

        expected_trace = _cuda_trace_wrapper()
        self.assertEqual(authorization["cuda_trace"], expected_trace)
        self.assertEqual(authorization["solver_profile"], _solver_profile_wrapper())
        request = startup.build_activation_request(authorization)
        self.assertEqual(request["cuda_trace"], expected_trace)
        self.assertEqual(request["solver_profile"], _solver_profile_wrapper())

        response = {
            "schema": startup.RESPONSE_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": authorization["request_id"],
            "source_sha256": authorization["source_sha256"],
            "status": "accepted",
            "session_id": "session-startup-cuda-trace",
            "run_id": "run-startup-cuda-trace",
            "step_ids": ["step-startup-cuda-trace"],
            "scene_revision": 1,
            "runtime_metadata": {"interactive": True, "wait_for_solve": False},
            "execution": {
                "mode": "canonical_live_v2",
                "auto_study": True,
                "interactive": "script_metadata",
                "wait_for_solve": "script_metadata",
                "legacy_cli": False,
            },
            "solver_profile_sha256": _canonical_sha256(_solver_profile_wrapper()),
            "cuda_trace_sha256": _canonical_sha256(expected_trace),
        }
        self.assertEqual(startup.validate_activation_response(response, authorization), response)

    def test_cuda_trace_hash_and_request_preserve_exact_legacy_and_current_wrappers(self) -> None:
        legacy_64 = {
            "schema_version": "accepted_cuda_trace.v1",
            "max_bytes": 67108864,
            "max_duration_ms": 60000,
        }
        legacy_128 = {
            "schema_version": "accepted_cuda_trace.v1",
            "max_bytes": 134217728,
            "max_duration_ms": 60000,
        }
        current_512 = _cuda_trace_wrapper()
        cases = (
            (legacy_64, "b4bcad66b67ece494bead3265b89d1541358869d2d510b63520b238b45e2152d"),
            (legacy_128, "046b402ff3c0ad94bd0bbfec7d8ba444774b9e6c7bacdfeec3b4cc4f10f28893"),
            (current_512, "ee2a5de0e9a18a03935e0c384b1f21983d658ed591c28ab1279415605d92ea38"),
        )
        digests = []
        for wrapper, expected_digest in cases:
            with self.subTest(max_bytes=wrapper["max_bytes"]):
                validated = startup._validate_cuda_trace(wrapper, "test")
                self.assertEqual(validated, wrapper)
                actual_digest = startup.cuda_trace_sha256(validated)
                self.assertEqual(actual_digest, expected_digest)
                digests.append(actual_digest)
        self.assertEqual(len(set(digests)), len(cases))

        authorization = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "source_root": "/source",
            "source_path": "/source/model.py",
            "source_relative": "model.py",
            "source_sha256": "a" * 64,
            "source_size_bytes": 10,
            "source_commit": None,
            "container_source_root": "/opt/fullmag/source",
            "container_script_path": "/opt/fullmag/source/model.py",
            "request_id": "startup-legacy-cuda-trace",
            "execution_policy": {
                "mode": "canonical_live_v2",
                "auto_study": True,
                "interactive": "script_metadata",
                "wait_for_solve": "script_metadata",
                "legacy_cli": False,
            },
            "cuda_trace": legacy_64,
        }
        request = startup.build_activation_request(authorization)
        self.assertEqual(request["cuda_trace"], legacy_64)
        started = startup._activation_receipt_started(authorization, "2" * 64)
        self.assertTrue(startup._receipt_identity_matches(started, authorization, "2" * 64))
        changed_authorization = {**authorization, "cuda_trace": current_512}
        self.assertFalse(
            startup._receipt_identity_matches(started, changed_authorization, "2" * 64)
        )

    def test_cuda_trace_requires_exact_preset_wrapper_and_boolean_opt_in(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.write_script(root)
            with self.assertRaisesRegex(startup.StartupScriptError, "cuda trace.*boolean"):
                startup.prepare(root, "models/scene.py", request_id="bad-cuda-trace-bool", cuda_trace=1)
            authorization = startup.prepare(
                root, "models/scene.py", request_id="bad-cuda-trace-wrapper", cuda_trace=True,
            ).as_dict()

        for mutation in (
            None,
            {"schema_version": "accepted_cuda_trace.v2", "max_bytes": 536870912, "max_duration_ms": 60000},
            {"schema_version": "accepted_cuda_trace.v1", "max_bytes": True, "max_duration_ms": 60000},
            {"schema_version": "accepted_cuda_trace.v1", "max_bytes": 536870912, "max_duration_ms": 60000, "enabled": True},
            {"schema_version": "accepted_cuda_trace.v1", "max_bytes": 536870911, "max_duration_ms": 60000},
            {"schema_version": "accepted_cuda_trace.v1", "max_bytes": 536870913, "max_duration_ms": 60000},
            {"schema_version": "accepted_cuda_trace.v1", "max_bytes": 536870912, "max_duration_ms": 60000.0},
        ):
            with self.subTest(wrapper=mutation), self.assertRaisesRegex(
                startup.StartupScriptError, "cuda trace"
            ):
                startup.build_activation_request({**authorization, "cuda_trace": mutation})

    def test_cuda_trace_response_requires_its_digest_and_rejects_unsolicited_digest(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.write_script(root)
            enabled = startup.prepare(
                root, "models/scene.py", request_id="startup-cuda-trace-response", cuda_trace=True,
            ).as_dict()
            disabled = startup.prepare(
                root, "models/scene.py", request_id="startup-cuda-trace-disabled-response",
            ).as_dict()

        response = {
            "schema": startup.RESPONSE_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": enabled["request_id"],
            "source_sha256": enabled["source_sha256"],
            "status": "accepted",
            "session_id": "session-startup-cuda-trace-response",
            "run_id": "run-startup-cuda-trace-response",
            "step_ids": ["step-startup-cuda-trace-response"],
            "scene_revision": 1,
            "runtime_metadata": {"interactive": True, "wait_for_solve": False},
            "execution": {
                "mode": "canonical_live_v2", "auto_study": True,
                "interactive": "script_metadata", "wait_for_solve": "script_metadata",
                "legacy_cli": False,
            },
            "cuda_trace_sha256": startup.cuda_trace_sha256(_cuda_trace_wrapper()),
        }
        self.assertEqual(startup.validate_activation_response(response, enabled), response)
        for digest in (None, "0" * 64):
            candidate = dict(response)
            if digest is None:
                del candidate["cuda_trace_sha256"]
            else:
                candidate["cuda_trace_sha256"] = digest
            with self.subTest(digest=digest), self.assertRaisesRegex(
                startup.StartupScriptError, "cuda trace digest"
            ):
                startup.validate_activation_response(candidate, enabled)

        unsolicited = {**response, "request_id": disabled["request_id"],
                       "source_sha256": disabled["source_sha256"]}
        with self.assertRaisesRegex(startup.StartupScriptError, "unsolicited cuda trace digest"):
            startup.validate_activation_response(unsolicited, disabled)

    def test_malformed_cuda_trace_is_refused_before_post(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.write_script(root)
            authorization = startup.prepare(
                root, "models/scene.py", request_id="startup-invalid-cuda-trace", cuda_trace=True,
            ).as_dict()
        authorization["cuda_trace"]["max_duration_ms"] = True

        opener = mock.Mock()
        with mock.patch.object(startup.urllib.request, "build_opener", return_value=opener):
            with self.assertRaisesRegex(startup.StartupScriptError, "cuda trace"):
                startup.activate(authorization)
        opener.open.assert_not_called()

    def test_replay_with_same_request_id_and_different_cuda_trace_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.write_script(root)
            legacy = startup.prepare(
                root, "models/scene.py", request_id="startup-cuda-trace-replay"
            ).as_dict()
            traced = startup.prepare(
                root,
                "models/scene.py",
                request_id="startup-cuda-trace-replay",
                cuda_trace=True,
            ).as_dict()

        started = startup._activation_receipt_started(legacy, "1" * 64)
        self.assertFalse(startup._receipt_identity_matches(started, traced, "2" * 64))
        with self.assertRaisesRegex(startup.StartupScriptError, "different request"):
            startup._replay_or_reject_existing_receipt(started, traced, "2" * 64)

    def test_solver_profile_response_requires_the_exact_wrapper_digest(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.write_script(root)
            authorization = startup.prepare(
                root,
                "models/scene.py",
                request_id="startup-profile-response",
                solver_profile=True,
            ).as_dict()

        response = {
            "schema": startup.RESPONSE_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": authorization["request_id"],
            "source_sha256": authorization["source_sha256"],
            "status": "accepted",
            "session_id": "session-startup-profile-response",
            "run_id": "run-startup-profile-response",
            "step_ids": ["step-startup-profile-response"],
            "scene_revision": 1,
            "runtime_metadata": {"interactive": True, "wait_for_solve": False},
            "execution": {
                "mode": "canonical_live_v2",
                "auto_study": True,
                "interactive": "script_metadata",
                "wait_for_solve": "script_metadata",
                "legacy_cli": False,
            },
        }
        for digest in (None, "0" * 64):
            candidate = dict(response)
            if digest is not None:
                candidate["solver_profile_sha256"] = digest
            with self.subTest(digest=digest), self.assertRaisesRegex(
                startup.StartupScriptError, "solver profile digest"
            ):
                startup.validate_activation_response(candidate, authorization)

    def test_invalid_solver_profile_is_refused_before_post(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.write_script(root)
            authorization = startup.prepare(
                root,
                "models/scene.py",
                request_id="startup-invalid-profile",
                solver_profile=True,
            ).as_dict()
        authorization["solver_profile"]["config"]["max_samples"] = 0

        opener = mock.Mock()
        with mock.patch.object(
            startup.urllib.request, "build_opener", return_value=opener
        ):
            with self.assertRaisesRegex(startup.StartupScriptError, "solver profile"):
                startup.activate(authorization)
        opener.open.assert_not_called()

    def test_profile_rejections_are_terminal_startup_rejections(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.write_script(root)
            authorization = startup.prepare(
                root,
                "models/scene.py",
                request_id="startup-profile-refusal",
                solver_profile=True,
            ).as_dict()

        for code in ("invalid_solver_profile", "accepted_solver_profile_unsupported"):
            payload = json.dumps({"code": code, "message": "profile refused"}).encode()
            http_error = startup.urllib.error.HTTPError(
                "http://127.0.0.1:8081/startup", 422, "Unprocessable", {}, io.BytesIO(payload)
            )
            opener = mock.Mock()
            opener.open.side_effect = http_error
            with self.subTest(code=code), mock.patch.object(
                startup.urllib.request, "build_opener", return_value=opener
            ):
                with self.assertRaises(startup.StartupScriptRejected) as raised:
                    startup.activate(authorization)
            self.assertEqual(raised.exception.code, code)

    def test_replay_with_same_request_id_and_different_profile_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.write_script(root)
            legacy = startup.prepare(
                root, "models/scene.py", request_id="startup-profile-replay"
            ).as_dict()
            opted_in = startup.prepare(
                root,
                "models/scene.py",
                request_id="startup-profile-replay",
                solver_profile=True,
            ).as_dict()

        started = startup._activation_receipt_started(legacy, "1" * 64)
        self.assertFalse(startup._receipt_identity_matches(started, opted_in, "2" * 64))
        with self.assertRaisesRegex(startup.StartupScriptError, "different request"):
            startup._replay_or_reject_existing_receipt(started, opted_in, "2" * 64)

    def test_managed_receipt_path_is_deterministic_and_bounded(self) -> None:
        key = "a" * 64
        expected = Path("/opt/fullmag/control/backend/script-activation-" + key + "/activation.json")
        self.assertEqual(startup.activation_receipt_path_for_key(key), expected)
        for invalid in ("", "A" * 64, "../" + "a" * 61, "a" * 63):
            with self.subTest(invalid=invalid), self.assertRaises(startup.StartupScriptError):
                startup.activation_receipt_path_for_key(invalid)

    def test_health_gate_accepts_only_a_definitive_empty_workspace(self) -> None:
        class Response:
            status = 200

            def __init__(self, payload):
                self.payload = payload

            def __enter__(self):
                return self

            def __exit__(self, *_):
                return False

            def read(self, _maximum):
                return json.dumps(self.payload).encode("utf-8")

        for payload, accepted in (
            ({"status": "ok", "active_session": False}, True),
            ({"status": "ok", "active_session": True}, False),
            ({"status": "ok", "active_session": None}, False),
            ({"status": "degraded", "active_session": False}, False),
        ):
            opener = mock.Mock()
            opener.open.return_value = Response(payload)
            with self.subTest(payload=payload), mock.patch.object(
                startup.urllib.request, "build_opener", return_value=opener
            ):
                if accepted:
                    self.assertEqual(
                        startup._assert_no_active_session("http://127.0.0.1:8081"),
                        payload,
                    )
                else:
                    with self.assertRaises(startup.StartupScriptError):
                        startup._assert_no_active_session("http://127.0.0.1:8081")
            request = opener.open.call_args.args[0]
            self.assertEqual(request.full_url, "http://127.0.0.1:8081/v2/platform/health")
            self.assertEqual(request.get_method(), "GET")

    def test_prepare_rejects_symlink_and_escape(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            self.write_script(root)
            outside = root.parent / (root.name + "-outside.py")
            outside.write_text("print('outside')\n", encoding="utf-8")
            link = root / "link.py"
            try:
                link.symlink_to(outside)
            except (OSError, NotImplementedError) as error:
                self.skipTest(f"symlinks unavailable: {error}")
            with self.assertRaises(startup.StartupScriptError):
                startup.prepare(root, link, request_id="startup-test-2")
            with self.assertRaises(startup.StartupScriptError):
                startup.prepare(root, "../" + outside.name, request_id="startup-test-3")

    def test_provenance_is_exclusive_and_digest_is_attested(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            script = self.write_script(root)
            authorization = startup.prepare(root, script, request_id="startup-test-provenance")
            target = root / "startup-provenance.json"
            observed = startup.write_provenance(target, authorization)
            self.assertEqual(observed, hashlib.sha256(target.read_bytes()).hexdigest())
            with self.assertRaisesRegex(startup.StartupScriptError, "already exists"):
                startup.write_provenance(target, authorization)

    def test_activation_response_requires_pinned_request_and_hash(self) -> None:
        authorization = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "startup-test-4",
            "source_sha256": "b" * 64,
            "source_size_bytes": 2,
        }
        response = {
            "schema": startup.RESPONSE_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "startup-test-4",
            "source_sha256": "b" * 64,
            "status": "waiting_for_solve",
            "session_id": "session-startup-test-4",
            "run_id": "run-startup-test-4",
            "step_ids": ["step-startup-test-4"],
            "scene_revision": 0,
            "runtime_metadata": {"interactive": True, "wait_for_solve": True},
            "execution": {
                "mode": "canonical_live_v2",
                "auto_study": True,
                "interactive": "script_metadata",
                "wait_for_solve": "script_metadata",
                "legacy_cli": False,
            },
        }
        self.assertEqual(startup.validate_activation_response(response, authorization), response)
        for field, value in (("request_id", "other"), ("source_sha256", "c" * 64)):
            tampered = dict(response)
            tampered[field] = value
            with self.assertRaises(startup.StartupScriptError):
                startup.validate_activation_response(tampered, authorization)

    def test_activation_uses_bounded_mesh_compatible_default_timeout(self) -> None:
        authorization = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "startup-test-timeout",
            "source_sha256": "b" * 64,
            "source_relative": "models/scene.py",
            "container_script_path": "/opt/fullmag/source/models/scene.py",
            "container_source_root": "/opt/fullmag/source",
        }
        response = {
            "schema": startup.RESPONSE_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": authorization["request_id"],
            "source_sha256": authorization["source_sha256"],
            "status": "waiting_for_solve",
            "session_id": "session-startup-timeout",
            "run_id": "run-startup-timeout",
            "step_ids": ["step-startup-timeout"],
            "scene_revision": 1,
            "runtime_metadata": {"interactive": True, "wait_for_solve": True},
            "execution": {
                "mode": "canonical_live_v2",
                "auto_study": True,
                "interactive": "script_metadata",
                "wait_for_solve": "script_metadata",
                "legacy_cli": False,
            },
        }

        class Response:
            status = 200

            def __enter__(self):
                return self

            def __exit__(self, *_):
                return False

            def read(self, _maximum):
                return json.dumps(response).encode("utf-8")

        observed = {}

        class Opener:
            def open(self, _request, *, timeout):
                observed["timeout"] = timeout
                return Response()

        with mock.patch.object(startup.urllib.request, "build_opener", return_value=Opener()):
            result = startup.activate(authorization)
        self.assertEqual(result, response)
        self.assertEqual(observed["timeout"], startup.STARTUP_ACTIVATION_TIMEOUT_SECONDS)
        self.assertEqual(startup.STARTUP_ACTIVATION_TIMEOUT_SECONDS, 2100.0)
        with mock.patch.object(startup.urllib.request, "build_opener", return_value=Opener()):
            self.assertEqual(startup.activate(authorization, timeout=7200), response)
        self.assertEqual(observed["timeout"], 7200)

    def test_activation_rejects_unbounded_timeout(self) -> None:
        authorization = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "startup-test-timeout-bound",
            "source_sha256": "b" * 64,
            "source_relative": "models/scene.py",
            "container_script_path": "/opt/fullmag/source/models/scene.py",
            "container_source_root": "/opt/fullmag/source",
        }
        with self.assertRaisesRegex(startup.StartupScriptError, "between 0 and 10800"):
            startup.activate(authorization, timeout=10801)

    def test_activation_response_rejects_legacy_cli_claim(self) -> None:
        authorization = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "startup-test-5",
            "source_sha256": "d" * 64,
        }
        response = {
            "schema": startup.RESPONSE_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "startup-test-5",
            "source_sha256": "d" * 64,
            "status": "accepted",
            "session_id": "session-startup-test-5",
            "run_id": "run-startup-test-5",
            "step_ids": ["step-startup-test-5"],
            "scene_revision": 2,
            "runtime_metadata": {"interactive": False, "wait_for_solve": False},
            "execution": {
                "mode": "canonical_live_v2",
                "auto_study": True,
                "interactive": "script_metadata",
                "wait_for_solve": "script_metadata",
                "legacy_cli": True,
            },
        }
        with self.assertRaises(startup.StartupScriptError):
            startup.validate_activation_response(response, authorization)

    def test_activation_response_requires_the_complete_live_execution_contract(self) -> None:
        authorization = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "startup-test-6",
            "source_sha256": "e" * 64,
        }
        response = {
            "schema": startup.RESPONSE_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "startup-test-6",
            "source_sha256": "e" * 64,
            "status": "accepted",
            "session_id": "session-startup-test-6",
            "run_id": "run-startup-test-6",
            "step_ids": ["step-startup-test-6"],
            "scene_revision": 3,
            "runtime_metadata": {"interactive": False, "wait_for_solve": False},
            "execution": {
                "mode": "canonical_live_v2",
                "auto_study": True,
                "interactive": "script_metadata",
                "wait_for_solve": "script_metadata",
                "legacy_cli": False,
            },
        }
        for field in ("mode", "auto_study", "interactive", "wait_for_solve", "legacy_cli"):
            tampered = json.loads(json.dumps(response))
            tampered["execution"].pop(field)
            with self.subTest(field=field), self.assertRaises(startup.StartupScriptError):
                startup.validate_activation_response(tampered, authorization)

    def test_activation_response_requires_server_execution_identity_and_wait_state(self) -> None:
        authorization = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "startup-test-dto",
            "source_sha256": "f" * 64,
        }
        response = {
            "schema": startup.RESPONSE_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": authorization["request_id"],
            "source_sha256": authorization["source_sha256"],
            "status": "accepted",
            "session_id": "session-startup-dto",
            "run_id": "run-startup-dto",
            "step_ids": ["step-startup-dto"],
            "scene_revision": 4,
            "runtime_metadata": {"interactive": True, "wait_for_solve": False},
            "execution": {
                "mode": "canonical_live_v2",
                "auto_study": True,
                "interactive": "script_metadata",
                "wait_for_solve": "script_metadata",
                "legacy_cli": False,
            },
        }
        self.assertEqual(startup.validate_activation_response(response, authorization), response)
        for field, value in (
            ("session_id", ""),
            ("run_id", None),
            ("step_ids", []),
            ("step_ids", ["duplicate", "duplicate"]),
            ("scene_revision", True),
            ("scene_revision", 2**64),
            ("runtime_metadata", {"interactive": 1, "wait_for_solve": False}),
            ("runtime_metadata", {"interactive": False, "wait_for_solve": True}),
            ("status", "waiting_for_solve"),
        ):
            tampered = json.loads(json.dumps(response))
            tampered[field] = value
            with self.subTest(field=field, value=value), self.assertRaises(startup.StartupScriptError):
                startup.validate_activation_response(tampered, authorization)

    def test_overlay_is_readonly_and_mounts_selected_checkout_only_when_enabled(self) -> None:
        authorization = {
            "source_root": "/host/checkout",
            "container_script_path": "/opt/fullmag/source/examples/start.py",
        }
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            overlay = root / "compose.startup.json"
            provenance = root / "run" / "startup-provenance.json"
            provenance.parent.mkdir()
            provenance.write_text("{}\n", encoding="utf-8")
            docker_runtime._write_startup_overlay(
                overlay, authorization, include_source=True,
                provenance_path=provenance,
                provenance_sha256="a" * 64, helper_sha256="b" * 64,
            )
            document = json.loads(overlay.read_text(encoding="utf-8"))
            service = document["services"]["backend"]
            self.assertEqual(service["environment"]["FULLMAG_STARTUP_ENABLED"], "1")
            self.assertEqual(
                service["environment"]["FULLMAG_STARTUP_SCRIPT"],
                authorization["container_script_path"],
            )
            self.assertEqual(service["environment"]["FULLMAG_STARTUP_PROVENANCE_SHA256"], "a" * 64)
            self.assertEqual(service["environment"]["FULLMAG_STARTUP_HELPER_SHA256"], "b" * 64)
            self.assertEqual(
                {mount["target"] for mount in service["volumes"]},
                {"/opt/fullmag/source", "/run/fullmag/startup-provenance.json"},
            )
            self.assertTrue(all(mount["read_only"] for mount in service["volumes"]))
            self.assertEqual(
                next(mount["source"] for mount in service["volumes"]
                     if mount["target"] == "/run/fullmag/startup-provenance.json"),
                str(provenance.resolve()),
            )
            docker_runtime._write_startup_overlay(
                overlay, authorization, include_source=False, provenance_path=provenance
            )
            document = json.loads(overlay.read_text(encoding="utf-8"))
            self.assertEqual(
                [mount["target"] for mount in document["services"]["backend"]["volumes"]],
                ["/run/fullmag/startup-provenance.json"],
            )

    def test_entrypoint_does_not_reintroduce_scratch_cli(self) -> None:
        entrypoint = Path(__file__).parents[1] / "docker/all-in-one/entrypoint.py"
        text = entrypoint.read_text(encoding="utf-8")
        self.assertIn("docker_startup_script.run_from_environment()", text)
        self.assertIn("/opt/fullmag/docker_startup_script.py", text)
        self.assertNotIn("/opt/fullmag/source/scripts", text)
        self.assertLess(text.index("startup_result = activate_startup_script()"),
                        text.index('receipt.update(state="ready"'))
        self.assertNotIn("fullmag-bin", text)

    def test_entrypoint_rejects_partial_startup_environment(self) -> None:
        entrypoint = Path(__file__).parents[1] / "docker/all-in-one/entrypoint.py"
        spec = importlib.util.spec_from_file_location("fullmag_all_in_one_entrypoint", entrypoint)
        self.assertIsNotNone(spec)
        module = importlib.util.module_from_spec(spec)
        assert spec.loader is not None
        spec.loader.exec_module(module)
        with mock.patch.dict(
            os.environ,
            {"FULLMAG_STARTUP_API": "http://127.0.0.1:8081"},
            clear=True,
        ):
            with self.assertRaisesRegex(RuntimeError, "environment is incomplete"):
                module.activate_startup_script()


class StartupRejectionTests(unittest.TestCase):
    def setUp(self):
        self.receipt_directory = tempfile.TemporaryDirectory()
        self.receipt_path = Path(self.receipt_directory.name) / "activation.json"
        self.receipt_patch = mock.patch.object(startup, "ACTIVATION_RECEIPT_PATH", self.receipt_path)
        self.receipt_patch.start()
        self.health_patch = mock.patch.object(startup, "_assert_no_active_session")
        self.health_check = self.health_patch.start()
        self.health_check.return_value = {"status": "ok", "active_session": False}

    def tearDown(self):
        self.health_patch.stop()
        self.receipt_patch.stop()
        self.receipt_directory.cleanup()

    def authorization(self):
        return {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "startup-rejection-test",
            "source_sha256": hashlib.sha256(b"script").hexdigest(),
            "source_relative": "models/scene.py",
            "source_size_bytes": len(b"script"),
            "container_script_path": "/opt/fullmag/source/models/scene.py",
            "container_source_root": "/opt/fullmag/source",
        }

    def run_environment(self):
        authorization = self.authorization()
        return mock.patch.dict(os.environ, {
            "FULLMAG_STARTUP_ENABLED": "1",
            "FULLMAG_STARTUP_SCRIPT": authorization["container_script_path"],
            "FULLMAG_STARTUP_PROVENANCE": "/run/fullmag/startup-provenance.json",
            startup.PROVENANCE_SHA256_ENV: "a" * 64,
        }, clear=True)

    def bounded_regular(self, path, _maximum, label):
        if label == "startup activation receipt":
            return self.receipt_path.read_bytes()
        return b"script"

    def test_only_structured_validation_http_errors_are_known_rejections(self):
        import io
        import urllib.error
        for status, payload, known in [
            (400, {"code": "bad_request", "message": "unsupported model"}, True),
            (422, {"code": "validation_error", "message": "invalid model"}, True),
            (422, {"code": "accepted_execution_plan_invalid", "message": "canonical accepted study lowering failed: shared-domain mesh missing"}, True),
            (422, {"code": "accepted_gpu_scope_unsupported", "message": "unsupported GPU study"}, True),
            (422, {"code": "accepted_script_capture_invalid", "message": "source closure invalid"}, True),
            (422, {"code": "accepted_script_capture_required", "message": "source capture required"}, True),
            (422, {"code": "accepted_script_compilation_failed", "message": "closed-loop compilation failed"}, True),
            (409, {"code": "accepted_script_source_changed", "message": "entry source changed"}, False),
            (409, {"code": "accepted_script_scene_changed", "message": "captured scene changed"}, False),
            (422, {"code": "accepted_run_commit_failed", "message": "durable store failed"}, False),
            (422, {"code": "accepted_run_catalog_failed", "message": "catalog publication failed"}, False),
            (422, {"code": "accepted_unknown_future_code", "message": "unknown boundary"}, False),
            (409, {"code": "accepted_execution_plan_invalid", "message": "release conflict after admission"}, False),
            (400, {"code": "unsupported_capability", "message": "interactive=false with wait_for_solve=true"}, True),
            (422, {"code": "docker_startup_output_mapping_required", "message": "output alias is required"}, True),
            (422, {"code": "docker_startup_output_mapping_invalid", "message": "output alias is invalid"}, True),
            (422, {"code": "docker_startup_output_mapping_future", "message": "unknown output failure"}, False),
            (409, {"code": "docker_startup_output_mapping_required", "message": "conflict"}, False),
            (500, {"code": "docker_startup_output_mapping_invalid", "message": "server failure"}, False),
            (422, {"code": "docker_startup_execution_policy_rejected", "message": "invalid protocol envelope"}, False),
            (500, {"code": "internal_error", "message": "service failure"}, False),
            (403, {"code": "forbidden", "message": "owner mismatch"}, False),
            (400, {"code": "bad_request"}, False),
            (400, {"code": [], "message": "invalid response"}, False),
        ]:
            error = urllib.error.HTTPError("http://127.0.0.1:8081", status, "error", {},
                                           io.BytesIO(json.dumps(payload).encode()))
            opener = mock.Mock()
            opener.open.side_effect = error
            with self.subTest(status=status, payload=payload), mock.patch.object(
                startup.urllib.request, "build_opener", return_value=opener,
            ):
                with self.assertRaises(startup.StartupScriptError) as caught:
                    startup.activate(self.authorization())
                self.assertEqual(isinstance(caught.exception, startup.StartupScriptRejected), known)

    def test_http_error_body_read_keeps_client_failures_fatal(self):
        import urllib.error

        class BrokenBody:
            def read(self, _maximum):
                raise OSError("response pipe closed")

            def close(self):
                pass

        for status, transport_unknown in ((401, False), (403, False), (409, True)):
            error = urllib.error.HTTPError(
                "http://127.0.0.1:8081", status, "error", {}, BrokenBody()
            )
            opener = mock.Mock()
            opener.open.side_effect = error
            with self.subTest(status=status), mock.patch.object(
                startup.urllib.request, "build_opener", return_value=opener,
            ):
                with self.assertRaises(startup.StartupScriptError) as caught:
                    startup.activate(self.authorization())
                self.assertEqual(
                    isinstance(caught.exception, startup._StartupActivationTransportUnknown),
                    transport_unknown,
                )

    def test_rejection_is_durable_bounded_and_fenced_without_activation(self):
        authorization = self.authorization()
        with self.run_environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(authorization, "a" * 64),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate", side_effect=startup.StartupScriptRejected(400, "bad_request", "x" * 3000),
        ):
            receipt = startup.run_from_environment()
        self.assertEqual(receipt["state"], "rejected")
        self.assertNotIn("response", receipt)
        self.assertEqual(len(receipt["rejection"]["message"]), 2048)
        self.assertEqual(startup.validate_rejection_receipt(receipt, authorization), receipt)
        with self.assertRaises(docker_runtime.StartupScriptRejected) as caught:
            docker_runtime._validate_startup_process_receipt({
                "schema": "fullmag.docker-process-tree.v1", "state": "ready",
                "startup_activation": receipt,
            }, authorization, startup)
        self.assertEqual(caught.exception.activation, receipt)
        for key in ("request_id", "source_sha256", "source_relative"):
            altered = {**receipt, key: "foreign"}
            with self.subTest(key=key), self.assertRaises(startup.StartupScriptError):
                startup.validate_rejection_receipt(altered, authorization)

    def test_preflight_rejection_is_durable_and_replays_without_posting(self):
        import io
        import urllib.error

        authorization = self.authorization()
        for code, message in (
            ("docker_startup_output_mapping_required", "output alias is unavailable"),
            ("docker_startup_output_mapping_invalid", "output alias is unavailable"),
            (
                "accepted_frequency_response_unsupported",
                "estimated compact sweep index exceeds the 1 MiB index bound",
            ),
        ):
            with self.subTest(code=code):
                self.receipt_path.unlink(missing_ok=True)
                opener = mock.Mock()
                opener.open.side_effect = urllib.error.HTTPError(
                    "http://127.0.0.1:8081", 422, "error", {},
                    io.BytesIO(json.dumps({"code": code, "message": message}).encode()),
                )
                with self.run_environment(), mock.patch.object(
                    startup, "_load_provenance_with_digest", return_value=(authorization, "a" * 64),
                ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
                    startup.urllib.request, "build_opener", return_value=opener,
                ):
                    first = startup.run_from_environment()
                    durable = self.receipt_path.read_bytes()
                    replay = startup.run_from_environment()
                self.assertEqual(first["state"], "rejected")
                self.assertEqual(first["rejection"]["code"], code)
                self.assertEqual(replay, first)
                self.assertEqual(self.receipt_path.read_bytes(), durable)
                self.assertEqual(json.loads(durable)["state"], "rejected")
                opener.open.assert_called_once()

    def test_long_rejection_preserves_traceback_start_and_final_cause(self):
        short = "unsupported mixed-P1 configuration"
        self.assertEqual(startup.StartupScriptRejected(422, "validation_error", short).message, short)

        prefix = 'Traceback (most recent call last):\n  File "/opt/fullmag/runner.py", line 42, in solve\n'
        final_cause = "RuntimeError: final native solver cause"
        rejection = startup.StartupScriptRejected(
            422,
            "validation_error",
            prefix + ("detail from an intermediate frame\n" * 200) + final_cause,
        )
        self.assertLessEqual(len(rejection.message), startup.MAX_STARTUP_REJECTION_MESSAGE_CHARS)
        self.assertTrue(rejection.message.startswith(prefix))
        self.assertIn(startup.STARTUP_REJECTION_TRUNCATION_MARKER, rejection.message)
        self.assertTrue(rejection.message.endswith(final_cause))

    def test_infrastructure_and_provenance_failures_remain_fatal(self):
        authorization = self.authorization()
        with self.run_environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(authorization, "a" * 64),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate", side_effect=startup.StartupScriptError(
                "startup activation response schema mismatch"
            ),
        ):
            with self.assertRaisesRegex(startup.StartupScriptError, "response schema mismatch"):
                startup.run_from_environment()
        self.receipt_path.unlink()
        with self.run_environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(authorization, "b" * 64),
        ), mock.patch.object(startup, "activate") as activate:
            with self.assertRaisesRegex(startup.StartupScriptError, "provenance differs"):
                startup.run_from_environment()
            activate.assert_not_called()

    def test_rejected_script_enters_healthy_supervision_before_user_shutdown(self):
        import copy
        import sys
        from types import SimpleNamespace
        entrypoint = Path(__file__).parents[1] / "docker/all-in-one/entrypoint.py"
        spec = importlib.util.spec_from_file_location("fullmag_rejection_entrypoint", entrypoint)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        authorization = self.authorization()
        receipts = []
        api = mock.Mock(pid=123)
        api.poll.return_value = None
        api.wait.return_value = 0
        with tempfile.TemporaryDirectory() as directory:
            paths = SimpleNamespace(state_root=Path(directory), store=Path(directory) / "store")
            handle = SimpleNamespace(owner={"state": "ready"})
            service = SimpleNamespace(
                prepare_storage=mock.Mock(return_value=paths),
                initialize_accepted_store=mock.Mock(return_value={"binding": "test"}),
                recover_container_namespace=mock.Mock(return_value=None),
                container_recovery_configuration_override=mock.Mock(
                    side_effect=lambda _paths, _recovery: nullcontext()
                ),
                recover_idle_failure=mock.Mock(return_value=None),
                POST_BUILD_START_ENV="FULLMAG_DOCKER_POST_BUILD_CONTINUATION",
                POST_BUILD_START_SHA_ENV="FULLMAG_DOCKER_POST_BUILD_CONTINUATION_SHA256",
                ensure_configuration=mock.Mock(return_value={}),
                process_environment=mock.Mock(return_value={}),
                terminal_observation_preflight=mock.Mock(return_value=None),
                accepted_reattach_preflight=lambda _paths: None,
                terminal_observation_api_input=mock.Mock(
                    side_effect=lambda _paths, **_kwargs: nullcontext(({}, None, None))
                ),
                process_receipt_path=mock.Mock(return_value=Path(directory) / "process-tree.json"),
                start=mock.Mock(return_value=handle),
                stop=mock.Mock(return_value={"state": "drained"}),
                _atomic_json=lambda _path, value, _label: receipts.append(copy.deepcopy(value)),
            )
            maintenance = mock.Mock()
            def start_maintenance(_service, _path, ready):
                self.assertEqual(ready["state"], "ready")
                self.assertEqual(receipts[-1]["state"], "ready")
                api.terminate.assert_not_called()
                return maintenance
            def stop_maintenance():
                api.terminate.assert_called_once()
                service.stop.assert_not_called()
                raise OSError("maintenance receipt failed")
            maintenance.stop.side_effect = stop_maintenance
            def user_shutdown(_seconds):
                api.terminate.assert_not_called()
                self.assertEqual(receipts[-1]["state"], "ready")
                self.assertEqual(receipts[-1]["startup_activation"]["state"], "rejected")
                return True
            event = mock.Mock()
            event.wait.side_effect = user_shutdown
            with self.run_environment(), mock.patch.dict(sys.modules, {
                "runtime_service": service,
                # Normal startup carries no unclaimed-cancellation request.
                "runtime_service_unclaimed_cancellation": mock.Mock(run=mock.Mock(return_value=None)),
            }), \
                    mock.patch.object(module.threading, "Event", return_value=event), \
                    mock.patch.object(module.signal, "signal"), \
                    mock.patch.object(module.subprocess, "Popen", return_value=api), \
                    mock.patch.object(module, "_start_cache_maintenance", side_effect=start_maintenance) as maintenance_start, \
                    mock.patch.object(module, "activate_startup_script", side_effect=startup.run_from_environment), \
                    mock.patch.object(startup, "_load_provenance_with_digest", return_value=(authorization, "a" * 64)), \
                    mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), \
                    mock.patch.object(startup, "activate", side_effect=startup.StartupScriptRejected(400, "bad_request", "unsupported model")):
                self.assertEqual(module.serve(), 0)
            service.terminal_observation_preflight.assert_called_once_with(paths)
            service.terminal_observation_api_input.assert_called_once_with(
                paths, terminal_preflight=None, accepted_preflight=None
            )
            maintenance_start.assert_called_once()
            maintenance.stop.assert_called_once()
            service.stop.assert_called_once_with(handle, timeout=30)
            self.assertEqual(receipts[-1]["state"], "drained")


class ActivationReceiptTests(unittest.TestCase):
    def setUp(self):
        self.receipt_directory = tempfile.TemporaryDirectory()
        self.receipt_path = Path(self.receipt_directory.name) / "activation.json"
        self.receipt_patch = mock.patch.object(startup, "ACTIVATION_RECEIPT_PATH", self.receipt_path)
        self.receipt_patch.start()
        self.health_patch = mock.patch.object(startup, "_assert_no_active_session")
        self.health_check = self.health_patch.start()
        self.health_check.return_value = {"status": "ok", "active_session": False}
        self.source_bytes = b"script"
        self.authorization = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "startup-receipt-test",
            "source_sha256": hashlib.sha256(self.source_bytes).hexdigest(),
            "source_relative": "models/scene.py",
            "source_size_bytes": len(self.source_bytes),
            "container_script_path": "/opt/fullmag/source/models/scene.py",
            "container_source_root": "/opt/fullmag/source",
        }
        self.provenance_sha256 = "a" * 64

    def tearDown(self):
        self.health_patch.stop()
        self.receipt_patch.stop()
        self.receipt_directory.cleanup()

    def environment(self):
        return mock.patch.dict(os.environ, {
            "FULLMAG_STARTUP_ENABLED": "1",
            "FULLMAG_STARTUP_SCRIPT": self.authorization["container_script_path"],
            "FULLMAG_STARTUP_PROVENANCE": "/run/fullmag/startup-provenance.json",
            startup.PROVENANCE_SHA256_ENV: self.provenance_sha256,
        }, clear=True)

    def bounded_regular(self, path, _maximum, label):
        if label == "startup activation receipt":
            return self.receipt_path.read_bytes()
        if label == "mounted startup script":
            return self.source_bytes
        raise AssertionError(f"unexpected bounded read: {label}")

    def response(self):
        return self.response_for(self.authorization)

    def response_for(self, authorization):
        return {
            "schema": startup.RESPONSE_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": authorization["request_id"],
            "source_sha256": authorization["source_sha256"],
            "status": "accepted",
            "session_id": "session-startup-receipt-test",
            "run_id": "run-startup-receipt-test",
            "step_ids": ["step-startup-receipt-test"],
            "scene_revision": 2,
            "runtime_metadata": {"interactive": True, "wait_for_solve": False},
            "execution": {
                "mode": "canonical_live_v2",
                "auto_study": True,
                "interactive": "script_metadata",
                "wait_for_solve": "script_metadata",
                "legacy_cli": False,
            },
        }

    def test_terminal_activation_replays_without_reading_changed_script_or_posting(self):
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate", return_value=self.response(),
        ) as activate:
            first = startup.run_from_environment()
        activate.assert_called_once()
        self.assertEqual(first["state"], "activated")
        durable = json.loads(self.receipt_path.read_text(encoding="utf-8"))
        self.assertEqual(durable["schema"], startup.ACTIVATION_RECEIPT_SCHEMA)
        self.assertEqual(durable["state"], "activated")
        self.assertEqual(durable["request_id"], self.authorization["request_id"])
        self.assertEqual(durable["provenance_sha256"], self.provenance_sha256)
        self.assertEqual(durable["source_sha256"], self.authorization["source_sha256"])
        self.source_bytes = b"changed-script"
        self.health_check.side_effect = startup.StartupScriptError(
            "active session should not be consulted for a terminal replay"
        )
        def no_script_read(path, _maximum, label):
            if label == "startup activation receipt":
                return self.receipt_path.read_bytes()
            raise AssertionError("terminal replay must not reread the mounted startup script")
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=no_script_read), mock.patch.object(
            startup, "activate",
        ) as activate:
            replay = startup.run_from_environment()
        self.assertEqual(replay, first)
        activate.assert_not_called()

    def test_two_distinct_requests_use_distinct_receipts_when_health_reports_no_active_session(self):
        root = Path(self.receipt_directory.name) / "control" / "backend"
        root.mkdir(parents=True)
        authorization_one = self.authorization
        authorization_two = {
            **authorization_one,
            "request_id": "startup-receipt-test-two",
            "source_sha256": hashlib.sha256(b"script-two").hexdigest(),
            "source_size_bytes": len(b"script-two"),
        }
        provenance_one = "a" * 64
        provenance_two = "b" * 64
        requests = (
            (authorization_one, b"script", provenance_one),
            (authorization_two, b"script-two", provenance_two),
        )
        with mock.patch.object(startup, "STARTUP_RECEIPT_ROOT", root):
            paths = [
                startup.activation_receipt_path_for_key(
                    hashlib.sha256(authorization["request_id"].encode()).hexdigest()
                )
                for authorization, _source, _provenance in requests
            ]
            for authorization, source_bytes, provenance_sha256 in requests:
                receipt_path = startup.activation_receipt_path_for_key(
                    hashlib.sha256(authorization["request_id"].encode()).hexdigest()
                )
                self.health_check.reset_mock()
                with mock.patch.object(startup, "ACTIVATION_RECEIPT_PATH", receipt_path), \
                        self.environment_for(authorization, provenance_sha256), \
                        mock.patch.object(
                            startup, "_load_provenance_with_digest",
                            return_value=(authorization, provenance_sha256),
                        ), \
                        mock.patch.object(
                            startup, "_bounded_regular",
                            side_effect=lambda path, _maximum, label: (
                                Path(path).read_bytes()
                                if label == "startup activation receipt"
                                else source_bytes
                                if label == "mounted startup script"
                                else (_ for _ in ()).throw(AssertionError(label))
                            ),
                        ), \
                        mock.patch.object(
                            startup, "activate", side_effect=lambda auth, **_: self.response_for(auth)
                        ) as activate:
                    result = startup.run_from_environment()
                self.assertEqual(result["state"], "activated")
                self.assertEqual(activate.call_count, 1)
                self.health_check.assert_called_once_with("http://127.0.0.1:8081")
        self.assertNotEqual(paths[0], paths[1])
        self.assertTrue(paths[0].exists())
        self.assertTrue(paths[1].exists())

    def environment_for(self, authorization, provenance_sha256):
        return mock.patch.dict(os.environ, {
            "FULLMAG_STARTUP_ENABLED": "1",
            "FULLMAG_STARTUP_SCRIPT": authorization["container_script_path"],
            "FULLMAG_STARTUP_PROVENANCE": "/run/fullmag/startup-provenance.json",
            startup.PROVENANCE_SHA256_ENV: provenance_sha256,
        }, clear=True)

    def test_active_session_refuses_new_request_before_started_marker(self):
        self.health_check.side_effect = startup.StartupScriptError(
            "backend has an active or unknown session"
        )
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate",
        ) as activate:
            with self.assertRaisesRegex(startup.StartupScriptError, "active or unknown"):
                startup.run_from_environment()
        self.assertFalse(self.receipt_path.exists())
        activate.assert_not_called()

    def test_started_receipt_blocks_unknown_post_retry(self):
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate", side_effect=startup._StartupActivationTransportUnknown("HTTP 500"),
        ) as activate:
            with self.assertRaises(startup.StartupActivationOutcomeUnknown) as caught:
                startup.run_from_environment()
        self.assertEqual(caught.exception.diagnostic["state"], "unknown")
        self.assertEqual(caught.exception.diagnostic["durable_state"], "started")
        self.assertEqual(caught.exception.diagnostic["request_id"], self.authorization["request_id"])
        activate.assert_called_once()
        self.health_check.reset_mock()
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate",
        ) as activate:
            with self.assertRaises(startup.StartupActivationOutcomeUnknown) as replay:
                startup.run_from_environment()
        self.assertIn("prevents a retry", replay.exception.diagnostic["error"])
        activate.assert_not_called()
        self.health_check.assert_not_called()

    def test_marker_fsync_failure_is_fatal_without_post_or_unknown(self):
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup.os, "fsync", side_effect=OSError("marker fsync failed"),
        ), mock.patch.object(startup, "activate") as activate:
            with self.assertRaisesRegex(startup.StartupScriptError, "cannot publish startup activation receipt"):
                startup.run_from_environment()
        self.assertTrue(self.receipt_path.exists())
        activate.assert_not_called()

    def test_rejected_terminal_result_replays_without_posting(self):
        rejection = startup.StartupScriptRejected(422, "validation_error", "invalid model")
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate", side_effect=rejection,
        ) as activate:
            first = startup.run_from_environment()
        self.assertEqual(first["state"], "rejected")
        activate.assert_called_once()
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate",
        ) as activate:
            replay = startup.run_from_environment()
        self.assertEqual(replay, first)
        activate.assert_not_called()

    def test_foreign_receipt_hash_fails_closed_without_post(self):
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate", return_value=self.response(),
        ):
            startup.run_from_environment()
        document = json.loads(self.receipt_path.read_text(encoding="utf-8"))
        document["provenance_sha256"] = "b" * 64
        self.receipt_path.write_text(json.dumps(document), encoding="utf-8")
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate",
        ) as activate:
            with self.assertRaisesRegex(startup.StartupScriptError, "different request"):
                startup.run_from_environment()
        activate.assert_not_called()

    def test_changed_receipt_authorization_snapshot_fails_closed_without_post(self):
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate", return_value=self.response(),
        ):
            startup.run_from_environment()
        document = json.loads(self.receipt_path.read_text(encoding="utf-8"))
        document["authorization"]["source_size_bytes"] += 1
        self.receipt_path.write_text(json.dumps(document), encoding="utf-8")
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate",
        ) as activate:
            with self.assertRaisesRegex(startup.StartupScriptError, "different request"):
                startup.run_from_environment()
        activate.assert_not_called()

    def test_receipt_symlink_is_rejected_without_post(self):
        target = self.receipt_path.with_name("foreign-receipt.json")
        target.write_text("{}", encoding="utf-8")
        try:
            self.receipt_path.symlink_to(target)
        except (OSError, NotImplementedError) as error:
            self.skipTest(f"symlinks unavailable: {error}")
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "activate") as activate:
            with self.assertRaises(startup.StartupScriptError):
                startup.run_from_environment()
        activate.assert_not_called()

    def test_corrupt_receipt_is_retained_and_blocks_post(self):
        self.receipt_path.write_text("{", encoding="utf-8")
        with self.environment(), mock.patch.object(
            startup, "_load_provenance_with_digest", return_value=(self.authorization, self.provenance_sha256),
        ), mock.patch.object(startup, "_bounded_regular", side_effect=self.bounded_regular), mock.patch.object(
            startup, "activate",
        ) as activate:
            with self.assertRaisesRegex(startup.StartupScriptError, "not valid JSON"):
                startup.run_from_environment()
        activate.assert_not_called()


class ApiBearerAuthHeaderTests(unittest.TestCase):
    def _mock_response(self, payload: dict, *, headers: dict[str, str] | None = None):
        body = json.dumps(payload).encode("utf-8")
        response_headers = dict(headers or {})

        class FakeResponse:
            status = 200
            headers = response_headers

            def read(self, _limit=None):
                return body

            def __enter__(self):
                return self

            def __exit__(self, *_args):
                return False

        return FakeResponse()

    def test_health_and_startup_attach_bearer_token_when_env_set(self) -> None:
        import http.server
        import threading

        captured: list[tuple[str, str, str | None, str | None]] = []

        class KeepAliveServer(http.server.ThreadingHTTPServer):
            accepted_connections = 0

            def get_request(self):
                conn, addr = super().get_request()
                self.accepted_connections += 1
                return conn, addr

        api_instance = "11111111-1111-4111-8111-111111111111"

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def _send(self, code: int, payload: dict, *, close: bool = False) -> None:
                body = json.dumps(payload).encode("utf-8")
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("x-api-contract-version", "1.0.0")
                self.send_header("x-fullmag-api-instance", api_instance)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "close" if close else "keep-alive")
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self) -> None:
                captured.append((
                    "GET",
                    self.path,
                    self.headers.get("Authorization"),
                    self.headers.get("x-fullmag-api-instance"),
                ))
                if self.path == "/healthz":
                    self._send(200, {"status": "ok", "service": "fullmag-api"}, close=False)
                elif self.path == "/v2/platform/health":
                    self._send(200, {"status": "ok", "active_session": False}, close=True)
                else:
                    self._send(404, {}, close=True)

            def do_POST(self) -> None:
                length = int(self.headers.get("Content-Length", "0"))
                if length:
                    self.rfile.read(length)
                captured.append((
                    "POST",
                    self.path,
                    self.headers.get("Authorization"),
                    self.headers.get("x-fullmag-api-instance"),
                ))
                self._send(
                    200,
                    {
                        "schema": startup.RESPONSE_SCHEMA,
                        "authorization": startup.AUTHORIZATION_KIND,
                        "request_id": "auth-test-req",
                        "source_sha256": "a" * 64,
                        "status": "waiting_for_solve",
                        "execution": {
                            "mode": "canonical_live_v2",
                            "auto_study": True,
                            "interactive": "script_metadata",
                            "wait_for_solve": "script_metadata",
                            "legacy_cli": False,
                        },
                        "session_id": "session-auth-1",
                        "run_id": "run-auth-1",
                        "step_ids": ["step-1"],
                        "scene_revision": 0,
                        "runtime_metadata": {"interactive": True, "wait_for_solve": True},
                    },
                    close=True,
                )

            def log_message(self, format: str, *args: object) -> None:
                pass

        server = KeepAliveServer(("127.0.0.1", 0), Handler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        auth = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "auth-test-req",
            "source_sha256": "a" * 64,
            "source_relative": "models/scene.py",
            "source_size_bytes": 12,
            "container_script_path": "/opt/fullmag/source/models/scene.py",
            "container_source_root": "/opt/fullmag/source",
        }
        try:
            api_base = f"http://127.0.0.1:{port}"
            with mock.patch.dict(
                os.environ,
                {
                    "FULLMAG_API_PORT": str(port),
                    "FULLMAG_API_AUTH_TOKEN": "  docker-api-secret  ",
                    "FULLMAG_API_INSTANCE_ID": api_instance,
                },
                clear=False,
            ):
                startup._assert_no_active_session(api_base)
                self.assertEqual(server.accepted_connections, 1)
                startup.activate(auth, api_base=api_base)
                self.assertEqual(server.accepted_connections, 2)
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=2)

        self.assertEqual(len(captured), 4)
        self.assertEqual(captured[0], ("GET", "/healthz", None, None))
        self.assertEqual(
            captured[1],
            ("GET", "/v2/platform/health", "Bearer docker-api-secret", api_instance),
        )
        self.assertEqual(captured[2], ("GET", "/healthz", None, None))
        self.assertEqual(
            captured[3],
            ("POST", startup.STARTUP_ENDPOINT, "Bearer docker-api-secret", api_instance),
        )

    def test_health_omits_authorization_header_when_env_unset_or_blank(self) -> None:
        captured: list = []

        def fake_open(request, timeout=None):
            captured.append(request)
            return self._mock_response({"status": "ok", "active_session": False})

        opener = mock.Mock()
        opener.open.side_effect = fake_open
        with mock.patch.dict(os.environ, {"FULLMAG_API_AUTH_TOKEN": "   "}, clear=False), mock.patch.object(
            startup.urllib.request, "build_opener", return_value=opener
        ):
            startup._assert_no_active_session("http://127.0.0.1:8081")

        self.assertEqual(len(captured), 1)
        self.assertIsNone(captured[0].get_header("Authorization"))

    def test_retirement_coexists_with_api_bearer_auth_using_operator_header(self) -> None:
        import http.server
        import threading

        captured: list[tuple[str, str | None, str | None, str | None]] = []

        class KeepAliveServer(http.server.ThreadingHTTPServer):
            accepted_connections = 0

            def get_request(self):
                conn, addr = super().get_request()
                self.accepted_connections += 1
                return conn, addr

        retire_instance = "22222222-2222-4222-8222-222222222222"

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self) -> None:
                captured.append((
                    self.path,
                    self.headers.get("Authorization"),
                    self.headers.get("x-fullmag-operator-token"),
                    self.headers.get("x-fullmag-api-instance"),
                ))
                if self.path == "/healthz":
                    body = json.dumps({"status": "ok", "service": "fullmag-api"}).encode("utf-8")
                    close = False
                else:
                    body = json.dumps({
                        "schema": "fullmag.live-workspace-retirement-context.v1",
                        "api_instance_id": retire_instance,
                        "request_scope_epoch": f"{retire_instance}:1",
                        "session_id": None,
                        "run_id": None,
                    }).encode("utf-8")
                    close = True
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("x-api-contract-version", "1.0.0")
                self.send_header("x-fullmag-api-instance", retire_instance)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "close" if close else "keep-alive")
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, format: str, *args: object) -> None:
                pass

        server = KeepAliveServer(("127.0.0.1", 0), Handler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        op_token = "0123456789abcdef0123456789abcdef"
        try:
            with tempfile.TemporaryDirectory(prefix="fullmag-retire-receipt-") as tmpdir:
                receipt_path = Path(tmpdir) / "runtime-service" / "process-tree.json"
                receipt_path.parent.mkdir(parents=True, exist_ok=True)
                receipt_path.write_text(
                    json.dumps({
                        "schema": "fullmag.docker-process-tree.v1",
                        "state": "ready",
                        "api_instance_id": retire_instance,
                    }),
                    encoding="utf-8",
                )
                with mock.patch.dict(
                    os.environ,
                    {
                        "FULLMAG_API_AUTH_TOKEN": "remote-api-secret",
                        "FULLMAG_STATE_ROOT": tmpdir,
                    },
                    clear=False,
                ), mock.patch.object(
                    startup, "_retirement_api_base", return_value=f"http://127.0.0.1:{port}"
                ):
                    os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                    os.environ.pop("FULLMAG_RUNTIME_CONTROL_ROOT", None)
                    os.environ.pop("FULLMAG_BACKEND_RECEIPT_PATH", None)
                    os.environ.pop("FULLMAG_RUNTIME_PROCESS_RECEIPT", None)
                    startup._retirement_context(f"http://127.0.0.1:{port}", op_token, timeout=5.0)
            self.assertEqual(server.accepted_connections, 1)
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=2)

        self.assertEqual(len(captured), 2)
        self.assertEqual(captured[0], ("/healthz", None, None, None))
        self.assertEqual(
            captured[1],
            (startup.RETIREMENT_ENDPOINT, "Bearer remote-api-secret", op_token, retire_instance),
        )

    def test_startup_rejects_connection_close_or_expected_instance_mismatch_without_sending_bearer(
        self,
    ) -> None:
        import http.server
        import threading

        auth = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "keepalive-guard-req",
            "source_sha256": "a" * 64,
            "source_relative": "models/scene.py",
            "source_size_bytes": 12,
            "container_script_path": "/opt/fullmag/source/models/scene.py",
            "container_source_root": "/opt/fullmag/source",
        }

        close_uuid = "33333333-3333-4333-8333-333333333333"
        actual_uuid = "44444444-4444-4444-8444-444444444444"
        expected_uuid = "55555555-5555-4555-8555-555555555555"
        scenarios = [
            ("connection_close", close_uuid, "close", close_uuid),
            ("instance_env_mismatch", actual_uuid, "keep-alive", expected_uuid),
        ]
        for label, served_instance, conn_header, expected_env_instance in scenarios:
            received: list[tuple[str, str | None]] = []

            class GuardHandler(http.server.BaseHTTPRequestHandler):
                protocol_version = "HTTP/1.1"

                def do_GET(self) -> None:
                    received.append((self.path, self.headers.get("Authorization")))
                    body = json.dumps({"status": "ok", "service": "fullmag-api"}).encode("utf-8")
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("x-api-contract-version", "1.0.0")
                    self.send_header("x-fullmag-api-instance", served_instance)
                    self.send_header("Content-Length", str(len(body)))
                    self.send_header("Connection", conn_header)
                    self.end_headers()
                    self.wfile.write(body)

                def do_POST(self) -> None:
                    length = int(self.headers.get("Content-Length", "0"))
                    if length:
                        self.rfile.read(length)
                    received.append((self.path, self.headers.get("Authorization")))
                    self.send_response(200)
                    self.send_header("Content-Length", "2")
                    self.send_header("Connection", "close")
                    self.end_headers()
                    self.wfile.write(b"{}")

                def log_message(self, format: str, *args: object) -> None:
                    pass

            server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), GuardHandler)
            port = server.server_address[1]
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                api_base = f"http://127.0.0.1:{port}"
                env = {
                    "FULLMAG_API_PORT": str(port),
                    "FULLMAG_API_AUTH_TOKEN": "startup-secret-never-sent",
                }
                if expected_env_instance is not None:
                    env["FULLMAG_API_INSTANCE_ID"] = expected_env_instance
                with self.subTest(scenario=label), mock.patch.dict(os.environ, env, clear=False):
                    if expected_env_instance is None:
                        os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                    with self.assertRaises(startup.StartupScriptError):
                        startup._assert_no_active_session(api_base)
                    with self.assertRaises(startup.StartupScriptError):
                        startup.activate(auth, api_base=api_base)
            finally:
                server.shutdown()
                server.server_close()
                thread.join(timeout=2)

            self.assertEqual(len(received), 2, f"{label}: expected only 2 /healthz probes, got {received}")
            for path, auth_header in received:
                self.assertEqual(path, "/healthz", f"{label}: unexpected follow-up request to {path}")
                self.assertIsNone(auth_header, f"{label}: Authorization must never be transmitted")

    def test_startup_refuses_to_send_bearer_when_healthz_identity_fails(self) -> None:
        import http.server
        import threading

        auth = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "healthz-identity-test",
            "source_sha256": "a" * 64,
            "source_relative": "models/scene.py",
            "source_size_bytes": 12,
            "container_script_path": "/opt/fullmag/source/models/scene.py",
            "container_source_root": "/opt/fullmag/source",
        }

        expected_uuid = "66666666-6666-4666-8666-666666666666"
        cases = [
            ("foreign_json", 200, b'{"status":"ok","service":"other-service"}', {"x-fullmag-api-instance": expected_uuid}),
            ("missing_instance_header", 200, b'{"status":"ok","service":"fullmag-api"}', {}),
            ("redirect_302", 302, b"{}", {"Location": "http://127.0.0.1:9/trap", "x-fullmag-api-instance": expected_uuid}),
            ("server_error_500", 500, b'{"status":"error"}', {"x-fullmag-api-instance": expected_uuid}),
        ]

        for label, status_code, body, extra_headers in cases:
            received: list[tuple[str, str | None]] = []

            class BadHealthzHandler(http.server.BaseHTTPRequestHandler):
                def do_GET(self) -> None:
                    received.append((self.path, self.headers.get("Authorization")))
                    self.send_response(status_code)
                    self.send_header("Content-Type", "application/json")
                    for key, value in extra_headers.items():
                        self.send_header(key, value)
                    self.end_headers()
                    self.wfile.write(body)

                def do_POST(self) -> None:
                    received.append((self.path, self.headers.get("Authorization")))
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.end_headers()
                    self.wfile.write(b"{}")

                def log_message(self, format: str, *args: object) -> None:
                    pass

            server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), BadHealthzHandler)
            port = server.server_address[1]
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                api_base = f"http://127.0.0.1:{port}"
                env = {
                    "FULLMAG_API_PORT": str(port),
                    "FULLMAG_API_AUTH_TOKEN": "startup-secret-must-not-leak",
                    "FULLMAG_API_INSTANCE_ID": expected_uuid,
                }
                with self.subTest(case=label), mock.patch.dict(os.environ, env, clear=False):
                    with self.assertRaises(startup.StartupScriptError):
                        startup._assert_no_active_session(api_base)
                    with self.assertRaises(startup.StartupScriptError):
                        startup.activate(auth, api_base=api_base)
            finally:
                server.shutdown()
                server.server_close()
                thread.join(timeout=2)

            self.assertTrue(received, f"{label}: expected /healthz preflight probes")
            for path, auth_header in received:
                self.assertEqual(path, "/healthz", f"{label}: unexpected follow-up request to {path}")
                self.assertIsNone(
                    auth_header,
                    f"{label}: Authorization header MUST NEVER be sent when /healthz fails: {auth_header!r}",
                )

    def test_startup_requires_trusted_instance_uuid_and_supports_docker_exec_receipt(self) -> None:
        import http.server
        import threading

        receipt_uuid = "77777777-7777-4777-8777-777777777777"
        other_uuid = "88888888-8888-4888-8888-888888888888"
        captured: list[tuple[int, str, str, str | None, str | None]] = []

        class KeepAliveHandler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def _send(self, payload: dict[str, object], *, close: bool) -> None:
                body = json.dumps(payload).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("x-api-contract-version", "1.0.0")
                self.send_header("x-fullmag-api-instance", receipt_uuid)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "close" if close else "keep-alive")
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self) -> None:
                captured.append((
                    id(self.connection),
                    "GET",
                    self.path,
                    self.headers.get("Authorization"),
                    self.headers.get("x-fullmag-api-instance"),
                ))
                if self.path == "/healthz":
                    self._send({"status": "ok", "service": "fullmag-api"}, close=False)
                else:
                    self._send({"status": "ok", "active_session": False}, close=True)

            def do_POST(self) -> None:
                length = int(self.headers.get("Content-Length", "0"))
                if length:
                    self.rfile.read(length)
                captured.append((
                    id(self.connection),
                    "POST",
                    self.path,
                    self.headers.get("Authorization"),
                    self.headers.get("x-fullmag-api-instance"),
                ))
                self._send(
                    {
                        "schema": startup.RESPONSE_SCHEMA,
                        "authorization": startup.AUTHORIZATION_KIND,
                        "request_id": "exec-receipt-req",
                        "source_sha256": "a" * 64,
                        "status": "waiting_for_solve",
                        "execution": {
                            "mode": "canonical_live_v2",
                            "auto_study": True,
                            "interactive": "script_metadata",
                            "wait_for_solve": "script_metadata",
                            "legacy_cli": False,
                        },
                        "session_id": "session-exec-1",
                        "run_id": "run-exec-1",
                        "step_ids": ["step-1"],
                        "scene_revision": 0,
                        "runtime_metadata": {"interactive": True, "wait_for_solve": True},
                    },
                    close=True,
                )

            def log_message(self, format: str, *args: object) -> None:
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), KeepAliveHandler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        auth = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "exec-receipt-req",
            "source_sha256": "a" * 64,
            "source_relative": "models/scene.py",
            "source_size_bytes": 12,
            "container_script_path": "/opt/fullmag/source/models/scene.py",
            "container_source_root": "/opt/fullmag/source",
        }
        api_base = f"http://127.0.0.1:{port}"
        try:
            with tempfile.TemporaryDirectory(prefix="fullmag-startup-receipt-") as tmpdir:
                empty_state = Path(tmpdir) / "empty-state"
                empty_state.mkdir()

                # Case 1: FULLMAG_API_AUTH_TOKEN set with NO env var and NO receipt -> fails closed, ZERO requests/Bearer sent!
                with mock.patch.dict(
                    os.environ,
                    {
                        "FULLMAG_API_PORT": str(port),
                        "FULLMAG_API_AUTH_TOKEN": "exec-secret-never-sent",
                        "FULLMAG_STATE_ROOT": str(empty_state),
                    },
                    clear=False,
                ):
                    os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                    os.environ.pop("FULLMAG_RUNTIME_CONTROL_ROOT", None)
                    os.environ.pop("FULLMAG_BACKEND_RECEIPT_PATH", None)
                    os.environ.pop("FULLMAG_RUNTIME_PROCESS_RECEIPT", None)
                    with self.assertRaises(startup.StartupScriptError):
                        startup._assert_no_active_session(api_base)
                    with self.assertRaises(startup.StartupScriptError):
                        startup.activate(auth, api_base=api_base)
                self.assertEqual(
                    captured,
                    [],
                    f"missing trusted UUID must fail closed before connecting: {captured!r}",
                )

                # Case 2: Valid private process-tree.json receipt with NO FULLMAG_API_INSTANCE_ID env
                # (simulating `docker exec`) -> reads UUID from receipt, probes /healthz on same socket,
                # and sends Bearer + x-fullmag-api-instance!
                receipt_path = Path(tmpdir) / "state" / "runtime-service" / "process-tree.json"
                receipt_path.parent.mkdir(parents=True, exist_ok=True)
                receipt_path.write_text(
                    json.dumps({
                        "schema": "fullmag.docker-process-tree.v1",
                        "state": "ready",
                        "api_instance_id": receipt_uuid,
                    }),
                    encoding="utf-8",
                )
                with mock.patch.dict(
                    os.environ,
                    {
                        "FULLMAG_API_PORT": str(port),
                        "FULLMAG_API_AUTH_TOKEN": "exec-secret-ok",
                        "FULLMAG_BACKEND_RECEIPT_PATH": str(receipt_path),
                    },
                    clear=False,
                ):
                    os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                    os.environ.pop("FULLMAG_RUNTIME_CONTROL_ROOT", None)
                    os.environ.pop("FULLMAG_STATE_ROOT", None)
                    os.environ.pop("FULLMAG_RUNTIME_PROCESS_RECEIPT", None)
                    startup._assert_no_active_session(api_base)
                    startup.activate(auth, api_base=api_base)

                self.assertEqual(len(captured), 4)
                self.assertEqual(captured[0][0], captured[1][0], "healthz and health must share one socket")
                self.assertEqual(captured[0][1:], ("GET", "/healthz", None, None))
                self.assertEqual(
                    captured[1][1:],
                    ("GET", "/v2/platform/health", "Bearer exec-secret-ok", receipt_uuid),
                )
                self.assertEqual(captured[2][0], captured[3][0], "healthz and startup must share one socket")
                self.assertEqual(captured[2][1:], ("GET", "/healthz", None, None))
                self.assertEqual(
                    captured[3][1:],
                    ("POST", startup.STARTUP_ENDPOINT, "Bearer exec-secret-ok", receipt_uuid),
                )

                # Case 3: Disagreement between process-tree.json and FULLMAG_API_INSTANCE_ID env ->
                # fails closed before connecting, ZERO Bearer sent!
                captured.clear()
                with mock.patch.dict(
                    os.environ,
                    {
                        "FULLMAG_API_PORT": str(port),
                        "FULLMAG_API_AUTH_TOKEN": "exec-secret-disagree",
                        "FULLMAG_API_INSTANCE_ID": other_uuid,
                        "FULLMAG_BACKEND_RECEIPT_PATH": str(receipt_path),
                    },
                    clear=False,
                ):
                    os.environ.pop("FULLMAG_RUNTIME_CONTROL_ROOT", None)
                    os.environ.pop("FULLMAG_STATE_ROOT", None)
                    os.environ.pop("FULLMAG_RUNTIME_PROCESS_RECEIPT", None)
                    with self.assertRaises(startup.StartupScriptError):
                        startup._assert_no_active_session(api_base)
                    with self.assertRaises(startup.StartupScriptError):
                        startup.activate(auth, api_base=api_base)
                self.assertEqual(
                    captured,
                    [],
                    f"env/receipt UUID disagreement must fail closed before connecting: {captured!r}",
                )

                # Case 4: Symlink process-tree.json receipt -> fails closed before connecting!
                symlink_path = Path(tmpdir) / "symlink-process-tree.json"
                symlink_path.symlink_to(receipt_path)
                with mock.patch.dict(
                    os.environ,
                    {
                        "FULLMAG_API_PORT": str(port),
                        "FULLMAG_API_AUTH_TOKEN": "exec-secret-symlink",
                        "FULLMAG_BACKEND_RECEIPT_PATH": str(symlink_path),
                    },
                    clear=False,
                ):
                    os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                    os.environ.pop("FULLMAG_RUNTIME_CONTROL_ROOT", None)
                    os.environ.pop("FULLMAG_STATE_ROOT", None)
                    os.environ.pop("FULLMAG_RUNTIME_PROCESS_RECEIPT", None)
                    with self.assertRaises(startup.StartupScriptError):
                        startup._assert_no_active_session(api_base)
                self.assertEqual(captured, [])
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=2)

    def test_unpinned_loopback_or_foreign_healthz_listener_never_receives_auth_token(self) -> None:
        import http.server
        import threading

        received_requests: list[tuple[str, str | None]] = []

        class ForeignHandler(http.server.BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                received_requests.append((self.path, self.headers.get("Authorization")))
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(b'{"status":"ok","active_session":false}')

            def do_POST(self) -> None:
                received_requests.append((self.path, self.headers.get("Authorization")))
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(b'{}')

            def log_message(self, format: str, *args: object) -> None:
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), ForeignHandler)
        foreign_port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        auth = {
            "schema": startup.AUTHORIZATION_SCHEMA,
            "authorization": startup.AUTHORIZATION_KIND,
            "request_id": "unpinned-test-req",
            "source_sha256": "a" * 64,
            "source_relative": "models/scene.py",
            "source_size_bytes": 12,
            "container_script_path": "/opt/fullmag/source/models/scene.py",
            "container_source_root": "/opt/fullmag/source",
        }
        try:
            env = {"FULLMAG_API_AUTH_TOKEN": "secret-must-not-leak"}
            with mock.patch.dict(os.environ, env, clear=False):
                os.environ.pop("FULLMAG_API_PORT", None)
                bad_urls = [
                    f"http://127.0.0.1:{foreign_port}",
                    f"http://localhost:{foreign_port}",
                    "http://127.0.0.1:8081/extra",
                    "http://user@127.0.0.1:8081",
                    "http://127.0.0.1:8081?q=1",
                    "https://127.0.0.1:8081",
                    "http://example.org:8081",
                ]
                for url in bad_urls:
                    with self.subTest(url=url):
                        with self.assertRaises(startup.StartupScriptError):
                            startup._assert_no_active_session(url)
                        with self.assertRaises(startup.StartupScriptError):
                            startup.activate(auth, api_base=url)
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=2)

        self.assertEqual(
            received_requests,
            [],
            f"unpinned/foreign loopback listener MUST NEVER receive any request or auth token: {received_requests!r}",
        )

    def test_runtime_service_and_healthcheck_attach_bearer_token_on_pinned_probes(self) -> None:
        import importlib.util
        import http.server
        import sys
        import threading
        import urllib.request

        docker_dir = Path(__file__).resolve().parent.parent / "docker" / "all-in-one"
        rs_spec = importlib.util.spec_from_file_location(
            "fullmag_test_runtime_service", docker_dir / "runtime_service.py"
        )
        assert rs_spec is not None and rs_spec.loader is not None
        runtime_service = importlib.util.module_from_spec(rs_spec)
        sys.modules[rs_spec.name] = runtime_service
        rs_spec.loader.exec_module(runtime_service)

        hc_spec = importlib.util.spec_from_file_location(
            "fullmag_test_healthcheck", docker_dir / "healthcheck.py"
        )
        assert hc_spec is not None and hc_spec.loader is not None
        healthcheck = importlib.util.module_from_spec(hc_spec)
        sys.modules[hc_spec.name] = healthcheck
        hc_spec.loader.exec_module(healthcheck)

        # 1. Verify runtime_service._http_json confirms trusted FULLMAG_API_INSTANCE_ID
        #    via unauthenticated /healthz on the SAME keep-alive socket before sending
        #    Authorization, omits Authorization when FULLMAG_API_AUTH_TOKEN is unset,
        #    and fails closed without sending Authorization when FULLMAG_API_INSTANCE_ID
        #    is missing.
        rs_instance = "12345678-1234-4234-8234-123456789abc"
        rs_captured: list[tuple[int, str, str | None, str | None]] = []

        class ProbeHandler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self) -> None:
                rs_captured.append((
                    id(self.connection),
                    self.path,
                    self.headers.get("Authorization"),
                    self.headers.get("x-fullmag-api-instance"),
                ))
                if self.path == "/healthz":
                    body = b'{"status":"ok","service":"fullmag-api"}'
                    conn_header = (
                        "close"
                        if (self.headers.get("Connection") or "").lower() == "close"
                        else "keep-alive"
                    )
                else:
                    body = b'{"status":"ok"}'
                    conn_header = "close"
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("x-api-contract-version", "1.0.0")
                self.send_header("x-fullmag-api-instance", rs_instance)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", conn_header)
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, format: str, *args: object) -> None:
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), ProbeHandler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with mock.patch.dict(
                os.environ,
                {
                    "FULLMAG_API_AUTH_TOKEN": "  supervisor-secret  ",
                    "FULLMAG_API_INSTANCE_ID": rs_instance,
                },
                clear=False,
            ):
                status, _, payload = runtime_service._http_json(port, "/v2/platform/runtime-service")
                self.assertEqual(status, 200)
                self.assertEqual(payload, {"status": "ok"})
                runtime_service._http_json(port, "/healthz")
            with mock.patch.dict(
                os.environ, {"FULLMAG_API_AUTH_TOKEN": "  supervisor-secret  "}, clear=False
            ):
                os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                with self.assertRaises(runtime_service.RuntimeServiceError):
                    runtime_service._http_json(port, "/v2/platform/runtime-service")
            with mock.patch.dict(os.environ, {"FULLMAG_API_AUTH_TOKEN": "   "}, clear=False):
                os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                runtime_service._http_json(port, "/v2/platform/runtime-service")
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=2)

        self.assertEqual(len(rs_captured), 4, f"unexpected runtime_service requests: {rs_captured!r}")
        self.assertEqual(
            rs_captured[0][0],
            rs_captured[1][0],
            "runtime_service._http_json must reuse the exact same keep-alive socket",
        )
        self.assertEqual(rs_captured[0][1:], ("/healthz", None, None))
        self.assertEqual(
            rs_captured[1][1:],
            ("/v2/platform/runtime-service", "Bearer supervisor-secret", rs_instance),
        )
        self.assertEqual(rs_captured[2][1:], ("/healthz", None, None))
        self.assertEqual(rs_captured[3][1:], ("/v2/platform/runtime-service", None, None))

        # 2. Verify healthcheck._check_backend_readiness confirms the receipt's
        #    api_instance_id via unauthenticated /healthz on a single keep-alive
        #    socket before attaching Authorization to /v2/platform/runtime-service.
        hc_instance = "23456789-2345-4234-8234-23456789abcd"
        hc_captured: list[tuple[int, str, str | None, str | None]] = []

        class HealthcheckHandler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self) -> None:
                hc_captured.append((
                    id(self.connection),
                    self.path,
                    self.headers.get("Authorization"),
                    self.headers.get("x-fullmag-api-instance"),
                ))
                if self.path == "/healthz":
                    body = b'{"status":"ok","service":"fullmag-api"}'
                    conn_header = "keep-alive"
                else:
                    body = json.dumps({
                        "schema_version": "application_service_status.v1",
                        "configured": True,
                        "state": "ready",
                    }).encode("utf-8")
                    conn_header = "close"
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("x-api-contract-version", "1.0.0")
                self.send_header("x-fullmag-api-instance", hc_instance)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", conn_header)
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, format: str, *args: object) -> None:
                pass

        hc_server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), HealthcheckHandler)
        hc_port = hc_server.server_address[1]
        hc_thread = threading.Thread(target=hc_server.serve_forever, daemon=True)
        hc_thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="fullmag-hc-auth-") as tmpdir:
                receipt = Path(tmpdir) / "process-tree.json"
                receipt.write_text(
                    json.dumps({
                        "schema": "fullmag.docker-process-tree.v1",
                        "state": "ready",
                        "api_instance_id": hc_instance,
                    }),
                    encoding="utf-8",
                )
                with mock.patch.dict(
                    os.environ, {"FULLMAG_API_AUTH_TOKEN": "  healthcheck-secret  "}, clear=False
                ):
                    os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                    healthcheck._check_backend_readiness(receipt, api_port=hc_port)
        finally:
            hc_server.shutdown()
            hc_server.server_close()
            hc_thread.join(timeout=2)

        self.assertEqual(len(hc_captured), 2)
        self.assertEqual(
            hc_captured[0][0],
            hc_captured[1][0],
            "healthcheck must reuse the exact same keep-alive socket",
        )
        self.assertEqual(hc_captured[0][1:], ("/healthz", None, None))
        self.assertEqual(
            hc_captured[1][1:],
            ("/v2/platform/runtime-service", "Bearer healthcheck-secret", hc_instance),
        )

    def test_healthcheck_never_follows_redirects_or_leaks_bearer_token(self) -> None:
        import http.server
        import importlib.util
        import sys
        import threading

        docker_dir = Path(__file__).resolve().parent.parent / "docker" / "all-in-one"
        hc_spec = importlib.util.spec_from_file_location(
            "fullmag_test_healthcheck_redirect", docker_dir / "healthcheck.py"
        )
        assert hc_spec is not None and hc_spec.loader is not None
        healthcheck = importlib.util.module_from_spec(hc_spec)
        sys.modules[hc_spec.name] = healthcheck
        hc_spec.loader.exec_module(healthcheck)

        trap_requests: list[tuple[str, str | None]] = []

        class TrapHandler(http.server.BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                trap_requests.append((self.path, self.headers.get("Authorization")))
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(
                    json.dumps({
                        "schema_version": "application_service_status.v1",
                        "configured": True,
                        "state": "ready",
                    }).encode("utf-8")
                )

            def log_message(self, format: str, *args: object) -> None:
                pass

        trap_server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), TrapHandler)
        trap_port = trap_server.server_address[1]
        trap_thread = threading.Thread(target=trap_server.serve_forever, daemon=True)
        trap_thread.start()

        redirect_instance = "34567890-3456-4234-8234-34567890abcd"
        redirect_mode = {"endpoint": "/healthz"}

        class RedirectHandler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self) -> None:
                if self.path == redirect_mode["endpoint"]:
                    self.send_response(302)
                    self.send_header("Location", f"http://127.0.0.1:{trap_port}/steal")
                    self.send_header("Content-Length", "0")
                    self.send_header("Connection", "close")
                    self.end_headers()
                    return
                body = b'{"status":"ok","service":"fullmag-api"}'
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("x-api-contract-version", "1.0.0")
                self.send_header("x-fullmag-api-instance", redirect_instance)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "keep-alive")
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, format: str, *args: object) -> None:
                pass

        redirect_server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), RedirectHandler)
        redirect_port = redirect_server.server_address[1]
        redirect_thread = threading.Thread(target=redirect_server.serve_forever, daemon=True)
        redirect_thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="fullmag-hc-redirect-") as tmpdir:
                receipt = Path(tmpdir) / "process-tree.json"
                receipt.write_text(
                    json.dumps({
                        "schema": "fullmag.docker-process-tree.v1",
                        "state": "ready",
                        "api_instance_id": redirect_instance,
                    }),
                    encoding="utf-8",
                )
                with mock.patch.dict(
                    os.environ,
                    {"FULLMAG_API_AUTH_TOKEN": "healthcheck-secret-must-not-leak"},
                    clear=False,
                ):
                    os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                    for endpoint in ("/healthz", "/v2/platform/runtime-service"):
                        redirect_mode["endpoint"] = endpoint
                        with self.subTest(redirect_endpoint=endpoint):
                            with self.assertRaises(RuntimeError):
                                healthcheck._check_backend_readiness(
                                    receipt, api_port=redirect_port
                                )
        finally:
            redirect_server.shutdown()
            redirect_server.server_close()
            redirect_thread.join(timeout=2)
            trap_server.shutdown()
            trap_server.server_close()
            trap_thread.join(timeout=2)

        self.assertEqual(
            trap_requests,
            [],
            f"healthcheck.py MUST NEVER follow 3xx redirects or leak Bearer token: {trap_requests!r}",
        )


if __name__ == "__main__":
    unittest.main()
