"""Exercise build policy without compiling Rust or CUDA unit tests."""
from pathlib import Path
import json
import os
import re
import shlex
import shutil
import subprocess
import tempfile
import tomllib

import pytest

ROOT = Path(__file__).resolve().parents[1]
MACRO = "FULLMAG_FDM_GPU_TRANSPORT_BUILD_DIGEST_HEX"


def test_backend_dev_keeps_incremental_compilation_and_optimized_cpu_kernels():
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    profile = workspace["profile"]["backend-dev"]
    assert profile["inherits"] == "dev"
    assert profile["incremental"] is True
    assert profile["lto"] == "off"
    assert profile["opt-level"] == 1
    assert profile["package"]["fullmag-engine"]["opt-level"] == 3
    assert profile["package"]["fullmag-fdm-demag"]["opt-level"] == 3


def test_docker_backend_build_selects_backend_dev_profile_and_separate_target_tree():
    makefile = (ROOT / "Makefile").read_text(encoding="utf-8")
    start = makefile.index("install-cli install-cli-dev install-cli-static:\n")
    end = makefile.index("\nshow-cli-path:", start)
    recipe = makefile[start:end]
    backend = (ROOT / "docker/all-in-one/backend_dev.py").read_text(encoding="utf-8")
    assert 'BACKEND_CARGO_PROFILE = "backend-dev"' in backend
    assert 'SUPPORTED_CARGO_PROFILES = frozenset({"backend-dev", "release"})' in backend
    assert '"FULLMAG_BACKEND_CARGO_PROFILE": cargo_profile' in backend
    assert 'make_target = "install-cli-dev" if cargo_profile == "backend-dev" else "install-cli"' in backend
    assert 'cargo_profile = _validate_cargo_profile(cargo_profile)' in backend
    assert '"cargo_profile": cargo_profile' in backend
    assert '"cargo_target_profile_dir": cargo_profile' in backend
    assert 'backend-dev) cargo_profile_args="--profile backend-dev"' in recipe
    assert 'cargo_target_profile_dir="$$cargo_target_dir/$$cargo_profile_dir"' in recipe
    assert '"$$cargo_target_profile_dir/fullmag-api"' in recipe
    assert '"$$cargo_target_dir/release/' not in recipe
    assert '"$$cargo_target_profile_dir/build"' in recipe
    assert 'if [ "$$cargo_profile_dir" = "backend-dev" ]; then' in recipe
    assert 'backend-dev FEM source snapshot is required' in recipe
    assert 'select_managed_fem_library.py --cargo-target \"$$cargo_target_dir\" --snapshot \"$$fem_snapshot\" --profile \"$$cargo_profile_dir\"' in recipe
    assert 'backend-dev FEM native root is required' not in recipe
    compose = (ROOT / "compose.dev.yaml").read_text(encoding="utf-8")
    assert 'FULLMAG_BACKEND_CARGO_PROFILE: ${FULLMAG_BACKEND_CARGO_PROFILE:-backend-dev}' in compose


def test_direct_compose_keeps_native_fem_release_for_backend_dev():
    build_script = (ROOT / "crates/fullmag-fem-sys/build.rs").read_text(encoding="utf-8")
    assert "fn native_cmake_build_type(cargo_profile: &str, direct_compose: bool) -> &'static str" in build_script
    assert 'if direct_compose || cargo_profile == "release" {' in build_script
    assert (
        'let direct_compose = explicit_env_flag("FULLMAG_DIRECT_COMPOSE").unwrap_or(false);'
        in build_script
    )
    assert (
        'let cmake_build_type = native_cmake_build_type(&cargo_profile, direct_compose);'
        in build_script
    )
    assert '"FULLMAG_DIRECT_COMPOSE": "1"' in (
        ROOT / "docker/all-in-one/backend_dev.py"
    ).read_text(encoding="utf-8")


@pytest.mark.skipif(os.name == "nt" or shutil.which("bash") is None,
                    reason="The extracted Makefile recipe is a Linux-container regression")
@pytest.mark.parametrize("contract_id", ["fem-demag-poisson", "fem-cuda-activity-trace", "llg-cpu-cuda",
                                        "fem-cuda-pgbb-reuse", "fem-cuda-rk-guard",
                                        "fem-cpu-pgbb-reuse", "fem-cpu-nonlinear", "fem-gpu-nonlinear",
                                        "fem-cuda-bb-exchange-mass", "fem-cuda-mapped-exchange",
                                        "fem-k0-modal-gpu-adapter-scale", "fem-cuda-oersted-vector-potential",
                                        "fem-cudss-poisson-budget"])
