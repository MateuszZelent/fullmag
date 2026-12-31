from __future__ import annotations

import json
from pathlib import Path
import shutil
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
import zipfile

FORUM_DIR = Path(__file__).resolve().parents[1]
REPO_ROOT = FORUM_DIR.parent
sys.path.insert(0, str(FORUM_DIR / "scripts"))

import package_theme  # noqa: E402
import render_app_yml  # noqa: E402


VALID_ENV = {
    "DISCOURSE_HOSTNAME": "forum.fullmag.mzelent.pl",
    "DISCOURSE_DEVELOPER_EMAILS": "mateusz.zelent@amu.edu.pl",
    "DISCOURSE_SMTP_ADDRESS": "smtp-relay.brevo.com",
    "DISCOURSE_SMTP_PORT": "587",
    "DISCOURSE_SMTP_USER_NAME": "fullmag-mailer",
    "DISCOURSE_SMTP_PASSWORD": "  super-secret __DISCOURSE_HOSTNAME__ value  ",
    "DISCOURSE_SMTP_ENABLE_START_TLS": "true",
    "DISCOURSE_SMTP_DOMAIN": "forum.fullmag.mzelent.pl",
    "DISCOURSE_NOTIFICATION_EMAIL": "noreply@forum.fullmag.mzelent.pl",
    "DISCOURSE_DB_SHARED_BUFFERS": "256MB",
    "DISCOURSE_UNICORN_WORKERS": "3",
    "FULLMAG_FORUM_HOST_DIR": "/var/discourse/shared/standalone/fullmag",
}


def _parse_yaml_with_ruby(text: str) -> dict:
    """Validate YAML with Ruby Psych (same parser Discourse uses) even when PyYAML is absent."""
    ruby = shutil.which("ruby")
    if not ruby:
        raise unittest.SkipTest("ruby executable unavailable for Psych YAML check")
    proc = subprocess.run(
        [ruby, "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.safe_load(STDIN.read))"],
        input=text,
        text=True,
        capture_output=True,
        check=True,
    )
    return json.loads(proc.stdout)


class ForumManifestAndThemeTest(unittest.TestCase):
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
        self.assertEqual(orcid["token_scope"], "")
        self.assertIs(orcid["match_by_email"], False)
        self.assertIs(orcid["allow_association_change"], False)
        self.assertIs(orcid["overrides_email"], False)

        policy = manifest["auth_policy"]
        self.assertIs(policy["login_required"], False)
        self.assertIs(policy["allow_new_registrations"], True)
        self.assertIs(policy["enable_local_logins"], False)
        self.assertIs(policy["enable_local_logins_via_email"], False)
        self.assertIs(policy["must_approve_users"], False)

        for bundled in ("discourse-openid-connect", "discourse-math", "discourse-solved", "discourse-ai"):
            self.assertIn(bundled, manifest["plugins"]["core"])

        slugs = [cat["slug"] for cat in manifest["categories"]]
        self.assertEqual(slugs, ["announcements", "tutorials", "questions", "ideas", "showcase"])
        by_slug = {cat["slug"]: cat for cat in manifest["categories"]}
        self.assertEqual(by_slug["announcements"]["permissions"], {"staff": 1, "everyone": 2})
        self.assertEqual(by_slug["tutorials"]["require_topic_approval_env"], "REQUIRE_TUTORIAL_APPROVAL")
        self.assertIs(by_slug["questions"]["allow_accepted_answers"], True)

    def test_theme_matches_website_and_docs_palette_and_chrome(self) -> None:
        theme_root = FORUM_DIR / "theme/fullmag-discourse-theme"
        theme = json.loads((theme_root / "about.json").read_text(encoding="utf-8"))
        light = theme["color_schemes"]["FullMag Light"]
        dark = theme["color_schemes"]["FullMag Dark"]
        self.assertEqual(light["primary"], "101d31")
        self.assertEqual(light["secondary"], "ffffff")
        self.assertEqual(light["tertiary"], "104dca")
        self.assertEqual(dark["primary"], "e5edf8")
        self.assertEqual(dark["secondary"], "0d1523")
        self.assertEqual(dark["tertiary"], "8ab8ff")
        self.assertEqual(theme["assets"]["inter-variable"], "assets/InterVariable-v4.1.woff2")
        self.assertEqual(theme["assets"]["fullmag-logo"], "assets/fullmag-favicon.svg")

        head_tag = (theme_root / "common/head_tag.html").read_text(encoding="utf-8")
        self.assertIn("__Secure-fullmag-theme", head_tag)
        self.assertIn('const parentDomain = "fullmag.mzelent.pl"', head_tag)
        self.assertIn("link.dark-scheme", head_tag)
        self.assertIn("data-fullmag-forum-theme-toggle", head_tag)
        self.assertIn("SameSite=Lax; Secure", head_tag)

        header = (theme_root / "common/header.html").read_text(encoding="utf-8")
        self.assertIn('class="header fm-product-header"', header)
        self.assertIn('href="/" aria-current="page">Forum</a>', header)
        self.assertIn("https://docs.fullmag.mzelent.pl/", header)
        self.assertIn("data-fullmag-forum-theme-toggle", header)

        footer = (theme_root / "common/footer.html").read_text(encoding="utf-8")
        self.assertIn("https://fullmag.mzelent.pl/privacy#forum", footer)
        self.assertIn("Grant 101208951 (CNMA)", footer)

        color_defs = (theme_root / "common/color_definitions.scss").read_text(encoding="utf-8")
        self.assertIn("dark-light-choose(#101d31, #e5edf8)", color_defs)
        self.assertIn("dark-light-choose(#ffffff, #0d1523)", color_defs)
        self.assertIn("dark-light-choose(#104dca, #2862d4)", color_defs)

    def test_package_theme_bundles_canonical_font_and_logo_into_zip(self) -> None:
        with TemporaryDirectory() as tmp:
            out_zip = Path(tmp) / "fullmag-discourse-theme.zip"
            package_theme.build_theme_zip(out_zip)
            self.assertTrue(out_zip.is_file())
            with zipfile.ZipFile(out_zip) as archive:
                names = set(archive.namelist())
                for required in (
                    "about.json",
                    "common/head_tag.html",
                    "common/header.html",
                    "common/footer.html",
                    "common/common.scss",
                    "common/color_definitions.scss",
                    "locales/en.yml",
                    "assets/InterVariable-v4.1.woff2",
                    "LICENSE-Inter-OFL.txt",
                    "assets/fullmag-favicon.svg",
                ):
                    self.assertIn(required, names)
                self.assertNotIn("assets/LICENSE-Inter-OFL.txt", names)


