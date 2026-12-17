"""Compare two committed FEM BDMM results, including their saved mode fields.

Examples
    python examples/validation/compare_bdmm_fem.py BEFORE.zarr AFTER.zarr --csv bands.csv
    python examples/validation/compare_bdmm_fem.py STUDY.zarr STUDY.zarr \
        --before-stage stage_0001_reference --after-stage stage_0002_reduced

Inputs can also be run directories or committed generation directories. A
stage selector is the exact run directory name, relative path, or unique
stage ID in fullmag-run.json. Ambiguous selections and uncommitted data fail.
The comparison requires identical mesh, equilibrium and physical settings.
Only published mode fields can be compared. Frequencies and harmonic weights
are checked for every sample. Degenerate profiles are checked as subspaces.
Per-mode harmonic weights can change under a rotation of a degenerate basis.
The weight gate remains strict for such modes.
"""

from __future__ import annotations

import argparse
import csv
from dataclasses import dataclass
import hashlib
import json
import math
from pathlib import Path
import re
import sys
from typing import Any

import numpy as np

from fullmag.analysis.bdmm_fit import _minimum_assignment
from fullmag.analysis.fem_bdmm import FemBdmmSpectrum, FemBlochMode, parse_fem_bdmm_spectrum


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def read_json(path: Path) -> dict[str, Any]:
    data = json.loads(path.read_text(encoding="utf-8"))
    require(isinstance(data, dict), f"{path} must contain a JSON object")
    return data


def digest_json(value: Any) -> str:
    data = json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()
    return "sha256:" + hashlib.sha256(data).hexdigest()


def select_generation(source: Path, stage: str | None = None) -> Path:
    """Resolve a single currently committed generation without guessing."""
    source = source.resolve(strict=True)
    require(source.is_dir(), f"{source} must be a directory")
    def matches(run: Path, root: Path) -> bool:
        if stage is None:
            return True
        manifest = run / "fullmag-run.json"
        ids = {s.get("id") for s in read_json(manifest).get("stages", [])
               if isinstance(s, dict)} if manifest.is_file() else set()
        return stage in (run.name, run.relative_to(root).as_posix()) or stage in ids

    if source.parent.name == "generations" and source.parent.parent.name == "frequency_domain":
        run = source.parent.parent.parent
        selectors = [run / "frequency_domain/generation.v2.json"]
        require(matches(run, run), "stage selector does not match generation")
    elif (source / "frequency_domain/generation.v2.json").is_file():
        selectors = [source / "frequency_domain/generation.v2.json"]
        require(matches(source, source), "stage selector does not match run")
    else:
        selectors = sorted(source.rglob("frequency_domain/generation.v2.json"))
        if stage is not None:
            selectors = [selector for selector in selectors if matches(selector.parent.parent, source)]
    require(len(selectors) == 1, f"expected one committed generation in {source}, found {len(selectors)}; select a stage")
    selector = selectors[0]
    require(not selector.parent.is_symlink() and not selector.is_symlink() and selector.is_file(),
            "invalid generation selector")
    commit = read_json(selector)
    body = commit.get("content")
    require(isinstance(body, dict) and body.get("schema_version") == "frequency_domain_artifact_generation.v2",
            "expected a v2 frequency-domain generation")
    identity = digest_json(body)
    require(commit.get("generation_id") == identity and re.fullmatch(r"sha256:[0-9a-f]{64}", identity) is not None,
            "generation digest mismatch")
    base = selector.parent / "generations" / identity[7:]
    require(not base.parent.is_symlink() and base.is_dir() and not base.is_symlink(),
            "committed generation is missing")
    if source.parent.name == "generations":
        require(base == source, "requested generation is no longer committed")
    return base


def member_bytes(base: Path, members: dict[str, Any], name: str) -> bytes:
    """Read only a declared, checksum-verified generation member."""
    relative = Path(name)
    require(not relative.is_absolute() and ".." not in relative.parts, "invalid member path")
    path = base
    for part in relative.parts:
        path /= part
        require(not path.is_symlink(), f"generation member is a symlink: {name}")
    declaration = members.get(name)
    require(isinstance(declaration, dict) and path.is_file(), f"missing generation member {name}")
    data = path.read_bytes()
    require(declaration.get("byte_length") == len(data)
            and declaration.get("sha256") == "sha256:" + hashlib.sha256(data).hexdigest(),
            f"generation member checksum mismatch: {name}")
    return data


