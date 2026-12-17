"""Unit tests for pre-compose docker_capture failure reconciliation."""
from __future__ import annotations

import base64
import json
import subprocess
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import docker_volume_precompose_timeout_reconcile as reconcile
from docker_build_control import BuildControlError, canonical
from docker_volume_reconcile import digest

ATTEMPT = "48da0492d38f4bfcacc92224f73d96b9"
PROJECT = "fullmag-worktree-mtj-m3-2-voronoi-energy-49271f166cd1978a"
NETWORK = PROJECT + "_fullmag"
CONTROL_VOLUME = "fullmag-build-control-" + PROJECT + "-56345d97493da74e"
MOUNTPOINT = "/var/lib/docker/volumes/" + CONTROL_VOLUME + "/_data"
ENGINE_ID = "bbe1fe54-45e5-4720-8acd-ba51dfc90a22"
IDENTITY = {
    "project_name": PROJECT,
    "network_name": NETWORK,
    "project_id": "fullmag-b29b72e8e8a9dfe0",
    "worktree_id": "mtj-m3-2-voronoi-energy-49271f166cd1978a",
    "checkout_kind": "worktree",
    "source_root": "/work/mtj-m3-2-voronoi-energy",
    "registered_name": "mtj-m3-2-voronoi-energy-49271f166cd1978a",
}


def base_receipt(**overrides) -> dict[str, object]:
    doc: dict[str, object] = {
        "schema": "fullmag.docker-build-operation.v1",
        "phase": "development",
        "state": "outcome-unknown-resources-retained",
        "attempt": ATTEMPT,
        "compose_project": PROJECT,
        "control_volume": CONTROL_VOLUME,
        "helper_container": "fullmag-control-" + ATTEMPT,
        "error": reconcile.EXPECTED_ERROR,
        "inputs": {
            "source_root": IDENTITY["source_root"],
            "source_project_id": IDENTITY["project_id"],
            "source_worktree_id": IDENTITY["worktree_id"],
            "source_checkout_kind": IDENTITY["checkout_kind"],
        },
    }
    doc.update(overrides)
    return doc


def helper_doc() -> dict[str, object]:
    return {
        "Id": "a" * 64,
        "Name": "/fullmag-control-" + ATTEMPT,
        "Image": "sha256:" + "e" * 64,
        "Config": {
            "Labels": {
                "com.docker.compose.project": PROJECT,
                "com.docker.compose.service": "build-control",
                "org.fullmag.source.project-id": IDENTITY["project_id"],
                "org.fullmag.source.worktree-id": IDENTITY["worktree_id"],
                "org.fullmag.source.checkout-kind": IDENTITY["checkout_kind"],
                "org.fullmag.compose.project": PROJECT,
            }
        },
        "HostConfig": {"NetworkMode": "none"},
        "State": {"Running": True},
        "NetworkSettings": {"Networks": {}},
        "Mounts": [],
    }


class FakeControl:
    def __init__(self, files: dict[str, bytes]) -> None:
        self.project = PROJECT
        self.volume = CONTROL_VOLUME
        self.namespace = None
        self.shared_labels = {"com.fullmag.compose.project": PROJECT}
        self.files = dict(files)

    def path(self, relative: str) -> str:
        return "/control/" + relative.lstrip("/")

    def helper_args(self, script: str) -> list[str]:
        return ["helper", script]


