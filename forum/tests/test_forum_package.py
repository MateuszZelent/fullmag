from __future__ import annotations

import json
from pathlib import Path
import stat
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest import mock

FORUM_DIR = Path(__file__).resolve().parents[1]
REPO_ROOT = FORUM_DIR.parent
sys.path.insert(0, str(FORUM_DIR / "scripts"))

import render_app_yml  # noqa: E402


VALID_ENV = {
    "DISCOURSE_HOSTNAME": "forum.fullmag.mzelent.pl",
    "DISCOURSE_DEVELOPER_EMAILS": "mateusz.zelent@amu.edu.pl",
    "DISCOURSE_SMTP_ADDRESS": "smtp-relay.brevo.com",
    "DISCOURSE_SMTP_PORT": "587",
    "DISCOURSE_SMTP_USER_NAME": "fullmag-mailer",
    "DISCOURSE_SMTP_PASSWORD": "super-secret-smtp-value",
    "DISCOURSE_SMTP_ENABLE_START_TLS": "true",
    "DISCOURSE_SMTP_DOMAIN": "forum.fullmag.mzelent.pl",
    "DISCOURSE_NOTIFICATION_EMAIL": "noreply@forum.fullmag.mzelent.pl",
    "DISCOURSE_DB_SHARED_BUFFERS": "256MB",
    "DISCOURSE_UNICORN_WORKERS": "3",
    "FULLMAG_FORUM_HOST_DIR": "/var/discourse/shared/standalone/fullmag",
}


