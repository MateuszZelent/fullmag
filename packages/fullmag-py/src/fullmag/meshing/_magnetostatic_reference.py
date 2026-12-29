"""Direct open-space magnetostatic reference for a coarse tetrahedral mesh.

The source is represented by the distributional magnetic charge
``rho_m = -div(M)`` in each tetrahedron and the one-sided trace ``M . n`` on
each oriented tetrahedron face.  Faces are deliberately kept per element:
their oriented contributions cancel for continuous magnetization and retain
the correct jump on a shared face when the traces differ.

All coordinates are SI.  The returned scalar potential is in A and ``H`` is
in A/m.  At points exactly on a charged face, ``sample`` returns the Cauchy
principal-value field (the mean of the two one-sided limits).
"""

from __future__ import annotations

from dataclasses import dataclass
from itertools import combinations
from typing import Final

import numpy as np
from numpy.typing import ArrayLike, NDArray


_FOUR_PI: Final[float] = 4.0 * np.pi
_DEFAULT_SOURCE_BUDGET: Final[int] = 240_000_000
_DEFAULT_QUADRATURE: Final[int] = 12
_FACE_BLOCK: Final[int] = 32
_PAIR_BLOCK: Final[int] = 12_000


@dataclass(frozen=True)
class _FaceSources:
    vertices_m: NDArray[np.float64]  # (face, 3, 3)
    normals: NDArray[np.float64]  # outward unit normals, (face, 3)
    sigma_Apm: NDArray[np.float64]  # nodal face charge, (face, 3)
    owner_tet: NDArray[np.int64]
    vertex_ids: NDArray[np.int64]
    diameter_m: NDArray[np.float64]