def test_native_contract_prebuild_is_opt_in_validated_and_precedes_library_copy(tmp_path, contract_id):
    makefile = (ROOT / "Makefile").read_text(encoding="utf-8")
    recipe_start = makefile.index("install-cli install-cli-dev install-cli-static:\n")
    recipe_end = makefile.index("\nshow-cli-path:", recipe_start)
    recipe = makefile[recipe_start:recipe_end]

    expansion = "$$"
    guard_anchor = recipe.index("\tnative_contracts=")
    guard_start = recipe.rfind("\t@set -e; \\", 0, guard_anchor)
    guard_end = recipe.index("\n\t@set -e\n", guard_anchor)
    guard = recipe[guard_start:guard_end].replace(expansion, "$").lstrip("\t@")
    guard = guard.replace('"$@"', '"$MAKE_TARGET"')

    def run_guard(selector=None, *, target="install-cli-dev", direct="1", profile="backend-dev"):
        environment = os.environ.copy()
        environment.update({
            "MAKE_TARGET": target,
            "FULLMAG_DIRECT_COMPOSE": direct,
            "FULLMAG_BACKEND_CARGO_PROFILE": profile,
        })
        if selector is None:
            environment.pop("FULLMAG_INTERNAL_NATIVE_CONTRACTS", None)
        else:
            environment["FULLMAG_INTERNAL_NATIVE_CONTRACTS"] = selector
        return subprocess.run(
            ["bash", "-c", guard],
            cwd=tmp_path,
            env=environment,
            capture_output=True,
            text=True,
        )

    assert run_guard().returncode == 0
    assert run_guard(contract_id).returncode == 0
    assert run_guard("unknown-contract").returncode == 2
    assert run_guard(contract_id, target="install-cli").returncode == 2
    assert run_guard(contract_id, direct="0").returncode == 2
    assert run_guard(contract_id, profile="release").returncode == 2

    marker = '\tif [ -n "' + expansion + '{FULLMAG_INTERNAL_NATIVE_CONTRACTS:-}" ]; then \\\n'
    prebuild_start = recipe.index(marker)
    prebuild_stop = recipe.index(
        '\n\tmkdir -p "$(FULLMAG_INTERNAL_INSTALL_ROOT)/lib";', prebuild_start
    )
    prebuild_end = recipe.rfind("\n\tfi;", prebuild_start, prebuild_stop) + len("\n\tfi; \\")
    package_start = recipe.index(
        '\tif [ "$$build_mode" = "cuda-fem-gpu" ] || [ "$$build_mode" = "fem-cpu" ]; then \\\n',
        prebuild_end,
    )
    prebuild = recipe[prebuild_start:prebuild_end].replace(expansion, "$")
    package_end = recipe.index("\tpostprocess_dir=", package_start)
    package_copy = recipe[package_start:package_end].replace(expansion, "$")
    package_copy = package_copy.replace(
        "$(FULLMAG_INTERNAL_INSTALL_ROOT)", '"$FULLMAG_INTERNAL_INSTALL_ROOT"'
    )

    fake_bin = tmp_path / "fake-bin"
    fake_bin.mkdir()
    fake_cargo = fake_bin / "cargo"
    fake_cargo.write_text(
        "#!/bin/sh\n"
        "printf '%s\\n' \"$*\" >> \"$FAKE_CARGO_LOG\"\n"
        "if [ \"$FAKE_CARGO_FAIL\" = \"1\" ]; then exit 6; fi\n",
        encoding="utf-8",
    )
    fake_cargo.chmod(0o755)
    fake_cmake = fake_bin / "cmake"
    fake_cmake.write_text(
        "#!/bin/sh\n"
        "printf '%s\\n' \"$*\" >> \"$FAKE_CMAKE_LOG\"\n"
        "if [ \"$FAKE_CMAKE_FAIL\" = \"1\" ]; then exit 7; fi\n"
        "printf 'post-prebuild-library' > \"$FAKE_FEM_LIBRARY\"\n",
        encoding="utf-8",
    )
    fake_cmake.chmod(0o755)
    real_python = shutil.which("python3")
    assert real_python is not None
    fake_python = fake_bin / "python3"
    fake_python.write_text(
        "#!/bin/sh\n"
        "if [ \"$1\" = \"$FAKE_HELPER\" ]; then\n"
        "  [ \"$2\" = \"prepare\" ] || exit 8\n"
        "  \"$FULLMAG_CMAKE\" --build \"$FULLMAG_FEM_NATIVE_BUILD_ROOT\" "
        "--target $FAKE_CONTRACT_TARGET --parallel \"$CARGO_BUILD_JOBS\"\n"
        'elif [ "$1" = "-B" ] && [ "$2" = "scripts/run_llg_dev_contract.py" ]; then\n'
        '  printf "llg-driver" >> "$FAKE_CARGO_LOG"\n'
        "elif [ \"$1\" = \"scripts/select_managed_fem_library.py\" ]; then\n"
        "  printf '%s\\n' \"$FAKE_FEM_SELECTION\"\n"
        "else\n"
        f"  exec {shlex.quote(real_python)} \"$@\"\n"
        "fi\n",
        encoding="utf-8",
    )
    fake_python.chmod(0o755)
    helper = tmp_path / "fake-native-contract-helper.py"
    helper.write_text("# fixture helper invoked by the Make recipe\n", encoding="utf-8")

    def run_build(case_root, *, selector, fail=False, cargo_fail=False, build_mode="cuda-fem-gpu"):
        native_root = case_root / "native-root"
        fem_build = native_root / "backends/fem"
        fem_build.mkdir(parents=True)
        build_library = fem_build / "libfullmag_fem.so.1"
        build_library.write_bytes(b"pre-build-library")
        install_root = case_root / "candidate"
        (install_root / "lib").mkdir(parents=True)
        capture = case_root / "cmake.log"
        script = "\n".join((
            "set -eu",
            f"cmake_bin={shlex.quote(str(fake_cmake))}",
            f"build_mode={build_mode}",
            "cargo_profile_dir=backend-dev",
            "cargo_profile_args='--profile backend-dev'",
            "nvcc_bin=/fake/nvcc",
            "build_incremental=1",
            f"cargo_target_dir={shlex.quote(str(case_root / 'cargo-target'))}",
            f"cargo_target_profile_dir={shlex.quote(str(case_root / 'cargo-target/backend-dev'))}",
            prebuild,
            package_copy,
        ))
        environment = os.environ.copy()
        environment.update({
            "PATH": str(fake_bin) + os.pathsep + environment["PATH"],
            "FULLMAG_INTERNAL_NATIVE_CONTRACTS": selector,
            "FULLMAG_INTERNAL_NATIVE_CONTRACT_HELPER": str(helper),
            "FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT": str(case_root / "preparation"),
            "FULLMAG_INTERNAL_INSTALL_ROOT": str(install_root),
            "FULLMAG_FEM_NATIVE_BUILD_ROOT": str(native_root),
            "FULLMAG_SOURCE_SNAPSHOT_SHA256": "a" * 64,
            "CARGO_BUILD_JOBS": "3",
            "FAKE_HELPER": str(helper),
            "FAKE_CONTRACT_TARGET": contract_id.replace("-", "_") + "_contract",
            "FAKE_FEM_SELECTION": str(fem_build),
            "FAKE_FEM_LIBRARY": str(build_library),
            "FAKE_CMAKE_LOG": str(capture),
            "FAKE_CARGO_LOG": str(case_root / "cargo.log"),
            "FAKE_CARGO_FAIL": "1" if cargo_fail else "0",
            "FULLMAG_FDM_NATIVE_BUILD_ROOT": str(case_root / "fdm-root"),
            "FAKE_CMAKE_FAIL": "1" if fail else "0",
        })
        return subprocess.run(
            # Avoid sourcing a user .bashrc ahead of the fixture's fake tools.
            ["bash", "--norc", "-c", script],
            cwd=case_root,
            env=environment,
            capture_output=True,
            text=True,
        ), install_root / "lib/libfullmag_fem.so.1", capture

    changed_root = tmp_path / "changed"
    changed_root.mkdir()
    result, packaged_library, cmake_log = run_build(
        changed_root, selector=contract_id
    )
    assert result.returncode == 0, result.stdout + result.stderr
    assert packaged_library.read_bytes() == b"post-prebuild-library"
    assert cmake_log.read_text(encoding="utf-8").strip() == (
        f"--build {changed_root / 'native-root'} --target {contract_id.replace('-', '_')}_contract --parallel 3"
    )

    if contract_id in {"fem-cudss-poisson-budget", "llg-cpu-cuda", "fem-cuda-mapped-exchange"}:
        cpu_root = tmp_path / "cpu"
        result, packaged, log = run_build(cpu_root, selector=contract_id, build_mode="fem-cpu")
        assert result.returncode == 2 and not packaged.exists() and not log.exists()

    cargo_log = changed_root / "cargo.log"
    if contract_id == "llg-cpu-cuda":
        cargo_command = cargo_log.read_text(encoding="utf-8")
        assert "fullmag-runner/cuda fullmag-runner/fem-gpu" in cargo_command
        assert "-p fullmag-engine" in cargo_command and "adaptive_cuda_" in cargo_command
        assert cargo_command.endswith("llg-driver")
        result, packaged, _ = run_build(tmp_path / "failed-rust", selector=contract_id, cargo_fail=True)
        assert result.returncode == 6 and not packaged.exists()
    elif contract_id == "fem-cudss-poisson-budget":
        cargo_command = cargo_log.read_text(encoding="utf-8")
        assert "+nightly test --locked --profile backend-dev" in cargo_command
        assert "-p fullmag-ir -p fullmag-plan -p fullmag-runner --lib" in cargo_command
        assert "--features fullmag-runner/cuda fullmag-runner/fem-gpu" in cargo_command
        assert "cudss_fp32" in cargo_command and "gpu_demag_runtime_metadata" in cargo_command
        result, packaged, _ = run_build(tmp_path / "failed-rust", selector=contract_id, cargo_fail=True)
        assert result.returncode == 6 and not packaged.exists()
    elif contract_id in {"fem-cpu-nonlinear", "fem-gpu-nonlinear"}:
        cargo_command = cargo_log.read_text(encoding="utf-8")
        assert "+nightly test --locked --profile backend-dev" in cargo_command
        assert "--features fullmag-runner/cuda fullmag-runner/fem-gpu" in cargo_command
        assert "fullmag-cli/cuda fullmag-cli/fem-gpu" in cargo_command
        assert "-p fullmag-cli" in cargo_command and "--bin fullmag " in cargo_command
        assert "--test conservative_nonlinear_dispersion" in cargo_command
        assert "--no-fail-fast" in cargo_command
        assert "-p fullmag-fem-sys" in cargo_command and "nonlinear_gpu" in cargo_command
        assert "nonlinear_orbit" in cargo_command and "floquet_orbit_source" in cargo_command
        assert "autonomous_orbit" in cargo_command and "auto_oscillator" in cargo_command
        assert "spin_torque_target_tests" in cargo_command
        assert "autosave_zarr::tests" in cargo_command
        rust_failed = tmp_path / "failed-rust"
        rust_failed.mkdir()
        result, packaged, _ = run_build(rust_failed, selector=contract_id, cargo_fail=True)
        assert result.returncode == 6 and not packaged.exists()
    else:
        assert not cargo_log.exists()

    skipped_root = tmp_path / "skipped"
    skipped_root.mkdir()
    result, packaged_library, cmake_log = run_build(skipped_root, selector="")
    assert result.returncode == 0, result.stdout + result.stderr
    assert packaged_library.read_bytes() == b"pre-build-library"
    assert not cmake_log.exists()
    assert not (skipped_root / "cargo.log").exists()

    failed_root = tmp_path / "failed"
    failed_root.mkdir()
    result, packaged_library, _ = run_build(
        failed_root, selector=contract_id, fail=True
    )
    assert result.returncode == 7
    assert not packaged_library.exists()


