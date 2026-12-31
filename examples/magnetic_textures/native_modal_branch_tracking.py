"""Analyze an authorized native bias-field sweep, one output per selected core.

Run only with inputs exported by a trusted Fullmag host after authorizing the
run. The manifest must be the validated modal_eigen_manifest.v2, and the owner
file must come independently from the host authorization decision. A manifest
and matching owner supplied by an untrusted client confer no permission.

Example
    python -m examples.magnetic_textures.native_modal_branch_tracking \
      --manifest /trusted/export/modal-manifest.json \
      --expected-owner /trusted/export/authorized-owner.json \
      --session-store /trusted/fullmag-session-store \
      --mesh-binding /trusted/export/mesh-binding.json \
      --fmmt /trusted/export/mesh.fmmt \
      --selection /trusted/export/core-selection.json --axis 0 0 1

mesh-binding contains session_id, run_id, mesh_generation_sha256, mesh_id,
topology_fingerprint, spectrum_topology_revision, fmmt_sha256 and
element_object_ids. The selection contains object_id, core_node_indices and
selections. Each selection contains sample_index, raw_mode_indices and the
trusted physics_sha256. Nodes are explicit full-domain indices. At least
three collinear bias-field samples and two published modes per sample are
required. Inputs must describe the same run and certified mesh.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path

from fullmag.analysis.textures.native_modal_access import (
    AuthorizedModalGeneration, LocalModalCasReader, analyze_native_branch_tracking,
)


def read_file(path: Path, limit: int) -> bytes:
    with path.open("rb") as handle:
        raw = handle.read(limit + 1)
    if len(raw) > limit:
        raise ValueError(f"Input exceeds {limit} bytes")
    return raw


def read_json(path: Path) -> dict:
    data = json.loads(read_file(path, 16 * 1024 * 1024))
    if not isinstance(data, dict):
        raise ValueError("Expected a JSON object")
    return data


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("manifest", "expected-owner", "session-store", "mesh-binding", "fmmt", "selection"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--axis", type=float, nargs=3, required=True)
    parser.add_argument("--phasor", choices=("exp_plus_i_omega_t", "exp_minus_i_omega_t"),
                        default="exp_plus_i_omega_t")
    args = parser.parse_args()
    manifest, owner = read_json(args.manifest), read_json(args.expected_owner)
    binding, selection = read_json(args.mesh_binding), read_json(args.selection)
    fmmt = read_file(args.fmmt, 256 * 1024 * 1024)
    with LocalModalCasReader(args.session_store) as reader:
        generation = AuthorizedModalGeneration(manifest=manifest, expected_owner=owner, read_object=reader)
        results = analyze_native_branch_tracking(
            generation, fmmt=fmmt, mesh_binding=binding, object_id=selection["object_id"],
            core_node_indices=selection["core_node_indices"], selections=selection["selections"],
            phasor_convention=args.phasor, bias_axis=args.axis,
        )
    print(json.dumps(results, allow_nan=False))


if __name__ == "__main__":
    main()
