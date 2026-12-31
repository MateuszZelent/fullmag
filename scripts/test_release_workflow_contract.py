from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import sysconfig
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import yaml


ROOT = Path(__file__).resolve().parents[1]
RELEASE_WORKFLOW = ROOT / ".github/workflows/release.yml"
WINDOWS_MSI_SCRIPT = ROOT / "scripts/windows/build_windows_msi.ps1"


class ReleaseWorkflowContractTests(unittest.TestCase):
    def test_release_workflow_file_exists(self) -> None:
        self.assertTrue(RELEASE_WORKFLOW.is_file(), "release.yml workflow file must exist")

    def test_workflow_has_only_manual_dispatch_trigger(self) -> None:
        content = RELEASE_WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("workflow_dispatch:", content)
        self.assertNotIn("push:", content)
        self.assertNotIn("pull_request:", content)

    @unittest.skipUnless(os.name == "posix", "GitHub CLI fixture uses a POSIX executable")
    def test_just_release_dispatches_one_unpublished_build_and_prints_its_url(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            python = directory / "fixture-python"
            python.symlink_to(sys.executable)
            cli = directory / "gh"
            calls = directory / "calls.jsonl"
            url = "https://github.com/team/fullmag/actions/runs/918"
            cli.write_text(
                f"#!{sys.executable}\n"
                "import json, os, sys\n"
                "with open(os.environ['CALLS'], 'a') as log:\n"
                "    print(json.dumps([sys.argv[1:], json.load(sys.stdin)]), file=log)\n"
                "if os.environ['RESPONSE'] == 'refused': sys.exit(4)\n"
                "if os.environ['RESPONSE'] == 'empty': sys.exit(0)\n"
                f"print(json.dumps({{'workflow_run_id': 918, 'html_url': '{url}'}}))\n",
                encoding="utf-8",
            )
            cli.chmod(0o700)

            # Even a successful dispatch must never prepare local build paths.
            checkout = directory / "Fullmag Test"
            (checkout / "scripts/ci").mkdir(parents=True)
            for name in ("justfile", "scripts/just_storage_shell.sh", "scripts/ci/dispatch_desktop_release.py"):
                (checkout / name).write_bytes((ROOT / name).read_bytes())
            (checkout / "scripts/fullmag_storage.py").write_text(
                "import sys\nif sys.argv[1] != 'resolve': sys.exit('unexpected local build job')\n",
                encoding="utf-8",
            )

            def release(*args, response="accepted"):
                calls.write_text("")
                env = {
                    **os.environ,
                    "PATH": tmp + os.pathsep + os.environ["PATH"],
                    "FULLMAG_STORAGE_PYTHON": str(python),
                    "GH_CONFIG_DIR": tmp,
                    "GH_TOKEN": "fixture",
                    "GITHUB_TOKEN": "fixture",
                    "CALLS": str(calls),
                    "RESPONSE": response,
                }
                return subprocess.run(
                    ["just", "release", *args], cwd=checkout, env=env, capture_output=True, text=True, timeout=30
                )

            for args, platform in [((), "both"), (("windows",), "windows"), (("linux",), "linux")]:
                with self.subTest(platform=platform):
                    result = release(*args)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIn(url, result.stdout)
                    [call] = calls.read_text().splitlines()
                    command, payload = json.loads(call)
                    self.assertEqual(command[0], "api")
                    self.assertIn("repos/{owner}/{repo}/actions/workflows/release.yml/dispatches", command)
                    self.assertIn("X-GitHub-Api-Version: 2026-03-10", command)
                    self.assertEqual(command[command.index("--method") + 1], "POST")
                    self.assertEqual(command[command.index("--input") + 1], "-")
                    self.assertEqual(payload, {
                        "ref": "master",
                        "inputs": {"platform": platform, "solver_profile": "native-mpi", "publish": False},
                    })
                    self.assertIs(payload["inputs"]["publish"], False)
            for response in ("refused", "empty"):
                with self.subTest(response=response):
                    result = release("linux", response=response)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertNotIn(url, result.stdout)
                    self.assertEqual(len(calls.read_text().splitlines()), 1)
            for invalid in ("macos", "windows; exit 0", "linux --publish"):
                with self.subTest(invalid=invalid):
                    self.assertNotEqual(release(invalid).returncode, 0)
                    self.assertEqual(calls.read_text(), "")

    def test_tag_binding_accepts_same_commit_and_rejects_mismatch(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            remote = root / "origin.git"
            repo = root / "checkout"
            subprocess.run(["git", "init", "--bare", "--quiet", remote], check=True)
            subprocess.run(["git", "init", "--quiet", repo], check=True)

            def git(*args):
                return subprocess.check_output(["git", *args], cwd=repo, text=True).strip()

            git("config", "user.email", "ci@example.invalid")
            git("config", "user.name", "CI")
            git("remote", "add", "origin", str(remote))
            git("commit", "--allow-empty", "-qm", "build source")
            first = git("rev-parse", "HEAD")
            bind = ["bash", str(ROOT / "scripts/ci/bind_release_tag.sh"), "v1.0.0"]
            subprocess.run([*bind, first], cwd=repo, check=True)
            subprocess.run([*bind, first], cwd=repo, check=True)
            git("commit", "--allow-empty", "-qm", "different build")
            result = subprocess.run([*bind, git("rev-parse", "HEAD")], cwd=repo)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(git("ls-remote", "origin", "refs/tags/v1.0.0").split()[0], first)

    def test_extracted_archive_rejects_file_or_identity_drift(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "fullmag"
            binary.write_bytes(b"binary")
            manifest = {
                "tag": "v1", "git_sha": "sha", "source_identity": {"head_commit_full": "sha"},
                "platform": "linux-x86_64", "files_sha256": {"fullmag": hashlib.sha256(b"binary").hexdigest()},
            }
            manifest_path = root / "release-manifest.json"
            command = [sys.executable, str(ROOT / "scripts/ci/verify_release_bundle.py"), str(root), "v1", "sha"]
            for name in ("LICENSE", "NOTICE", "CITATION.cff", "CITATION.bib"):
                content = (ROOT / name).read_bytes()
                (root / name).write_bytes(content)
                manifest["files_sha256"][name] = hashlib.sha256(content).hexdigest()
            importer = "fullmag/importers/mx3/cli.py"
            target = root / "python/site-packages" / importer
            target.parent.mkdir(parents=True)
            target.write_bytes(b"importer")
            wheel = root / "python/fullmag-0.1.0-py3-none-any.whl"
            with zipfile.ZipFile(wheel, "w") as archive:
                archive.writestr(importer, target.read_bytes())
            for path in (target, wheel):
                manifest["files_sha256"][path.relative_to(root).as_posix()] = hashlib.sha256(path.read_bytes()).hexdigest()
            manifest_path.write_text(json.dumps(manifest))
            subprocess.run([*command, "linux-x86_64"], check=True, capture_output=True)
            pinned = [*command, "linux-x86_64", "--desktop", "native-mpi", "53", "team/fullmag"]
            manifest.update(product="fullmag", repository="team/fullmag", solver_profile="native-mpi", release_build=53)
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8-sig")
            subprocess.run(pinned, check=True, capture_output=True)
            for key, invalid in (
                ("product", "other"), ("repository", "owner/fork"), ("solver_profile", "native"),
                ("release_build", "53"), ("release_build", 52), ("release_build", None),
            ):
                with self.subTest(key=key, invalid=invalid):
                    manifest_path.write_text(json.dumps({**manifest, key: invalid}))
                    mismatch = subprocess.run(pinned, capture_output=True, text=True)
                    self.assertNotEqual(mismatch.returncode, 0)
                    self.assertIn("desktop update identity", mismatch.stderr)
            # An internally consistent inventory can still omit the attribution.
            notice = root / "NOTICE"
            notice.unlink()
            digest = manifest["files_sha256"].pop("NOTICE")
            manifest_path.write_text(json.dumps(manifest))
            missing = subprocess.run([*command, "linux-x86_64"], capture_output=True, text=True)
            self.assertNotEqual(missing.returncode, 0)
            self.assertIn("NOTICE", missing.stderr)
            notice.write_bytes((ROOT / "NOTICE").read_bytes())
            manifest["files_sha256"]["NOTICE"] = digest
            manifest_path.write_text(json.dumps(manifest))
            self.assertNotEqual(subprocess.run([*command, "windows-x86_64"], capture_output=True).returncode, 0)
            binary.write_bytes(b"modified")
            self.assertNotEqual(subprocess.run([*command, "linux-x86_64"], capture_output=True).returncode, 0)
            binary.unlink()
            self.assertNotEqual(subprocess.run([*command, "linux-x86_64"], capture_output=True).returncode, 0)

    def test_desktop_rejects_the_developer_bridge_in_either_python_copy(self) -> None:
        verify = runpy.run_path(str(ROOT / "scripts/ci/verify_release_bundle.py"))["verify_desktop_importer"]
        importer = "fullmag/importers/mx3/cli.py"
        bridge = "fullmag/importers/mx3/valid_bridge.py"
        for section in ("site", "wheel", "neither"):
            with self.subTest(section=section), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                python = root / "python"
                site = python / "site-packages"
                (site / importer).parent.mkdir(parents=True)
                (site / importer).write_bytes(b"importer")
                if section == "site":
                    (site / bridge).write_bytes(b"developer")
                with zipfile.ZipFile(python / "fullmag-0.1-py3-none-any.whl", "w") as wheel:
                    wheel.writestr(importer, b"importer")
                    if section == "wheel":
                        wheel.writestr(bridge, b"developer")
                if section == "neither":
                    verify(root)
                else:
                    with self.assertRaisesRegex(ValueError, "valid_bridge"):
                        verify(root)

    def test_workflow_defines_required_inputs(self) -> None:
        content = RELEASE_WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("version_prefix:", content)
        self.assertIn("custom_tag:", content)
        self.assertIn("is_prerelease:", content)

    def test_workflow_has_linux_and_windows_matrix_jobs(self) -> None:
        content = RELEASE_WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("build-linux:", content)
        self.assertEqual(yaml.safe_load(content)["jobs"]["build-linux"]["runs-on"], "ubuntu-22.04")
        self.assertIn("build-windows:", content)
        self.assertEqual(yaml.safe_load(content)["jobs"]["build-windows"]["runs-on"], "windows-2022")
        self.assertIn("publish-release:", content)

    def test_workflow_builds_the_complete_runtime_and_static_frontend(self) -> None:
        content = RELEASE_WORKFLOW.read_text(encoding="utf-8")
        self.assertGreaterEqual(content.count("-p fullmag-api"), 2)
        self.assertGreaterEqual(content.count("FULLMAG_CONTROL_ROOM_STATIC_EXPORT: 1"), 2)
        self.assertIn(".fullmag/local/web/index.html", content)
        self.assertIn("fullmag-api.exe", content)
        self.assertIn("libdbus-1-dev", content)

    def test_builds_pin_the_desktop_platform_and_include_private_python(self) -> None:
        jobs = yaml.safe_load(RELEASE_WORKFLOW.read_text(encoding="utf-8"))["jobs"]
        self.assertEqual(jobs["build-linux"]["runs-on"], "ubuntu-22.04")
        for job in ("build-linux", "build-windows"):
            with self.subTest(job=job):
                commands = "\n".join(step.get("run", "") for step in jobs[job]["steps"])
                self.assertLess(commands.index("stage_release_python.py"), commands.index("files_sha256"))
                self.assertEqual(commands.count("stage_release_python.py"), 1)
                wheel = next(step for step in jobs[job]["steps"] if step.get("name") == "Build Python wheel package")
                self.assertEqual(wheel["env"]["FULLMAG_DESKTOP_WHEEL"], "1")

    def test_release_uses_only_hashed_desktop_wheels(self) -> None:
        stage = runpy.run_path(str(ROOT / "scripts/ci/stage_release_python.py"))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "python").mkdir()
            wheel = root / "fullmag-0.1.0-py3-none-any.whl"
            wheel.write_bytes(b"first-party wheel")

            def inspect_install(args, *, check):
                self.assertTrue(check)
                self.assertIn("--require-hashes", args)
                self.assertIn("--only-binary=:all:", args)
                self.assertNotIn("--no-deps", args)
                self.assertEqual(Path(args[args.index("--target") + 1]), root / "python/site-packages")
                locked = Path(args[args.index("-r") + 1]).read_text(encoding="utf-8")
                for name in ("numpy", "h5py", "zarr"):
                    self.assertRegex(locked, rf"(?m)^{name}==[\d.]+ --hash=sha256:[0-9a-f]{{64}}")
                digest = hashlib.sha256(wheel.read_bytes()).hexdigest()
                self.assertIn(f"{wheel.as_uri()} --hash=sha256:{digest}", locked)

            with patch.object(subprocess, "run", side_effect=inspect_install) as install:
                stage["install_packages"](root, wheel)
                install.assert_called_once()
            self.assertEqual((root / "python" / wheel.name).read_bytes(), wheel.read_bytes())

    def test_native_python_resolves_meshing_with_pinned_wheels(self) -> None:
        stage = runpy.run_path(str(ROOT / "scripts/ci/stage_release_python.py"))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "python").mkdir()
            wheel = root / "fullmag-0.1.0-py3-none-any.whl"
            wheel.write_bytes(b"first-party wheel")

            def inspect_install(args, *, check):
                self.assertTrue(check)
                self.assertIn("--require-hashes", args)
                locked = Path(args[args.index("-r") + 1]).read_text(encoding="utf-8")
                self.assertIn(f"fullmag[meshing] @ {wheel.as_uri()} --hash=", locked)
                self.assertIn("--ignore-installed", args)
                prefix = Path(args[args.index("--prefix") + 1])
                site = Path(sysconfig.get_path("purelib", vars={"base": str(prefix)}))
                site.relative_to(prefix)
                site.mkdir(parents=True)
                (site / "gmsh.py").write_text("binding")
                (prefix / "lib").mkdir(exist_ok=True)
                (prefix / "lib" / library).write_bytes(b"native")
                (prefix / "lib/gmsh.dll.lib").write_bytes(b"unused import library")
                notices = prefix / "share/doc/gmsh"
                notices.mkdir(parents=True)
                (notices / "LICENSE.txt").write_text("notice")
                for name in ("gmsh", "manifold3d", "meshio", "scipy", "trimesh", "numpy"):
                    line = next(line for line in locked.splitlines() if line.startswith(name + "=="))
                    count = 1 if name in {"meshio", "trimesh"} else 2
                    self.assertRegex(line, rf"^{name}==[\d.]+( --hash=sha256:[0-9a-f]{{64}}){{{count}}}$")

            library = "gmsh-4.15.dll" if sys.platform == "win32" else "libgmsh.so.4.15"
            (root / "python/site-packages").mkdir()
            with patch.object(subprocess, "run", side_effect=inspect_install) as install:
                stage["install_packages"](root, wheel, native=True)
                install.assert_called_once()
            self.assertEqual((root / "python/site-packages/gmsh.py").read_text(), "binding")
            self.assertEqual((root / "python/lib" / library).read_bytes(), b"native")
            self.assertEqual((root / "licenses/Gmsh.txt").read_text(), "notice")
            self.assertFalse((root / "python/lib/gmsh.dll.lib").exists())

    def test_release_registers_only_the_shipped_cpu_engine(self) -> None:
        stage = ROOT / "scripts/ci/stage_release_runtime.py"
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "bin").mkdir()
            cli = root / "bin" / ("fullmag.exe" if sys.platform == "win32" else "fullmag")
            command = [sys.executable, "-B", str(stage), str(root), "v1.2.3"]
            missing = subprocess.run(command, capture_output=True, text=True)
            self.assertNotEqual(missing.returncode, 0)
            self.assertIn("Missing packaged Fullmag CLI", missing.stderr)
            cli.write_bytes(b"cli")
            subprocess.run(command, check=True)
            example = "examples/fdm_cpu_relax_smoke.py"
            self.assertEqual((root / example).read_bytes(), (ROOT / example).read_bytes())
            guide = (root / "readme.md").read_text(encoding="utf-8")
            self.assertIn("fullmag-ui.exe", guide)
            self.assertIn("FDM", guide)
            self.assertNotIn("fullmagvalid", guide.lower())
            manifest = root / "runtimes/cpu-reference/manifest.json"
            pack = json.loads(manifest.read_text())
            self.assertEqual((pack["family"], pack["version"]), ("cpu-reference", "v1.2.3"))
            self.assertEqual((manifest.parent / pack["worker"]).resolve(strict=True), cli)
            self.assertEqual(pack["engines"], [{
                "backend": "fdm", "device": "cpu", "mode": "strict",
                "precision": "double", "public": True, "stability": "production",
            }])

    def test_every_archive_job_checks_the_tauri_worker_exit_before_packaging(self) -> None:
        jobs = yaml.safe_load(RELEASE_WORKFLOW.read_text(encoding="utf-8"))["jobs"]
        for job in ("build-linux", "build-windows"):
            with self.subTest(job=job):
                steps = jobs[job]["steps"]
                checks = [step for step in steps if "cargo test" in step.get("run", "")
                          and "-p fullmag-desktop --bin fullmag-ui" in step["run"]]
                self.assertEqual(len(checks), 1)
                self.assertNotIn("if", checks[0])
                self.assertIn("script_mode_worker_exit", checks[0]["run"].split())
                self.assertIn("desktop_window::tests", checks[0]["run"].split())
                self.assertIn("splash::tests", checks[0]["run"].split())
                self.assertIn("api_sidecar::tests", checks[0]["run"].split())
                self.assertIn("desktop_updates::tests", checks[0]["run"].split())
                stage = next(s for s in steps if "stage_release_runtime.py" in s.get("run", ""))
                self.assertLess(steps.index(checks[0]), steps.index(stage))

    def test_release_manifests_bind_solver_profile_build_number_and_repository(self) -> None:
        jobs = yaml.safe_load(RELEASE_WORKFLOW.read_text(encoding="utf-8"))["jobs"]
        expected_env = {
            "SOLVER_PROFILE": "${{ inputs.solver_profile }}",
            "RELEASE_BUILD": "${{ github.run_number }}",
            "REPOSITORY": "${{ github.repository }}",
        }
        for job in ("build-linux", "build-windows"):
            with self.subTest(job=job):
                assemble = next(
                    step for step in jobs[job]["steps"]
                    if step.get("name", "").startswith("Assemble ")
                )
                self.assertEqual({key: assemble["env"].get(key) for key in expected_env}, expected_env)

        linux_assemble = next(
            step for step in jobs["build-linux"]["steps"]
            if step.get("name") == "Assemble Linux release bundle"
        )
        run = linux_assemble["run"]
        heredoc = "python - \"$DIST_DIR\" \"$TAG\" \"$GIT_SHA\" <<'PY'\n"
        start = run.index(heredoc) + len(heredoc)
        end = run.index("\nPY", start)
        serializer = run[start:end]

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            dist = root / "dist"
            dist.mkdir()
            (root / "source-identity.json").write_text(
                json.dumps({"head_commit_full": "a" * 40}), encoding="utf-8"
            )
            env = os.environ.copy()
            env.update({
                "SOLVER_PROFILE": "native-mpi",
                "RELEASE_BUILD": "123",
                "REPOSITORY": "fullmag/fullmag",
                "VERSION_PREFIX": "0.1.0",
            })
            subprocess.run(
                [sys.executable, "-B", "-c", serializer, str(dist), "v0.1.0-20261217-120000", "a" * 40],
                cwd=root,
                env=env,
                check=True,
            )
            manifest = json.loads((dist / "release-manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(
            {key: manifest[key] for key in ("solver_profile", "release_build", "repository")},
            {"solver_profile": "native-mpi", "release_build": 123, "repository": "fullmag/fullmag"},
        )

        windows_assemble = next(
            step for step in jobs["build-windows"]["steps"]
            if step.get("name") == "Assemble Windows release bundle"
        )
        self.assertIn("$solverProfile = $env:SOLVER_PROFILE", windows_assemble["run"])
        self.assertIn("release_build = $releaseBuild", windows_assemble["run"])
        self.assertIn("$repository = $env:REPOSITORY", windows_assemble["run"])

    def test_release_body_has_one_dynamic_desktop_update_marker(self) -> None:
        publish_job = yaml.safe_load(RELEASE_WORKFLOW.read_text(encoding="utf-8"))["jobs"]["publish-release"]
        self.assertEqual(publish_job["if"], "inputs.publish")
        steps = publish_job["steps"]
        publish = next(step for step in steps if step.get("name") == "Create GitHub Release")
        body = publish["with"]["body"]
        marker_lines = [line for line in body.splitlines() if line.startswith("<!-- fullmag-desktop-v1 ")]
        self.assertEqual(len(marker_lines), 1)
        marker_json = marker_lines[0].removeprefix("<!-- fullmag-desktop-v1 ").removesuffix(" -->")
        self.assertEqual(
            marker_json,
            '{"solver_profile":"${{ inputs.solver_profile }}","release_build":${{ github.run_number }}}',
        )
        resolved = marker_json.replace("${{ inputs.solver_profile }}", "native-mpi")
        resolved = resolved.replace("${{ github.run_number }}", "123")
        self.assertEqual(json.loads(resolved), {"solver_profile": "native-mpi", "release_build": 123})
        self.assertEqual(publish["with"]["tag_name"], "${{ needs.prepare-release.outputs.tag_name }}")

    def test_both_release_jobs_smoke_the_packaged_cpu_solver_before_upload(self) -> None:
        jobs = yaml.safe_load(RELEASE_WORKFLOW.read_text(encoding="utf-8"))["jobs"]
        for job in ("build-linux", "build-windows"):
            with self.subTest(job=job):
                steps = jobs[job]["steps"]
                commands = "\n".join(step.get("run", "") for step in steps)
                self.assertIn("stage_release_runtime.py", commands)
                self.assertIn("smoke_release_solver.py", commands)
                self.assertLess(commands.index("stage_release_runtime.py"), commands.index("files_sha256"))
                self.assertLess(commands.index("verify_release_bundle.py"), commands.index("smoke_release_solver.py"))
                self.assertGreater(commands.rindex("verify_release_bundle.py"), commands.index("smoke_release_solver.py"))
                self.assertTrue(steps[-1]["uses"].startswith("actions/upload-artifact@"))

    def test_workflow_rejects_unsafe_release_inputs(self) -> None:
        content = RELEASE_WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("CUSTOM_TAG_INPUT", content)
        self.assertIn("VERSION_PREFIX_INPUT", content)
        self.assertIn("invalid semantic version prefix", content)
        self.assertIn("invalid custom tag", content)
        self.assertNotIn('PREFIX="${{ inputs.version_prefix }}"', content)
        self.assertNotIn('CUSTOM_TAG="${{ inputs.custom_tag }}"', content)

    def test_workflow_validates_bundle_contents_before_upload(self) -> None:
        content = RELEASE_WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("test -x \"${DIST_DIR}/bin/fullmag\"", content)
        self.assertIn('test -f "${WEB_DIR}/index.html"', content)
        self.assertIn("tar -tzf", content)
        self.assertIn('"$WEB\\index.html"', content)
        self.assertIn("CreateFromDirectory", content)
        self.assertNotIn('Compress-Archive -Path "$DIST"', content)
        self.assertIn("FullName.Replace('\\', '/')", content)
        self.assertIn('(Resolve-Path $DIST).Path', content)
        self.assertIn("ZipFile", content)

    def test_runtime_resolvers_support_packaged_install_root(self) -> None:
        cli = (ROOT / "crates/fullmag-cli/src/control_room.rs").read_text(encoding="utf-8")
        desktop = (ROOT / "apps/desktop/src-tauri/src/api_sidecar.rs").read_text(encoding="utf-8")
        for content in (cli, desktop):
            self.assertIn("packaged_install_root", content)
            self.assertIn(".fullmag", content)
            self.assertIn("local", content)
            self.assertIn("web", content)

    def test_windows_msi_uses_the_active_static_export(self) -> None:
        content = WINDOWS_MSI_SCRIPT.read_text(encoding="utf-8")
        self.assertIn("FULLMAG_CONTROL_ROOM_STATIC_EXPORT", content)
        self.assertIn("apps\\control-room\\out", content)
        self.assertIn("web\\index.html", content)
        self.assertNotIn("apps\\web\\out", content)

    def test_accepted_runtimes_are_in_portable_and_windows_packages(self) -> None:
        portable = (ROOT / "scripts/package_fullmag_portable.sh").read_text(encoding="utf-8")
        validator = (ROOT / "scripts/validate_portable_bundle.sh").read_text(encoding="utf-8")
        windows = WINDOWS_MSI_SCRIPT.read_text(encoding="utf-8")
        packaged_binaries = (
            "fullmag-api-accepted-scheduler",
            "fullmag-runtime-service",
            "fullmag-api-resource-pool",
            "fullmag-api-accepted-fem-preparer",
            "fullmag-api-accepted-fem-preparation-supervisor",
            "fullmag-api-accepted-fem-preparation-scheduler",
            "fullmag-api-preparation-resource-pool",
            "fullmag-api-preparation-retry",
        )
        for binary in packaged_binaries:
            with self.subTest(binary=binary):
                self.assertIn(f"bin/{binary}", portable)
                self.assertIn(f"bin/{binary}", validator)
                self.assertIn(f"bin/{binary}.exe", windows)

    def test_portable_runtime_dependencies_are_installed_with_runpath(self) -> None:
        portable = (ROOT / "scripts/package_fullmag_portable.sh").read_text(encoding="utf-8")
        makefile = (ROOT / "Makefile").read_text(encoding="utf-8")
        required = set(re.findall(
            r'require_file "\$\{REPO_ROOT\}/\.fullmag/local/bin/(fullmag-api-[\w-]+)"',
            portable,
        ))
        self.assertEqual(len(required), 9)
        installed = set(re.findall(r'cargo_target_profile_dir/(fullmag-api-[\w-]+)', makefile))
        runpath = set(re.findall(
            r"patchelf --set-rpath '[^']+' \"\$\(FULLMAG_INTERNAL_INSTALL_ROOT\)/bin/(fullmag-api-[\w-]+)",
            makefile,
        ))
        for names, body in re.findall(r'for binary in ([^;]+); do \\\n(.*?)\n\t*done', makefile, re.S):
            if '$$cargo_target_profile_dir/$$binary' in body and 'cp ' in body and 'mv -f' in body:
                installed.update(names.split())
            if 'patchelf --set-rpath' in body and 'bin/$$binary' in body:
                runpath.update(names.split())
        self.assertFalse(required - installed, f"Not installed: {sorted(required - installed)}")
        self.assertFalse(required - runpath, f"Missing runpath: {sorted(required - runpath)}")

    def test_managed_runtime_export_has_safe_automatic_pruning(self) -> None:
        exporter = (ROOT / "scripts/export_fem_gpu_runtime.sh").read_text(encoding="utf-8")
        pruner = (ROOT / "scripts/prune_managed_fem_runtimes.sh").read_text(encoding="utf-8")
        self.assertIn("FULLMAG_RUNTIME_PRUNE", exporter)
        self.assertIn("prune_managed_fem_runtimes.sh", exporter)
        self.assertIn("FULLMAG_RUNTIME_KEEP_PER_FAMILY", pruner)
        self.assertIn("PROTECTED_ROOTS", pruner)
        self.assertIn("fem-gpu-host", pruner)

    def test_fullmagvalid_release_gate_runs_before_remote_tag_binding(self) -> None:
        content = RELEASE_WORKFLOW.read_text(encoding="utf-8")
        publish_section = content.split("publish-release:", 1)[1]
        checksum_idx = publish_section.index("> SHA256SUMS")
        gate_idx = publish_section.index("Verify FullMagValid Release Gate")
        verify_script_idx = publish_section.index("verify_fullmagvalid_release_gate.py")
        bind_tag_idx = publish_section.index("bind_release_tag.sh")
        gh_release_idx = publish_section.index("Create GitHub Release")
        self.assertLess(checksum_idx, gate_idx)
        self.assertLess(gate_idx, verify_script_idx)
        self.assertLess(verify_script_idx, bind_tag_idx)
        self.assertLess(bind_tag_idx, gh_release_idx)

    def test_public_release_contains_only_user_packages_and_their_checksums(self) -> None:
        steps = yaml.safe_load(RELEASE_WORKFLOW.read_text(encoding="utf-8"))["jobs"]["publish-release"]["steps"]
        publish = next(step for step in steps if step.get("name") == "Create GitHub Release")
        base = "release-artifacts/fullmag-${{ needs.prepare-release.outputs.tag_name }}"
        self.assertEqual(publish["with"]["files"].splitlines(), [
            f"{base}-linux-x86_64.tar.gz",
            f"{base}-windows-x86_64.zip",
            "release-artifacts/SHA256SUMS",
        ])
        gate = next(step for step in steps if step.get("name") == "Verify FullMagValid Release Gate")
        self.assertNotIn(">> SHA256SUMS", gate["run"])
        self.assertNotIn("release-artifacts/release-qualification-", gate["run"])

    def test_version_tag_computation_format(self) -> None:
        prefix = "0.1.0"
        timestamp = datetime.now(timezone.utc).strftime("%Y%m%d-%H%M%S")
        generated_tag = f"v{prefix}-{timestamp}"

        # Assert format: v0.1.0-YYYYMMDD-HHMMSS
        pattern = r"^v\d+\.\d+\.\d+-\d{8}-\d{6}$"
        self.assertIsNotNone(
            re.match(pattern, generated_tag),
            f"Generated tag {generated_tag} does not match expected iterative timestamp format",
        )


if __name__ == "__main__":
    unittest.main()