@pytest.mark.skipif(
    os.name == "nt" or shutil.which("bash") is None,
    reason="The extracted Makefile recipe is a Linux-container regression",
)
def test_install_cli_dev_pins_fdm_package_to_explicit_native_root():
    makefile = (ROOT / "Makefile").read_text(encoding="utf-8")
    start = makefile.index('\tif [ -n "$${FULLMAG_FDM_NATIVE_BUILD_ROOT:-}" ]; then')
    end = makefile.index('\tif [ "$$build_mode"', start)
    # Execute the recipe fragment itself after undoing Make's dollar escaping.
    recipe = makefile[start:end].replace("$$", "$").replace(
        "$(FULLMAG_INTERNAL_INSTALL_ROOT)", '"$FULLMAG_INTERNAL_INSTALL_ROOT"'
    )

    def run_fragment(case_root, configured_root=None, create_destination=True):
        (case_root / ".fullmag/local").mkdir(parents=True, exist_ok=True)
        if create_destination:
            (case_root / ".fullmag/local/lib").mkdir()
        environment = os.environ.copy()
        environment.pop("FULLMAG_FDM_NATIVE_BUILD_ROOT", None)
        environment["FULLMAG_INTERNAL_INSTALL_ROOT"] = str(case_root / ".fullmag/local")
        if configured_root is not None:
            environment["FULLMAG_FDM_NATIVE_BUILD_ROOT"] = str(configured_root)
        script = "\n".join(
            (
                "set -eu",
                f"cargo_target_dir={shlex.quote(str(case_root / 'cargo-target'))}",
                "cargo_profile_dir=release",
                "cargo_target_profile_dir=\"$cargo_target_dir/$cargo_profile_dir\"",
                recipe,
            )
        )
        return subprocess.run(
            ["bash", "-c", script],
            cwd=case_root,
            env=environment,
            capture_output=True,
            text=True,
        )

    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        selected_case = root / "selected"
        selected = selected_case / "native/backends/fdm/libfullmag_fdm.so.1"
        selected.parent.mkdir(parents=True)
        selected.write_text("selected", encoding="utf-8")
        foreign = selected_case / "cargo-target/release/build/fullmag-fdm-sys-new/out/native-build/backends/fdm/libfullmag_fdm.so.9"
        foreign.parent.mkdir(parents=True)
        foreign.write_text("foreign", encoding="utf-8")

        result = run_fragment(selected_case, selected_case / "native")
        assert result.returncode == 0, result.stderr
        assert (selected_case / ".fullmag/local/lib/libfullmag_fdm.so.1").read_text(encoding="utf-8") == "selected"

        missing_case = root / "missing"
        missing_result = run_fragment(missing_case, missing_case / "does-not-exist")
        assert missing_result.returncode == 2
        assert "no regular libfullmag_fdm.so*" in missing_result.stderr

        relative_case = root / "relative"
        relative_result = run_fragment(relative_case, Path("relative-root"))
        assert relative_result.returncode == 2
        assert "must be absolute" in relative_result.stderr

        copy_failure_case = root / "copy-failure"
        copy_failure_selected = copy_failure_case / "native/backends/fdm/libfullmag_fdm.so.1"
        copy_failure_selected.parent.mkdir(parents=True)
        copy_failure_selected.write_text("selected", encoding="utf-8")
        (copy_failure_case / ".fullmag/local").mkdir(parents=True)
        (copy_failure_case / ".fullmag/local/lib").write_text("destination-is-not-a-directory", encoding="utf-8")
        copy_failure = run_fragment(
            copy_failure_case,
            copy_failure_case / "native",
            create_destination=False,
        )
        assert copy_failure.returncode == 2
        assert "Failed to copy FDM library" in copy_failure.stderr