@dataclass
class Result:
    base: Path
    members: dict[str, Any]
    spectrum: FemBdmmSpectrum
    mesh: dict[str, Any]
    equilibrium: np.ndarray
    physics: dict[str, Any]
    saved_fields: set[tuple[int, int]]

    def profile(self, sample: int, mode: FemBlochMode) -> np.ndarray:
        name = f"eigen/mode_fields/sample_{sample:04d}/mode_{mode.raw_mode_index:04d}/vector.bin"
        data = member_bytes(self.base, self.members, name)
        require(len(data) == len(self.equilibrium) * 3 * 16, f"wrong complex P1 field length: {name}")
        values = np.frombuffer(data, dtype="<c16").reshape((-1, 3))
        require(bool(np.all(np.isfinite(values))), f"nonfinite mode field: {name}")
        return values


def load_result(source: Path, stage: str | None = None) -> Result:
    base = select_generation(source, stage)
    commit = read_json(base.parent.parent / "generation.v2.json")
    require(isinstance(commit.get("content"), dict) and digest_json(commit["content"]) == "sha256:" + base.name
            and commit.get("generation_id") == "sha256:" + base.name, "committed generation changed")
    members = commit["content"].get("members")
    require(isinstance(members, dict), "generation has no members")
    meta = json.loads(member_bytes(base, members, "metadata.json"))
    spectrum_name = next((name for name in ("eigen/spectrum.v3.json", "eigen/spectrum.v2.json")
                          if name in members), None)
    require(spectrum_name is not None, "generation has no FEM spectrum")
    raw_spectrum = json.loads(member_bytes(base, members, spectrum_name))
    spectrum = parse_fem_bdmm_spectrum(raw_spectrum)
    saved_fields = set()
    for sample in raw_spectrum["samples"]:
        for mode in sample["modes"]:
            available = mode.get("mode_field_available")
            require(isinstance(available, bool), "missing mode field availability")
            index, raw = sample["sample_index"], mode["raw_mode_index"]
            name = f"eigen/mode_fields/sample_{index:04d}/mode_{raw:04d}/vector.bin"
            require((name in members) == available, f"mode field declaration differs from generation: {name}")
            if available:
                saved_fields.add((index, raw))
    plan = meta.get("execution_plan", {}).get("backend_plan")
    require(isinstance(plan, dict) and plan.get("kind") == "fem_eigen", "missing FEM eigen execution plan")
    require(plan.get("fe_order") == 1, "comparison requires P1 magnetization")
    mesh = plan.get("mesh")
    require(isinstance(mesh, dict), "missing FEM mesh")
    equilibrium = np.asarray(plan.get("equilibrium_magnetization"), dtype=np.float64)
    nodes = np.asarray(mesh.get("nodes"), dtype=np.float64)
    require(nodes.ndim == 2 and nodes.shape[1] == 3 and np.all(np.isfinite(nodes))
            and equilibrium.shape == nodes.shape and np.all(np.isfinite(equilibrium)),
            "missing or invalid equilibrium magnetization used by the eigen stage")
    mesh_keys = ("nodes", "cells", "element_markers", "facets", "boundary_markers",
                 "periodic_boundary_pairs", "periodic_node_pairs")
    require(all(key in mesh for key in mesh_keys), "incomplete mesh identity")
    identity_mesh = {key: mesh[key] for key in mesh_keys}
    physics_keys = ("material", "mesh_parts", "external_field", "gyromagnetic_ratio",
                    "enable_exchange", "enable_demag", "spin_wave_bc", "magnetostatic_bc",
                    "air_box_config", "domain_frame", "fe_order", "precision", "exchange_bc", "damping_policy")
    require(all(key in plan for key in physics_keys), "incomplete physical settings")
    physics = {key: plan[key] for key in physics_keys}
    require(isinstance(meta.get("material_field_assets"), list), "missing material field provenance")
    physics["material_field_assets"] = meta["material_field_assets"]
    return Result(base, members, spectrum, identity_mesh, equilibrium, physics, saved_fields)


