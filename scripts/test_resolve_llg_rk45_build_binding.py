"""Build binding checks without invoking Cargo or a native runtime."""
import hashlib
import json

import resolve_llg_rk45_build_binding as binding


def test_binding_requires_matching_validated_registry_and_inputs(tmp_path, monkeypatch):
    root = tmp_path
    registry_path = root / "benchmarks/fem-llg/qualification-registry-v1.json"
    registry_path.parent.mkdir(parents=True)
    artifact = registry_path.parent / "bundle.json"
    config = "c" * 64
    artifact.write_text(json.dumps({"schema_version": binding.SCHEMA,
        "source_identity": {"build_configuration_sha256": config}}))
    monkeypatch.setenv("FULLMAG_LLG_RK45_CONFIGURATION_SHA256", config)
    inputs, digest = "a" * 64, hashlib.sha256(artifact.read_bytes()).hexdigest()
    entry = {"key": {"integrator": "rk45"}, "validation_state": "algebra_validated",
             "runtime_source_inputs_sha256": inputs, "artifact_sha256": digest,
             "artifact_path": artifact.relative_to(root).as_posix()}
    registry_path.write_text(json.dumps({"entries": [entry]}))
    monkeypatch.setattr(binding, "validate_registry", lambda registry, root: None)
    monkeypatch.setattr(binding, "snapshot", lambda root: (inputs, []))
    assert binding.resolve(root) == (inputs, digest)
    calls = []
    monkeypatch.setattr(binding, "validate_bundle",
                        lambda bundle, root, for_promotion: calls.append(for_promotion))
    binding.verify_promoted_sources(root)
    assert calls == [True]
    monkeypatch.setenv("FULLMAG_LLG_RK45_CONFIGURATION_SHA256", "d" * 64)
    assert binding.resolve(root) is None
    monkeypatch.delenv("FULLMAG_LLG_RK45_CONFIGURATION_SHA256")
    assert binding.resolve(root) is None
    monkeypatch.setenv("FULLMAG_LLG_RK45_CONFIGURATION_SHA256", config)
    monkeypatch.setattr(binding, "snapshot", lambda root: ("b" * 64, []))
    assert binding.resolve(root) is None


def test_build_configuration_binds_toolchain_architecture_and_float_flags():
    import pytest
    from hash_llg_rk45_runtime_sources import build_configuration
    env = {"FULLMAG_TOOLCHAIN_IMAGE_ID": "sha256:" + "a" * 64,
           "FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev", "FULLMAG_CUDA_ARCHITECTURES": "89-real"}
    with pytest.raises(ValueError):
        build_configuration({})
    expected = build_configuration(env)
    assert build_configuration(dict(env, CARGO_TARGET_DIR="/cache2")) == expected
    for name in ("RUSTFLAGS", "CFLAGS", "CXXFLAGS", "CARGO_ENCODED_RUSTFLAGS", "NVCC_APPEND_FLAGS",
                 "FULLMAG_CUDA_ARCHITECTURES", "CARGO_PROFILE_BACKEND_DEV_OPT_LEVEL"):
        assert build_configuration({**env, name: "changed"}) != expected
    assert build_configuration(dict(env, FULLMAG_TOOLCHAIN_IMAGE_ID="sha256:" + "e" * 64)) != expected


def test_make_recipe_and_its_shell_are_bound(tmp_path):
    from pathlib import Path
    from hash_llg_rk45_runtime_sources import snapshot, MANIFEST, manifest_entries
    files = ("Makefile", "scripts/make_storage_shell.sh")
    names = dict(manifest_entries(Path(__file__).resolve().parents[1]))
    assert all(names[name] is False for name in files)
    (tmp_path / MANIFEST).parent.mkdir()
    (tmp_path / MANIFEST).write_text("\n".join(files) + "\n")
    for name in files:
        (tmp_path / name).write_bytes(b"before")
    for name in files:
        before = snapshot(tmp_path)[0]
        (tmp_path / name).write_bytes(b"after")
        assert snapshot(tmp_path)[0] != before


def test_invalid_registry_is_never_bound(tmp_path, monkeypatch):
    registry = tmp_path / "benchmarks/fem-llg/qualification-registry-v1.json"
    registry.parent.mkdir(parents=True)
    registry.write_text("{}")
    def reject(document, root):
        raise RuntimeError("invalid registry")
    monkeypatch.setattr(binding, "validate_registry", reject)
    try:
        binding.resolve(tmp_path)
    except RuntimeError:
        pass
    else:
        raise AssertionError("invalid registry was accepted")