@pytest.mark.skipif(
    os.name == "nt" or shutil.which("bash") is None,
    reason="The extracted Makefile recipe is a Linux-container regression",
)
def test_native_library_fallback_stays_within_selected_profile():
    makefile = (ROOT / "Makefile").read_text(encoding="utf-8")
    start = makefile.index('\tif [ -n "$${FULLMAG_FDM_NATIVE_BUILD_ROOT:-}" ]; then')
    end = makefile.index("\tprintf '%s\\n' \"$$build_mode\"", start)
    recipe = makefile[start:end].replace("$$", "$")

    def run_fragment(case_root):
        (case_root / ".fullmag/local/lib").mkdir(parents=True, exist_ok=True)
        environment = os.environ.copy()
        environment.pop("FULLMAG_FDM_NATIVE_BUILD_ROOT", None)
        environment.pop("FULLMAG_SOURCE_SNAPSHOT_SHA256", None)
        script = "\n".join(
            (
                "set -eu",
                f"cargo_target_dir={shlex.quote(str(case_root / 'cargo-target'))}",
                "cargo_profile_dir=release",
                "cargo_target_profile_dir=\"$cargo_target_dir/$cargo_profile_dir\"",
                "build_mode=fem-cpu",
                recipe,
            )
        )
        return subprocess.run(
            ["bash", "-c", script],
            cwd=case_root,
            env=environment,
            capture_output=True,
            text=True,
        )

    with tempfile.TemporaryDirectory() as directory:
        case_root = Path(directory) / "foreign-only"
        for family in ("fdm", "fem"):
            foreign = (
                case_root
                / "cargo-target/backend-dev/build"
                / f"fullmag-{family}-sys-foreign/out/native-build/backends/{family}"
                / f"libfullmag_{family}.so.9"
            )
            foreign.parent.mkdir(parents=True, exist_ok=True)
            foreign.write_text("foreign", encoding="utf-8")

        result = run_fragment(case_root)
        assert result.returncode == 0, result.stderr
        assert not list((case_root / ".fullmag/local/lib").glob("libfullmag_*.so*"))


