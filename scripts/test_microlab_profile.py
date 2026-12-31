"""Exercise the actual DPAPI protocol against a temporary synthetic account."""
import json
from pathlib import Path
import subprocess
import sys
import unittest
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import microlab_device as device
from microlab_profile_bridge import launch_profile


@unittest.skipUnless(device._powershell().is_file(), "needs Windows or WSL with PowerShell")
class ProfileTest(unittest.TestCase):
    def setUp(self):
        self.home = "Fullmag-Test-" + uuid.uuid4().hex
        self.sample = "synthetic-token-for-testing-only"
        script = Path(__file__).with_name("microlab_profile.ps1").read_text()
        self.assertEqual(script.count(r"Fullmag\MicroLab"), 1)
        self.script = script.replace(r"Fullmag\MicroLab", self.home)
        self.directory = ("$dir = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) '"
                          + self.home + "'\n$f = Join-Path $dir 'cli-token-v1.dpapi'\n")
        self.addCleanup(self.run_ps, self.directory + """
if ([IO.File]::Exists($f)) { [IO.File]::Delete($f) }
if ([IO.Directory]::Exists($dir)) { [IO.Directory]::Delete($dir) }
""")

    @staticmethod
    def run_ps(script, data=b""):
        return launch_profile(subprocess.run, device._powershell(), script=script,
                              input=data, capture_output=True, timeout=15, check=True).stdout

    def request(self, *commands):
        data = b"".join(json.dumps(c).encode() + b"\n" for c in commands)
        lines = self.run_ps(self.script, data).splitlines()
        self.assertEqual(len(lines), len(commands))
        return [json.loads(line) for line in lines]

    def test_device_settings_and_logout_cross_independent_processes(self):
        empty, saved = self.request({"op": "status"}, {"op": "save", "token": self.sample})
        self.assertFalse(empty["enabled"])
        self.assertTrue(saved["enabled"] and saved["remember"] and saved["saved"])
        self.assertTrue(saved["auto_sign_in"])
        self.assertRegex(saved["auth_revision"], r"^[0-9a-f]{32}$")
        self.assertNotIn(self.sample, str(saved))
        self.assertEqual(self.run_ps(self.directory + """
if ([IO.Directory]::GetFiles($dir).Length -ne 1) { exit 1 }
[Console]::Write([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($f)).Contains(
    [Console]::In.ReadToEnd()))
""", self.sample.encode()), b"False")
        status, login, signed_out, denied, explicit = self.request(
            {"op": "status"}, {"op": "load"}, {"op": "signout"},
            {"op": "load"}, {"op": "load", "explicit": True})
        self.assertEqual(status, saved)
        self.assertEqual(login["token"], self.sample)
        self.assertNotIn("token", denied)
        self.assertTrue(signed_out["signed_out"])
        self.assertNotEqual(signed_out["auth_revision"], saved["auth_revision"])
        self.assertEqual(explicit["token"], self.sample)
        auto_off, denied_auto, manual = self.request(
            {"op": "configure", "enabled": True, "remember": True, "auto_sign_in": False},
            {"op": "load"}, {"op": "load", "explicit": True})
        self.assertFalse(auto_off["auto_sign_in"])
        self.assertEqual(auto_off["auth_revision"], signed_out["auth_revision"])
        self.assertNotIn("token", denied_auto)
        self.assertEqual(manual["token"], self.sample)
        disabled, denied, conflict, removed, after = self.request(
            {"op": "configure", "enabled": False, "remember": True, "auto_sign_in": False},
            {"op": "load", "explicit": True},
            {"op": "unlock", "revision": signed_out["revision"]},
            {"op": "forget"}, {"op": "status"})
        self.assertFalse(disabled["enabled"])
        self.assertFalse(disabled["auto_sign_in"])
        self.assertEqual(disabled["auth_revision"], signed_out["auth_revision"])
        self.assertNotIn("token", denied)
        self.assertIn("error", conflict)
        self.assertFalse(removed["saved"])
        self.assertEqual(after, removed)
        self.assertNotIn("token", self.request({"op": "load", "explicit": True})[0])

    def test_token_replacement_and_account_switch_revoke_old_auth_generation(self):
        first = self.request({"op": "save", "token": self.sample, "account_id": "42"})[0]
        same = self.request({"op": "save", "token": self.sample, "account_id": "42"})[0]
        self.assertEqual(same["auth_revision"], first["auth_revision"])
        replacement = "replacement-synthetic-token-only"
        changed_token = self.request({"op": "save", "token": replacement, "account_id": "42"})[0]
        self.assertNotEqual(changed_token["auth_revision"], same["auth_revision"])
        switched_account = self.request({"op": "save", "token": replacement, "account_id": "43"})[0]
        self.assertNotEqual(switched_account["auth_revision"], changed_token["auth_revision"])

    def test_other_instance_cannot_clear_saved_login_implicitly(self):
        for command in (
            {"op": "temporary"},
            {"op": "configure", "enabled": False, "remember": False, "auto_sign_in": False},
        ):
            with self.subTest(operation=command["op"]):
                saved = self.request({"op": "save", "port": 4197, "token": self.sample})[0]
                reply = self.request({**command, "port": 4297, "revision": saved["revision"]})[0]
                status, restored = self.request({"op": "status"}, {"op": "load", "port": 4197})
                self.assertEqual(reply, {"error": "saved_login"})
                self.assertEqual(status, saved)
                self.assertEqual(restored["token"], self.sample)

    def test_temporary_login_after_explicit_forget_cannot_resume_previous_account(self):
        saved, forgotten = self.request({"op": "save", "token": self.sample}, {"op": "forget"})
        self.assertNotEqual(forgotten["auth_revision"], saved["auth_revision"])
        self.assertFalse(forgotten["saved"])
        temporary = self.request({"op": "temporary", "revision": forgotten["revision"]})[0]
        self.assertNotEqual(temporary["auth_revision"], forgotten["auth_revision"])
        self.assertFalse(temporary["saved"])
        self.assertNotIn("token", self.request({"op": "load", "explicit": True})[0])

    def test_legacy_token_enables_new_build_and_disabled_state_survives(self):
        self.run_ps(self.directory + """
Add-Type -AssemblyName System.Security
[IO.Directory]::CreateDirectory($dir) | Out-Null
[IO.File]::WriteAllBytes($f, [Security.Cryptography.ProtectedData]::Protect(
    [Text.Encoding]::ASCII.GetBytes([Console]::In.ReadToEnd()),
    [Text.Encoding]::ASCII.GetBytes('Fullmag.MicroLab.CLI.v1'),
    [Security.Cryptography.DataProtectionScope]::CurrentUser))
""", self.sample.encode())
        initial, disabled = self.request(
            {"op": "status"},
            {"op": "configure", "enabled": False, "remember": True, "auto_sign_in": False})
        self.assertTrue(initial["enabled"] and initial["saved"])
        self.assertNotIn(self.sample, str(initial))
        again, enabled, loaded = self.request({"op": "status"},
                                             {"op": "configure", "enabled": True,
                                              "remember": True, "auto_sign_in": True},
                                             {"op": "load"})
        self.assertEqual(disabled, again)
        self.assertTrue(enabled["enabled"])
        self.assertEqual(loaded["token"], self.sample)

    def test_session_only_preference_and_corruption_fail_closed(self):
        empty, temporary = self.request({"op": "status"}, {"op": "temporary"})
        self.assertNotEqual(temporary["auth_revision"], empty["auth_revision"])
        status, denied = self.request({"op": "status"}, {"op": "load"})
        self.assertFalse(status["remember"])
        self.assertNotIn("token", denied)
        self.run_ps(self.directory + "[IO.File]::WriteAllBytes($f, [byte[]](1,2,3))")
        for reply in self.request(
                {"op": "load"},
                {"op": "configure", "enabled": True, "remember": True, "auto_sign_in": True}):
            self.assertIn("error", reply)
            self.assertNotIn("token", reply)
        self.assertEqual(self.run_ps(self.directory + "[Console]::Write([IO.File]::ReadAllBytes($f).Length)"), b"3")
