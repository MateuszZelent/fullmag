#!/usr/bin/env python3
"""Verify FullMagValid Release Gate and validate signed `ReleaseQualificationReceipt.v1`.

Designed for `.github/workflows/release.yml` (pure Python 3 stdlib, zero pip deps).
Queries `POST /api/ci/release-qualification/verify` on FullMagValid Hub for `--commit-sha`,
cryptographically verifies the returned `ReleaseQualificationReceipt.v1` signature
(`hmac-sha256` or `ed25519`), writes `release-qualification-receipt.json` (and optional
`release-qualification-dossier.zip`), and fails closed on missing/blocked gates or
missing Hub configuration on protected production releases.
"""

from __future__ import annotations

import argparse
import hashlib
import hmac
import json
import os
import re
import subprocess
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

COMMIT_SHA_RE = re.compile(r"^[0-9a-f]{40}$")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
RECEIPT_SCHEMA_V1 = "fullmagvalid/release-qualification-receipt-v1"


def _open_url(req: urllib.request.Request, *, timeout: int) -> Any:
    host = (urllib.parse.urlsplit(req.full_url).hostname or "").lower()
    if host in ("127.0.0.1", "localhost", "::1"):
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        return opener.open(req, timeout=timeout)
    return urllib.request.urlopen(req, timeout=timeout)


def parse_bool_flag(raw: str | None, default: bool = False) -> bool:
    if raw is None:
        return default
    norm = raw.strip().lower()
    if norm in ("1", "true", "yes", "on"):
        return True
    if norm in ("0", "false", "no", "off", ""):
        return False
    return default


def canonicalize_receipt_payload(receipt: dict[str, Any]) -> bytes:
    unsigned = {k: v for k, v in receipt.items() if k != "signature"}
    return json.dumps(
        unsigned,
        sort_keys=True,
        separators=(",", ":"),
        ensure_ascii=False,
    ).encode("utf-8")


