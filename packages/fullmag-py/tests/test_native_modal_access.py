import copy
import hashlib
import json
from pathlib import Path

import pytest

from fullmag.analysis.textures.native_modal_access import (
    AuthorizedModalGeneration, LocalModalCasReader, analyze_native_branch_tracking,
)
from test_native_modal_source import fixture


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def manifest_for(members, owner):
    producer = {"run_id":owner["run_id"], "stage_id":owner["step_id"], "stage_kind":owner["stage_kind"]}
    records = {path: {"byte_length":len(raw), "sha256":"sha256:"+sha(raw)}
               for path, raw in sorted(members.items())}
    content = {"schema_version":"frequency_domain_artifact_generation.v2",
               "producer":producer, "members":records}
    generation = "sha256:" + sha(json.dumps(content, ensure_ascii=False, separators=(",", ":")).encode())
    entries = {path: {"object_ref":sha(raw), "byte_length":len(raw)} for path, raw in members.items()}
    unique = {entry["object_ref"]:entry["byte_length"] for entry in entries.values()}
    return {"schema_version":"fullmag.study.modal_eigen_manifest.v2", "generation_id":generation,
            "commit":{"generation_id":generation,"content":content}, "owner":owner,
            "members":entries, "member_count":len(entries),
            "logical_bytes":sum(len(raw) for raw in members.values()),
            "unique_cas_bytes":sum(unique.values()), "recovery":None}


def setup_native():
    _, members, args = fixture(3)
    owner = {"session_id":"session-1","run_id":"run-1","step_id":"step-1",
             "stage_kind":"eigenmodes","task_id":"task-1","attempt_id":"attempt-1",
             "ownership_epoch":1,"runtime_id":"runtime-1"}
    members["frequency_domain/manifest.v1.json"] = b"{}"
    members["eigen/diagnostics/solver.v1.json"] = b"{}"
    spectrum = {"schema_version":"eigen_spectrum.v2","sample_count":3,"samples":[
        {"sample_index":i, "mesh_id":"film-mesh","topology_revision":"topology-v6",
         "external_field_a_per_m":[0,0,i+1], "modes":[
             {"raw_mode_index":m,"mode_field_available":True,
              "mode_field_id":f"analysis:eigen:sample-{i:04}:mode-{m:04}",
              "frequency_hz":1e9+i+m} for m in range(2)]}
        for i in range(3)]}
    members["eigen/spectrum.v2.json"] = json.dumps(spectrum).encode()
    revision = "sha256:" + sha(members["eigen/spectrum.v2.json"])
    for i in range(3):
        for m in range(2):
            path = f"eigen/modes/sample_{i:04}/mode_{m:04}.json"
            meta = json.loads(members[path])
            meta["source_spectrum_revision"] = revision
            members[path] = json.dumps(meta).encode()
    binding = {**args["mesh_binding"], "session_id":"session-1", "run_id":"run-1",
               "mesh_generation_sha256":"c"*64, "spectrum_topology_revision":"topology-v6"}
    selections = [{"sample_index":i, "raw_mode_indices":[0,1], "physics_sha256":"b"*64}
                  for i in range(3)]
    manifest = manifest_for(members, owner)
    objects = {sha(raw):raw for raw in members.values()}
    def read(digest, length):
        return objects[digest]
    return owner, manifest, objects, read, args["fmmt"], binding, selections


def run(generation, fmmt, binding, selections, axis=(0,0,1)):
    return analyze_native_branch_tracking(generation, fmmt=fmmt, mesh_binding=binding,
        object_id="film", core_node_indices={"core-a":[0,1,2,3], "core-b":[4,5,6,7]},
        selections=selections, phasor_convention="exp_minus_i_omega_t", bias_axis=list(axis))


