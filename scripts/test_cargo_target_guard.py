"""Contract tests for scripts/rust/cargo_target_guard.rs and compact [profile.dev] workspace settings."""

from __future__ import annotations

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
GUARD_RS = ROOT / "scripts" / "rust" / "cargo_target_guard.rs"
GUARDED_BUILD_SCRIPTS = (
    ROOT / "crates" / "fullmag-build-info" / "build.rs",
    ROOT / "crates" / "fullmag-fem-sys" / "build.rs",
    ROOT / "crates" / "fullmag-fdm-sys" / "build.rs",
    ROOT / "crates" / "fullmag-postprocess-sys" / "build.rs",
)


class CargoTargetGuardContractTests(unittest.TestCase):
    def test_workspace_build_scripts_and_compact_dev_profile_are_wired(self):
        self.assertTrue(GUARD_RS.is_file(), f"Missing {GUARD_RS}")
        for build_rs in GUARDED_BUILD_SCRIPTS:
            text = build_rs.read_text(encoding="utf-8")
            self.assertIn("cargo_target_guard.rs", text, f"{build_rs} must import cargo_target_guard.rs")
            self.assertIn(
                "cargo_target_guard::enforce_external_target_dir(",
                text,
                f"{build_rs} must call enforce_external_target_dir",
            )

        cargo_toml = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
        self.assertIn("[profile.dev]", cargo_toml)
        self.assertIn('debug = "line-tables-only"', cargo_toml)
        self.assertIn('[profile.dev.package."*"]', cargo_toml)
        self.assertIn("debug = 0", cargo_toml)

    def test_guard_runtime_blocks_in_tree_target_and_allows_sanctioned_routes(self):
        rustc = shutil.which("rustc")
        if rustc is None:
            self.skipTest("rustc is not installed on this runner")

        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp).resolve()
            repo = tmp_path / "repo"
            (repo / "crates").mkdir(parents=True)
            (repo / "target" / "debug" / "build" / "fullmag-build-info").mkdir(parents=True)
            external_out = tmp_path / "external-target" / "debug" / "build" / "fullmag-build-info"
            external_out.mkdir(parents=True)

            harness = tmp_path / "harness.rs"
            harness.write_text(
                f'#[path = r#"{GUARD_RS}"#]\n'
                "mod cargo_target_guard;\n"
                "fn main() {\n"
                '    let repo = std::env::args().nth(1).expect("repo arg");\n'
                "    cargo_target_guard::enforce_external_target_dir(std::path::Path::new(&repo));\n"
                "}\n",
                encoding="utf-8",
            )
            binary = tmp_path / ("guard_harness.exe" if os.name == "nt" else "guard_harness")
            compile_res = subprocess.run(
                [rustc, "--edition=2021", str(harness), "-o", str(binary)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(compile_res.returncode, 0, compile_res.stderr)

            base_env = {
                k: v
                for k, v in os.environ.items()
                if k
                not in {
                    "CI",
                    "GITHUB_ACTIONS",
                    "FULLMAG_ALLOW_IN_TREE_TARGET",
                    "FULLMAG_ALLOW_HOST_CARGO",
                    "OUT_DIR",
                    "CARGO_TARGET_DIR",
                }
            }

            def run_guard(extra_env: dict[str, str]) -> subprocess.CompletedProcess[str]:
                return subprocess.run(
                    [str(binary), str(repo)],
                    env={**base_env, **extra_env},
                    capture_output=True,
                    text=True,
                    check=False,
                )

            # 1. Unguarded in-tree OUT_DIR fails closed with actionable guidance.
            in_tree_out = str(repo / "target" / "debug" / "build" / "fullmag-build-info" / "out")
            blocked = run_guard({"OUT_DIR": in_tree_out})
            self.assertNotEqual(blocked.returncode, 0)
            self.assertIn("Refusing to build Rust artifacts into in-tree target directory", blocked.stderr)
            self.assertIn("FULLMAG_ALLOW_IN_TREE_TARGET=1", blocked.stderr)

            # 2. Lexical parent traversal into in-tree target/ is also blocked.
            traversal_out = str(repo / "crates" / ".." / "target" / "debug" / "out")
            blocked_traversal = run_guard({"OUT_DIR": traversal_out})
            self.assertNotEqual(blocked_traversal.returncode, 0)

            # 3. External target dir (Docker volume or storage/builds/<id>) succeeds.
            allowed_external = run_guard({"OUT_DIR": str(external_out / "out")})
            self.assertEqual(allowed_external.returncode, 0, allowed_external.stderr)

            # 4. CI and GITHUB_ACTIONS bypass succeeds.
            self.assertEqual(run_guard({"OUT_DIR": in_tree_out, "CI": "true"}).returncode, 0)
            self.assertEqual(run_guard({"OUT_DIR": in_tree_out, "GITHUB_ACTIONS": "true"}).returncode, 0)

            # 5. Explicit opt-in overrides succeed.
            self.assertEqual(
                run_guard({"OUT_DIR": in_tree_out, "FULLMAG_ALLOW_IN_TREE_TARGET": "1"}).returncode, 0
            )
            self.assertEqual(
                run_guard({"OUT_DIR": in_tree_out, "FULLMAG_ALLOW_HOST_CARGO": "true"}).returncode, 0
            )

            # 6. Missing OUT_DIR succeeds (standalone build.rs contract checks).
            self.assertEqual(run_guard({}).returncode, 0)


if __name__ == "__main__":
    unittest.main()