@pytest.mark.skipif(
    os.name == "nt" or shutil.which("bash") is None,
    reason="The extracted Makefile recipe is a Linux-container regression",
)
def test_install_cli_dev_packages_the_linked_postprocess_library(tmp_path):
    makefile = (ROOT / "Makefile").read_text(encoding="utf-8")
    start = makefile.index('\tpostprocess_dir=')
    end = makefile.index("\tprintf '%s\\n'", start)
    recipe = makefile[start:end].replace("$$", "$").replace(
        "$(FULLMAG_INTERNAL_INSTALL_ROOT)", "$FULLMAG_INTERNAL_INSTALL_ROOT"
    )
    install = tmp_path / "package with spaces"
    (install / "lib").mkdir(parents=True)
    library = "libfullmag_postprocess.so"
    built = tmp_path / "native"
    built.mkdir()
    (built / library).write_text("native")
    prebuilt = tmp_path / "external"
    prebuilt.mkdir()
    (prebuilt / library).write_text("external")

    def run(build_root=None, lib_dir=None, mode="cuda-fem-gpu"):
        environment = os.environ.copy()
        environment.update(
            FULLMAG_INTERNAL_INSTALL_ROOT=str(install),
            FULLMAG_POSTPROCESS_NATIVE_BUILD_ROOT=str(build_root or ""),
            FULLMAG_POSTPROCESS_LIB_DIR=str(lib_dir or ""),
            cargo_target_profile_dir=str(tmp_path / "target/release"),
            build_mode=mode,
        )
        return subprocess.run(["bash", "-ec", recipe], env=environment, capture_output=True, text=True)

    installed = install / "lib" / library
    assert run().returncode == 2
    assert run(built).returncode == 0
    assert installed.read_text() == "native"
    assert run(built, prebuilt).returncode == 0
    assert installed.read_text() == "external"
    assert run(built, tmp_path / "missing").returncode == 2
    assert run("relative").returncode == 2
    assert run(tmp_path / "missing").returncode == 2
    assert run(tmp_path / "missing", mode="cpu").returncode == 0

    (built / "CMakeCache.txt").write_text("CMAKE_BUILD_TYPE:STRING=RelWithDebInfo\n")
    (built / "RelWithDebInfo").mkdir()
    (built / "RelWithDebInfo" / library).write_text("multi-config")
    assert run(built).returncode == 0
    assert installed.read_text() == "multi-config"

    cargo_lib = tmp_path / "target/release/build/fullmag-postprocess-sys-hash/out/postprocess-cmake-build"
    cargo_lib.mkdir(parents=True)
    (cargo_lib / library).write_text("cargo")
    assert run().returncode == 0
    assert installed.read_text() == "cargo"


