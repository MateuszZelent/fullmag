"""Contract tests for the CUDA desktop release recipe, without a compiler."""
import hashlib
import io
import json
import math
import os
from pathlib import Path
import subprocess
import runpy
import tarfile
import tempfile
import unittest
from unittest import mock
import zipfile

import yaml


ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts/ci/release_desktop_native.py"


class NativeDesktopReleaseTests(unittest.TestCase):
    def setUp(self):
        self.native = runpy.run_path(str(SCRIPT))
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)

    def test_scoped_cuda_archives_and_pinned_hash(self):
        archive = self.work / "sdk.zip"
        with zipfile.ZipFile(archive, "w") as data:
            data.writestr("libcufft-archive/bin/cufft64_11.dll", b"runtime")
            data.writestr("libcufft-archive/lib/x64/cufft.lib", b"link")
            data.writestr("libcufft-archive/lib/x64/cufft_static.lib", b"unused")
        dest = self.work / "sdk"
        unpack = self.native["unpack_cuda"]
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            unpack(archive, dest, "0" * 64)
        self.assertFalse(dest.exists())
        unpack(archive, dest, hashlib.sha256(archive.read_bytes()).hexdigest())
        self.assertEqual((dest / "bin/cufft64_11.dll").read_bytes(), b"runtime")
        self.assertTrue((dest / "lib/x64/cufft.lib").is_file())
        self.assertFalse((dest / "lib/x64/cufft_static.lib").exists())
        self.assertNotIn("nvidia_driver", self.native["COMPONENTS"])
        self.assertNotIn("cuda_compat", self.native["COMPONENTS"])

    def test_rejects_an_escaping_sdk_path(self):
        for name in ("pkg/../outside", "pkg/dir/../../../outside", "/absolute", "pkg/C:/outside"):
            with self.subTest(name=name):
                path = self.work / "bad.zip"
                with zipfile.ZipFile(path, "w") as data:
                    data.writestr(name, b"wrong")
                with self.assertRaises(ValueError):
                    self.native["unpack_cuda"](path, self.work / "sdk", hashlib.sha256(path.read_bytes()).hexdigest())
                self.assertFalse((self.work / "outside").exists())

    def test_linux_toolkit_keeps_sonames_and_cuda_link_inputs_only(self):
        path = self.work / "sdk.tar.xz"
        with tarfile.open(path, "w:xz") as data:
            for name in ("libcublas.so.12.1", "libcudadevrt.a", "libcudart_static.a", "libcublas_static.a"):
                item = tarfile.TarInfo("pkg/lib/" + name)
                item.size = 3
                data.addfile(item, io.BytesIO(b"elf"))
            link = tarfile.TarInfo("pkg/lib/libcublas.so.12")
            link.type = tarfile.SYMTYPE
            link.linkname = "libcublas.so.12.1"
            data.addfile(link)
        dest = self.work / "sdk"
        self.native["unpack_cuda"](path, dest, hashlib.sha256(path.read_bytes()).hexdigest())
        lib = dest / "lib"
        self.assertTrue((lib / "libcublas.so.12").samefile(lib / "libcublas.so.12.1"))
        self.assertTrue((lib / "libcudadevrt.a").is_file())
        self.assertTrue((lib / "libcudart_static.a").is_file())
        self.assertFalse((lib / "libcublas_static.a").exists())

    def test_mpich_stages_only_the_pinned_runtime_its_headers_and_licenses(self):
        archive = self.work / "mpich.whl"
        unpack = self.native["unpack_mpich"]
        dest = self.work / "mpich"
        with zipfile.ZipFile(archive, "w") as data:
            for file in ("include/mpi.h", "include/mpi_proto.h", "include/mpio.h", "lib/libmpi.so.12",
                         "lib/mpich/libfabric.so.1", "lib/mpich/libucs.so.0", "lib/mpich/libuct.so.0",
                         "lib/mpich/libucs_signal.so.0", "lib/mpich/libucm.so.0", "lib/mpich/libucp.so.0",
                         "bin/mpiexec", "lib/mpich/libfabric/libverbs-fi.so", "../../escape"):
                data.writestr("mpich-4.3.2.data/data/" + file, b"example")
            for item in ("LICENSE", "LICENSE.ofi", "LICENSE.ucx"):
                data.writestr("mpich-4.3.2.dist-info/licenses/" + item, b"notice")
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            unpack(archive, dest, "0" * 64)
        self.assertFalse(dest.exists())
        unpack(archive, dest, hashlib.sha256(archive.read_bytes()).hexdigest())
        self.assertEqual((dest / "include/mpi.h").read_bytes(), b"example")
        self.assertFalse((dest / "bin").exists())
        self.assertFalse((self.work / "escape").exists())
        stage = runpy.run_path(str(ROOT / "scripts/ci/stage_release_native.py"))
        lib, notices = self.work / "lib", self.work / "notices"
        lib.mkdir()
        notices.mkdir()
        stage["stage_mpich"](dest, lib, notices)
        self.assertEqual((lib / "libmpi.so.12").read_bytes(), b"example")
        self.assertEqual(len(list((lib / "mpich").iterdir())), 6)
        self.assertEqual((lib / "etc/ucx/ucx.conf").read_bytes(), b"UCX_TLS=self\n")
        self.assertFalse((lib / "include").exists())
        self.assertEqual((notices / "MPICH/LICENSE.ofi").read_bytes(), b"notice")

    def test_mpi_flags_use_the_same_distribution_as_the_packaged_libraries(self):
        flags = self.native["mpi_flags"]
        with mock.patch.dict(flags.__globals__, DEVICE_POISSON=True, WINDOWS=False):
            args = flags(self.work)
            for lang in ("C", "CXX"):
                self.assertIn(f"-DMPI_{lang}_COMPILER_INCLUDE_DIRS=" + (self.work / "mpich/include").as_posix(), args)
                self.assertIn(f"-DMPI_{lang}_LIB_NAMES=mpi", args)
            self.assertIn("-DMPI_mpi_LIBRARY=" + (self.work / "mpich/lib/libmpi.so.12").as_posix(), args)
        with mock.patch.dict(flags.__globals__, DEVICE_POISSON=True, WINDOWS=True):
            self.assertIn("-DMPI_GUESS_LIBRARY_NAME=MSMPI", flags(self.work))
        with mock.patch.dict(flags.__globals__, DEVICE_POISSON=False):
            self.assertEqual(flags(self.work), [])

    def test_msmpi_packaging_rejects_an_unverified_installer(self):
        stage = runpy.run_path(str(ROOT / "scripts/ci/stage_release_native.py"))
        installer = self.work / "MSMpiSetup.exe"
        installer.write_bytes(b"fixture")
        root = self.work / "archive"
        root.mkdir()
        with self.assertRaisesRegex(ValueError, "Microsoft MPI"):
            stage["stage_msmpi"](self.work, root)
        self.assertFalse((root / "prerequisites").exists())
        with mock.patch.dict(stage["stage_msmpi"].__globals__, MSMPI_HASH=hashlib.sha256(b"fixture").hexdigest()):
            stage["stage_msmpi"](self.work, root)
        self.assertEqual((root / "prerequisites/MSMpiSetup.exe").read_bytes(), b"fixture")

    def test_device_poisson_pairs_cuda_hypre_with_mpi_mfem(self):
        for mpi in (False, True):
            with self.subTest(mpi=mpi):
                flags = self.native["hypre_flags"](self.work, mpi=mpi)
                mfem = self.native["mfem_flags"](self.work, mpi=mpi)
                setting = "ON" if mpi else "OFF"
                self.assertIn(f"-DHYPRE_ENABLE_MPI={setting}", flags)
                self.assertIn(f"-DHYPRE_ENABLE_CUDA={setting}", flags)
                self.assertIn("-DHYPRE_ENABLE_UMPIRE=OFF", flags)
                self.assertIn(f"-DMFEM_USE_MPI={setting}", mfem)
                self.assertIn("-DMFEM_USE_CUDA=ON", mfem)
                self.assertEqual("-DHYPRE_DIR=" + (self.work / "hypre").as_posix() in mfem, mpi)
        action = yaml.safe_load((ROOT / ".github/actions/desktop-native/action.yml").read_text())
        steps = action["runs"]["steps"]
        stages = {s.get("id"): i for i, s in enumerate(steps) if s.get("id")}
        self.assertLess(stages["hypre"], stages["mfem"])
        for key in ("hypre", "mfem"):
            self.assertIn("env.DESKTOP_MPI", steps[stages[key]]["with"]["key"])

    def test_desktop_uses_standalone_mfem_and_checks_shutdown_status(self):
        self.assertIn("-DFULLMAG_FEM_WITH_SLEPC=OFF", self.native["fullmag_flags"](self.work))
        check = runpy.run_path(str(ROOT / "scripts/ci/smoke_release_solver.py"))["check_fem_shutdown"]
        for statuses in ((0, 0), (-1,), (0, -1)):
            with self.subTest(statuses=statuses):
                native = mock.Mock()
                finalize = native.fullmag_fem_process_runtime_finalize_v1
                finalize.side_effect = statuses
                if statuses == (0, 0):
                    check(native)
                else:
                    with self.assertRaisesRegex(RuntimeError, "shutdown"):
                        check(native)
                self.assertEqual(finalize.call_count, len(statuses))

    def test_driverless_build_keeps_production_transport_sources(self):
        flags = self.native["fullmag_flags"](self.work)
        self.assertIn("-DFULLMAG_FEM_BUILD_TESTS=OFF", flags)
        self.assertIn("-DFULLMAG_FEM_CHECK_SNAPSHOT_SLOTS=ON", flags)
        cmake = (ROOT / "backends/fem/CMakeLists.txt").read_text()
        libraries, tests = cmake.split("if(NOT FULLMAG_FEM_BUILD_TESTS)")
        self.assertIn('option(FULLMAG_FEM_BUILD_TESTS "Build FEM contract tests and benchmarks" ON)', libraries)
        self.assertIn("target_sources(fullmag_fem PRIVATE\n            ${FULLMAG_OET0_PRODUCTION_SOURCES})", libraries)
        self.assertIn("fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)", tests)
        self.assertNotIn("target_sources(fullmag_fem PRIVATE", tests)

    def test_desktop_inventory_requires_matching_compiled_sass_and_ptx_targets(self):
        packager = runpy.run_path(str(ROOT / "scripts/ci/stage_release_native.py"))
        targets = packager["desktop_cuda_targets"]
        cache = self.work / "CMakeCache.txt"
        fem = "CMAKE_CUDA_ARCHITECTURES:UNINITIALIZED=80\n"
        fdm = "FULLMAG_FDM_CUDA_ARCHITECTURES:STRING=80\n"
        cache.write_text(fem + fdm)
        self.assertEqual(targets(cache), "80-real;80-virtual")
        for value in (fem, fdm, fem + fdm.replace("80", "86"), fem + fdm + fdm,
                      (fem + fdm).replace("80", "86-real")):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "CUDA architectures"):
                cache.write_text(value)
                targets(cache)

    def test_native_link_uses_unique_products_without_bundling_sdk_or_driver(self):
        packager = runpy.run_path(str(ROOT / "scripts/ci/stage_release_native.py"))
        for windows in (True, False):
            with self.subTest(windows=windows):
                build = self.work / ("windows" if windows else "linux")
                build.mkdir()
                paths = packager["link_directories"]
                with self.assertRaisesRegex(ValueError, "one build output"):
                    paths(build, windows)
                for module in ("fdm", "fem", "postprocess"):
                    (build / module).mkdir()
                    filename = f"fullmag_{module}.lib" if windows else f"libfullmag_{module}.so"
                    (build / module / filename).write_bytes(b"output")
                self.assertEqual(paths(build, windows), {
                    "FULLMAG_FDM_LIB_DIR": build / "fdm",
                    "FULLMAG_FEM_LIB_DIR": build / "fem",
                    "FULLMAG_POSTPROCESS_LIB_DIR": build / "postprocess",
                })
                (build / filename).write_bytes(b"ambiguous")
                with self.assertRaisesRegex(ValueError, "one build output"):
                    paths(build, windows)
        for driver in ("libcuda.so.1", "libcuda.so", "nvcuda.dll", "nvcc.exe", "cublas.lib"):
            with self.subTest(driver=driver):
                with self.assertRaisesRegex(ValueError, "runtime"):
                    packager["check_cuda_name"](driver)
        for shared in ("libcublasLt.so.12", "cufft64_11.dll", "nvJitLink_120_0.dll", "libnvJitLink.so.12"):
            packager["check_cuda_name"](shared)

    def test_fem_binary_must_export_the_p2_gradient_api_before_linking_rust(self):
        verify = runpy.run_path(str(ROOT / "scripts/ci/stage_release_native.py"))["verify_fem_exports"]
        names = ["fullmag_fem_compute_p2_tet4_edge_dofs"] + [
            f"fullmag_fem_p2_volume_average_gradient_workspace_{op}_v1"
            for op in ("create", "evaluate", "periodic_dof_map", "destroy")
        ]
        for windows in (True, False):
            with self.subTest(windows=windows), mock.patch.dict(os.environ, VCToolsInstallDir=str(self.work)):
                binary = self.work / ("fullmag_fem.dll" if windows else "libfullmag_fem.so")
                prefix = "     18   11 00009F10 " if windows else "0000000000009f10 T "
                exports = "\n".join(prefix + name for name in names)
                with mock.patch("subprocess.check_output", return_value=exports) as listing:
                    with self.assertRaisesRegex(ValueError, "process_runtime_finalize_v1"):
                        verify(binary, windows)
                    listing.return_value = exports + "\n" + prefix + "fullmag_fem_process_runtime_finalize_v1"
                    verify(binary, windows)
                    self.assertIn(binary, listing.call_args.args[0])
                    # The serial Windows build linked its DLL but failed at the Rust link.
                    listing.return_value = prefix + names[0] + "\n" + prefix + names[1] + "_other"
                    with self.assertRaisesRegex(ValueError, "workspace_create_v1") as missing:
                        verify(binary, windows)
                    for name in names[1:]:
                        self.assertIn(name, str(missing.exception))

    def test_reference_windows_stages_only_the_imported_application_local_crt(self):
        from scripts.test_windows_pe_dependencies import image

        stage = runpy.run_path(str(ROOT / "scripts/ci/stage_release_native.py"))
        out = self.work / "bin"
        out.mkdir()
        image(out / "fullmag-ui.exe")
        redist = self.work / "redist"
        crt = redist / "x64/Microsoft.VC143.CRT"
        crt.mkdir(parents=True)
        for name in ("vcruntime140.dll", "vcruntime140_1.dll", "unused.dll"):
            image(crt / name)
        dependencies = {
            "fullmag-ui.exe": ["vcruntime140_1.dll", "kernel32.dll"],
            "vcruntime140_1.dll": ["vcruntime140.dll"],
            "vcruntime140.dll": ["ucrtbase.dll"],
        }

        def dump(command, **kwargs):
            names = dependencies[Path(command[-1]).name]
            report = ["File Type: DLL", "Image has the following dependencies:", *names, "Summary"]
            return subprocess.CompletedProcess(command, 0, stdout="\n".join(report))

        env = {"VCToolsRedistDir": str(redist), "VCToolsInstallDir": str(self.work)}
        with mock.patch.dict(os.environ, env), mock.patch.object(subprocess, "run", side_effect=dump):
            stage["stage_windows_dependencies"](self.work, ROOT)
            self.assertEqual({p.name for p in out.iterdir()}, set(dependencies))
            dependencies["fullmag-ui.exe"].append("nvcuda.dll")
            with self.assertRaisesRegex(ValueError, "Missing SDK dependency"):
                stage["stage_windows_dependencies"](self.work, ROOT)

    def test_only_complete_archive_pairs_are_publishable(self):
        workflow = yaml.safe_load((ROOT / ".github/workflows/release.yml").read_text())
        inputs = workflow[True]["workflow_dispatch"]["inputs"]
        self.assertEqual(inputs["platform"]["default"], "both")
        script = workflow["jobs"]["prepare-release"]["steps"][0]["run"]
        for profile in inputs["solver_profile"]["options"]:
            for platform in inputs["platform"]["options"]:
                for publish in ("true", "false"):
                    with self.subTest(profile=profile, platform=platform, publish=publish):
                        env = dict(os.environ, GITHUB_OUTPUT=str(self.work / "outputs"), SOLVER_PROFILE=profile,
                                   PLATFORM=platform, PUBLISH=publish, VERSION_PREFIX_INPUT="0.1.0", CUSTOM_TAG_INPUT="")
                        result = subprocess.run(["bash", "-c", script], env=env, capture_output=True)
                        complete = profile in {"reference", "native", "native-mpi"} and platform == "both"
                        self.assertEqual(result.returncode == 0, publish == "false" or complete, result.stderr)

    def test_release_notes_identify_the_solver_edition_before_download(self):
        workflow = yaml.safe_load((ROOT / ".github/workflows/release.yml").read_text())
        prepare = workflow["jobs"]["prepare-release"]
        step = prepare["steps"][0]
        self.assertEqual(step["env"]["SOLVER_PROFILE"], "${{ inputs.solver_profile }}")
        self.assertEqual(prepare["outputs"]["edition"], "${{ steps.tag.outputs.edition }}")
        publish = workflow["jobs"]["publish-release"]["steps"]
        body = next(s for s in publish if s.get("name") == "Create GitHub Release")["with"]["body"]
        self.assertIn("${{ needs.prepare-release.outputs.edition }}", body)
        self.assertNotIn("fullmagvalid", body.lower())
        for profile in ("reference", "native", "native-mpi"):
            output = self.work / profile
            env = dict(os.environ, GITHUB_OUTPUT=str(output), SOLVER_PROFILE=profile,
                       PLATFORM="both", PUBLISH="true", VERSION_PREFIX_INPUT="0.1.0", CUSTOM_TAG_INPUT="")
            subprocess.run(["bash", "-c", step["run"]], env=env, check=True, capture_output=True)
            edition = dict(line.split("=", 1) for line in output.read_text().splitlines())["edition"]
            self.assertIn("FDM", edition)
            self.assertIn("CPU", edition)
            self.assertEqual("CUDA" in edition, profile != "reference")
            self.assertEqual("FEM" in edition, profile != "reference")
            self.assertEqual("Microsoft MPI" in edition, profile == "native-mpi")

    def test_native_release_builds_and_stages_both_backends_in_the_archive_job(self):
        workflow = yaml.safe_load((ROOT / ".github/workflows/release.yml").read_text())
        self.assertIn("native", workflow[True]["workflow_dispatch"]["inputs"]["solver_profile"]["options"])
        self.assertIn("native-mpi", workflow[True]["workflow_dispatch"]["inputs"]["solver_profile"]["options"])
        for job in ("build-linux", "build-windows"):
            build = workflow["jobs"][job]
            self.assertIn("'native-mpi'", build["if"])
            self.assertEqual(build["env"]["DESKTOP_MPI"], "${{ inputs.solver_profile == 'native-mpi' && '1' || '0' }}")
            steps = build["steps"]
            actions = [step.get("uses") for step in steps]
            self.assertIn("./.github/actions/desktop-native", actions)
            commands = "\n".join(step.get("run", "") for step in steps)
            for package in ("fullmag-cli", "fullmag-api"):
                self.assertIn(f"{package}/cuda", commands)
                self.assertIn(f"{package}/fem-gpu", commands)
            self.assertLess(commands.index("stage_release_native.py"), commands.index("stage_release_runtime.py"))
            self.assertLess(commands.index("stage_release_runtime.py"), commands.index("files_sha256"))

    def test_first_compute_requires_the_same_ready_run_in_all_three_resources(self):
        check = runpy.run_path(str(ROOT / "scripts/ci/smoke_release_solver.py"))["check_waiting_controls"]
        status = dict(lifecycle=dict(solver="waiting_for_compute", commandability="allowed"),
                      run=dict(run_id="r", solver_steps=0))
        solver = dict(runtime_state="waiting_for_compute", is_busy=False, run_id="r")
        queue = dict(runtime_controls=[dict(kind="solve", enabled=True)])
        check(status, solver, queue)
        for readings in (
            (dict(status, lifecycle=dict(solver="running", commandability="forbidden")), solver, queue),
            (status, dict(solver, runtime_state="running", is_busy=True), queue),
            (status, dict(solver, run_id="old"), queue),
            (status, solver, dict(runtime_controls=[dict(kind="solve", enabled=False)])),
            (status, solver, dict(runtime_controls=[])),
        ):
            with self.subTest(readings=readings), self.assertRaisesRegex(ValueError, "Compute blocked"):
                check(*readings)

    def test_idle_desktop_performance_cannot_carry_measurements_or_another_run(self):
        check = runpy.run_path(str(ROOT / "scripts/ci/smoke_release_solver.py"))["check_waiting_performance"]
        idle = dict(run_id="r", state="unavailable", sample_sequence=0, points=[])
        check(idle, "r")
        for changed in (dict(state="running"), dict(run_id="stale"), dict(sample_sequence=1),
                        dict(points=[{}]), dict(attempt_id="stale"), dict(ownership_epoch=0), dict(task_id="task")):
            with self.subTest(changed=changed), self.assertRaisesRegex(ValueError, "performance"):
                check(dict(idle, **changed), "r")

    def test_prepared_fem_mesh_gates_compute_even_when_solver_is_waiting(self):
        check = runpy.run_path(str(ROOT / "scripts/ci/smoke_release_solver.py"))["check_waiting_fem_mesh"]
        ready = dict(ready_to_run=True, blockers=[])
        done = dict(id="postprocessing", status="done")
        last = dict(id="ready", status="active")
        build = dict(active_build=None, mesh_pipeline_status=[done, last])
        check(build, ready)
        for mesh, model in (
            (dict(build, mesh_pipeline_status=[dict(done, status="active"), dict(last, status="idle")]), ready),
            (dict(build, mesh_pipeline_status=[dict(done, status="active"), last]), ready),
            (dict(build, active_build={"status": "running"}), ready),
            (dict(build, mesh_pipeline_status=[]), ready),
            (build, dict(ready, ready_to_run=False)),
            (build, dict(ready, blockers=["stale mesh"])),
        ):
            with self.subTest(mesh=mesh, model=model), self.assertRaisesRegex(ValueError, "FEM Compute"):
                check(mesh, model)

    def test_mpi_relaxation_includes_a_separate_initial_sample(self):
        smoke = runpy.run_path(str(ROOT / "scripts/ci/smoke_release_solver.py"))
        check = smoke["check_demag_samples"]
        run = dict(total_steps=4, final_e_demag=1.5e-18)
        rows = [dict(step=str(i), time="0", solver_dt="0", E_total=str(6 - i),
                     max_torque_T="1", E_demag="1.5e-18") for i in range(5)]
        check(run, rows)
        for samples in (rows[1:], rows[:-1], [rows[0], *rows], [rows[0], rows[2], *rows[2:]]):
            with self.subTest(samples=samples), self.assertRaises(ValueError):
                check(run, samples)
        for column, value in (("time", "1"), ("solver_dt", "1"), ("max_torque_T", "nan"),
                              ("E_total", "1"), ("E_demag", "0")):
            with self.subTest(column=column), self.assertRaises(ValueError):
                check(run, [{**rows[0], column: value}, *rows[1:]])
        for final in (0, -1, math.inf, math.nan):
            with self.subTest(final=final), self.assertRaises(ValueError):
                check(dict(run, final_e_demag=final), rows)

    def test_solver_process_verifies_shutdown_even_after_a_successful_receipt(self):
        check = runpy.run_path(str(ROOT / "scripts/ci/smoke_release_solver.py"))["check_worker_exit"]
        outcome = {"status": "completed", "exit_code": 0}
        summary = '{"status": "completed"}'
        receipt = self.work / "receipt.json"
        receipt.write_text(json.dumps({"outcome": outcome}), encoding="utf-8")
        check(subprocess.CompletedProcess([], 0, summary, "completed"), receipt)
        # Windows can tear down CUDA after printing the result and writing the receipt.
        with self.assertRaises(subprocess.CalledProcessError):
            check(subprocess.CompletedProcess([], 3221226505, summary, ""), receipt)
        for stdout, stderr in ((summary, "CUDA error: (cudaFreeHost(ptr)) failed"),
                               (summary + "\nCUDA ERROR (code = 4, driver shutting down)", "")):
            with self.subTest(stderr=stderr), self.assertRaisesRegex(RuntimeError, "CUDA"):
                check(subprocess.CompletedProcess([], 0, stdout, stderr), receipt)
        for failed in (dict(outcome, status="failed"), dict(outcome, exit_code=1)):
            receipt.write_text(json.dumps({"outcome": failed}), encoding="utf-8")
            with self.assertRaisesRegex(RuntimeError, "receipt"):
                check(subprocess.CompletedProcess([], 0, summary, ""), receipt)

    def test_worker_failure_reports_ucx_diagnostics_from_stdout_without_dumping_results(self):
        check = runpy.run_path(str(ROOT / "scripts/ci/smoke_release_solver.py"))["check_worker_exit"]
        diagnostic = "[worker:0] address.c:1007 UCX  ERROR failed to unpack address"
        failed = subprocess.CompletedProcess([], 15, diagnostic + '\n{"data": "private"}', "MPI failed")
        with mock.patch("sys.stderr", new_callable=io.StringIO) as errors:
            with self.assertRaises(subprocess.CalledProcessError) as raised:
                check(failed, self.work / "no-receipt.json")
        self.assertEqual(raised.exception.returncode, 15)
        self.assertEqual(errors.getvalue().strip(), diagnostic)

    def test_strict_execution_refuses_missing_or_changed_requested_device_and_fallback(self):
        check = runpy.run_path(str(ROOT / "scripts/ci/smoke_release_solver.py"))["check_execution"]
        expected = {"device": "gpu", "backend": "fem", "precision": "double", "mode": "strict"}
        actual = dict(expected, engine_id="fem_native_gpu", runtime_family="fem-gpu", fallback=None)
        request = dict(expected, fallback_policy="forbidden")
        run = dict(status="completed", total_steps=10, final_e_total=1.5e-18, requested_execution=request)
        check(run, actual, "fem", "gpu")
        for field, value in (("engine_id", "fem_cpu_native"), ("device", "cpu"), ("fallback", {}),
                             ("runtime_family", "cpu-reference"), ("precision", "single")):
            with self.subTest(field=field), self.assertRaises(ValueError):
                check(run, {**actual, field: value}, "fem", "gpu")
        for requested in ({}, dict(request, device="auto"), dict(request, fallback_policy="allowed")):
            with self.subTest(request=requested), self.assertRaises(ValueError):
                check(dict(run, requested_execution=requested), actual, "fem", "gpu")

    def test_native_manifests_require_real_shared_libraries_and_one_packaged_worker(self):
        stage = runpy.run_path(str(ROOT / "scripts/ci/stage_release_runtime.py"))["stage"]
        for windows in (True, False):
            with self.subTest(windows=windows):
                root = self.work / ("win" if windows else "linux")
                (root / "bin").mkdir(parents=True)
                worker = root / "bin" / ("fullmag.exe" if windows else "fullmag")
                worker.write_bytes(b"cli")
                lib = root / ("bin" if windows else "lib")
                lib.mkdir(exist_ok=True)
                targets = (("fullmag_fdm.dll", "fullmag_fem.dll", "fullmag_postprocess.dll")
                           if windows else ("libfullmag_fdm.so.0", "libfullmag_fem.so.0", "libfullmag_postprocess.so"))
                for target in targets:
                    with self.assertRaisesRegex(ValueError, "Missing native"):
                        stage(root, "v1", native=True, windows=windows)
                    self.assertFalse((root / "runtimes").exists())
                    (lib / target).write_bytes(b"lib")
                stage(root, "v1", native=True, windows=windows)
                packs = {}
                for path in (root / "runtimes").glob("*/manifest.json"):
                    manifest = json.loads(path.read_text())
                    self.assertTrue((path.parent / manifest["worker"]).samefile(worker))
                    self.assertEqual(manifest["family"], path.parent.name)
                    packs[manifest["family"]] = manifest["engines"]
                self.assertEqual(set(packs), {"cpu-reference", "fdm-cuda", "fem-cpu-native", "fem-gpu"})
                public_strict = {
                    (e["backend"], e["device"], e["precision"])
                    for entries in packs.values() for e in entries
                    if e["public"] and e["mode"] == "strict" and e["stability"] == "production"
                }
                self.assertEqual(public_strict, {("fdm", "cpu", "double"), ("fdm", "gpu", "double")})
                self.assertEqual({e["precision"] for e in packs["fdm-cuda"]}, {"double", "single"})
                for device, family in (("cpu", "fem-cpu-native"), ("gpu", "fem-gpu")):
                    self.assertEqual(packs[family], [{
                        "backend": "fem", "device": device, "precision": "double", "mode": "strict",
                        "public": False, "stability": "experimental",
                    }])
                self.assertIn("CUDA 12.8", (root / "readme.md").read_text(encoding="utf-8"))
                for file in ("fem_zhang_li_skew_tetra_runtime.py", "assets/zhang_li_skew_tetra_r0.mesh.json",
                             "fdm_gpu_field_visualization_10_steps.py"):
                    self.assertEqual((root / "examples" / file).read_bytes(), (ROOT / "examples" / file).read_bytes())

    def test_mpi_runtime_requires_a_packaged_prerequisite_and_matching_gpu_hypre(self):
        packager = runpy.run_path(str(ROOT / "scripts/ci/stage_release_runtime.py"))
        smoke = runpy.run_path(str(ROOT / "scripts/ci/smoke_release_solver.py"))
        for windows, prereq in ((True, "prerequisites/MSMpiSetup.exe"), (False, "lib/libmpi.so.12")):
            root = self.work / ("windows" if windows else "linux")
            (root / "bin").mkdir(parents=True)
            (root / "bin" / ("fullmag.exe" if windows else "fullmag")).write_bytes(b"cli")
            lib = root / ("bin" if windows else "lib")
            lib.mkdir(exist_ok=True)
            for name in ("fdm", "fem", "postprocess"):
                suffix = ".so" if name == "postprocess" else ".so.0"
                (lib / (f"fullmag_{name}.dll" if windows else f"libfullmag_{name}{suffix}")).write_bytes(b"lib")
            with self.assertRaisesRegex(ValueError, "MPI"):
                packager["stage"](root, "v1", native=True, windows=windows, mpi=True)
            (root / prereq).parent.mkdir(exist_ok=True)
            (root / prereq).write_bytes(b"mpi")
            packager["stage"](root, "v1", native=True, windows=windows, mpi=True)
            self.assertIn("MPI", (root / "readme.md").read_text(encoding="utf-8").splitlines()[2])
            self.assertEqual((root / "examples/fem_relax_gpu_smoke.py").read_bytes(),
                             (ROOT / "examples/fem_relax_gpu_smoke.py").read_bytes())
        check = smoke["check_fem_build"]
        info = smoke["FemAvailability"]()
        info.built_with_mfem_stack = info.built_with_cuda_runtime = info.mfem_cuda_available = 1
        check(info, mpi=False, gpu=False)
        with self.assertRaisesRegex(ValueError, "hypre"):
            check(info, mpi=True, gpu=False)
        info.hypre_gpu_available = 1
        check(info, mpi=True, gpu=False)
        with self.assertRaisesRegex(ValueError, "demag"):
            check(info, mpi=True, gpu=True)
        info.native_fem_gpu_full_demag_available = 1
        check(info, mpi=True, gpu=True)
        with self.assertRaisesRegex(ValueError, "hypre"):
            check(info, mpi=False, gpu=True)

    def test_enable_msvc_math_constants_for_host_and_cuda(self):
        for flag in self.native["msvc_compiler_flags"]():
            self.assertIn("-D_USE_MATH_DEFINES", flag)
        self.assertEqual(len(self.native["msvc_compiler_flags"]()), 2)
        cuda = next(f for f in self.native["msvc_compiler_flags"]() if f.startswith("-DCMAKE_CUDA_FLAGS="))
        self.assertIn("--extended-lambda", cuda)
        action = (ROOT / ".github/actions/desktop-native/action.yml").read_text()
        self.assertIn("boost-rational:x64-windows", action)

    def test_windows_only_gives_cuda_lambda_hosts_external_linkage(self):
        patch = self.native["external_cuda_functions"]
        sample = (
            "static void init() { int value = 2;\n}\n"
            "template<int N>\nstatic void Apply(double *x)\n{\n"
            "   mfem::forall(N, [=] MFEM_HOST_DEVICE (int i) { x[i] = 0; });\n}\n"
        )
        result, count = patch(sample)
        self.assertEqual(count, 1)
        self.assertEqual(result, sample.replace("static void Apply", "inline void Apply"))

    def test_windows_nvcc_also_requires_external_linkage_on_split_templates(self):
        sample = (
            "template<int D = 0, int Q = 0> static\n"
            "void GradAssemble2D(int ne, int q)\n{\n"
            "   mfem::forall_2D(ne, q, q, [=] MFEM_HOST_DEVICE (int e) {});\n}\n"
            "template<int N> static\nvoid Ordinary()\n{\n}\n"
        )
        result, count = self.native["external_cuda_functions"](sample)
        self.assertEqual(count, 1)
        self.assertEqual(result, sample.replace("static", "inline", 1))

    def test_windows_mpi_communicator_cuda_hosts_keep_their_overloads(self):
        names = ("ExtractSubArray", "SetSubArray", "SetSubArray", "BooleanAddMult", "BooleanReduceApply")
        source = self.work / "communication.cpp"
        other = b"static void BuildNeighborDofTable() {}\r\n"
        hosts = b"".join(
            f"template <typename T>\r\nstatic void {name}(T &v, int (&a)[{i + 1}]) {{}}\r\n".encode()
            for i, name in enumerate(names)
        )
        source.write_bytes(other + hosts)
        patch = self.native["patch_mfem_mpi_communicator"]
        patch(source)
        self.assertEqual(source.read_bytes(), other + hosts.replace(b"static void ", b"inline void "))
        source.write_bytes(other + hosts.replace(b"SetSubArray", b"UnexpectedOverload", 1))
        with self.assertRaisesRegex(ValueError, "communication.cpp"):
            patch(source)

    def test_windows_mfem_uses_the_portable_integer_log(self):
        header = self.work / "reducers.hpp"
        stub = "#elif defined(_MSC_VER)\n      return sizeof(unsigned) * 8 - __lzclz(N);\n#else\n"
        header.write_bytes((stub + "      int res = 0;\n").replace("\n", "\r\n").encode())
        patch = self.native["select_portable_mfem_reducer"]
        patch(header)
        self.assertEqual(header.read_bytes(), b"#else\r\n      int res = 0;\r\n")
        with self.assertRaisesRegex(ValueError, "MFEM"):
            patch(header)

    def test_cudss_is_pinned_separately_and_uses_cuda12(self):
        for windows, platform in ((True, "windows-x86_64"), (False, "linux-x86_64")):
            with self.subTest(platform=platform):
                install = self.native["install_cudss"]
                data = {"libcudss": {platform: {"cuda12": {
                    "relative_path": "libcudss/test.zip", "sha256": "a" * 64, "size": 20,
                }}}}
                content = json.dumps(data).encode()

                def download(_url, target):
                    target.write_bytes(content)

                with mock.patch.dict(install.__globals__, WINDOWS=windows, download=download):
                    with self.assertRaisesRegex(ValueError, "SHA-256"):
                        install(self.work)
                    with mock.patch.dict(install.__globals__, CUDSS_HASH=hashlib.sha256(content).hexdigest(),
                                         unpack_cuda=mock.Mock()) as env:
                        install(self.work)
                        args = env["unpack_cuda"].call_args.args
                        self.assertEqual(args[1:], (self.work / "cudss", "a" * 64))

    def test_native_build_requires_both_cuda_backends(self):
        flags = self.native["fullmag_flags"](self.work)
        self.assertIn("-DFULLMAG_USE_MFEM_STACK=ON", flags)
        self.assertIn("-DFULLMAG_ENABLE_CUDA=ON", flags)
        self.assertIn("-DFULLMAG_ENABLE_FEM_GPU=ON", flags)
        self.assertIn("-DFULLMAG_FEM_REQUIRE_GPU=ON", flags)
        self.assertIn("-DCMAKE_CUDA_RUNTIME_LIBRARY=Shared", flags)
        if os.name != "nt":
            self.assertIn("-DCMAKE_SHARED_LINKER_FLAGS=-Wl,-z,defs", flags)
        self.assertIn("-DFULLMAG_CUDSS_ROOT=" + (self.work / "cudss").as_posix(), flags)
        self.assertIn("-DFULLMAG_FEM_HYPRE_ROOT=" + (self.work / "hypre").as_posix(), flags)
        action = yaml.safe_load((ROOT / ".github/actions/desktop-native/action.yml").read_text())
        checkout = {step["with"]["repository"]: step["with"]["ref"] for step in action["runs"]["steps"]
                    if "repository" in step.get("with", {})}
        self.assertEqual(checkout["hypre-space/hypre"], self.native["HYPRE_REF"])
        flow = yaml.safe_load((ROOT / ".github/workflows/desktop-native.yml").read_text())
        self.assertEqual(flow["permissions"], {"contents": "read"})
        self.assertEqual(flow["jobs"]["compile"]["strategy"]["fail-fast"], False)
        self.assertEqual(set(flow["jobs"]["compile"]["strategy"]["matrix"]["os"]), {"ubuntu-22.04", "windows-2022"})