class MagnetostaticReference:
    """Evaluate the free-space ``phi`` and ``H`` of P1 tetrahedral sources.

    ``magnetization_Apm`` may be nodal ``(N, 3)`` data or tetrahedron-local
    ``(M, 4, 3)`` P1 data.  The former is gathered through ``tetrahedra``.
    The integration is direct and bounded by ``source_budget`` work units;
    this is intended for coarse magnetic meshes and fixed probe sets, not as a
    replacement for the production demagnetization operator.

    ``sample(..., quadrature=q)`` selects the Gauss-Legendre order along each
    Duffy fan edge.  Values from 6 to 20 are supported.  Increasing ``q`` is
    useful for close probes and source-refinement checks.
    """

    def __init__(
        self,
        points_m: ArrayLike,
        tetrahedra: ArrayLike,
        magnetization_Apm: ArrayLike,
        *,
        source_budget: int = _DEFAULT_SOURCE_BUDGET,
    ) -> None:
        points = np.asarray(points_m, dtype=np.float64)
        tets_raw = np.asarray(tetrahedra)
        magnetization = np.asarray(magnetization_Apm, dtype=np.float64)

        if points.ndim != 2 or points.shape[1] != 3 or points.shape[0] < 4:
            raise ValueError("points_m must have shape (N, 3), N >= 4")
        if not np.all(np.isfinite(points)):
            raise ValueError("points_m must contain only finite SI coordinates")
        if tets_raw.ndim != 2 or tets_raw.shape[1] != 4 or tets_raw.shape[0] == 0:
            raise ValueError("tetrahedra must have shape (M, 4), M >= 1")
        if not np.issubdtype(tets_raw.dtype, np.integer):
            if not np.all(np.isfinite(tets_raw)) or not np.all(tets_raw == np.floor(tets_raw)):
                raise ValueError("tetrahedra must contain integer point indices")
        tets = np.asarray(tets_raw, dtype=np.int64)
        if np.min(tets) < 0 or np.max(tets) >= points.shape[0]:
            raise ValueError("tetrahedra contain an out-of-range point index")
        if np.any(np.sort(tets, axis=1)[:, 1:] == np.sort(tets, axis=1)[:, :-1]):
            raise ValueError("each tetrahedron must reference four distinct points")
        if not np.all(np.isfinite(magnetization)):
            raise ValueError("magnetization_Apm must contain only finite values")
        if magnetization.shape == (points.shape[0], 3):
            magnetization_local = magnetization[tets]
        elif magnetization.shape == (tets.shape[0], 4, 3):
            magnetization_local = magnetization
        else:
            raise ValueError(
                "magnetization_Apm must have shape (N, 3) or (M, 4, 3)"
            )
        if isinstance(source_budget, bool) or not isinstance(source_budget, (int, np.integer)):
            raise ValueError("source_budget must be a positive integer")
        if source_budget <= 0:
            raise ValueError("source_budget must be a positive integer")

        # Discard unreferenced mesh nodes so a large CAD vertex pool does not
        # travel with the numerical source object.
        used_points = np.unique(tets.ravel())
        remap = np.full(points.shape[0], -1, dtype=np.int64)
        remap[used_points] = np.arange(used_points.size, dtype=np.int64)
        points = points[used_points]
        tets = remap[tets]
        tet_points = points[tets]
        edge_rows = tet_points[:, 1:, :] - tet_points[:, :1, :]
        edge_scale = np.max(np.linalg.norm(edge_rows, axis=2), axis=1)
        determinants = np.linalg.det(edge_rows)
        degenerate = np.abs(determinants) <= (
            64.0 * np.finfo(np.float64).eps * np.maximum(edge_scale, 1.0e-300) ** 3
        )
        if np.any(degenerate):
            bad = int(np.flatnonzero(degenerate)[0])
            raise ValueError(f"tetrahedron {bad} is degenerate or numerically singular")
        volumes = np.abs(determinants) / 6.0

        # grad(M_component) is obtained from D @ grad(M_component) = dM.
        # The trace of this tensor is div(M), constant on each P1 tetrahedron.
        grad_m = np.linalg.solve(
            edge_rows,
            magnetization_local[:, 1:, :] - magnetization_local[:, :1, :],
        ).transpose(0, 2, 1)
        rho = -np.trace(grad_m, axis1=1, axis2=2)

        face_vertices: list[NDArray[np.float64]] = []
        face_normals: list[NDArray[np.float64]] = []
        face_sigma: list[NDArray[np.float64]] = []
        face_owners: list[int] = []
        face_vertex_ids: list[NDArray[np.int64]] = []
        face_keys: list[tuple[int, int, int]] = []
        for tet_index, (tet, xyz, local_m) in enumerate(
            zip(tets, tet_points, magnetization_local, strict=True)
        ):
            for opposite in range(4):
                local_ids = [i for i in range(4) if i != opposite]
                tri_xyz = xyz[local_ids].copy()
                tri_m = local_m[local_ids].copy()
                tri_ids = tet[local_ids].copy()
                cross = np.cross(tri_xyz[1] - tri_xyz[0], tri_xyz[2] - tri_xyz[0])
                if float(np.dot(cross, xyz[opposite] - tri_xyz[0])) > 0.0:
                    tri_xyz[[1, 2]] = tri_xyz[[2, 1]]
                    tri_m[[1, 2]] = tri_m[[2, 1]]
                    tri_ids[[1, 2]] = tri_ids[[2, 1]]
                    cross = -cross
                norm = float(np.linalg.norm(cross))
                if norm <= 0.0:
                    raise ValueError(f"tetrahedron {tet_index} has a degenerate face")
                normal = cross / norm
                face_vertices.append(tri_xyz)
                face_normals.append(normal)
                face_sigma.append(tri_m @ normal)
                face_owners.append(tet_index)
                face_vertex_ids.append(tri_ids)
                face_keys.append(tuple(sorted(int(v) for v in tri_ids)))

        # Suppress only topologically shared pairs whose two volume sources are
        # zero and whose one-sided face charges cancel at all shared vertices.
        # A discontinuous normal trace remains as two oriented source panels.
        by_key: dict[tuple[int, int, int], list[int]] = {}
        for face_index, key in enumerate(face_keys):
            by_key.setdefault(key, []).append(face_index)
        drop: set[int] = set()
        local_div_tolerance = np.empty(tets.shape[0], dtype=np.float64)
        for tet_index, (local_m, scale) in enumerate(zip(magnetization_local, edge_scale, strict=True)):
            local_div_tolerance[tet_index] = (
                128.0 * np.finfo(np.float64).eps
                * max(float(np.max(np.abs(local_m))), 1.0e-300)
                / max(float(scale), 1.0e-300)
            )
        for key, face_indices in by_key.items():
            if len(face_indices) > 2:
                raise ValueError(f"nonmanifold tetrahedral face {key} has {len(face_indices)} owners")
            if len(face_indices) != 2:
                continue
            fa, fb = face_indices
            ta, tb = face_owners[fa], face_owners[fb]
            if abs(rho[ta]) > local_div_tolerance[ta] or abs(rho[tb]) > local_div_tolerance[tb]:
                continue
            sigma_a = dict(zip(face_vertex_ids[fa], face_sigma[fa], strict=True))
            sigma_b = dict(zip(face_vertex_ids[fb], face_sigma[fb], strict=True))
            combined = np.asarray([sigma_a[node] + sigma_b[node] for node in key])
            sigma_scale = max(
                float(np.max(np.abs(face_sigma[fa]))),
                float(np.max(np.abs(face_sigma[fb]))),
                1.0e-300,
            )
            if float(np.max(np.abs(combined))) <= 128.0 * np.finfo(np.float64).eps * sigma_scale:
                drop.update((fa, fb))

        keep = [i for i in range(len(face_owners)) if i not in drop]
        face_array = np.asarray([face_vertices[i] for i in keep], dtype=np.float64)
        face_diameters = np.asarray(
            [
                max(
                    float(np.linalg.norm(face_array[j, 0] - face_array[j, 1])),
                    float(np.linalg.norm(face_array[j, 0] - face_array[j, 2])),
                    float(np.linalg.norm(face_array[j, 1] - face_array[j, 2])),
                )
                for j in range(len(keep))
            ],
            dtype=np.float64,
        )

        self.points_m = points.copy()
        self.tetrahedra = tets.copy()
        self.magnetization_Apm = magnetization_local.copy()
        self.tetrahedron_volumes_m3 = volumes
        self.volume_charge_Apm2 = rho
        self.source_budget = int(source_budget)
        self._faces = _FaceSources(
            vertices_m=face_array,
            normals=np.asarray([face_normals[i] for i in keep], dtype=np.float64),
            sigma_Apm=np.asarray([face_sigma[i] for i in keep], dtype=np.float64),
            owner_tet=np.asarray([face_owners[i] for i in keep], dtype=np.int64),
            vertex_ids=np.asarray([face_vertex_ids[i] for i in keep], dtype=np.int64),
            diameter_m=face_diameters,
        )
        self.face_count = int(self._faces.normals.shape[0])
        # Precompute 7-point degree-5 triangle rule & 1-point far-field centroid quantities
        # once per reference so repeated boundary evaluations never recompute geometry.
        _a = 0.059715871789770
        _b = 0.470142064105115
        _c = 0.797426985353087
        _d = 0.101286507323456
        _bary = np.asarray(
            [
                [1 / 3, 1 / 3, 1 / 3],
                [_a, _b, _b], [_b, _a, _b], [_b, _b, _a],
                [_c, _d, _d], [_d, _c, _d], [_d, _d, _c],
            ],
            dtype=np.float64,
        )
        _w7 = np.asarray(
            [0.225, 0.132394152788506, 0.132394152788506, 0.132394152788506,
             0.125939180544827, 0.125939180544827, 0.125939180544827],
            dtype=np.float64,
        )
        self._face_centers = (
            np.mean(face_array, axis=1)
            if face_array.size
            else np.zeros((0, 3), dtype=np.float64)
        )
        self._face_areas = (
            0.5
            * np.linalg.norm(
                np.cross(face_array[:, 1] - face_array[:, 0], face_array[:, 2] - face_array[:, 0]),
                axis=1,
            )
            if face_array.size
            else np.zeros(0, dtype=np.float64)
        )
        self._far_q_points = (
            np.einsum("qv,fvi->fqi", _bary, face_array)
            if face_array.size
            else np.zeros((0, 7, 3), dtype=np.float64)
        )
        self._far_q_area_w = (
            self._face_areas[:, None] * _w7[None, :]
            if face_array.size
            else np.zeros((0, 7), dtype=np.float64)
        )
        _sigma_q = (
            np.einsum("qv,fv->fq", _bary, self._faces.sigma_Apm)
            if face_array.size
            else np.zeros((0, 7), dtype=np.float64)
        )
        self._far_q_sigma_w = self._far_q_area_w * _sigma_q
        self._far_1pt_sigma_w = (
            self._face_areas * np.mean(self._faces.sigma_Apm, axis=1)
            if face_array.size
            else np.zeros(0, dtype=np.float64)
        )
        self._face_owner_rho = (
            rho[self._faces.owner_tet]
            if face_array.size
            else np.zeros(0, dtype=np.float64)
        )
        self._zero_volume_charge = bool(np.all(self._face_owner_rho == 0.0))

    @staticmethod
    def _gauss_rule(order: int) -> tuple[NDArray[np.float64], NDArray[np.float64]]:
        roots, weights = np.polynomial.legendre.leggauss(order)
        return (roots + 1.0) * 0.5, weights * 0.5

    @staticmethod
    def _radial_integrals(
        h_abs: NDArray[np.float64], a: NDArray[np.float64]
    ) -> tuple[
        NDArray[np.float64],
        NDArray[np.float64],
        NDArray[np.float64],
        NDArray[np.float64],
    ]:
        """Return the s-integrals used by a Duffy fan of the source triangle."""
        h_abs, a = np.broadcast_arrays(h_abs, a)
        a = np.maximum(a, np.finfo(np.float64).tiny ** 0.25)
        h_abs = np.maximum(h_abs, np.finfo(np.float64).tiny ** 0.25)
        radius = np.hypot(h_abs, a)
        p1 = 1.0 / (radius + h_abs)
        ratio = a / h_abs

        p2 = np.empty_like(a)
        q2 = np.empty_like(a)
        q3 = np.empty_like(a)
        zero_h = h_abs <= 8.0 * np.finfo(np.float64).tiny ** 0.25
        small = (ratio < 1.0e-3) & ~zero_h
        normal = ~(small | zero_h)

        # Series avoid cancellation when the probe is far from the source fan.
        x2 = ratio * ratio
        p2[small] = (1.0 / h_abs[small]) * (
            1.0 / 3.0 - x2[small] / 10.0 + 3.0 * x2[small] ** 2 / 56.0
        )
        q2[small] = (1.0 / h_abs[small] ** 3) * (
            1.0 / 3.0 - 3.0 * x2[small] / 10.0 + 15.0 * x2[small] ** 2 / 56.0
        )
        q3[small] = (1.0 / h_abs[small] ** 3) * (
            1.0 / 4.0 - x2[small] / 4.0 + 15.0 * x2[small] ** 2 / 64.0
        )

        safe_ratio = ratio[normal]
        safe_a = a[normal]
        safe_h = h_abs[normal]
        safe_radius = radius[normal]
        asinh = np.arcsinh(safe_ratio)
        p2[normal] = (
            safe_radius / (2.0 * safe_a**2)
            - safe_h**2 * asinh / (2.0 * safe_a**3)
        )
        q2[normal] = (asinh - safe_a / safe_radius) / safe_a**3
        q3[normal] = (
            safe_radius + safe_h**2 / safe_radius - 2.0 * safe_h
        ) / safe_a**4

        # A nonzero face-normal distance is regularized for the principal-value
        # limit at a source face.  This branch is used only when h was replaced
        # by a small, positive geometric epsilon by sample().
        p2[zero_h] = 0.5 / a[zero_h]
        # q2 has a logarithmic radial term.  The angular contributions of the
        # complete signed fan cancel at interior face points; finite epsilon
        # gives the symmetric principal value without dropping a face jump.
        h0 = h_abs[zero_h]
        a0 = a[zero_h]
        r0 = np.hypot(h0, a0)
        asinh0 = np.arcsinh(a0 / h0)
        q2[zero_h] = (asinh0 - a0 / r0) / a0**3
        q3[zero_h] = (r0 + h0**2 / r0 - 2.0 * h0) / a0**4
        return p1, p2, q2, q3

    @staticmethod
    def _validate_quadrature(quadrature: int) -> int:
        if isinstance(quadrature, bool) or not isinstance(quadrature, (int, np.integer)):
            raise ValueError("quadrature must be an integer Gauss-Legendre order")
        order = int(quadrature)
        if not 6 <= order <= 20:
            raise ValueError("quadrature order must be between 6 and 20")
        return order

    @classmethod
    def _integrate_duffy_pairs(
        cls,
        probes: NDArray[np.float64],
        vertices: NDArray[np.float64],
        normals: NDArray[np.float64],
        sigma: NDArray[np.float64],
        order: int,
    ) -> tuple[NDArray[np.float64], NDArray[np.float64], NDArray[np.float64]]:
        """Integrate near panels after analytic radial integration of a Duffy fan."""
        nodes, weights = cls._gauss_rule(order)
        v0, v1, v2 = vertices[:, 0], vertices[:, 1], vertices[:, 2]
        e1, e2 = v1 - v0, v2 - v0
        edge11 = np.einsum("pi,pi->p", e1, e1)
        edge12 = np.einsum("pi,pi->p", e1, e2)
        edge22 = np.einsum("pi,pi->p", e2, e2)
        denominator = edge11 * edge22 - edge12 * edge12
        rel = probes - v0
        h = np.einsum("pi,pi->p", rel, normals)
        projected = probes - h[:, None] * normals
        rel_plane = projected - v0
        d20 = np.einsum("pi,pi->p", rel_plane, e1)
        d21 = np.einsum("pi,pi->p", rel_plane, e2)
        bary1 = (edge22 * d20 - edge12 * d21) / denominator
        bary2 = (edge11 * d21 - edge12 * d20) / denominator
        sigma_p = sigma[:, 0] + bary1 * (sigma[:, 1] - sigma[:, 0]) + bary2 * (sigma[:, 2] - sigma[:, 0])
        diameter = np.maximum(
            np.linalg.norm(e1, axis=1),
            np.maximum(np.linalg.norm(e2, axis=1), np.linalg.norm(v2 - v1, axis=1)),
        )
        coordinate_scale = np.maximum(np.max(np.abs(probes), axis=1), np.max(np.abs(vertices), axis=(1, 2)))
        plane_tolerance = 64.0 * np.finfo(np.float64).eps * np.maximum(coordinate_scale, diameter)
        bary_tolerance = 128.0 * np.finfo(np.float64).eps
        on_face = (
            (np.abs(h) <= plane_tolerance)
            & (bary1 >= -bary_tolerance)
            & (bary2 >= -bary_tolerance)
            & (bary1 + bary2 <= 1.0 + bary_tolerance)
        )
        h_eval = np.where(
            np.abs(h) <= plane_tolerance,
            np.maximum(
                1.0e-8 * diameter,
                64.0 * np.finfo(np.float64).eps * np.maximum(coordinate_scale, diameter),
            ),
            np.abs(h),
        )

        i0 = np.zeros(probes.shape[0], dtype=np.float64)
        phi = np.zeros(probes.shape[0], dtype=np.float64)
        field = np.zeros((probes.shape[0], 3), dtype=np.float64)
        t = nodes[None, :]
        wt = weights[None, :]
        h3 = h_eval[:, None]
        for ia, ib in ((0, 1), (1, 2), (2, 0)):
            va, vb = vertices[:, ia], vertices[:, ib]
            q = (
                (1.0 - t[..., None]) * (va - projected)[:, None, :]
                + t[..., None] * (vb - projected)[:, None, :]
            )
            qnorm = np.linalg.norm(q, axis=-1)
            radius = np.hypot(h3, qnorm)
            p1, p2, q2, q3 = cls._radial_integrals(h3, qnorm)
            jacobian = np.einsum(
                "pi,pi->p", np.cross(va - projected, vb - va), normals
            )[:, None]
            sigma_edge = (1.0 - t) * sigma[:, ia, None] + t * sigma[:, ib, None]
            sigma_slope = sigma_edge - sigma_p[:, None]
            i0 += np.sum(jacobian * p1 * wt, axis=1)
            phi += np.sum(jacobian * (sigma_p[:, None] * p1 + sigma_slope * p2) * wt, axis=1)

            normal1 = np.sign(h[:, None]) / (radius * (radius + h3))
            normal2 = h[:, None] * q2
            normal1 = np.where(on_face[:, None], 0.0, normal1)
            normal2 = np.where(on_face[:, None], 0.0, normal2)
            normal_scalar = sigma_p[:, None] * normal1 + sigma_slope * normal2
            tangent_scalar = sigma_p[:, None] * q2 + sigma_slope * q3
            field_integrand = normal_scalar[:, :, None] * normals[:, None, :] - q * tangent_scalar[:, :, None]
            field += np.sum(jacobian[:, :, None] * field_integrand * wt[:, :, None], axis=1)
        return i0, phi, field

    @staticmethod
    def _integrate_far_pairs(
        probes: NDArray[np.float64],
        vertices: NDArray[np.float64],
        sigma: NDArray[np.float64],
    ) -> tuple[NDArray[np.float64], NDArray[np.float64], NDArray[np.float64]]:
        """Seven-point degree-five triangle rule for well-separated probe panels."""
        a = 0.059715871789770
        b = 0.470142064105115
        c = 0.797426985353087
        d = 0.101286507323456
        barycentric = np.asarray(
            [
                [1 / 3, 1 / 3, 1 / 3],
                [a, b, b], [b, a, b], [b, b, a],
                [c, d, d], [d, c, d], [d, d, c],
            ],
            dtype=np.float64,
        )
        weights = np.asarray(
            [0.225, 0.132394152788506, 0.132394152788506, 0.132394152788506,
             0.125939180544827, 0.125939180544827, 0.125939180544827],
            dtype=np.float64,
        )
        source_points = np.einsum("qv,pvi->pqi", barycentric, vertices)
        displacement = probes[:, None, :] - source_points
        radius = np.linalg.norm(displacement, axis=-1)
        inv_radius = 1.0 / radius
        area = 0.5 * np.linalg.norm(
            np.cross(vertices[:, 1] - vertices[:, 0], vertices[:, 2] - vertices[:, 0]), axis=1
        )
        sigma_q = np.einsum("qv,pv->pq", barycentric, sigma)
        i0 = area * np.sum(weights[None, :] * inv_radius, axis=1)
        phi = area * np.sum(weights[None, :] * sigma_q * inv_radius, axis=1)
        field = area[:, None] * np.sum(
            weights[None, :, None]
            * sigma_q[:, :, None]
            * displacement
            * inv_radius[:, :, None] ** 3,
            axis=1,
        )
        return i0, phi, field

    def estimate_work(self, points_m: ArrayLike, quadrature: int | None = None) -> int:
        """Estimate triangle-rule and edge-rule evaluations for a probe set."""
        probes = np.asarray(points_m, dtype=np.float64)
        if probes.ndim != 2 or probes.shape[1] != 3 or not np.all(np.isfinite(probes)):
            raise ValueError("sample points_m must be a finite (P, 3) array")
        order = self._validate_quadrature(
            _DEFAULT_QUADRATURE if quadrature is None else quadrature
        )
        required = 0
        face = self._faces
        for first in range(0, self.face_count, _FACE_BLOCK):
            last = min(first + _FACE_BLOCK, self.face_count)
            centers = np.mean(face.vertices_m[first:last], axis=1)
            distance = np.linalg.norm(probes[:, None, :] - centers[None, :, :], axis=2)
            far = distance >= 4.0 * face.diameter_m[None, first:last]
            far_count = int(np.count_nonzero(far))
            required += far_count * 7 + (far.size - far_count) * 3 * order
        return int(required)

    def sample(
        self, points_m: ArrayLike, quadrature: int | None = None
    ) -> tuple[NDArray[np.float64], NDArray[np.float64]]:
        """Return ``(phi_A, H_Apm)`` at ``(P, 3)`` SI probe coordinates.

        Well-separated panels use a seven-point degree-five triangle rule;
        near panels use a Duffy fan with analytic radial integration.  The
        estimated number of triangle-rule and edge-rule evaluations is bounded
        by ``source_budget``. Pair batches are limited to 12,000 probe-panel
        pairs (under roughly 128 MiB of temporary arrays at maximum quadrature).
        """
        probes = np.asarray(points_m, dtype=np.float64)
        if probes.ndim != 2 or probes.shape[1] != 3:
            raise ValueError("sample points_m must have shape (P, 3)")
        if probes.shape[0] == 0 or not np.all(np.isfinite(probes)):
            raise ValueError("sample points_m must be nonempty and finite")
        order = self._validate_quadrature(
            _DEFAULT_QUADRATURE if quadrature is None else quadrature
        )
        face = self._faces
        phi = np.zeros(probes.shape[0], dtype=np.float64)
        field = np.zeros((probes.shape[0], 3), dtype=np.float64)
        rho = self.volume_charge_Apm2

        # Count actual near/far work before allocating quadrature tensors.
        required = self.estimate_work(probes, order)
        if required > self.source_budget:
            raise ValueError(
                f"source_budget exceeded: estimated {required:,} triangle/edge evaluations, "
                f"budget {self.source_budget:,}"
            )

        probe_block = 256
        face_block = 128
        for p_start in range(0, probes.shape[0], probe_block):
            p_stop = min(p_start + probe_block, probes.shape[0])
            p_chunk = probes[p_start:p_stop]
            p_len = p_stop - p_start
            phi_chunk = np.zeros(p_len, dtype=np.float64)
            field_chunk = np.zeros((p_len, 3), dtype=np.float64)
            for first in range(0, self.face_count, face_block):
                last = min(first + face_block, self.face_count)
                centers = self._face_centers[first:last]
                diam = face.diameter_m[first:last]
                disp_c = p_chunk[:, None, :] - centers[None, :, :]
                dist2_c = np.einsum("pfi,pfi->pf", disp_c, disp_c)
                dist_c = np.sqrt(dist2_c)
                far_mask = dist_c >= 4.0 * diam[None, :]

                # Fast vectorized 1-point centroid rule for very-far panels when
                # coarse boundary quadrature (order <= 8) is requested and rho == 0.
                if (
                    order <= 8
                    and self._zero_volume_charge
                    and bool(np.all(dist_c >= 8.0 * diam[None, :]))
                ):
                    inv_r = 1.0 / dist_c
                    sw = self._far_1pt_sigma_w[first:last]
                    phi_chunk += inv_r @ sw
                    inv_r3_sw = (inv_r * inv_r * inv_r) * sw[None, :]
                    field_chunk += np.einsum("pf,pfi->pi", inv_r3_sw, disp_c)
                    continue

                if bool(np.all(far_mask)):
                    # All pairs in this block are well-separated: use precomputed 7-pt rule directly.
                    q_pts = self._far_q_points[first:last].reshape(-1, 3)
                    q_sw = self._far_q_sigma_w[first:last].reshape(-1)
                    d_q = p_chunk[:, None, :] - q_pts[None, :, :]
                    inv_r = 1.0 / np.sqrt(np.einsum("pqi,pqi->pq", d_q, d_q))
                    phi_chunk += inv_r @ q_sw
                    field_chunk += np.einsum(
                        "pq,pqi->pi", (inv_r * inv_r * inv_r) * q_sw[None, :], d_q
                    )
                    if not self._zero_volume_charge:
                        q_aw = self._far_q_area_w[first:last]
                        i0_pf = np.einsum(
                            "pfq,fq->pf",
                            inv_r.reshape(p_len, last - first, 7),
                            q_aw,
                        )
                        h_pf = np.einsum(
                            "pfi,fi->pf",
                            p_chunk[:, None, :] - face.vertices_m[first:last, 0][None, :, :],
                            face.normals[first:last],
                        )
                        f_rho = self._face_owner_rho[first:last]
                        phi_chunk += np.sum(0.5 * f_rho[None, :] * (-h_pf) * i0_pf, axis=1)
                        field_chunk += np.einsum(
                            "pf,fi->pi",
                            f_rho[None, :] * i0_pf,
                            face.normals[first:last],
                        )
                    continue

                for mask, far_rule in ((far_mask, True), (~far_mask, False)):
                    probe_indices, local_faces = np.nonzero(mask)
                    for start in range(0, probe_indices.size, _PAIR_BLOCK):
                        stop = min(start + _PAIR_BLOCK, probe_indices.size)
                        pids = probe_indices[start:stop]
                        fids = first + local_faces[start:stop]
                        pair_points = p_chunk[pids]
                        pair_vertices = face.vertices_m[fids]
                        pair_normals = face.normals[fids]
                        pair_sigma = face.sigma_Apm[fids]
                        owners = face.owner_tet[fids]
                        if far_rule:
                            i0, phi_surface, field_surface = self._integrate_far_pairs(
                                pair_points, pair_vertices, pair_sigma
                            )
                        else:
                            i0, phi_surface, field_surface = self._integrate_duffy_pairs(
                                pair_points, pair_vertices, pair_normals, pair_sigma, order
                            )
                        h = np.einsum(
                            "pi,pi->p", pair_points - pair_vertices[:, 0], pair_normals
                        )
                        owner_rho = rho[owners]
                        pair_phi = phi_surface + 0.5 * owner_rho * (-h) * i0
                        pair_field = field_surface + owner_rho[:, None] * pair_normals * i0[:, None]
                        phi_chunk += np.bincount(pids, weights=pair_phi, minlength=p_len)
                        for axis in range(3):
                            field_chunk[:, axis] += np.bincount(
                                pids, weights=pair_field[:, axis], minlength=p_len
                            )
            phi[p_start:p_stop] = phi_chunk
            field[p_start:p_stop] = field_chunk

        return phi / _FOUR_PI, field / _FOUR_PI


__all__ = ["MagnetostaticReference"]