@pytest.mark.skipif(not shutil.which("cmake"), reason="CMake required")
def test_cuda_source_digest_changes_only_its_consumer_compile_definition(tmp_path):
    source = (ROOT / "backends/fdm/CMakeLists.txt").read_text(encoding="utf-8")
    commands = re.findall(
        r"(?:target_compile_definitions\(fullmag_fdm PRIVATE|"
        r"set_property\(SOURCE gpu/cuda/transport/context\.cu)"
        r"[^)]*FULLMAG_FDM_GPU_TRANSPORT_BUILD_DIGEST_HEX[^)]*\)",
        source,
    )
    assert len(commands) == 1, "Expected one owning build-digest definition"
    script = tmp_path / "CMakeLists.txt"
    # A language-free configure inspects source properties without detecting
    # a compiler, CUDA toolkit, compiling, or linking any executable.
    script.write_text('''
cmake_minimum_required(VERSION 3.20)
project(FullmagBuildIdentityScope LANGUAGES NONE)
function(target_compile_definitions target)
  set_property(GLOBAL PROPERTY old_target_definitions "${ARGN}")
endfunction()
set(FDM_GPU_TRANSPORT_BUILD_DIGEST "''' + "a" * 64 + '''")
''' + commands[0] + '''
get_source_file_property(context_defs gpu/cuda/transport/context.cu COMPILE_DEFINITIONS)
get_source_file_property(exchange_defs gpu/cuda/interactions/exchange_fp64.cu COMPILE_DEFINITIONS)
get_property(target_defs GLOBAL PROPERTY old_target_definitions)
if(NOT context_defs MATCHES "''' + MACRO + '''=.*aaaaaaaa")
  message(FATAL_ERROR "Digest must be available to its context.cu consumer")
endif()
if(exchange_defs MATCHES "''' + MACRO + '''" OR target_defs MATCHES "''' + MACRO + '''")
  message(FATAL_ERROR "Digest must not invalidate unrelated translation units")
endif()
set(FDM_GPU_TRANSPORT_BUILD_DIGEST "''' + "b" * 64 + '''")
''' + commands[0] + '''
get_source_file_property(changed_defs gpu/cuda/transport/context.cu COMPILE_DEFINITIONS)
if(NOT changed_defs MATCHES "''' + MACRO + '''=.*bbbbbbbb")
  message(FATAL_ERROR "Changed source identity was not published to its consumer")
endif()
''', encoding="utf-8")
    result = subprocess.run(["cmake", "-S", str(tmp_path), "-B", str(tmp_path / "build")],
                            capture_output=True, text=True)
    assert result.returncode == 0, result.stdout + result.stderr
    # Adding another consumer requires updating the production owner and this
    # scope gate, rather than silently restoring a target-wide compiler flag.
    consumers = [p for p in (ROOT / "backends/fdm").rglob("*")
                 if p.suffix in (".cu", ".cpp", ".hpp", ".h")
                 and MACRO in p.read_text(encoding="utf-8")]
    assert consumers == [ROOT / "backends/fdm/gpu/cuda/transport/context.cu"]



