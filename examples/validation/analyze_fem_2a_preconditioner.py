"""Independent CPU study of a matrix-free Newton product on a saved GPU or CPU 2A P1 orbit.

This conditioning experiment takes the uniform Larmor orbit as given.
Dense LU factors cover the spatial and harmonic blocks of the test preconditioner.
"""

from __future__ import annotations

import argparse
import json
from inspect import signature
from pathlib import Path

import numpy as np
from scipy.linalg import lu_factor, lu_solve
from scipy.sparse import csr_matrix
from scipy.sparse.linalg import LinearOperator, gmres

if __package__:
    from .check_fem_2a_larmor import (
        MU0_T_M_PER_A,
        _artifact_paths,
        _mesh_operators,
        _physical_orbit_check,
        _read_phase_fields,
        _require,
    )
else:
    from check_fem_2a_larmor import (
        MU0_T_M_PER_A,
        _artifact_paths,
        _mesh_operators,
        _physical_orbit_check,
        _read_phase_fields,
        _require,
    )


def _rotate(values: np.ndarray) -> np.ndarray:
    return np.stack((-values[..., 1], values[..., 0]), axis=-1)


def _chart(q: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    radius2 = np.sum(q * q, axis=-1)
    s = np.sqrt(1 - 0.25 * radius2)
    m = np.concatenate((s[:, None] * q, (1 - 0.5 * radius2)[:, None]), axis=1)
    jacobian = np.broadcast_to(np.eye(3, 2), (len(q), 3, 2)).copy()
    jacobian *= s[:, None, None]
    jacobian[:, :2, :] -= q[:, :, None] * q[:, None, :] / (4 * s[:, None, None])
    jacobian[:, 2, :] = -q
    return m, jacobian


class UniformTangent:
    def __init__(
        self, m0: np.ndarray, masses: np.ndarray, exchange: np.ndarray, k: int
    ):
        _require(k >= 1, "conditioning probe requires at least one harmonic")
        # Normalize time to the solved frequency. All tangent coefficients
        # are real and ordered as constant, cos(1), sin(1), ..., cos(K), sin(K).
        self.k, self.width = k, len(masses) * 2
        self.n = (2 * k + 1) * self.width + 2
        self.exchange = csr_matrix(exchange)
        self.weights = masses / np.sum(masses)
        angle = np.arctan2(m0[1], m0[0])
        radius = np.sqrt(2 * (1 - m0[2]))
        self.radius = radius
        self.theta = np.arange(max(64, 8 * k + 1)) * 2 * np.pi / max(64, 8 * k + 1)
        self.q = radius * np.stack(
            (np.cos(self.theta + angle), np.sin(self.theta + angle)), axis=-1
        )
        self.rate = _rotate(self.q)
        _, self.jac = _chart(self.q)
        basis, derivative = [np.ones_like(self.theta)], [np.zeros_like(self.theta)]
        for h in range(1, k + 1):
            c, s = (
                np.sqrt(2) * np.cos(h * self.theta),
                np.sqrt(2) * np.sin(h * self.theta),
            )
            basis.extend((c, s))
            derivative.extend((-h * s, h * c))
        self.basis = np.stack(basis, axis=1)
        self.derivative = np.stack(derivative, axis=1)
        self.project = self.basis.T / len(self.theta)
        # Border columns and rows are exact. Only harmonic 1 participates.
        p, a = self.project[1:3] @ self.rate, self.project[1:3] @ self.q
        self.columns = np.stack((-a, p), axis=-1) / radius
        self.columns = np.repeat(self.columns[:, None], len(masses), axis=1).reshape(
            -1, 2
        )
        self.rows = np.stack((p, 2 * a), axis=0) / radius**2
        self.rows = (
            self.rows[:, :, None, :] * self.weights[None, None, :, None]
        ).reshape(2, -1)

    def _apply_exchange(self, field: np.ndarray) -> np.ndarray:
        # Apply the spatial operator to independent phase/component columns.
        nodes = len(self.weights)
        columns = field.transpose(1, 0, 2).reshape(nodes, -1)
        result = self.exchange @ (columns - columns[:1])
        return result.reshape(nodes, -1, 3).transpose(1, 0, 2)

    def _project(self, residual: np.ndarray, direction: np.ndarray) -> np.ndarray:
        projected = (
            self.project @ residual.reshape(len(self.theta), -1)
        ).ravel() / self.radius
        h1 = slice(self.width, 3 * self.width)
        projected[h1] += self.columns @ direction[-2:]
        return np.concatenate((projected, self.rows @ direction[h1]))

    def apply(self, direction: np.ndarray) -> np.ndarray:
        coefficients = direction[:-2].reshape(-1, self.width)
        delta = (self.basis @ coefficients).reshape(len(self.theta), -1, 2)
        rate = (self.derivative @ coefficients).reshape(delta.shape)
        # The base exchange field vanishes only on this uniform orbit.
        delta_m = delta @ self.jac.transpose(0, 2, 1)
        exchange = self._apply_exchange(delta_m)
        return self._project(delta + _rotate(rate) + exchange @ self.jac, direction)

    def _sampled_residual(self, step: np.ndarray) -> np.ndarray:
        coefficients = step[:-2].reshape(-1, self.width)
        q = self.q[:, None] + (self.basis @ coefficients).reshape(
            len(self.theta), -1, 2
        )
        rate = self.rate[:, None] + (self.derivative @ coefficients).reshape(q.shape)
        m, jac = _chart(q.reshape(-1, 2))
        field = self._apply_exchange(m.reshape(len(q), -1, 3)).reshape(-1, 3)
        field[:, 2] -= 1
        nonlinear = np.einsum("ni,nij->nj", field, jac).reshape(q.shape)
        r = (1 + step[-2]) * _rotate(rate) + step[-1] * rate + nonlinear
        phi = np.mean(
            np.sum((q - self.q[:, None]) * self.rate[:, None], axis=-1) @ self.weights
        )
        area = np.mean(np.sum(_rotate(q) * rate, axis=-1) @ self.weights)
        projected = (self.project @ r.reshape(len(q), -1)).ravel() / self.radius
        return np.concatenate(
            (projected, [phi / self.radius**2, area / self.radius**2 - 1])
        )

    def derivative_error(self, direction: np.ndarray) -> float:
        h = 2.0e-6 / np.linalg.norm(direction)
        finite = (
            self._sampled_residual(h * direction)
            - self._sampled_residual(-h * direction)
        ) / (2 * h)
        analytic = self.apply(direction)
        return float(np.linalg.norm(analytic - finite) / np.linalg.norm(analytic))

    def preconditioner(self, *, diagonal: bool) -> LinearOperator:
        metric = np.mean(self.jac.transpose(0, 2, 1) @ self.jac, axis=0)
        stiffness = self.exchange.toarray()
        if diagonal:
            stiffness = np.diag(stiffness.diagonal())
        frozen = np.eye(self.width) + np.kron(stiffness, metric)
        spin = np.kron(np.eye(len(self.weights)), np.array([[0.0, -1.0], [1.0, 0.0]]))
        factors = [lu_factor(frozen / self.radius)]
        for h in range(1, self.k + 1):
            block = np.block([[frozen, h * spin], [-h * spin, frozen]]) / self.radius
            if h == 1:
                block = np.block([[block, self.columns], [self.rows, np.zeros((2, 2))]])
            factors.append(lu_factor(block))

        def solve(rhs: np.ndarray) -> np.ndarray:
            result = np.empty_like(rhs)
            result[: self.width] = lu_solve(factors[0], rhs[: self.width])
            for h in range(1, self.k + 1):
                band = slice((2 * h - 1) * self.width, (2 * h + 1) * self.width)
                if h == 1:
                    corrected = lu_solve(
                        factors[h], np.concatenate((rhs[band], rhs[-2:]))
                    )
                    result[band], result[-2:] = corrected[:-2], corrected[-2:]
                else:
                    result[band] = lu_solve(factors[h], rhs[band])
            return result

        return LinearOperator((self.n, self.n), matvec=solve, dtype=float)

    def probe(self, seed: int) -> dict:
        rng = np.random.default_rng(seed)
        error = self.derivative_error(rng.standard_normal(self.n))
        _require(
            error < 1.0e-7,
            "matrix-free 2A action disagrees with a full nonlinear difference",
        )
        operator = LinearOperator((self.n, self.n), matvec=self.apply, dtype=float)
        # A nonuniform RHS excites spatial and temporal directions which an
        # inexact but perfectly uniform Larmor seed would leave untested.
        rhs = rng.standard_normal(self.n)
        results = {}
        for name, pre in (
            ("none", None),
            ("diagonal_exchange", self.preconditioner(diagonal=True)),
            ("frozen_metric", self.preconditioner(diagonal=False)),
        ):
            history = []
            tolerance = "rtol" if "rtol" in signature(gmres).parameters else "tol"
            solution, info = gmres(
                operator,
                rhs,
                M=pre,
                restart=32,
                maxiter=5,
                atol=0,
                callback_type="pr_norm",
                callback=history.append,
                **{tolerance: 1.0e-9},
            )
            residual = float(
                np.linalg.norm(self.apply(solution) - rhs) / np.linalg.norm(rhs)
            )
            results[name] = dict(
                iterations=len(history), status=int(info), true_residual=residual
            )
        return dict(
            harmonics=self.k, dimension=self.n, directional_error=error, gmres=results
        )


def analyze(root: Path, harmonics: tuple[int, ...] = (1, 3, 9)) -> dict:
    stage, descriptor, _, metadata = _artifact_paths(root)
    plan = json.loads(descriptor.read_bytes())
    active, masses, _, stiffness = _mesh_operators(plan)
    provenance = json.loads(stage.read_bytes())["provenance"]
    _physical_orbit_check(provenance, plan, stage.parent / "fields/m")
    fields, _ = _read_phase_fields(
        stage.parent / "fields/m", provenance["output_phase_count"], len(masses)
    )
    m = fields[:, active]
    _require(
        np.max(np.abs(m - m[:, :1])) < 1e-8
        and np.max(np.abs(m[..., 2] - m[0, 0, 2])) < 1e-8,
        "conditioning study requires a spatially uniform cone",
    )
    material = plan["material"]
    exchange = (
        (
            2
            * material["exchange_stiffness"]
            / (MU0_T_M_PER_A * material["saturation_magnetisation"])
            / plan["external_field"][2]
        )
        * stiffness
        / masses[active, None]
    )
    cases = [
        UniformTangent(m[0, 0], masses[active], exchange, k).probe(785)
        for k in harmonics
    ]
    return dict(
        method="CPU independent matrix-free 2A tangent",
        run_id=metadata["run_id"],
        relative_tolerance=1e-9,
        restart=32,
        max_restarts=5,
        seed=785,
        cases=cases,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    print(json.dumps(analyze(parser.parse_args().run), allow_nan=False, indent=2))
