"""Fixed GMRES policy for independent HBM conditioning experiments."""

from inspect import signature

import numpy as np
from scipy.sparse.linalg import LinearOperator, gmres


def solve_probe(operator: LinearOperator, rhs: np.ndarray, preconditioners) -> dict:
    """Compare the same right hand side and report the unpreconditioned defect."""
    results = {}
    tolerance = "rtol" if "rtol" in signature(gmres).parameters else "tol"
    for name, pre in preconditioners:
        history = []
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
        residual = float(np.linalg.norm(operator @ solution - rhs) / np.linalg.norm(rhs))
        results[name] = dict(iterations=len(history), status=int(info), true_residual=residual)
    return results
