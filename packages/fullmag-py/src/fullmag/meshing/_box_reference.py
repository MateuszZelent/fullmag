"""Analytic free-space potential of an axis-aligned, uniformly magnetized Box."""

import numpy as np


class UniformBoxReference:
    """Integrate the six charged rectangles independently of the FEM mesh."""

    def __init__(self, lower_m, upper_m, magnetization_Apm):
        self.points_m = np.array([lower_m, upper_m], dtype=np.float64)
        self.magnetization_Apm = np.asarray(magnetization_Apm, dtype=np.float64)
        spans = self.points_m[1] - self.points_m[0]
        if (spans.shape != (3,) or not np.all(np.isfinite(self.points_m))
                or np.any(spans <= 0.) or self.magnetization_Apm.shape != (3,)
                or not np.all(np.isfinite(self.magnetization_Apm))):
            raise ValueError("uniform box reference requires finite three-dimensional bounds and magnetization")
        self._scale = float(spans.max())
        self.face_count = 2 * int(np.count_nonzero(self.magnetization_Apm))

    def potential(self, points_m):
        """Potential remains finite on the rectangle edges and corners."""
        return self._evaluate(points_m, field_requested=False)[0]

    def sample(self, points_m, quadrature=None):
        """Return scalar potential in A and vector field in A/m."""
        return self._evaluate(points_m, field_requested=True)

    def _evaluate(self, points_m, *, field_requested):
        points = np.asarray(points_m, dtype=np.float64)
        if points.ndim != 2 or points.shape[1] != 3 or not np.all(np.isfinite(points)):
            raise ValueError("uniform box reference requires finite (N, 3) probe points")

        offsets = (self.points_m[:, None, :] - points[None, :, :]) / self._scale
        potential = np.zeros(len(points))
        field = np.zeros_like(points)
        for normal, magnetization in enumerate(self.magnetization_Apm):
            if magnetization == 0.:
                continue
            axis_u, axis_v = (axis for axis in range(3) if axis != normal)
            u = offsets[:, :, axis_u]
            v = offsets[:, :, axis_v]
            for side, sign in enumerate((-1., 1.)):
                d = -offsets[side, :, normal]
                distance = np.abs(d)
                if field_requested:
                    on_edge = (
                        (np.any(u == 0., axis=0) & (v[0] <= 0.) & (v[1] >= 0.))
                        | (np.any(v == 0., axis=0) & (u[0] <= 0.) & (u[1] >= 0.))
                    )
                    if np.any((d == 0.) & on_edge):
                        raise ValueError("the magnetic field of a charged Box edge is singular")
                weight = sign * magnetization / (4. * np.pi)
                for i, j in ((0, 0), (0, 1), (1, 0), (1, 1)):
                    x, y = u[i], v[j]
                    # At a corner of the integration rectangle, x*asinh(y/|x|)
                    # has a continuous zero limit. Scale the geometry above so a
                    # finite cutoff can evaluate that product on the face too.
                    a = np.arcsinh(y / np.maximum(np.hypot(x, d), 1e-150))
                    b = np.arcsinh(x / np.maximum(np.hypot(y, d), 1e-150))
                    r = np.hypot(np.hypot(x, y), d)
                    angle = np.arctan2(x * y, distance * r)
                    coefficient = weight if i == j else -weight
                    potential += coefficient * (x * a + y * b - distance * angle)
                    if field_requested:
                        field[:, axis_u] += coefficient * a
                        field[:, axis_v] += coefficient * b
                        field[:, normal] += coefficient * np.sign(d) * angle
        return potential * self._scale, field