def _verify_ed25519_with_openssl(canonical_bytes: bytes, sig_bytes: bytes, pem_key: str) -> bool:
    with tempfile.TemporaryDirectory(prefix="fmv-ed25519-") as tmp_dir:
        tmp = Path(tmp_dir)
        key_path = tmp / "input_key.pem"
        pub_path = tmp / "pub_key.pem"
        msg_path = tmp / "msg.bin"
        sig_path = tmp / "sig.bin"

        key_path.write_text(pem_key.strip() + "\n", encoding="utf-8")
        msg_path.write_bytes(canonical_bytes)
        sig_path.write_bytes(sig_bytes)

        if "PRIVATE KEY-----" in pem_key:
            extract = subprocess.run(
                ["openssl", "pkey", "-in", str(key_path), "-pubout", "-out", str(pub_path)],
                capture_output=True,
                text=True,
                check=False,
            )
            if extract.returncode != 0:
                return False
        else:
            pub_path = key_path

        proc = subprocess.run(
            [
                "openssl",
                "pkeyutl",
                "-verify",
                "-pubin",
                "-inkey",
                str(pub_path),
                "-rawin",
                "-in",
                str(msg_path),
                "-sigfile",
                str(sig_path),
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        return proc.returncode == 0


def verify_receipt_signature(
    receipt: dict[str, Any],
    verify_key: str,
    *,
    expected_commit_sha: str | None = None,
) -> bool:
    if not isinstance(receipt, dict):
        return False
    if receipt.get("schema_version") != RECEIPT_SCHEMA_V1:
        return False
    git_commit = str(receipt.get("git_commit") or "").strip().lower()
    if not COMMIT_SHA_RE.fullmatch(git_commit) or git_commit == "0" * 40:
        return False
    if expected_commit_sha and git_commit != expected_commit_sha.strip().lower():
        return False

    scenarios = receipt.get("scenarios")
    if not isinstance(scenarios, list) or len(scenarios) == 0:
        return False

    sig_hex = str(receipt.get("signature") or "").strip()
    if not sig_hex or len(sig_hex) % 2 != 0:
        return False
    try:
        sig_bytes = bytes.fromhex(sig_hex)
    except ValueError:
        return False

    key_material = (verify_key or "").strip()
    if not key_material:
        return False

    canonical_bytes = canonicalize_receipt_payload(receipt)
    alg = receipt.get("signature_algorithm")
    is_pem = key_material.startswith("-----BEGIN ") and "-----END " in key_material

    if alg == "hmac-sha256":
        if is_pem:
            return False
        expected_hex = hmac.new(
            key_material.encode("utf-8"),
            canonical_bytes,
            hashlib.sha256,
        ).hexdigest()
        return hmac.compare_digest(sig_hex.lower(), expected_hex.lower())

    if alg == "ed25519":
        if not is_pem:
            return False
        return _verify_ed25519_with_openssl(canonical_bytes, sig_bytes, key_material)

    return False


def main(argv: list[str] | None = None, env: dict[str, str] | None = None) -> int:
    effective_env = dict(os.environ) if env is None else dict(env)

    parser = argparse.ArgumentParser(
        description="Verify FullMagValid release qualification gate and signed ReleaseQualificationReceipt.v1."
    )
    parser.add_argument("--commit-sha", required=True, help="40-char Git commit SHA being released")
    parser.add_argument("--output", required=True, help="Output path for verified release-qualification-receipt.json")
    parser.add_argument("--dossier-output", default=None, help="Optional output path for dossier.zip")
    parser.add_argument("--source-snapshot-sha256", default=None, help="Optional 64-char SHA-256 snapshot digest")
    parser.add_argument("--sha256sums", default=None, help="Optional SHA256SUMS file to hash when snapshot digest is omitted")
    parser.add_argument("--hub-url", default=None, help="FullMagValid Hub base URL (defaults to FULLMAGVALID_HUB_URL)")
    parser.add_argument("--token", default=None, help="Bearer token (defaults to FULLMAGVALID_API_TOKEN)")
    parser.add_argument(
        "--verify-key",
        default=None,
        help="Ed25519 public PEM or HMAC-SHA256 secret (defaults to FULLMAGVALID_RELEASE_VERIFY_KEY)",
    )
    parser.add_argument("--publish", default=None, help="Whether release publishing is active (true/false)")
    parser.add_argument("--is-prerelease", default=None, help="Whether this release is marked prerelease (true/false)")
    parser.add_argument("--timeout", type=int, default=30, help="HTTP request timeout in seconds")
    args = parser.parse_args(argv)

    commit_sha = args.commit_sha.strip().lower()
    if not COMMIT_SHA_RE.fullmatch(commit_sha) or commit_sha == "0" * 40:
        sys.stderr.write(f"[fullmagvalid-release-gate] ERROR: Invalid 40-char commit SHA '{args.commit_sha}'.\n")
        return 2

    hub_url = (args.hub_url if args.hub_url is not None else effective_env.get("FULLMAGVALID_HUB_URL", "")).strip().rstrip("/")
    token = (
        args.token
        if args.token is not None
        else (
            effective_env.get("FULLMAGVALID_API_TOKEN", "").strip()
            or effective_env.get("FULLMAGVALID_OPERATOR_TOKEN", "").strip()
            or effective_env.get("FULLMAGVALID_RELEASE_TOKEN", "").strip()
        )
    ).strip()
    verify_key = (
        args.verify_key
        if args.verify_key is not None
        else (
            effective_env.get("FULLMAGVALID_RELEASE_VERIFY_KEY", "").strip()
            or effective_env.get("FULLMAGVALID_RELEASE_PUBLIC_KEY", "").strip()
            or effective_env.get("FULLMAGVALID_RELEASE_SIGNING_KEY", "").strip()
        )
    ).strip()

    publish = parse_bool_flag(
        args.publish if args.publish is not None else effective_env.get("FULLMAG_RELEASE_PUBLISH"),
        default=True,
    )
    is_prerelease = parse_bool_flag(
        args.is_prerelease
        if args.is_prerelease is not None
        else effective_env.get("FULLMAG_RELEASE_IS_PRERELEASE"),
        default=False,
    )

    if not hub_url:
        if publish and not is_prerelease:
            sys.stderr.write(
                "[fullmagvalid-release-gate] BLOCKED (fail-closed): FULLMAGVALID_HUB_URL is not configured, "
                "and protected production release publishing is enabled (publish=true, is_prerelease=false).\n"
            )
            return 1
        sys.stderr.write(
            "[fullmagvalid-release-gate] Notice: FULLMAGVALID_HUB_URL is not set; skipping receipt fetch "
            f"(publish={publish}, is_prerelease={is_prerelease}).\n"
        )
        return 0

    if not (hub_url.startswith("https://") or hub_url.startswith("http://")):
        sys.stderr.write("[fullmagvalid-release-gate] ERROR: FULLMAGVALID_HUB_URL must start with https:// or http://.\n")
        return 2
    if not token:
        sys.stderr.write("[fullmagvalid-release-gate] ERROR: FULLMAGVALID_API_TOKEN is required when FULLMAGVALID_HUB_URL is set.\n")
        return 2
    if not verify_key:
        sys.stderr.write(
            "[fullmagvalid-release-gate] ERROR: FULLMAGVALID_RELEASE_VERIFY_KEY (or FULLMAGVALID_RELEASE_PUBLIC_KEY / "
            "FULLMAGVALID_RELEASE_SIGNING_KEY) is required to verify ReleaseQualificationReceipt.v1.\n"
        )
        return 2

    snapshot_sha: str | None = (args.source_snapshot_sha256 or "").strip().lower() or None
    if snapshot_sha is None and args.sha256sums:
        sums_path = Path(args.sha256sums)
        if not sums_path.is_file():
            sys.stderr.write("[fullmagvalid-release-gate] ERROR: Requested archive checksum file is missing.\n")
            return 2
        try:
            snapshot_sha = hashlib.sha256(sums_path.read_bytes()).hexdigest()
        except OSError as exc:
            sys.stderr.write(f"[fullmagvalid-release-gate] ERROR: Cannot read archive checksums: {exc}\n")
            return 2
    if snapshot_sha is not None and not SHA256_RE.fullmatch(snapshot_sha):
        sys.stderr.write(
            f"[fullmagvalid-release-gate] ERROR: Invalid 64-char source_snapshot_sha256 '{snapshot_sha}'.\n"
        )
        return 2

    verify_endpoint = f"{hub_url}/api/ci/release-qualification/verify"
    req_body = json.dumps(
        {
            "git_commit": commit_sha,
            "source_snapshot_sha256": snapshot_sha,
        }
    ).encode("utf-8")
    req = urllib.request.Request(
        verify_endpoint,
        data=req_body,
        headers={
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
            "Accept": "application/json",
            "User-Agent": "FullMagValid-Release-Gate/1.0",
        },
        method="POST",
    )

    try:
        with _open_url(req, timeout=max(5, args.timeout)) as resp:
            raw_json = resp.read().decode("utf-8")
    except urllib.error.HTTPError as http_err:
        err_body = ""
        try:
            err_body = http_err.read().decode("utf-8", errors="replace")
        except Exception:  # noqa: BLE001
            err_body = ""
        sys.stderr.write(
            f"[fullmagvalid-release-gate] BLOCKED: Hub returned HTTP {http_err.code} for commit {commit_sha}.\n"
        )
        if err_body:
            sys.stderr.write(f"{err_body.strip()}\n")
        return 1
    except Exception as exc:  # noqa: BLE001
        sys.stderr.write(f"[fullmagvalid-release-gate] ERROR: Failed to contact Hub at {verify_endpoint}: {exc}\n")
        return 1

    try:
        parsed = json.loads(raw_json)
    except json.JSONDecodeError as exc:
        sys.stderr.write(f"[fullmagvalid-release-gate] ERROR: Invalid JSON response from Hub: {exc}\n")
        return 1

    receipt = parsed.get("receipt") if isinstance(parsed, dict) else None
    if not isinstance(receipt, dict):
        sys.stderr.write("[fullmagvalid-release-gate] ERROR: Hub response did not contain a 'receipt' object.\n")
        return 1

    if not verify_receipt_signature(receipt, verify_key, expected_commit_sha=commit_sha):
        sys.stderr.write(
            "[fullmagvalid-release-gate] BLOCKED: Cryptographic signature or schema verification FAILED "
            "for ReleaseQualificationReceipt.v1!\n"
        )
        return 1

    # Rebuilding one commit can produce different archives. Check the
    # signed snapshot before saving the receipt or requesting its dossier.
    if snapshot_sha is not None and receipt.get("source_snapshot_sha256") != snapshot_sha:
        sys.stderr.write("[fullmagvalid-release-gate] BLOCKED: Signed snapshot does not match this build.\n")
        return 1

    out_path = Path(args.output)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    sys.stdout.write(
        f"[fullmagvalid-release-gate] Verified ReleaseQualificationReceipt.v1 ({receipt.get('receipt_id')}, "
        f"alg={receipt.get('signature_algorithm')}, gates={len(receipt.get('scenarios', []))}) -> {out_path}\n"
    )

    if args.dossier_output:
        query = (
            f"?source_snapshot_sha256={urllib.parse.quote(snapshot_sha)}"
            if snapshot_sha
            else ""
        )
        dossier_url = f"{hub_url}/api/ci/release-qualification/{commit_sha}/dossier.zip{query}"
        dossier_req = urllib.request.Request(
            dossier_url,
            headers={
                "Authorization": f"Bearer {token}",
                "Accept": "application/zip",
                "User-Agent": "FullMagValid-Release-Gate/1.0",
            },
            method="GET",
        )
        try:
            with _open_url(dossier_req, timeout=max(5, args.timeout)) as d_resp:
                zip_bytes = d_resp.read()
            if len(zip_bytes) < 22 or not zip_bytes.startswith(b"PK\x03\x04"):
                sys.stderr.write("[fullmagvalid-release-gate] ERROR: Downloaded dossier.zip is not a valid ZIP archive.\n")
                return 1
            dossier_path = Path(args.dossier_output)
            dossier_path.parent.mkdir(parents=True, exist_ok=True)
            dossier_path.write_bytes(zip_bytes)
            sys.stdout.write(f"[fullmagvalid-release-gate] Downloaded compliance dossier -> {dossier_path}\n")
        except Exception as exc:  # noqa: BLE001
            sys.stderr.write(f"[fullmagvalid-release-gate] ERROR: Failed to download dossier.zip: {exc}\n")
            return 1

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
