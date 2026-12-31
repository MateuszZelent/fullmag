"""Offline contract of the VM-side provisioning command."""
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))


class ProvisionCommandTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "forum.env"
        self.path.write_text(
            "ORCID_ENV=sandbox\nORCID_CLIENT_ID=APP-SANDBOX\n"
            "ORCID_CLIENT_SECRET='literal $key=word with spaces'\n"
            "DISCOURSE_SMTP_PASSWORD=do-not-pass\nPATH=ignore-me\n"
            "REQUIRE_TUTORIAL_APPROVAL=true\nENABLE_AI_MODERATION=true\n",
            encoding="utf-8",
        )
        self.path.chmod(0o600)

    def test_only_named_inputs_are_forwarded_without_shell_expansion(self):
        from run_provision import provision
        with patch.dict(os.environ, {"ENABLE_DOCS_EMBED": "true"}, clear=True):
            with patch("run_provision.subprocess.run") as run:
                provision(self.path)
        run.assert_called_once()
        args, kwargs = run.call_args
        cmd, env = args[0], kwargs["env"]
        self.assertEqual(cmd[:2], ["docker", "exec"])
        self.assertEqual(cmd[-6:], ["app", "bundle", "exec", "rails", "runner",
                                   "/shared/fullmag/scripts/provision.rb"])
        self.assertIn("ORCID_CLIENT_SECRET", cmd)
        self.assertNotIn("literal", str(cmd))
        self.assertEqual(env["ORCID_CLIENT_SECRET"], "literal $key=word with spaces")
        self.assertEqual(env["ORCID_ENV"], "sandbox")
        self.assertEqual(env["REQUIRE_TUTORIAL_APPROVAL"], "true")
        self.assertEqual(env["ENABLE_DOCS_EMBED"], "false")
        self.assertEqual(env["ENABLE_AI_MODERATION"], "true")
        self.assertNotIn("DISCOURSE_SMTP_PASSWORD", env)
        self.assertNotEqual(env.get("PATH"), "ignore-me")
        self.assertFalse(kwargs.get("shell"))
        self.assertTrue(kwargs["check"])

    def test_insecure_file_or_unset_credentials_do_not_launch_a_command(self):
        from run_provision import provision
        with patch("run_provision.subprocess.run") as run:
            self.path.chmod(0o644)
            with self.assertRaises(ValueError):
                provision(self.path)
            self.path.chmod(0o600)
            self.path.write_text("ORCID_CLIENT_ID=APP-CHANGE-ME\nORCID_CLIENT_SECRET=change-me\n")
            with self.assertRaises(ValueError):
                provision(self.path)
            link = self.path.with_name("link")
            link.symlink_to(self.path)
            with self.assertRaises(ValueError):
                provision(link)
            run.assert_not_called()


    def test_invalid_moderation_flag_does_not_launch(self):
        from run_provision import provision
        with self.path.open("a", encoding="utf-8") as handle:
            handle.write("ENABLE_AI_MODERATION=maybe\n")
        with patch("run_provision.subprocess.run") as run:
            with self.assertRaisesRegex(ValueError, "ENABLE_AI_MODERATION"):
                provision(self.path)
            run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