class PrecomposeTimeoutReconcileTests(unittest.TestCase):
    def test_validate_precompose_receipt_rejects_wrong_error_or_post_boundary_keys(self):
        validate = reconcile.validate_precompose_receipt
        self.assertEqual(
            validate(
                base_receipt(),
                attempt=ATTEMPT,
                project=PROJECT,
                volume=CONTROL_VOLUME,
                identity=IDENTITY,
            ),
            reconcile.EXPECTED_ERROR,
        )
        for bad in (
            base_receipt(error="all predefined address pools have been fully subnetted"),
            base_receipt(compose_preflight="PASS"),
            base_receipt(config_sha256="b" * 64),
            base_receipt(backend_container_id="c" * 64),
            base_receipt(phase="activation"),
        ):
            with self.subTest(bad=bad), self.assertRaises(BuildControlError):
                validate(
                    bad,
                    attempt=ATTEMPT,
                    project=PROJECT,
                    volume=CONTROL_VOLUME,
                    identity=IDENTITY,
                )

    def _run_reconcile(self, files: dict[str, bytes], *, apply: bool, extra_containers=None):
        control = FakeControl(files)
        receipt_sha = digest(files[f"development/attempts/{ATTEMPT}/receipt.json"])
        args = argparse_ns(apply=apply, receipt_sha256=receipt_sha)
        helper_id = "a" * 64
        containers = [helper_doc()]
        if extra_containers:
            containers.extend(extra_containers)

        def fake_read_raw(ctrl, rel, optional=False):
            if rel in ctrl.files:
                return ctrl.files[rel]
            if optional:
                return None
            raise BuildControlError("missing: " + rel)

        def fake_docker_capture(*cmd, allow_failure=False):
            if cmd[:2] == ("info", "--format"):
                return SimpleNamespace(returncode=0, stdout=(ENGINE_ID + "\n").encode(), stderr=b"")
            if cmd[:2] == ("network", "inspect"):
                return SimpleNamespace(
                    returncode=1,
                    stdout=b"[]",
                    stderr=f"Error response from daemon: network {NETWORK} not found".encode(),
                )
            raise AssertionError(f"unexpected docker_capture: {cmd}")

        def fake_bounded_capture(argv, data=b"", timeout=60):
            script = argv[-1]
            if "find '" in script:
                return SimpleNamespace(returncode=0, stdout=f"{ATTEMPT}\td\n".encode(), stderr=b"")
            # Apply CAS transaction
            encoded_lines = [line for line in data.decode("utf-8").splitlines() if line]
            root = f"development/attempts/{ATTEMPT}"
            # Keep deterministic order matching _cas_script publication_documents:
            # archive, proof, result, prepared
            payloads = [base64.b64decode(line.encode("ascii")) for line in encoded_lines]
            self.assertEqual(len(payloads), 4)
            control.files[root + "/unknown-receipt.json"] = payloads[0]
            control.files[root + "/reconciliation/precompose-timeout-proof.json"] = payloads[1]
            control.files[root + "/reconciliation/result.json"] = payloads[2]
            control.files[root + "/reconciliation/prepared.json"] = payloads[3]
            control.files[root + "/receipt.json"] = payloads[2]
            control.files["development/current.json"] = payloads[2]
            control.files[root + "/terminal.json"] = payloads[2]
            control.files.pop("active", None)
            return SimpleNamespace(returncode=0, stdout=b"", stderr=b"")

        with (
            patch.object(reconcile, "_identity_and_control", return_value=(Path(IDENTITY["source_root"]), IDENTITY, control)),
            patch.object(reconcile, "read_raw", side_effect=fake_read_raw),
            patch.object(reconcile, "docker_capture", side_effect=fake_docker_capture),
            patch.object(reconcile, "bounded_capture", side_effect=fake_bounded_capture),
            patch.object(
                reconcile,
                "_control_volume_evidence",
                return_value={"control_volume_fingerprint": "f" * 64, "control_volume_mountpoint": MOUNTPOINT},
            ),
            patch.object(reconcile, "_validate_helper", return_value=(helper_doc(), helper_id)),
            patch.object(reconcile, "_validate_helper_logged", return_value="READY\nLOGGED\n"),
            patch.object(reconcile, "_container_inventory", return_value=containers),
            patch.object(reconcile, "_probe_helper_absence", return_value="d" * 64),
            patch.object(reconcile.time, "sleep", return_value=None),
        ):
            return reconcile.reconcile(args), control

    def test_preview_and_apply_publish_failure_only_receipts(self):
        raw_receipt = canonical(base_receipt()) + b"\n"
        files = {
            f"development/attempts/{ATTEMPT}/receipt.json": raw_receipt,
            "active": (ATTEMPT + "\n").encode(),
        }
        preview, ctrl_preview = self._run_reconcile(files, apply=False)
        self.assertEqual(preview["state"], "validated-only")
        self.assertIn("active", ctrl_preview.files)
        self.assertNotIn("development/current.json", ctrl_preview.files)

        applied, ctrl_applied = self._run_reconcile(files, apply=True)
        self.assertEqual(applied["state"], "failed-confirmed")
        self.assertNotIn("active", ctrl_applied.files)
        self.assertNotIn("development/verified.json", ctrl_applied.files)
        result = json.loads(ctrl_applied.files[f"development/attempts/{ATTEMPT}/terminal.json"])
        self.assertEqual(result["state"], "failed-confirmed")
        self.assertEqual(result["build_data_qualification"], "NOT VERIFIED")
        self.assertEqual(result["reconciliation"]["schema"], reconcile.SCHEMA)

    def test_group_ledger_probe_timeout_allows_only_a_precompose_failure(self):
        error = reconcile.EXPECTED_ERROR.replace("30s", "120s")
        receipt = base_receipt(error=error, ledger_profile="group-ledger-v1")
        key = f"development/attempts/{ATTEMPT}/receipt.json"
        files = {key: canonical(receipt), "active": (ATTEMPT + "\n").encode()}
        preview, _ = self._run_reconcile(files, apply=False)
        self.assertEqual(preview["state"], "validated-only")
        for change in ({"ledger_profile": "host-ledger-v1"}, {"error": error.replace("120s", "90s")},
                       {"compose_preflight": "PASS"}):
            with self.subTest(change=change), self.assertRaises(BuildControlError):
                self._run_reconcile({**files, key: canonical({**receipt, **change})}, apply=False)
        for blocker in ("compose.json", "group-ledger.json"):
            with self.subTest(blocker=blocker), self.assertRaises(BuildControlError):
                self._run_reconcile({**files, f"development/attempts/{ATTEMPT}/{blocker}": b"{}"}, apply=False)

    def test_rejects_when_compose_or_group_ledger_exists(self):
        raw_receipt = canonical(base_receipt()) + b"\n"
        for blocker in ("compose.json", "group-ledger.json"):
            files = {
                f"development/attempts/{ATTEMPT}/receipt.json": raw_receipt,
                f"development/attempts/{ATTEMPT}/{blocker}": b"{}",
                "active": (ATTEMPT + "\n").encode(),
            }
            with self.subTest(blocker=blocker), self.assertRaises(BuildControlError):
                self._run_reconcile(files, apply=False)

    def test_rejects_when_service_container_present(self):
        raw_receipt = canonical(base_receipt()) + b"\n"
        files = {
            f"development/attempts/{ATTEMPT}/receipt.json": raw_receipt,
            "active": (ATTEMPT + "\n").encode(),
        }
        rogue = {
            "Id": "b" * 64,
            "Name": "/" + PROJECT + "-backend-1",
            "Config": {"Labels": {"com.docker.compose.project": PROJECT}},
            "HostConfig": {},
            "State": {"Running": True},
            "NetworkSettings": {"Networks": {}},
            "Mounts": [],
        }
        with self.assertRaises(BuildControlError):
            self._run_reconcile(files, apply=False, extra_containers=[rogue])

    def test_rejects_mismatched_digest_or_unlogged_helper(self):
        raw_receipt = canonical(base_receipt()) + b"\n"
        files = {
            f"development/attempts/{ATTEMPT}/receipt.json": raw_receipt,
            "active": (ATTEMPT + "\n").encode(),
        }
        control = FakeControl(files)
        bad_args = argparse_ns(apply=False, receipt_sha256="0" * 64)
        with (
            patch.object(
                reconcile,
                "_identity_and_control",
                return_value=(Path(IDENTITY["source_root"]), IDENTITY, control),
            ),
            patch.object(reconcile, "read_raw", side_effect=lambda c, r, optional=False: c.files.get(r)),
            patch.object(
                reconcile,
                "docker_capture",
                return_value=SimpleNamespace(returncode=0, stdout=(ENGINE_ID + "\n").encode(), stderr=b""),
            ),
            patch.object(
                reconcile,
                "_control_volume_evidence",
                return_value={"control_volume_fingerprint": "f" * 64, "control_volume_mountpoint": MOUNTPOINT},
            ),
            self.assertRaisesRegex(BuildControlError, "digest differs"),
        ):
            reconcile.reconcile(bad_args)

        good_args = argparse_ns(apply=False, receipt_sha256=digest(raw_receipt))
        with (
            patch.object(
                reconcile,
                "_identity_and_control",
                return_value=(Path(IDENTITY["source_root"]), IDENTITY, control),
            ),
            patch.object(reconcile, "read_raw", side_effect=lambda c, r, optional=False: c.files.get(r)),
            patch.object(
                reconcile,
                "docker_capture",
                return_value=SimpleNamespace(returncode=0, stdout=(ENGINE_ID + "\n").encode(), stderr=b""),
            ),
            patch.object(
                reconcile,
                "_control_volume_evidence",
                return_value={"control_volume_fingerprint": "f" * 64, "control_volume_mountpoint": MOUNTPOINT},
            ),
            patch.object(reconcile, "_validate_helper", return_value=(helper_doc(), "a" * 64)),
            patch.object(reconcile, "_validate_helper_logged", return_value="READY\n"),
            self.assertRaisesRegex(BuildControlError, "durably acknowledged"),
        ):
            reconcile.reconcile(good_args)


def argparse_ns(*, apply: bool, receipt_sha256: str) -> SimpleNamespace:
    return SimpleNamespace(
        source_root=IDENTITY["source_root"],
        attempt=ATTEMPT,
        receipt_sha256=receipt_sha256,
        engine_id=ENGINE_ID,
        apply=apply,
    )


if __name__ == "__main__":
    unittest.main()