@pytest.mark.skipif(
    os.name == "nt" or shutil.which("cmake") is None or shutil.which("make") is None,
    reason="Unix CMake generator required for configure-only source contract",
)
def test_direct_compose_fem_snapshot_header_isolated_from_shared_flags(tmp_path):
    cmake_source = (ROOT / "backends/fem/CMakeLists.txt").read_text(encoding="utf-8")
    function_start = cmake_source.index(
        "function(fullmag_configure_runtime_source_snapshot target)"
    )
    function_end = cmake_source.index("endfunction()", function_start) + len("endfunction()")
    production_function = cmake_source[function_start:function_end]
    template = (ROOT / "backends/fem/cpu/mfem/runtime/runtime_build_info_snapshot.hpp.in").read_text(
        encoding="utf-8"
    )
    runtime = tmp_path / "cpu/mfem/runtime"
    runtime.mkdir(parents=True)
    (runtime / "runtime_build_info.cpp").write_text(
        "int runtime_build_info_fixture() { return 0; }\n", encoding="utf-8"
    )
    (runtime / "runtime_build_info_snapshot.hpp.in").write_text(template, encoding="utf-8")
    (runtime.parent / "other.cpp").write_text(
        "int unrelated_fixture() { return 0; }\n", encoding="utf-8"
    )
    (tmp_path / "CMakeLists.txt").write_text(
        "\n".join(
            (
                "cmake_minimum_required(VERSION 3.20)",
                "project(FullmagFemRuntimeSnapshotScope LANGUAGES CXX)",
                'set(FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256 "" CACHE STRING "")',
                'set(FULLMAG_DIRECT_COMPOSE "1" CACHE STRING "")',
                "add_library(fullmag_fem SHARED cpu/mfem/runtime/runtime_build_info.cpp cpu/mfem/other.cpp)",
                production_function,
                "fullmag_configure_runtime_source_snapshot(fullmag_fem)",
                "",
            )
        ),
        encoding="utf-8",
    )

    cmake = shutil.which("cmake")
    build = tmp_path / "build"
    digest_a = "a" * 64
    digest_b = "b" * 64

    def configure(digest, direct="1", build_dir=build):
        result = subprocess.run(
            [
                cmake,
                "-G",
                "Unix Makefiles",
                "-S",
                str(tmp_path),
                "-B",
                str(build_dir),
                "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON",
                f"-DFULLMAG_FEM_SOURCE_SNAPSHOT_SHA256={digest}",
                f"-DFULLMAG_DIRECT_COMPOSE={direct}",
            ],
            capture_output=True,
            text=True,
        )
        assert result.returncode == 0, result.stdout + result.stderr

    configure(digest_a)
    header = build / "generated/fullmag_fem_runtime_source_snapshot.hpp"
    flags = build / "CMakeFiles/fullmag_fem.dir/flags.make"
    assert digest_a in header.read_text(encoding="utf-8")
    header_a_mtime = header.stat().st_mtime_ns
    flags_a = flags.read_bytes()
    flags_a_mtime = flags.stat().st_mtime_ns
    assert digest_a.encode() not in flags_a
    commands = json.loads((build / "compile_commands.json").read_text(encoding="utf-8"))
    runtime_command = next(item["command"] for item in commands if item["file"].endswith("runtime_build_info.cpp"))
    other_command = next(item["command"] for item in commands if item["file"].endswith("other.cpp"))
    generated_include = str(build / "generated")
    assert generated_include in runtime_command
    assert generated_include not in other_command

    configure(digest_a)
    assert header.read_text(encoding="utf-8")
    assert header.stat().st_mtime_ns == header_a_mtime
    assert flags.read_bytes() == flags_a
    assert flags.stat().st_mtime_ns == flags_a_mtime

    configure(digest_b)
    assert digest_b in header.read_text(encoding="utf-8")
    assert digest_a not in header.read_text(encoding="utf-8")
    assert flags.read_bytes() == flags_a
    assert flags.stat().st_mtime_ns == flags_a_mtime

    legacy_build = tmp_path / "legacy-build"
    configure(digest_b, direct="0", build_dir=legacy_build)
    legacy_flags = (legacy_build / "CMakeFiles/fullmag_fem.dir/flags.make").read_text(
        encoding="utf-8"
    )
    assert "FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256" in legacy_flags
    assert digest_b in legacy_flags


@pytest.mark.skipif(os.name == "nt" or shutil.which("bash") is None,
                    reason="The extracted Makefile helper is a Linux-container regression")