def test_authorized_native_cas_to_branch_results(tmp_path):
    pytest.importorskip("zarr")
    owner, manifest, objects, _, fmmt, binding, selections = setup_native()
    directory = tmp_path / "objects" / "sha256"
    directory.mkdir(parents=True)
    for digest, raw in objects.items():
        (directory/digest).write_bytes(raw)
    with LocalModalCasReader(tmp_path) as reader:
        generation = AuthorizedModalGeneration(manifest=manifest, expected_owner=owner, read_object=reader)
        results = run(generation, fmmt, binding, selections)
    assert set(results) == {"core-a", "core-b"}
    for result in results.values():
        summary = result["summary"]["branch_tracking"]
        assert summary["parameter_units"] == "A/m"
        assert summary["branch_ids"] == [0,1]
        assert len(result["raw_blocks"]) == 4


def test_foreign_or_missing_authorization_rejected():
    owner, manifest, _, read, fmmt, binding, selections = setup_native()
    for change in ({"run_id":"foreign"}, {"session_id":"foreign"}, {"attempt_id":"foreign"},
                   {"ownership_epoch":2}):
        with pytest.raises(PermissionError):
            AuthorizedModalGeneration(manifest=manifest, expected_owner={**owner, **change}, read_object=read)
    with pytest.raises((ValueError, PermissionError)):
        AuthorizedModalGeneration(manifest=manifest, expected_owner={}, read_object=read)
    with pytest.raises(PermissionError):
        AuthorizedModalGeneration(manifest=manifest, expected_owner=owner, read_object=None)
    with pytest.raises(PermissionError):
        run(None, fmmt, binding, selections)
    generation = AuthorizedModalGeneration(manifest=manifest, expected_owner=owner, read_object=read)
    with pytest.raises(PermissionError, match="different run"):
        run(generation, fmmt, {**binding,"run_id":"foreign"}, selections)


def test_manifest_digest_member_and_path_checks():
    owner, manifest, objects, read, _, _, _ = setup_native()
    changed = copy.deepcopy(manifest)
    changed["generation_id"] = "sha256:" + "a"*64
    with pytest.raises(ValueError, match="digest"):
        AuthorizedModalGeneration(manifest=changed, expected_owner=owner, read_object=read)
    changed = copy.deepcopy(manifest)
    key = "eigen/spectrum.v2.json"
    changed["members"][key]["object_ref"] = "a"*64
    with pytest.raises(ValueError, match="differs"):
        AuthorizedModalGeneration(manifest=changed, expected_owner=owner, read_object=read)
    generation = AuthorizedModalGeneration(manifest=manifest, expected_owner=owner, read_object=read)
    with pytest.raises(ValueError, match="path"):
        generation.read_member("../other", 100)
    with pytest.raises(FileNotFoundError):
        generation.read_member("eigen/foreign.json", 100)
    with pytest.raises(ValueError, match="limit"):
        generation.read_member(key, 1)
    digest = manifest["members"][key]["object_ref"]
    objects[digest] = bytes(len(objects[digest]))
    with pytest.raises(ValueError, match="checksum"):
        generation.read_member(key, 16*1024*1024)


def test_local_cas_symlink_is_not_followed(tmp_path):
    owner, manifest, objects, _, _, _, _ = setup_native()
    directory = tmp_path / "objects" / "sha256"
    directory.mkdir(parents=True)
    key = "eigen/spectrum.v2.json"
    digest = manifest["members"][key]["object_ref"]
    other = tmp_path / "outside"
    other.write_bytes(objects[digest])
    (directory/digest).symlink_to(other)
    with LocalModalCasReader(tmp_path) as reader:
        generation = AuthorizedModalGeneration(manifest=manifest, expected_owner=owner, read_object=reader)
        with pytest.raises(OSError):
            generation.read_member(key, 16*1024*1024)


def test_reject_unpublished_mode_mesh_mismatch_and_noncollinear_field():
    owner, manifest, _, read, fmmt, binding, selections = setup_native()
    generation = AuthorizedModalGeneration(manifest=manifest, expected_owner=owner, read_object=read)
    with pytest.raises(ValueError, match="absent"):
        run(generation, fmmt, binding, [{**s,"raw_mode_indices":[0,99]} for s in selections])
    with pytest.raises(ValueError, match="mesh identity"):
        run(generation, fmmt, {**binding,"spectrum_topology_revision":"wrong"}, selections)
    with pytest.raises(ValueError, match="collinear"):
        run(generation, fmmt, binding, selections, axis=(1,0,0))
