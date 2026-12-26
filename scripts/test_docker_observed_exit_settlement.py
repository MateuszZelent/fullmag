"""Settlement must consume exactly the verified nonzero exit, never another task."""
import copy
from pathlib import Path
import unittest

from test_docker_observed_exit import collect, observed
import docker_volume_observed_exit as v4


def request():
    ledger, docs = observed()
    pin = collect(ledger, docs)
    return dict(claimed_interruption_build=pin, claimed_build_pin_sha256="b" * 64,
                owner_sha256="a" * 64, process_receipt_sha256="f" * 64,
                package_receipt_sha256="e" * 64, run_id="run-one", task_id="task-one",
                backend_container_id="1" * 64, backend_started_at="then", image_id="sha256:" + "d" * 64,
                source_root="/worktrees/selected", compose_project="project", verify_only=True,
                controller_sha256="d" * 64)


def acknowledgement(req):
    return dict(status="verified" if req["verify_only"] else "settled", run_id="run-one",
                task_id="task-one", attempt_id="attempt-one",
                receipt_id=v4.receipt_name(req["claimed_interruption_build"]["identity"]),
                exit_code=1, retry_scheduled=False)


class ObservedExitControllerTests(unittest.TestCase):
    def test_only_the_dedicated_non_dispatch_entrypoint(self):
        req = request()
        config = dict(store_root="/state/session", compute_pool_id="compute",
                      host_execution=dict(compute_max_concurrency=1))
        command = v4.native_command(req, "/pkg/bin/fullmag-api-accepted-supervisor",
                                    "/cfg", "e"*64, config)
        self.assertEqual(command[1], "--settle-observed-exit")
        self.assertEqual(command[-1], "--verify-only")
        self.assertNotIn("--worker-executable", command)
        rust = Path("crates/fullmag-api/src/observed_exit_settlement.rs")
        import re
        options = re.findall(r'"(--[a-z][a-z0-9-]+)"', rust.read_text().split("fn pinned(")[0])
        self.assertEqual(set(command[2::2]), set(options))
        self.assertEqual(len(command[2::2]), len(set(options)))
        req["verify_only"] = False
        self.assertEqual(v4.native_command(req, command[0], "/cfg", "e"*64, config), command[:-1])
        compile(v4.controller_code(), "<observed-exit>", "exec")

    def test_strict_native_acknowledgement(self):
        req = request()
        for verify in (True, False):
            req["verify_only"] = verify
            ack = acknowledgement(req)
            v4.validate_ack(req, ack, 1)
            for key, value in (("status", "completed"), ("task_id", "other"), ("run_id", "other"),
                               ("attempt_id", "other"), ("receipt_id", "other"), ("exit_code", True),
                               ("exit_code", 0), ("exit_code", 17), ("retry_scheduled", 0),
                               ("retry_scheduled", True)):
                with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                    v4.validate_ack(req, dict(ack, **{key: value}), 1)

    def test_apply_requires_successful_verification_of_the_same_inputs(self):
        req = request()
        attempt = "1" * 32
        proof = dict(schema="fullmag.docker-build-operation.v1", phase="observed-exit-verify",
                     state="succeeded", attempt=attempt, compose_project="project",
                     control_volume="volume", inputs=v4.public_inputs(req),
                     observed_exit=dict(state="verified", native=acknowledgement(req),
                                        effects_sha256="3" * 64, after_sha256="3" * 64,
                                        request_sha256=v4.request_digest(dict(req, result_path="/verify")),
                                        native_invoked=True, native_exit_code=0, exit_code=1))
        req["verify_only"] = False
        self.assertEqual(v4.verified_effects(req, proof, attempt, "volume", "/verify"), "3" * 64)
        with self.assertRaises(ValueError):
            v4.verified_effects(req, proof, attempt, "volume", "/other")
        for key in ("owner_sha256", "backend_started_at", "image_id", "package_receipt_sha256",
                    "controller_sha256", "claimed_build_pin_sha256", "source_root", "task_id"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                v4.verified_effects(dict(req, **{key:"other"}), proof, attempt, "volume", "/verify")
        for key in ("state", "attempt", "phase", "compose_project", "control_volume"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                v4.verified_effects(req, dict(proof, **{key:"other"}), attempt, "volume", "/verify")
        for key in ("request_sha256", "after_sha256", "native_invoked", "native_exit_code", "exit_code"):
            broken = copy.deepcopy(proof)
            broken["observed_exit"].pop(key, None)
            with self.subTest(missing=key), self.assertRaises(ValueError):
                v4.verified_effects(req, broken, attempt, "volume", "/verify")
        changed = copy.deepcopy(proof)
        changed["observed_exit"]["native"]["retry_scheduled"] = True
        with self.assertRaises(ValueError):
            v4.verified_effects(req, changed, attempt, "volume", "/verify")

    def test_rejection_and_uncertain_side_effects_are_different(self):
        req = request()
        result = dict(state="rejected", request_sha256="1"*64, native_invoked=True,
                      native_exit_code=1, effects_sha256="3"*64, after_sha256="3"*64)
        self.assertEqual(v4.phase_result(req, result, "1"*64), "rejected")
        for field in ("after_sha256", "request_sha256", "native_exit_code", "native_invoked"):
            with self.subTest(field=field), self.assertRaises(ValueError):
                v4.phase_result(req, dict(result, **{field:None}), "1"*64)
        with self.assertRaises(ValueError):
            v4.phase_result(req, dict(result, state="settled"), "1"*64)

    def test_success_requires_independent_confirmation_of_both_releases(self):
        req = request()
        req["verify_only"] = False
        result = dict(state="settled", request_sha256="1"*64, native_invoked=True,
                      native_exit_code=0, native=acknowledgement(req), exit_code=1, effects_sha256="3"*64,
                      postcondition=dict(release_sha256="2"*64, receipt_sha256="4"*64,
                                         catalog_sha256="5"*64, lease_sha256="6"*64))
        req["expected_effects_sha256"] = "3"*64
        self.assertEqual(v4.phase_result(req, result, "1"*64), "settled")
        for field in result["postcondition"]:
            broken = copy.deepcopy(result)
            del broken["postcondition"][field]
            with self.subTest(field=field), self.assertRaises(ValueError):
                v4.phase_result(req, broken, "1"*64)

    def test_confirm_requires_the_same_archived_wait_failure_and_actual_host_proof(self):
        from contextlib import nullcontext
        import hashlib
        import json
        import os
        from tempfile import TemporaryDirectory
        from types import SimpleNamespace
        from unittest.mock import patch
        from test_docker_claimed_build import raw
        req = request()
        req["verify_only"] = False
        native = acknowledgement(req)
        rid = native["receipt_id"]
        pin = req["claimed_interruption_build"]
        claim = pin["identity"]
        ledger, docs = observed()
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            store = root / "store"
            run = store / "runs" / claim["run_id"]
            services = root / "service"
            paths = SimpleNamespace(store=store, config=root / "config")
            runtime = SimpleNamespace(process_receipt_path=lambda p: root / "process",
                                      runtime_services_root=lambda p: services)
            backend = SimpleNamespace(PROVENANCE_PATH=root / "provenance")
            before = {}
            def write(path, content, previous=False):
                path.parent.mkdir(parents=True, exist_ok=True)
                payload = raw(content)
                path.write_bytes(payload)
                digest = hashlib.sha256(payload).hexdigest()
                if previous:
                    before[str(path)] = digest
                return digest

            for p in (paths.config, services / "OWNER.json", root / "process", backend.PROVENANCE_PATH):
                write(p, {}, True)
            archive = store / "worker-exit-observations" / rid
            for role, binding in pin["files"].items():
                slot_file = role in ("supervisor_slot", "worker_identity", "observation", "cleanup")
                binding["path"] = str((store / "slot" if slot_file else run) / role)
                write(archive / role if slot_file else run / role, docs[role])
            journal = run / "coordinator_journal" / "claim"
            write(journal / "previous.json", dict(direction="command"), True)
            event = {k:claim[k] for k in ("run_id", "task_id", "attempt_id", "ownership_epoch", "lease_token")}
            failure = dict(kind="failed", retryable=True, reason="solver stopped")
            event.update(direction="event", terminal=True, payload=dict(
                message=dict(direction="event", envelope=dict(event=failure))))
            write(journal / "final.json", event)
            docs["catalog"]["tasks"][0]["lifecycle"] = "failed"
            write(run / "catalog", docs["catalog"])
            lease = dict(docs["lease"], state="released")
            write(run / "lease", lease)
            saved = {k:claim[k] for k in ("run_id", "task_id", "attempt_id", "ownership_epoch",
                                          "lease_token", "resource_id")}
            saved.update(termination_evidence=dict(kind="wait_status"), status_success=False, timed_out=False,
                         stop_requested=False, receipt_id=rid, lease_heartbeat_sequence=lease["heartbeat_sequence"],
                         process_id=docs["observation"]["process_id"], failure_reason=failure["reason"],
                         process_start_token=docs["observation"]["process_start_token"], exit_code=1)
            write(run / "worker_process_exit_receipts" / (rid + ".json"), saved)
            row, = ledger["reservations"]
            proof = dict(schema_version="host_resource_release_proof.v1", kind="worker",
                         request_sha256=claim["reservation_request_sha256"], host_id=claim["host_id"],
                         store_id=claim["store_id"], worker_receipt=saved, released_worker_lease=lease)

            def publish(value):
                digest = hashlib.sha256(raw(value)).hexdigest()
                write(root / "proofs" / (digest + ".json"), value)
                row.update(state="released", release_proof_sha256=digest)
                write(root / "HOST_RESOURCE_LEDGER.json", ledger)
                return digest

            def check():
                return v4.confirm_settlement(req, before, native)
            with patch.dict(v4.confirm_settlement.__globals__, dict(
                    runtime=runtime, backend=backend, os=os, read=Path.read_bytes,
                    runtime_locks=lambda: nullcontext(paths), claimed_build_locks=lambda *a: nullcontext())), \
                    patch.dict(os.environ, FULLMAG_HOST_LEDGER_ROOT=str(root)):
                digest = publish(proof)
                self.assertEqual(check()["release_sha256"], digest)
                for key in ("kind", "request_sha256", "host_id", "store_id", "worker_receipt", "released_worker_lease"):
                    with self.subTest(key=key), self.assertRaises(ValueError):
                        publish(dict(proof, **{key:"other"}))
                        check()
                digest = publish(proof)
                write(root / "proofs" / (digest + ".json"), {})
                with self.assertRaises(ValueError):
                    check()
                publish(proof)
                for field, value in (("terminal", False), ("lease_token", "other"), ("task_id", "other")):
                    write(journal / "final.json", dict(event, **{field:value}))
                    with self.subTest(field=field), self.assertRaises(ValueError):
                        check()
                write(journal / "final.json", event)
                write(archive / "observation", {"unix_wait_status": 0})
                with self.assertRaises(ValueError):
                    check()

    def test_only_observations_can_retry_after_the_child_exits(self):
        import json
        import os
        from types import SimpleNamespace
        from unittest.mock import Mock, patch
        for verify in (True, False):
            for transient in (True, False):
                req = request()
                req.update(verify_only=verify, request_sha256="7"*64, result_path="/result",
                           expected_effects_sha256=v4.hashlib.sha256(b"{}").hexdigest())
                ack = acknowledgement(req)
                snapshot = ({}, ["one"], 1)
                error = BlockingIOError() if transient else ValueError("evidence changed")
                post = dict(release_sha256="2"*64, receipt_sha256="4"*64,
                            catalog_sha256="5"*64, lease_sha256="6"*64)
                observe = Mock(side_effect=[snapshot, error, snapshot] if verify else [snapshot])
                confirm = Mock(side_effect=[error, post])
                write = Mock()
                child = Mock(return_value=SimpleNamespace(stdout=json.dumps(ack).encode(),
                                                           stderr=b"", returncode=0))
                clock = Mock()
                clock.monotonic.return_value = 10
                with self.subTest(verify=verify, transient=transient), patch.dict(
                        os.environ, FULLMAG_COMPOSE_PROJECT=req["compose_project"],
                        FULLMAG_SOURCE_HOST_ROOT=req["source_root"]), patch.dict(
                        v4.invoke.__globals__, dict(os=os, time=clock, backend=SimpleNamespace(_write_json=write),
                                                 observe=observe, confirm_settlement=confirm,
                                                 subprocess=SimpleNamespace(run=child))):
                    v4.invoke(req)
                    child.assert_called_once()
                    write.assert_called_once()
                    result = write.call_args.args[1]
                    self.assertEqual(result.get("native"), ack)
                    self.assertEqual(result["state"], ack["status"] if transient else "uncertain")
                    self.assertEqual(clock.sleep.call_count, int(transient))
                    if transient:
                        self.assertEqual(v4.phase_result(req, result, req["request_sha256"]), ack["status"])

    def test_retry_budget_is_bounded_even_for_busy_postcondition_locks(self):
        from unittest.mock import Mock, patch
        busy = Mock(side_effect=BlockingIOError())
        clock = Mock()
        clock.monotonic.side_effect = [10., 11., 111., 112.]
        with patch.dict(v4.invoke.__globals__, dict(time=clock)), self.assertRaises(BlockingIOError):
            v4.read_with_retry(busy)
        self.assertEqual(busy.call_count, 2)
        clock.sleep.assert_called_once()

    def test_cli_separates_v4_verification_settlement_and_legacy_requests(self):
        import contextlib
        import io
        from unittest.mock import patch
        import docker_volume_claimed_interruption as claims
        req = request()
        req["claimed_build_pin"] = "verification/claimed-interruption/" + "1"*32 + "/build-pin.json"
        argv = []
        for key in ("source_root", "image_id", "backend_container_id", "owner_sha256", "process_receipt_sha256",
                    "claimed_build_pin", "claimed_build_pin_sha256", "run_id", "task_id", "package_receipt_sha256"):
            argv.extend(["--" + key.replace("_","-"), req[key]])
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            with patch.object(v4, "run", return_value={"state":"verified"}) as action:
                self.assertEqual(claims.main(["verify-observed-exit", *argv]), 0)
                self.assertEqual(action.call_args.args[0].phase, "verify-observed-exit")
                self.assertEqual(claims.main(["settle-observed-exit", *argv, "--verification-attempt",
                                              "1"*32, "--verification-sha256", "a"*64]), 0)
                self.assertEqual(action.call_args.args[0].phase, "settle-observed-exit")
            with patch.object(v4, "require_host"), patch.object(v4.repair, "inspect_one") as inspect:
                for phase, extra in (("verify-observed-exit", ["--candidate-basename","pkg"]),
                                     ("verify-observed-exit", ["--verification-attempt","1"*32]),
                                     ("settle-observed-exit", []),
                                     ("settle-observed-exit", ["--verification-attempt","1"*32])):
                    with self.subTest(phase=phase, extra=extra), self.assertRaises(SystemExit):
                        claims.main([phase, *argv, *extra])
                inspect.assert_not_called()
            for phase in ("prepare-request", "verify-prepare", "collect-build-pin", "collect-request"):
                with self.subTest(phase=phase), patch.object(claims, "require_host"), \
                        patch.object(claims, "prepare_request") as legacy, self.assertRaises(SystemExit):
                    claims.main([phase, *argv])
                legacy.assert_not_called()