class MassMetric:
    """Consistent P1 mass product on the magnetic tetrahedra."""

    def __init__(self, mesh: dict[str, Any], parts: list[dict[str, Any]]) -> None:
        nodes = np.asarray(mesh["nodes"], dtype=np.float64)
        cells = mesh["cells"]
        types = cells.get("types")
        offsets = np.asarray(cells.get("offsets"), dtype=np.int64)
        indices = np.asarray(cells.get("nodes"), dtype=np.int64)
        require(isinstance(types, list) and len(types) > 0 and all(t == "tet4" for t in types)
                and offsets.shape == (len(types) + 1,) and offsets[0] == 0
                and np.all(np.diff(offsets) == 4) and offsets[-1] == len(indices),
                "comparison requires a tetrahedral P1 mesh")
        tetrahedra = indices.reshape((-1, 4))
        require(np.all(tetrahedra >= 0) and np.all(tetrahedra < len(nodes)), "invalid tetrahedral node index")
        magnetic = np.zeros(len(types), dtype=bool)
        for part in parts:
            if part.get("role") != "magnetic_object":
                continue
            selector = part.get("element_selector", {})
            start, count = selector.get("start"), selector.get("count")
            require(selector.get("kind") == "element_range" and isinstance(start, int) and isinstance(count, int)
                    and start >= 0 and count > 0 and start + count <= len(types), "invalid magnetic element range")
            require(not np.any(magnetic[start:start + count]), "overlapping magnetic element ranges")
            magnetic[start:start + count] = True
        require(bool(np.any(magnetic)), "no magnetic tetrahedra")
        self.tets = tetrahedra[magnetic]
        vertices = nodes[self.tets]
        edges = vertices[:, 1:] - vertices[:, :1]
        determinants = np.abs(np.linalg.det(edges))
        edge_scale = np.prod(np.linalg.norm(edges, axis=2), axis=1)
        require(np.all(np.isfinite(determinants)) and np.all(determinants > 32 * np.finfo(float).eps * edge_scale),
                "degenerate magnetic tetrahedron")
        self.factor = determinants / np.sum(determinants) / 20

    def gram(self, fields: list[np.ndarray]) -> np.ndarray:
        # Form all products in one pass. Each element contributes V/20
        # times the sum of the nodal products and of the nodal sums.
        local = np.stack([u[self.tets] for u in fields])
        sums = local.sum(axis=2)
        gram = np.einsum("aetc,betc,e->ab", local.conj(), local, self.factor, optimize=True)
        gram += np.einsum("aec,bec,e->ab", sums.conj(), sums, self.factor, optimize=True)
        require(bool(np.all(np.isfinite(gram))) and bool(np.all(gram.diagonal().real > 0)),
                "mode has nonpositive or nonfinite mass norm")
        norm = np.sqrt(gram.diagonal().real)
        return gram / (norm[:, None] * norm[None, :])


def subspace_overlap(gram: np.ndarray, left: list[int], right: list[int]) -> float:
    """Smallest cosine of the principal angles in the consistent mass metric."""
    def inverse_root(indices: list[int]) -> np.ndarray:
        block = gram[np.ix_(indices, indices)]
        eigenvalues, vectors = np.linalg.eigh((block + block.conj().T) / 2)
        require(eigenvalues[0] > 1e-12 * eigenvalues[-1], "saved modes are mass-linearly dependent")
        return (vectors * (1 / np.sqrt(eigenvalues))) @ vectors.conj().T
    cross = inverse_root(left) @ gram[np.ix_(left, right)] @ inverse_root(right)
    return float(np.clip(np.linalg.svd(cross, compute_uv=False)[-1], 0, 1))


def frequency_error(a: FemBlochMode, b: FemBlochMode, floor_hz: float) -> float:
    delta = abs(complex(a.frequency_hz - b.frequency_hz, a.frequency_imag_hz - b.frequency_imag_hz))
    return delta / max(abs(a.frequency_hz), floor_hz)