class RenderAppYmlTest(unittest.TestCase):
    def test_env_example_is_rejected_until_placeholders_are_replaced(self) -> None:
        example_env = render_app_yml.parse_env_file(FORUM_DIR / ".env.example")
        with self.assertRaisesRegex(ValueError, "placeholder"):
            render_app_yml.render_app_yml(example_env, mode="standalone")

    def test_renders_standalone_template_without_cloning_core_bundled_plugins(self) -> None:
        rendered = render_app_yml.render_app_yml(VALID_ENV, mode="standalone")
        self.assertIn("templates/web.ssl.template.yml", rendered)
        self.assertIn("templates/cloudflare.template.yml", rendered)
        self.assertNotIn("web.letsencrypt.ssl.template.yml", rendered)
        for bundled in ("discourse-openid-connect.git", "discourse-math.git", "discourse-solved.git", "discourse-ai.git"):
            self.assertNotIn(bundled, rendered)
        self.assertIn("discourse-fullmag-orcid", rendered)

        parsed = _parse_yaml_with_ruby(rendered)
        self.assertEqual(parsed["env"]["DISCOURSE_HOSTNAME"], "forum.fullmag.mzelent.pl")
        # Single-pass substitution preserves literal token-like strings and whitespace in password
        self.assertEqual(
            parsed["env"]["DISCOURSE_SMTP_PASSWORD"],
            "  super-secret __DISCOURSE_HOSTNAME__ value  ",
        )
        self.assertIs(parsed["env"]["DISCOURSE_FORCE_HTTPS"], True)
        self.assertIn("templates/cloudflare.template.yml", parsed["templates"])
        self.assertEqual(parsed["expose"], ["80:80", "443:443"])

    def test_renders_reverse_proxy_mode_without_cloudflare_template_spoof_vector(self) -> None:
        rendered = render_app_yml.render_app_yml(VALID_ENV, mode="reverse-proxy")
        parsed = _parse_yaml_with_ruby(rendered)
        self.assertIn("templates/web.socketed.template.yml", parsed["templates"])
        self.assertNotIn("templates/cloudflare.template.yml", parsed["templates"])
        self.assertEqual(parsed["expose"], [])

        nginx = (FORUM_DIR / "config/nginx-reverse-proxy.conf.tmpl").read_text(encoding="utf-8")
        self.assertIn("map $http_upgrade $connection_upgrade", nginx)
        self.assertIn("proxy_set_header X-Real-IP $remote_addr;", nginx)
        self.assertIn("proxy_set_header X-Forwarded-For $remote_addr;", nginx)

        caddy = (FORUM_DIR / "config/Caddyfile.tmpl").read_text(encoding="utf-8")
        self.assertIn("trusted_proxies static", caddy)
        self.assertIn("header_up X-Real-IP {client_ip}", caddy)
        self.assertNotIn("{http.request.header.CF-Connecting-IP}", caddy)

    def test_rejects_traversal_root_dir_control_chars_and_invalid_values(self) -> None:
        for field, value, pattern in (
            ("FULLMAG_FORUM_HOST_DIR", "/var/discourse/../etc", "FULLMAG_FORUM_HOST_DIR"),
            ("FULLMAG_FORUM_HOST_DIR", "/", "FULLMAG_FORUM_HOST_DIR"),
            ("DISCOURSE_SMTP_PORT", "99999", "DISCOURSE_SMTP_PORT"),
            ("DISCOURSE_HOSTNAME", "https://forum.fullmag.mzelent.pl", "DISCOURSE_HOSTNAME"),
            ("DISCOURSE_SMTP_ADDRESS", "not a host", "DISCOURSE_SMTP_ADDRESS"),
            ("DISCOURSE_SMTP_PASSWORD", "bad\u2028line", "control characters"),
            ("DISCOURSE_SMTP_PASSWORD", "my-change-me-pass", "placeholder"),
            ("DISCOURSE_SMTP_DOMAIN", "mail.example.net", "placeholder"),
        ):
            with self.subTest(field=field, value=value):
                bad = dict(VALID_ENV, **{field: value})
                with self.assertRaisesRegex(ValueError, pattern):
                    render_app_yml.render_app_yml(bad)

    def test_cli_writes_file_atomically_with_0600_even_over_0644_file(self) -> None:
        with TemporaryDirectory() as tmp:
            env_path = Path(tmp) / "forum.env"
            out_path = Path(tmp) / "containers/app.yml"
            out_path.parent.mkdir(parents=True)
            out_path.write_text("stale", encoding="utf-8")
            out_path.chmod(0o644)

            env_path.write_text(
                "\n".join(f'{k}="{v}"' if k == "DISCOURSE_SMTP_PASSWORD" else f"{k}={v}" for k, v in VALID_ENV.items())
                + "\n",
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
            self.assertEqual(stat.S_IMODE(out_path.stat().st_mode), 0o600)
            parsed = _parse_yaml_with_ruby(out_path.read_text(encoding="utf-8"))
            self.assertEqual(
                parsed["env"]["DISCOURSE_SMTP_PASSWORD"],
                "  super-secret __DISCOURSE_HOSTNAME__ value  ",
            )

    def test_sync_script_copies_expected_runtime_tree_and_theme_zip(self) -> None:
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
            self.assertTrue((target / "theme/fullmag-discourse-theme/assets/InterVariable-v4.1.woff2").is_file())
            self.assertTrue((target / "theme/fullmag-discourse-theme.zip").is_file())


class ForumPluginAndProvisioningContractTest(unittest.TestCase):
    def test_plugin_uses_modern_glimmer_api_initializer_and_preloaded_custom_fields(self) -> None:
        plugin_root = FORUM_DIR / "plugins/discourse-fullmag-orcid"
        required = [
            "plugin.rb",
            "lib/fullmag_orcid/identifier.rb",
            "config/settings.yml",
            "config/locales/client.en.yml",
            "config/locales/server.en.yml",
            "assets/javascripts/discourse/components/fullmag-orcid-badge.gjs",
            "assets/javascripts/discourse/api-initializers/fullmag-orcid-badge.gjs",
            "assets/javascripts/discourse/connectors/user-card-after-username/fullmag-orcid-badge.gjs",
            "assets/javascripts/discourse/connectors/user-profile-primary/fullmag-orcid-badge.gjs",
            "assets/stylesheets/fullmag-orcid.scss",
        ]
        for rel in required:
            self.assertTrue((plugin_root / rel).is_file(), f"Missing plugin file: {rel}")
        self.assertFalse((plugin_root / "assets/javascripts/discourse/initializers").exists())

        initializer = (
            plugin_root / "assets/javascripts/discourse/api-initializers/fullmag-orcid-badge.gjs"
        ).read_text(encoding="utf-8")
        self.assertIn("registerValueTransformer", initializer)
        self.assertIn("post-meta-data-infos", initializer)
        self.assertIn("before: metaDataInfoKeys.DATE", initializer)
        self.assertNotIn("metaDataInfoKeys?.USERNAME", initializer)
        self.assertNotIn("addPosterIcon", initializer)
        self.assertNotIn("decorateWidget", initializer)

        ruby_plugin = (plugin_root / "plugin.rb").read_text(encoding="utf-8")
        self.assertIn("allow_public_user_custom_field", ruby_plugin)
        self.assertIn("@topic_view&.user_custom_fields", ruby_plugin)
        self.assertIn("on: %i[create update destroy]", ruby_plugin)
        self.assertIn("editable: false", ruby_plugin)
        self.assertIn("Identifier.extract", ruby_plugin)

    def test_provision_script_fails_closed_on_security_settings_and_uses_modern_category_apis(self) -> None:
        provision = (FORUM_DIR / "scripts/provision.rb").read_text(encoding="utf-8")
        self.assertIn("def set_required!", provision)
        self.assertIn("set_required!(:enable_local_logins", provision)
        self.assertIn("set_required!(:openid_connect_match_by_email", provision)
        self.assertIn("set_required!(:openid_connect_allow_association_change", provision)
        self.assertIn("defined?(::CategorySetting)", provision)
        self.assertIn("topic_posting_review_mode", provision)
        self.assertIn('category.custom_fields["enable_accepted_answers"] = "true"', provision)
        self.assertIn("parent_category_id: nil", provision)
        self.assertIn("existing.destroy!", provision)


if __name__ == "__main__":
    unittest.main()