class ForumManifestTest(unittest.TestCase):
    def test_manifest_enforces_orcid_only_and_public_read_contract(self) -> None:
        manifest = json.loads((FORUM_DIR / "config/forum-manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["hostname"], "forum.fullmag.mzelent.pl")
        self.assertEqual(manifest["url"], "https://forum.fullmag.mzelent.pl")
        self.assertEqual(manifest["shared_theme_cookie"], "__Secure-fullmag-theme")
        self.assertEqual(manifest["shared_cookie_domain"], "fullmag.mzelent.pl")

        orcid = manifest["orcid"]
        self.assertEqual(orcid["production_discovery_url"], "https://orcid.org/.well-known/openid-configuration")
        self.assertEqual(orcid["sandbox_discovery_url"], "https://sandbox.orcid.org/.well-known/openid-configuration")
        self.assertEqual(orcid["authorize_scope"], "openid")
        self.assertEqual(orcid["token_scope"], "openid")
        self.assertIs(orcid["match_by_email"], False)
        self.assertIs(orcid["allow_association_change"], False)
        self.assertIs(orcid["overrides_email"], False)

        policy = manifest["auth_policy"]
        self.assertIs(policy["login_required"], False)
        self.assertIs(policy["allow_new_registrations"], True)
        self.assertIs(policy["enable_local_logins"], False)
        self.assertIs(policy["enable_local_logins_via_email"], False)
        self.assertIs(policy["must_approve_users"], False)

        slugs = [cat["slug"] for cat in manifest["categories"]]
        self.assertEqual(slugs, ["announcements", "tutorials", "questions", "ideas", "showcase"])
        by_slug = {cat["slug"]: cat for cat in manifest["categories"]}
        self.assertEqual(by_slug["announcements"]["permissions"], {"staff": 1, "everyone": 2})
        self.assertEqual(by_slug["tutorials"]["require_topic_approval_env"], "REQUIRE_TUTORIAL_APPROVAL")
        self.assertIs(by_slug["questions"]["allow_accepted_answers"], True)

    def test_theme_colors_match_website_palette(self) -> None:
        theme = json.loads(
            (FORUM_DIR / "theme/fullmag-discourse-theme/about.json").read_text(encoding="utf-8")
        )
        light = theme["color_schemes"]["FullMag Light"]
        dark = theme["color_schemes"]["FullMag Dark"]
        self.assertEqual(light["primary"], "101d31")
        self.assertEqual(light["secondary"], "ffffff")
        self.assertEqual(light["tertiary"], "104dca")
        self.assertEqual(dark["primary"], "e5edf8")
        self.assertEqual(dark["secondary"], "0d1523")
        self.assertEqual(dark["tertiary"], "8ab8ff")

        head_tag = (FORUM_DIR / "theme/fullmag-discourse-theme/common/head_tag.html").read_text(
            encoding="utf-8"
        )
        self.assertIn("__Secure-fullmag-theme", head_tag)
        self.assertIn('const parentDomain = "fullmag.mzelent.pl"', head_tag)
        self.assertIn("SameSite=Lax; Secure", head_tag)


class RenderAppYmlTest(unittest.TestCase):
    def test_env_example_is_rejected_until_placeholders_are_replaced(self) -> None:
        example_env = render_app_yml.parse_env_file(FORUM_DIR / ".env.example")
        with self.assertRaisesRegex(ValueError, "placeholder"):
            render_app_yml.render_app_yml(example_env, mode="standalone")

    def test_renders_standalone_template_with_cloudflare_ssl_and_plugins(self) -> None:
        rendered = render_app_yml.render_app_yml(VALID_ENV, mode="standalone")
        self.assertIn('templates/web.ssl.template.yml', rendered)
        self.assertIn('templates/cloudflare.template.yml', rendered)
        self.assertNotIn("web.letsencrypt.ssl.template.yml", rendered)
        self.assertNotIn("discourse-openid-connect.git", rendered)
        self.assertNotIn("discourse-math.git", rendered)
        self.assertNotIn("discourse-solved.git", rendered)
        self.assertIn("discourse-fullmag-orcid", rendered)
        self.assertNotIn("discourse-ai.git", rendered)
        self.assertIn('DISCOURSE_HOSTNAME: "forum.fullmag.mzelent.pl"', rendered)
        self.assertIn("DISCOURSE_FORCE_HTTPS: true", rendered)
        try:
            import yaml
        except ImportError:
            yaml = None
        if yaml is not None:
            parsed = yaml.safe_load(rendered)
            self.assertEqual(parsed["env"]["DISCOURSE_HOSTNAME"], "forum.fullmag.mzelent.pl")
            self.assertIn("templates/cloudflare.template.yml", parsed["templates"])
            self.assertIn("80:80", parsed["expose"])
            self.assertIn("443:443", parsed["expose"])

    def test_renders_reverse_proxy_mode_with_socket_and_read_only_assets(self) -> None:
        rendered = render_app_yml.render_app_yml(VALID_ENV, mode="reverse-proxy")
        self.assertIn('templates/web.socketed.template.yml', rendered)
        self.assertIn('templates/cloudflare.template.yml', rendered)
        self.assertIn("expose: []", rendered)
        for plugin in ("discourse-math", "discourse-solved", "discourse-ai", "discourse-openid-connect"):
            self.assertNotIn(f"git clone https://github.com/discourse/{plugin}", rendered)
        self.assertIn("guest: /shared/fullmag:ro", rendered)

    def test_rejects_traversal_and_invalid_values(self) -> None:
        bad = dict(VALID_ENV, FULLMAG_FORUM_HOST_DIR="/var/discourse/../etc")
        with self.assertRaisesRegex(ValueError, "FULLMAG_FORUM_HOST_DIR"):
            render_app_yml.render_app_yml(bad)

        bad_port = dict(VALID_ENV, DISCOURSE_SMTP_PORT="99999")
        with self.assertRaisesRegex(ValueError, "DISCOURSE_SMTP_PORT"):
            render_app_yml.render_app_yml(bad_port)

        bad_host = dict(VALID_ENV, DISCOURSE_HOSTNAME="https://forum.fullmag.mzelent.pl")
        with self.assertRaisesRegex(ValueError, "DISCOURSE_HOSTNAME"):
            render_app_yml.render_app_yml(bad_host)

    @unittest.skipUnless(shutil.which("ruby"), "Ruby is required for YAML parsing")
    def test_rendered_yaml_preserves_special_secret_values(self) -> None:
        secret = '  p"ass\\word__DISCOURSE_HOSTNAME__  '
        env = dict(VALID_ENV, DISCOURSE_SMTP_PASSWORD=secret)
        for mode in ("standalone", "reverse-proxy"):
            rendered = render_app_yml.render_app_yml(env, mode=mode)
            parsed = subprocess.run(
                ["ruby", "-rpsych", "-rjson", "-e",
                 "puts JSON.generate(Psych.safe_load(STDIN.read))"],
                input=rendered, capture_output=True, text=True, check=True,
            )
            config = json.loads(parsed.stdout)
            self.assertEqual(config["env"]["DISCOURSE_SMTP_PASSWORD"], secret)
            self.assertIn({"volume": {"host": env["FULLMAG_FORUM_HOST_DIR"],
                                      "guest": "/shared/fullmag:ro"}}, config["volumes"])

    def test_rejects_control_characters_without_exposing_secret(self) -> None:
        with self.assertRaisesRegex(ValueError, "control characters"):
            render_app_yml.render_app_yml(dict(VALID_ENV, DISCOURSE_SMTP_PASSWORD="secret\x00value"))

    def test_rejects_unsafe_volume_arguments(self) -> None:
        for host_dir in ("/", "/tmp/full mag", "/tmp/x:/etc", "/tmp/x --privileged -v /etc",
                         "/tmp/../etc", "/tmp//fullmag", "relative/path"):
            with self.subTest(host_dir=host_dir), self.assertRaisesRegex(ValueError, "FULLMAG_FORUM_HOST_DIR"):
                render_app_yml.render_app_yml(dict(VALID_ENV, FULLMAG_FORUM_HOST_DIR=host_dir))

    def test_replaces_existing_file_atomically_with_restricted_permissions(self) -> None:
        with TemporaryDirectory() as tmp:
            out = Path(tmp) / "app.yml"
            out.write_text("old", encoding="utf-8")
            out.chmod(0o644)
            replace = render_app_yml.os.replace

            def check_replace(source: str, destination: Path) -> None:
                self.assertEqual(stat.S_IMODE(Path(source).stat().st_mode), 0o600)
                self.assertEqual(out.read_text(encoding="utf-8"), "old")
                replace(source, destination)

            with mock.patch.object(render_app_yml.os, "replace", side_effect=check_replace):
                render_app_yml.write_restricted(out, "secret")
            self.assertEqual(out.read_text(encoding="utf-8"), "secret")
            self.assertEqual(stat.S_IMODE(out.stat().st_mode), 0o600)

    def test_refuses_symlink_and_preserves_existing_file_on_failure(self) -> None:
        with TemporaryDirectory() as tmp:
            target = Path(tmp) / "target"
            target.write_text("unchanged", encoding="utf-8")
            link = Path(tmp) / "app.yml"
            link.symlink_to(target)
            with self.assertRaisesRegex(ValueError, "symlink"):
                render_app_yml.write_restricted(link, "secret")
            self.assertEqual(target.read_text(encoding="utf-8"), "unchanged")
            with mock.patch.object(render_app_yml.os, "replace", side_effect=OSError("failure")):
                with self.assertRaises(OSError):
                    render_app_yml.write_restricted(target, "secret")
            self.assertEqual(target.read_text(encoding="utf-8"), "unchanged")
            self.assertEqual(sorted(p.name for p in Path(tmp).iterdir()), ["app.yml", "target"])

    def test_proxy_socket_and_trusted_client_headers(self) -> None:
        caddy = (FORUM_DIR / "config/Caddyfile.tmpl").read_text(encoding="utf-8")
        nginx = (FORUM_DIR / "config/nginx-reverse-proxy.conf.tmpl").read_text(encoding="utf-8")
        socket = "/var/discourse/shared/standalone/nginx.http.sock"
        self.assertEqual(caddy.count("unix/" + socket), 2)
        self.assertIn("proxy_pass http://unix:" + socket + ":;", nginx)
        self.assertIn("@cloudflare remote_ip ", caddy)
        self.assertIn("header_up CF-Connecting-IP {http.request.remote.host}", caddy)
        self.assertIn("proxy_set_header CF-Connecting-IP $remote_addr;", nginx)
        self.assertNotIn("$proxy_add_x_forwarded_for", nginx)

    def test_cli_writes_file_with_0600_permissions(self) -> None:
        with TemporaryDirectory() as tmp:
            env_path = Path(tmp) / "forum.env"
            out_path = Path(tmp) / "containers/app.yml"
            env_path.write_text(
                "\n".join(f"{k}={v}" for k, v in VALID_ENV.items()) + "\n",
                encoding="utf-8",
            )
            subprocess.run(
                [
                    sys.executable,
                    "-B",
                    str(FORUM_DIR / "scripts/render_app_yml.py"),
                    "--env-file",
                    str(env_path),
                    "--mode",
                    "standalone",
                    "--output",
                    str(out_path),
                ],
                check=True,
            )
            self.assertTrue(out_path.is_file())
            mode = stat.S_IMODE(out_path.stat().st_mode)
            self.assertEqual(mode, 0o600)
            content = out_path.read_text(encoding="utf-8")
            self.assertIn("forum.fullmag.mzelent.pl", content)

    def test_sync_script_copies_expected_runtime_tree(self) -> None:
        with TemporaryDirectory() as tmp:
            target = Path(tmp) / "shared-fullmag"
            subprocess.run(
                ["bash", str(FORUM_DIR / "scripts/sync_forum_assets.sh"), str(target)],
                check=True,
            )
            self.assertTrue((target / "config/forum-manifest.json").is_file())
            self.assertTrue((target / "scripts/provision.rb").is_file())
            self.assertTrue((target / "plugins/discourse-fullmag-orcid/plugin.rb").is_file())
            self.assertTrue((target / "theme/fullmag-discourse-theme/about.json").is_file())


    def test_sync_replaces_hardlinked_files_without_modifying_other_names(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "shared"
            (target / "config").mkdir(parents=True)
            external = root / "external"
            external.write_text("unchanged", encoding="utf-8")
            (target / "config/forum-manifest.json").hardlink_to(external)
            subprocess.run(
                ["bash", str(FORUM_DIR / "scripts/sync_forum_assets.sh"), str(target)],
                check=True, capture_output=True, text=True,
            )
            self.assertEqual(external.read_text(encoding="utf-8"), "unchanged")
            self.assertEqual(
                (target / "config/forum-manifest.json").read_bytes(),
                (FORUM_DIR / "config/forum-manifest.json").read_bytes(),
            )
            self.assertFalse(list(target.glob(".fullmag-sync.*")))

    def test_sync_refuses_source_and_symlink_destinations(self) -> None:
        script = str(FORUM_DIR / "scripts/sync_forum_assets.sh")
        with TemporaryDirectory() as tmp:
            target = Path(tmp) / "shared"
            target.mkdir()
            outside = Path(tmp) / "outside"
            outside.mkdir()
            (target / "plugins").symlink_to(outside, target_is_directory=True)
            for unsafe in (FORUM_DIR, FORUM_DIR.parent, target):
                result = subprocess.run(["bash", script, str(unsafe)], capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
            self.assertEqual(list(outside.iterdir()), [])


class ForumPluginStructureTest(unittest.TestCase):
    def test_plugin_files_exist_and_avoid_deprecated_widget_api(self) -> None:
        plugin_root = FORUM_DIR / "plugins/discourse-fullmag-orcid"
        required = [
            "plugin.rb",
            "lib/fullmag_orcid/identifier.rb",
            "config/settings.yml",
            "config/locales/client.en.yml",
            "config/locales/server.en.yml",
            "assets/javascripts/discourse/components/fullmag-orcid-badge.gjs",
            "assets/javascripts/discourse/initializers/fullmag-orcid-badge.gjs",
            "assets/javascripts/discourse/connectors/user-card-after-username/fullmag-orcid-badge.gjs",
            "assets/javascripts/discourse/connectors/user-profile-primary/fullmag-orcid-badge.gjs",
            "assets/stylesheets/fullmag-orcid.scss",
        ]
        for rel in required:
            self.assertTrue((plugin_root / rel).is_file(), f"Missing plugin file: {rel}")

        initializer = (
            plugin_root / "assets/javascripts/discourse/initializers/fullmag-orcid-badge.gjs"
        ).read_text(encoding="utf-8")
        self.assertIn("registerValueTransformer", initializer)
        self.assertIn("post-meta-data-infos", initializer)
        self.assertNotIn("addPosterIcon", initializer)
        self.assertNotIn("decorateWidget", initializer)

        ruby_plugin = (plugin_root / "plugin.rb").read_text(encoding="utf-8")
        self.assertIn("allow_public_user_custom_field", ruby_plugin)
        self.assertIn("editable: false", ruby_plugin)
        self.assertIn("Identifier.extract", ruby_plugin)
        self.assertIn("require_relative \"lib/fullmag_orcid/identifier\"", ruby_plugin)


if __name__ == "__main__":
    unittest.main()