def compare(before: Result, after: Result, *, frequency_floor_hz: float = 1.0,
            degeneracy_relative_gap: float = 1e-6) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    require(digest_json(before.mesh) == digest_json(after.mesh), "mesh differs")
    require(np.array_equal(before.equilibrium, after.equilibrium), "eigen-stage equilibrium magnetization differs")
    require(digest_json(before.physics) == digest_json(after.physics), "physical settings differ")
    require(before.spectrum.translations_m == after.spectrum.translations_m
            and before.spectrum.reciprocal_rad_per_m == after.spectrum.reciprocal_rad_per_m,
            "lattices differ")
    a_samples = {s.sample_index: s for s in before.spectrum.samples}
    b_samples = {s.sample_index: s for s in after.spectrum.samples}
    require(a_samples.keys() == b_samples.keys() and bool(a_samples), "sample indices differ")
    metric = MassMetric(before.mesh, before.physics["mesh_parts"])
    rows, weights = [], []
    profile_count = 0
    for index in sorted(a_samples):
        a, b = a_samples[index], b_samples[index]
        require(np.allclose(a.k_rad_per_m, b.k_rad_per_m, rtol=1e-12, atol=1e-5), f"q differs at sample {index}")
        am = sorted(a.modes, key=lambda mode: (mode.frequency_hz, mode.raw_mode_index))
        bm = sorted(b.modes, key=lambda mode: (mode.frequency_hz, mode.raw_mode_index))
        require(len(am) == len(bm) and len(am) > 0, f"mode count differs at sample {index}")
        a_fields, b_fields = {}, {}
        for result, modes, fields in ((before, am, a_fields), (after, bm, b_fields)):
            for pos, mode in enumerate(modes):
                if (index, mode.raw_mode_index) in result.saved_fields:
                    fields[pos] = result.profile(index, mode)
        require(len(a_fields) == len(b_fields), f"saved profile count differs at sample {index}")
        a_pos, b_pos = sorted(a_fields), sorted(b_fields)
        gram = metric.gram([a_fields[i] for i in a_pos] + [b_fields[i] for i in b_pos]) if a_pos else None
        n = len(a_pos)
        a_map, b_map = {p: j for j, p in enumerate(a_pos)}, {p: n + j for j, p in enumerate(b_pos)}
        cost = np.empty((len(am), len(bm)))
        for i, ma in enumerate(am):
            for j, mb in enumerate(bm):
                error = frequency_error(ma, mb, frequency_floor_hz)
                if (i in a_map) != (j in b_map) or ma.zero_mode != mb.zero_mode:
                    error += 1e12
                elif gram is not None and i in a_map:
                    error += 0.01 * (1 - abs(gram[a_map[i], b_map[j]]))
                cost[i, j] = error
        assignment = _minimum_assignment(cost)
        require(all((i in a_map) == (j in b_map) and am[i].zero_mode == bm[j].zero_mode
                    for i, j in enumerate(assignment)), f"profile availability or zero modes differ at sample {index}")
        # A basis may rotate within a degenerate eigenspace. Check its
        # principal angles as well as each phase-independent pair overlap.
        groups: list[list[int]] = []
        for i, mode in enumerate(am):
            if groups and frequency_error(am[groups[-1][-1]], mode, frequency_floor_hz) <= degeneracy_relative_gap:
                groups[-1].append(i)
            else:
                groups.append([i])
        subspaces = {}
        for group in groups:
            require(not any(i in a_map for i in group) or all(i in a_map for i in group),
                    f"only part of a degenerate subspace was saved at sample {index}")
            if all(i in a_map for i in group):
                overlap = subspace_overlap(gram, [a_map[i] for i in group],
                                           [b_map[assignment[i]] for i in group])
                subspaces.update({i: overlap for i in group})
        for i, j in enumerate(assignment):
            ma, mb = am[i], bm[j]
            ah = {h.orders: h for h in ma.harmonics}
            bh = {h.orders: h for h in mb.harmonics}
            require(ah.keys() == bh.keys(), f"harmonic orders differ at sample {index}")
            max_weight_error = 0.0
            for order in sorted(ah):
                ha, hb = ah[order], bh[order]
                require(np.allclose(ha.k_rad_per_m, hb.k_rad_per_m, rtol=1e-12, atol=1e-5),
                        f"harmonic wavevector differs at sample {index}")
                delta = np.abs(np.asarray(ha.weights_xyz) - hb.weights_xyz)
                max_weight_error = max(max_weight_error, float(delta.max()))
                weights.append(dict(sample=index, before_mode=ma.raw_mode_index, after_mode=mb.raw_mode_index,
                                    n1=order[0], n2=order[1], n3=order[2],
                                    kx_rad_um=ha.k_rad_per_m[0] * 1e-6, ky_rad_um=ha.k_rad_per_m[1] * 1e-6,
                                    kz_rad_um=ha.k_rad_per_m[2] * 1e-6,
                                    before_x=ha.weights_xyz[0], before_y=ha.weights_xyz[1], before_z=ha.weights_xyz[2],
                                    after_x=hb.weights_xyz[0], after_y=hb.weights_xyz[1], after_z=hb.weights_xyz[2],
                                    max_abs_error=float(delta.max())))
            overlap = min(1.0, float(abs(gram[a_map[i], b_map[j]]))) if i in a_map else None
            if overlap is not None:
                profile_count += 1
            rows.append(dict(sample=index, qx_rad_um=a.k_rad_per_m[0] * 1e-6,
                             qy_rad_um=a.k_rad_per_m[1] * 1e-6, qz_rad_um=a.k_rad_per_m[2] * 1e-6,
                             before_mode=ma.raw_mode_index, after_mode=mb.raw_mode_index,
                             before_hz=ma.frequency_hz, after_hz=mb.frequency_hz,
                             before_imag_hz=ma.frequency_imag_hz, after_imag_hz=mb.frequency_imag_hz,
                             relative_frequency_error=frequency_error(ma, mb, frequency_floor_hz),
                             max_weight_error=max_weight_error, profile_overlap=overlap,
                             subspace_min_overlap=subspaces.get(i)))
    require(profile_count > 0, "no saved mode profiles to compare; enable mode output for at least one sample")
    return rows, weights


