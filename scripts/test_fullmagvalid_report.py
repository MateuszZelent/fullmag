import hashlib
import hmac
import http.server
import io
import json
import subprocess
import sys
import tempfile
import threading
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent / "ci"))
import fullmagvalid_report as fmv_rep  # noqa: E402
import verify_fullmagvalid_release_gate as fmv_gate  # noqa: E402


def read_json_request(handler: http.server.BaseHTTPRequestHandler) -> dict[str, object]:
    # Consume the POST before responding. Closing with unread bytes can reset the socket on Windows.
    length = int(handler.headers["Content-Length"])
    return json.loads(handler.rfile.read(length))


class FullMagValidReportTests(unittest.TestCase):
    def test_parses_python_unittest_and_node_tap_cases(self) -> None:
        sample = "\n".join(
            [
                "test_root_resolution (test_fullmag_storage.StorageTests) ... ok",
                "test_broken_path (test_fullmag_storage.StorageTests) ... FAIL",
                "test_optional (test_fullmag_storage.StorageTests) ... skipped 'win only'",
                "ok 1 - cleans control-room next dir safely",
                "not ok 2 - rejects traversal outside checkout",
            ]
        )
        cases = fmv_rep.parse_test_cases(sample, fallback_suite="node_guard")
        self.assertEqual(len(cases), 5)
        self.assertEqual(cases[0]["name"], "test_root_resolution")
        self.assertEqual(cases[0]["status"], "passed")
        self.assertEqual(cases[1]["status"], "failed")
        self.assertEqual(cases[2]["status"], "skipped")
        self.assertEqual(cases[3]["name"], "cleans control-room next dir safely")
        self.assertEqual(cases[3]["status"], "passed")
        self.assertEqual(cases[4]["status"], "failed")

    def test_builds_v1_report_with_github_actions_attempt_and_pr_metadata(self) -> None:
        env = {
            "GITHUB_ACTIONS": "true",
            "GITHUB_REPOSITORY": "MateuszZelent/fullmag",
            "GITHUB_SERVER_URL": "https://github.com",
            "GITHUB_RUN_ID": "987654",
            "GITHUB_RUN_ATTEMPT": "2",
            "GITHUB_JOB": "storage-guards",
            "GITHUB_WORKFLOW": "contract-guard",
            "GITHUB_HEAD_REF": "antigravity/fullmagvalid-v2",
            "GITHUB_REF": "refs/pull/42/merge",
            "GITHUB_ACTOR": "MateuszZelent",
            "RUNNER_OS": "Linux",
            "RUNNER_NAME": "GitHub Actions 7",
        }
        report = fmv_rep.build_report(
            scenario_id="contract-guard-storage",
            commit_sha="A" * 40,
            verdict="passed",
            cases=[{"name": "test_a", "suite_name": "s", "status": "passed", "duration_ms": 5, "message": None}],
            duration_ms=420,
            started_at="2026-12-07T12:00:00Z",
            finished_at="2026-12-07T12:00:01Z",
            env=env,
        )
        self.assertEqual(report["schema_version"], "fullmagvalid/ci-report-v1")
        self.assertEqual(report["commit_sha"], "a" * 40)
        self.assertEqual(report["external_run_id"], "987654")
        self.assertEqual(report["external_run_attempt"], 2)
        self.assertEqual(report["external_pr_number"], 42)
        self.assertEqual(report["ref_name"], "antigravity/fullmagvalid-v2")
        self.assertEqual(report["environment_id"], "env-github-ubuntu")
        self.assertEqual(
            report["external_job_url"],
            "https://github.com/MateuszZelent/fullmag/actions/runs/987654/attempts/2",
        )

    def test_cli_runs_command_and_writes_json_report(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out_file = Path(tmp) / "report.json"
            rc = fmv_rep.main(
                [
                    "--scenario-id",
                    "contract-guard-storage",
                    "--output",
                    str(out_file),
                    "--commit-sha",
                    "b" * 40,
                    "--cmd",
                    f"{sys.executable} -c \"print('test_ok (suite.T) ... ok')\"",
                ]
            )
            self.assertEqual(rc, 0)
            payload = json.loads(out_file.read_text(encoding="utf-8"))
            self.assertEqual(payload["verdict"], "passed")
            self.assertEqual(payload["commit_sha"], "b" * 40)
            self.assertEqual(len(payload["cases"]), 1)
            self.assertEqual(payload["cases"][0]["name"], "test_ok")

    def test_maybe_push_report_retries_transient_503_and_enforces_require_ingest(self) -> None:
        report = {"scenario_id": "contract-guard-storage", "verdict": "passed"}
        calls: list[tuple[str, str, dict[str, object]]] = []

        class MockIngestHandler(http.server.BaseHTTPRequestHandler):
            def do_POST(self) -> None:  # noqa: N802
                auth = self.headers.get("Authorization", "")
                calls.append((self.path, auth, read_json_request(self)))
                if len(calls) == 1:
                    self.send_response(503)
                    self.end_headers()
                    self.wfile.write(b"hub restarting")
                    return
                self.send_response(201)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(b'{"ok":true}')

            def log_message(self, format: str, *args: object) -> None:  # noqa: A002
                return

        srv = http.server.HTTPServer(("127.0.0.1", 0), MockIngestHandler)
        thread = threading.Thread(target=srv.serve_forever, daemon=True)
        thread.start()
        try:
            port = srv.server_address[1]
            ok = fmv_rep.maybe_push_report(
                report,
                {
                    "FULLMAGVALID_HUB_URL": f"http://127.0.0.1:{port}",
                    "FULLMAGVALID_CI_INGEST_TOKEN": "fmv_ci_least_priv_token",
                },
                require_ingest=True,
                retry_delay_s=0.01,
            )
            self.assertTrue(ok)
            self.assertEqual(len(calls), 2)
            for call in calls:
                self.assertEqual(call, ("/api/ingest/runs", "Bearer fmv_ci_least_priv_token", report))

            missing_ok = fmv_rep.maybe_push_report(
                report,
                {},
                require_ingest=True,
            )
            self.assertFalse(missing_ok)
        finally:
            srv.shutdown()
            srv.server_close()

    def test_release_gate_binds_the_signed_receipt_to_the_archive_checksums(self) -> None:
        commit = "b" * 40
        secret = "local-release-test"
        sums = b"a" * 64 + b"  fullmag-v1-linux-x86_64.tar.gz\n" + b"b" * 64 + b"  fullmag-v1-windows-x86_64.zip\n"
        digest = hashlib.sha256(sums).hexdigest()
        payload = {
            "schema_version": fmv_gate.RECEIPT_SCHEMA_V1,
            "git_commit": commit,
            "source_snapshot_sha256": digest,
            "scenarios": [{"verdict": "passed"}],
            "signature_algorithm": "hmac-sha256",
        }
        signature = hmac.new(secret.encode(), fmv_gate.canonicalize_receipt_payload(payload), hashlib.sha256).hexdigest()
        response = json.dumps({"receipt": {**payload, "signature": signature}}).encode()
        env = {
            "FULLMAGVALID_HUB_URL": "https://hub.invalid",
            "FULLMAGVALID_API_TOKEN": "local-test",
            "FULLMAGVALID_RELEASE_VERIFY_KEY": secret,
        }
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            checksums = root / "SHA256SUMS"
            for name, contents, expected in (
                ("match", sums, 0),
                ("rebuilt", sums.replace(b"b" * 64, b"c" * 64), 1),
                ("absent", None, 2),
            ):
                with self.subTest(name=name):
                    if contents is not None:
                        checksums.write_bytes(contents)
                    else:
                        checksums.unlink()
                    out = root / (name + ".json")
                    with patch.object(fmv_gate, "_open_url", return_value=io.BytesIO(response)) as send:
                        rc = fmv_gate.main(
                            ["--commit-sha", commit, "--sha256sums", str(checksums), "--output", str(out)],
                            env=env,
                        )
                    self.assertEqual(rc, expected)
                    self.assertEqual(out.exists(), expected == 0)
                    if contents is None:
                        send.assert_not_called()
                    else:
                        request = json.loads(send.call_args.args[0].data)
                        self.assertEqual(request["source_snapshot_sha256"], hashlib.sha256(contents).hexdigest())

    def test_release_gate_verifier_validates_hmac_ed25519_and_fail_closed_rules(self) -> None:
        commit_sha = "c" * 40
        snapshot_sha = "d" * 64
        secret = "release-hmac-secret-" + ("z" * 40)

        unsigned_receipt = {
            "schema_version": "fullmagvalid/release-qualification-receipt-v1",
            "receipt_id": "rqr_test001",
            "git_commit": commit_sha,
            "source_snapshot_sha256": snapshot_sha,
            "qualified_at": "2026-12-12T17:00:00Z",
            "hub_origin": "https://valid.fullmag.mzelent.pl:8443",
            "covered_lanes": ["fdm_cpu", "fdm_gpu", "fem_cpu", "fem_gpu"],
            "scenarios": [
                {
                    "scenario_id": "mumag-sp4",
                    "version_id": "mumag-sp4@v1",
                    "package_sha256": "e" * 64,
                    "lab_run_id": "run_1",
                    "attempt_id": "att_1",
                    "verdict": "passed",
                    "fidelity_status": "verified",
                    "visual_hygiene": "not_applicable",
                    "covered_lanes": ["fdm_cpu", "fdm_gpu", "fem_cpu", "fem_gpu"],
                    "executed_commit_sha": commit_sha,
                }
            ],
            "signature_algorithm": "hmac-sha256",
            "key_id": None,
        }
        canonical = json.dumps(unsigned_receipt, sort_keys=True, separators=(",", ":")).encode("utf-8")
        hmac_sig = hmac.new(secret.encode("utf-8"), canonical, hashlib.sha256).hexdigest()
        signed_receipt = {**unsigned_receipt, "signature": hmac_sig}
        self.assertTrue(
            fmv_gate.verify_receipt_signature(signed_receipt, secret, expected_commit_sha=commit_sha)
        )
        self.assertFalse(
            fmv_gate.verify_receipt_signature(signed_receipt, "wrong-secret", expected_commit_sha=commit_sha)
        )

        # Verify Ed25519 signature via openssl
        with tempfile.TemporaryDirectory() as key_tmp:
            priv_pem_path = Path(key_tmp) / "ed25519_priv.pem"
            pub_pem_path = Path(key_tmp) / "ed25519_pub.pem"
            msg_path = Path(key_tmp) / "msg.bin"
            sig_path = Path(key_tmp) / "sig.bin"
            subprocess.run(
                ["openssl", "genpkey", "-algorithm", "ED25519", "-out", str(priv_pem_path)],
                check=True,
                capture_output=True,
            )
            subprocess.run(
                ["openssl", "pkey", "-in", str(priv_pem_path), "-pubout", "-out", str(pub_pem_path)],
                check=True,
                capture_output=True,
            )
            ed_unsigned = {**unsigned_receipt, "signature_algorithm": "ed25519"}
            ed_canonical = json.dumps(ed_unsigned, sort_keys=True, separators=(",", ":")).encode("utf-8")
            msg_path.write_bytes(ed_canonical)
            subprocess.run(
                [
                    "openssl",
                    "pkeyutl",
                    "-sign",
                    "-inkey",
                    str(priv_pem_path),
                    "-rawin",
                    "-in",
                    str(msg_path),
                    "-out",
                    str(sig_path),
                ],
                check=True,
                capture_output=True,
            )
            ed_receipt = {**ed_unsigned, "signature": sig_path.read_bytes().hex()}
            pub_pem = pub_pem_path.read_text(encoding="utf-8")
            self.assertTrue(
                fmv_gate.verify_receipt_signature(ed_receipt, pub_pem, expected_commit_sha=commit_sha)
            )
            # Algorithm confusion guard: forging hmac-sha256 with public PEM must fail
            forged = {**ed_receipt, "signature_algorithm": "hmac-sha256"}
            self.assertFalse(
                fmv_gate.verify_receipt_signature(forged, pub_pem, expected_commit_sha=commit_sha)
            )

        # Fail-closed when FULLMAGVALID_HUB_URL is missing on publish=true, is_prerelease=false
        with tempfile.TemporaryDirectory() as tmp:
            out_path = Path(tmp) / "receipt.json"
            blocked_rc = fmv_gate.main(
                ["--commit-sha", commit_sha, "--output", str(out_path)],
                env={"FULLMAG_RELEASE_PUBLISH": "true", "FULLMAG_RELEASE_IS_PRERELEASE": "false"},
            )
            self.assertEqual(blocked_rc, 1)
            self.assertFalse(out_path.exists())

            prerelease_rc = fmv_gate.main(
                ["--commit-sha", commit_sha, "--output", str(out_path)],
                env={"FULLMAG_RELEASE_PUBLISH": "true", "FULLMAG_RELEASE_IS_PRERELEASE": "true"},
            )
            self.assertEqual(prerelease_rc, 0)

            # Live HTTP server check (200 + dossier.zip, and 409 block)
            zip_buf = io.BytesIO()
            with zipfile.ZipFile(zip_buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
                zf.writestr("release-qualification-receipt.json", json.dumps(signed_receipt))
            dossier_bytes = zip_buf.getvalue()
            mode_state = {"block": False}
            requests: list[dict[str, object]] = []

            class MockHubHandler(http.server.BaseHTTPRequestHandler):
                def do_POST(self) -> None:  # noqa: N802
                    requests.append(read_json_request(self))
                    if mode_state["block"]:
                        self.send_response(409)
                        self.send_header("Content-Type", "application/json")
                        self.end_headers()
                        self.wfile.write(b'{"code":"RELEASE_GATE_BLOCKED"}')
                        return
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.end_headers()
                    self.wfile.write(json.dumps({"receipt": signed_receipt}).encode("utf-8"))

                def do_GET(self) -> None:  # noqa: N802
                    self.send_response(200)
                    self.send_header("Content-Type", "application/zip")
                    self.end_headers()
                    self.wfile.write(dossier_bytes)

                def log_message(self, format: str, *args: object) -> None:  # noqa: A002
                    return

            hub_srv = http.server.HTTPServer(("127.0.0.1", 0), MockHubHandler)
            t = threading.Thread(target=hub_srv.serve_forever, daemon=True)
            t.start()
            try:
                hub_port = hub_srv.server_address[1]
                dossier_out = Path(tmp) / "dossier.zip"
                ok_rc = fmv_gate.main(
                    [
                        "--commit-sha",
                        commit_sha,
                        "--source-snapshot-sha256",
                        snapshot_sha,
                        "--output",
                        str(out_path),
                        "--dossier-output",
                        str(dossier_out),
                    ],
                    env={
                        "FULLMAGVALID_HUB_URL": f"http://127.0.0.1:{hub_port}",
                        "FULLMAGVALID_API_TOKEN": "fmv_op_tok",
                        "FULLMAGVALID_RELEASE_VERIFY_KEY": secret,
                    },
                )
                self.assertEqual(ok_rc, 0)
                self.assertTrue(out_path.is_file())
                self.assertTrue(dossier_out.is_file())

                mode_state["block"] = True
                fail_rc = fmv_gate.main(
                    ["--commit-sha", commit_sha, "--output", str(Path(tmp) / "blocked.json")],
                    env={
                        "FULLMAGVALID_HUB_URL": f"http://127.0.0.1:{hub_port}",
                        "FULLMAGVALID_API_TOKEN": "fmv_op_tok",
                        "FULLMAGVALID_RELEASE_VERIFY_KEY": secret,
                    },
                )
                self.assertEqual(fail_rc, 1)
                self.assertEqual(requests, [
                    {"git_commit": commit_sha, "source_snapshot_sha256": snapshot_sha},
                    {"git_commit": commit_sha, "source_snapshot_sha256": None},
                ])
            finally:
                hub_srv.shutdown()
                hub_srv.server_close()


if __name__ == "__main__":
    unittest.main()