def test_install_cli_selects_one_package_qualified_cli_api_feature_graph(tmp_path):
    makefile = (ROOT / "Makefile").read_text(encoding="utf-8")
    recipe_start = makefile.index("install-cli install-cli-dev install-cli-static:\n")
    recipe_end = makefile.index("\nshow-cli-path:", recipe_start)
    recipe = makefile[recipe_start:recipe_end]
    helper_start = recipe.index("\tcargo_cli_api_build() { \\\n")
    helper_end = recipe.index("\n\tbuild_mode=\"cpu\";", helper_start)
    helper = recipe[helper_start:helper_end].replace("$$", "$")
    recipe_without_helper = recipe[:helper_start] + recipe[helper_end:]
    assert not re.search(
        r"cargo \+nightly build --locked -p fullmag-(?:cli|api|py-core)\b",
        recipe_without_helper,
    )

    fake_bin = tmp_path / "bin"
    fake_bin.mkdir()
    fake_cargo = fake_bin / "cargo"
    fake_cargo.write_text(
        "#!/bin/sh\n"
        "printf '%s\\0' \"$@\" > \"$FULLMAG_CAPTURE\"\n"
        "printf '%s\\0' \"${CARGO_TARGET_DIR-}\" \"${CARGO_INCREMENTAL-}\" "
        "\"${FULLMAG_USE_MFEM_STACK-}\" \"${FULLMAG_FEM_REQUIRE_GPU-}\" "
        "\"${FULLMAG_FEM_REQUIRE_CEED-}\" \"${FULLMAG_CMAKE-}\" "
        "\"${CUDACXX-}\" > \"$FULLMAG_ENV_CAPTURE\"\n",
        encoding="utf-8",
    )
    fake_cargo.chmod(0o755)

    base_environment = os.environ.copy()
    base_environment["PATH"] = str(fake_bin) + os.pathsep + base_environment["PATH"]
    for name in (
        "FULLMAG_USE_MFEM_STACK", "FULLMAG_FEM_REQUIRE_GPU", "FULLMAG_FEM_REQUIRE_CEED",
        "FULLMAG_CMAKE", "CUDACXX",
    ):
        base_environment.pop(name, None)

    def invoke(feature_set, assignments=()):
        capture = tmp_path / "cargo-args"
        env_capture = tmp_path / "cargo-env"
        environment = dict(base_environment)
        environment["FULLMAG_CAPTURE"] = str(capture)
        environment["FULLMAG_ENV_CAPTURE"] = str(env_capture)
        assignment_args = " ".join(shlex.quote(item) for item in assignments)
        script = "\n".join((
            "set -eu",
            f"cargo_target_dir={shlex.quote(str(tmp_path / 'cargo-target'))}",
            "build_incremental=1",
            "cargo_profile_args='--profile backend-dev'",
            helper,
            f"cargo_cli_api_build {shlex.quote(feature_set)} {assignment_args}",
        ))
        result = subprocess.run(
            ["bash", "-c", script],
            cwd=tmp_path,
            env=environment,
            capture_output=True,
            text=True,
        )
        assert result.returncode == 0, result.stdout + result.stderr
        argv = capture.read_bytes().split(b"\0")[:-1]
        observed_env = env_capture.read_bytes().split(b"\0")[:-1]
        return [item.decode() for item in argv], [item.decode() for item in observed_env]

    expected_prefix = [
        "+nightly", "build", "--locked", "-p", "fullmag-cli", "-p", "fullmag-api",
        "-p", "fullmag-py-core", "--profile", "backend-dev", "--no-default-features",
    ]
    cases = (
        ("", (), expected_prefix),
        (
            "fullmag-cli/fem-gpu fullmag-api/fem-gpu",
            ("FULLMAG_USE_MFEM_STACK=ON", "FULLMAG_FEM_REQUIRE_GPU=0", "FULLMAG_FEM_REQUIRE_CEED=0"),
            expected_prefix + ["--features", "fullmag-cli/fem-gpu fullmag-api/fem-gpu"],
        ),
        (
            "fullmag-cli/cuda fullmag-cli/fem-gpu fullmag-cli/stage-autosave-hdf5 fullmag-api/cuda fullmag-api/fem-gpu fullmag-api/stage-autosave-hdf5",
            ("FULLMAG_USE_MFEM_STACK=ON", "FULLMAG_FEM_REQUIRE_GPU=1", "FULLMAG_FEM_REQUIRE_CEED=1",
             "FULLMAG_CMAKE=/opt/cmake", "CUDACXX=/opt/nvcc"),
            expected_prefix + ["--features", "fullmag-cli/cuda fullmag-cli/fem-gpu fullmag-cli/stage-autosave-hdf5 fullmag-api/cuda fullmag-api/fem-gpu fullmag-api/stage-autosave-hdf5"],
        ),
        (
            "fullmag-cli/cuda fullmag-api/cuda",
            ("FULLMAG_CMAKE=/opt/cmake", "CUDACXX=/opt/nvcc"),
            expected_prefix + ["--features", "fullmag-cli/cuda fullmag-api/cuda"],
        ),
    )
    for feature_set, assignments, expected in cases:
        argv, observed_env = invoke(feature_set, assignments)
        assert argv == expected
        assert observed_env[:2] == [str(tmp_path / "cargo-target"), "1"]
        assert all(
            item == "" or item.startswith(("fullmag-cli/", "fullmag-api/"))
            for item in feature_set.split()
        )
    assert "--all-features" not in recipe
    assert recipe.count("-p fullmag-cli -p fullmag-api") == 2


def test_dev_packing_profile_participates_in_the_shared_key(monkeypatch, tmp_path):
    """Changing packaging alone invalidates reuse without changing the Cargo profile."""
    monkeypatch.syspath_prepend(str(ROOT / "docker/all-in-one"))
    monkeypatch.syspath_prepend(str(ROOT / "scripts"))
    import backend_dev as backend
    import backend_package_profile as policy
    import backend_shared_store as shared
    from test_docker_backend_dev import BackendPackageTests

    manifest, _ = BackendPackageTests._live_manifest(tmp_path)
    toolchain = BackendPackageTests._toolchain_fixture()
    monkeypatch.setenv(policy.PROFILE_ENV, policy.BASELINE)
    baseline = backend._shared_package_identity(manifest, toolchain, "86-real")
    monkeypatch.setattr(policy, "resolve", lambda *args: {**policy.baseline(), "name": policy.COMPACT})
    candidate = backend._shared_package_identity(manifest, toolchain, "86-real")
    assert candidate["build"]["cargo_profile"] == baseline["build"]["cargo_profile"] == "backend-dev"
    assert shared.key_for(candidate) != shared.key_for(baseline)