def write_csv(path: Path, rows: list[dict[str, Any]]) -> None:
    with path.open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--before-stage", help="exact stage ID, run directory name or relative path")
    parser.add_argument("--after-stage", help="exact stage ID, run directory name or relative path")
    parser.add_argument("--csv", type=Path, help="write per-mode comparison; harmonic CSV uses the -weights suffix")
    parser.add_argument("--max-relative-frequency-error", type=float, default=1e-3)
    parser.add_argument("--max-weight-error", type=float, default=1e-3)
    parser.add_argument("--min-profile-overlap", type=float, default=0.999)
    parser.add_argument("--frequency-floor-hz", type=float, default=1.0)
    parser.add_argument("--degeneracy-relative-gap", type=float, default=1e-6)
    args = parser.parse_args()
    try:
        require(all(math.isfinite(x) and x >= 0 for x in (
            args.max_relative_frequency_error, args.max_weight_error, args.min_profile_overlap,
            args.frequency_floor_hz, args.degeneracy_relative_gap)) and args.frequency_floor_hz > 0
            and args.min_profile_overlap <= 1, "invalid tolerance")
        before = load_result(args.before, args.before_stage)
        after = load_result(args.after, args.after_stage)
        rows, weights = compare(before, after, frequency_floor_hz=args.frequency_floor_hz,
                                degeneracy_relative_gap=args.degeneracy_relative_gap)
        if args.csv:
            write_csv(args.csv, rows)
            write_csv(args.csv.with_name(args.csv.stem + "-weights" + args.csv.suffix), weights)
        max_frequency = max(r["relative_frequency_error"] for r in rows)
        max_weight = max(r["max_weight_error"] for r in rows)
        overlaps = [r["subspace_min_overlap"] for r in rows if r["subspace_min_overlap"] is not None]
        require(bool(overlaps), "no valid profile subspaces")
        min_overlap = min(overlaps)
        print(f"{len(rows)} modes, {len(weights)} harmonics, {len(overlaps)} saved profiles")
        print(f"max relative frequency error {max_frequency:.9g}, max weight error {max_weight:.9g}, "
              f"min profile overlap {min_overlap:.12g}")
        require(max_frequency <= args.max_relative_frequency_error, "frequency tolerance exceeded")
        require(max_weight <= args.max_weight_error, "harmonic weight tolerance exceeded")
        require(min_overlap >= args.min_profile_overlap, "profile overlap tolerance exceeded")
        return 0
    except (ValueError, KeyError, TypeError, OSError, np.linalg.LinAlgError) as error:
        print(f"Comparison failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
