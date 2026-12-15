from __future__ import annotations

from dataclasses import dataclass, field
import math
from typing import TYPE_CHECKING, Any, Literal, Mapping, Sequence, TypeAlias

if TYPE_CHECKING:
    from fullmag.model.structure import Material

from fullmag._validation import (
    as_vector3,
    require_finite,
    require_non_empty,
    require_non_negative,
    require_positive,
)
from fullmag.model.absorbing_boundary import AbsorbingGeometry, SpatialAbsorbingLayer
from fullmag.model.spin_torque import (
    ConstantEnvelope,
    PiecewiseLinearEnvelope,
    PulseEnvelope,
    SincEnvelope,
    SinusoidalEnvelope,
    TabulatedEnvelope,
    TimeEnvelope,
    TimeEnvelopePoint,
)


SO3_TOLERANCE = 1.0e-12
VOIGT21_DIAGONAL_INDICES: tuple[int, ...] = (0, 6, 11, 15, 18, 20)
EPSILON_0_F_PER_M: float = 8.8541878128e-12  # CODATA 2018 vacuum permittivity [F/m]

ElasticSymmetry: TypeAlias = Literal[
    "isotropic",
    "cubic",
    "hexagonal",
    "trigonal_3m",
    "tetragonal_4mmm",
    "orthorhombic",
    "anisotropic",
]

MagnetoelasticKind: TypeAlias = Literal["cubic", "isotropic", "hexagonal"]
AnisotropyReference: TypeAlias = Literal["stress_free", "clamped"]
ElasticKinematics: TypeAlias = Literal["small_strain", "green_lagrange"]
FiniteStrainConstitutiveModel: TypeAlias = Literal["saint_venant_kirchhoff", "neo_hookean"]

_KINEMATICS_ALIASES: dict[str, ElasticKinematics] = {
    "small_strain": "small_strain",
    "green_lagrange": "green_lagrange",
}

_CONSTITUTIVE_MODEL_ALIASES: dict[str, FiniteStrainConstitutiveModel] = {
    "saint_venant_kirchhoff": "saint_venant_kirchhoff",
    "svk": "saint_venant_kirchhoff",
    "neo_hookean": "neo_hookean",
}


def _normalize_elastic_kinematics(value: object) -> ElasticKinematics:
    raw = str(value).strip().lower()
    canonical = _KINEMATICS_ALIASES.get(raw)
    if canonical is None:
        raise ValueError(
            f"kinematics must be 'small_strain' or 'green_lagrange', got {value!r}"
        )
    return canonical


def _normalize_constitutive_model(value: object) -> FiniteStrainConstitutiveModel:
    raw = str(value).strip().lower()
    canonical = _CONSTITUTIVE_MODEL_ALIASES.get(raw)
    if canonical is None:
        raise ValueError(
            f"constitutive_model must be 'saint_venant_kirchhoff' or 'neo_hookean', got {value!r}"
        )
    return canonical


def _require_finite_scalar(value: object, name: str) -> float:
    if isinstance(value, bool):
        raise TypeError(f"{name} must be a real number, got bool")
    return require_finite(value, name)


def _require_positive_scalar(value: object, name: str) -> float:
    if isinstance(value, bool):
        raise TypeError(f"{name} must be a positive real number, got bool")
    return require_positive(value, name)


def _require_non_negative_scalar(value: object, name: str) -> float:
    if isinstance(value, bool):
        raise TypeError(f"{name} must be a non-negative real number, got bool")
    return require_non_negative(value, name)


def _ir_bool(raw: Mapping[str, object], key: str, default: bool, context: str) -> bool:
    if key not in raw:
        return default
    value = raw[key]
    if type(value) is not bool:
        raise ValueError(f"{context}.{key} must be a boolean")
    return value


def _upper21_from_matrix6(matrix: Sequence[Sequence[float]]) -> tuple[float, ...]:
    values: list[float] = []
    for row in range(6):
        for col in range(row, 6):
            values.append(float(matrix[row][col]))
    return tuple(values)


def _matrix6_from_upper21(upper_21: Sequence[float], field_name: str) -> list[list[float]]:
    if isinstance(upper_21, (str, bytes)) or len(upper_21) != 21:
        raise ValueError(f"{field_name} must contain exactly 21 upper-triangular Voigt entries")
    entries = [_require_finite_scalar(v, f"{field_name}[{idx}]") for idx, v in enumerate(upper_21)]
    mat = [[0.0] * 6 for _ in range(6)]
    idx = 0
    for row in range(6):
        for col in range(row, 6):
            val = entries[idx]
            mat[row][col] = val
            mat[col][row] = val
            idx += 1
    return mat


_BORN_SUMMARY_BY_SYMMETRY: dict[str, str] = {
    "cubic": " (requires C11 - C12 > 0, C11 + 2*C12 > 0, C44 > 0)",
    "hexagonal": " (requires C11 > |C12|, (C11+C12)*C33 > 2*C13^2, C33 > 0, C44 > 0)",
    "trigonal_3m": " (requires C11 > |C12|, (C11+C12)*C33 > 2*C13^2, C33 > 0, C44 > 0, (C11-C12)*C44 > 2*C14^2)",
    "tetragonal_4mmm": " (requires C11 > |C12|, (C11+C12)*C33 > 2*C13^2, C33 > 0, C44 > 0, C66 > 0)",
}


def _validate_voigt6x6_spd(
    matrix: Sequence[Sequence[float]],
    context: str,
    *,
    symmetry: str | None = None,
) -> None:
    """Verify strict positive definiteness (Born stability) via 6x6 Cholesky."""
    hint = _BORN_SUMMARY_BY_SYMMETRY.get(symmetry or "", "")
    for i in range(6):
        for j in range(6):
            if not math.isfinite(matrix[i][j]):
                raise ValueError(
                    f"{context}: non-finite stiffness entry at ({i + 1}, {j + 1})"
                )
        if matrix[i][i] <= 0.0:
            raise ValueError(
                f"{context}: stiffness matrix violates Born stability "
                f"(Born SPD: non-positive diagonal C[{i + 1},{i + 1}]={matrix[i][i]!r}){hint}"
            )
    lower = [[0.0] * 6 for _ in range(6)]
    for i in range(6):
        for j in range(i + 1):
            total = float(matrix[i][j])
            for k in range(j):
                total -= lower[i][k] * lower[j][k]
            if i == j:
                if not math.isfinite(total) or total <= 0.0:
                    raise ValueError(
                        f"{context}: 6x6 Voigt stiffness matrix is not strictly positive definite "
                        f"(Born stability / Born SPD violated at pivot {i + 1}, pivot={total!r}){hint}"
                    )
                lower[i][j] = math.sqrt(total)
            else:
                lower[i][j] = total / lower[j][j]


def _sym_min_eigenvalue_6x6(matrix: Sequence[Sequence[float]]) -> float:
    """Compute the exact minimum eigenvalue of a symmetric 6x6 matrix via cyclic Jacobi."""
    a = [[float(matrix[i][j]) for j in range(6)] for i in range(6)]
    frob = math.sqrt(sum(a[i][j] * a[i][j] for i in range(6) for j in range(6)))
    if frob == 0.0:
        return 0.0
    eps = 1.0e-15 * frob
    for _ in range(100):
        max_off = 0.0
        for p in range(6):
            for q in range(p + 1, 6):
                apq = a[p][q]
                abs_apq = abs(apq)
                if abs_apq > max_off:
                    max_off = abs_apq
                if abs_apq <= eps:
                    continue
                tau = (a[q][q] - a[p][p]) / (2.0 * apq)
                if tau >= 0.0:
                    t = 1.0 / (tau + math.hypot(1.0, tau))
                else:
                    t = -1.0 / (-tau + math.hypot(1.0, tau))
                c = 1.0 / math.hypot(1.0, t)
                s = t * c
                a[p][p] -= t * apq
                a[q][q] += t * apq
                a[p][q] = 0.0
                a[q][p] = 0.0
                for k in range(6):
                    if k == p or k == q:
                        continue
                    akp = a[k][p]
                    akq = a[k][q]
                    vkp = c * akp - s * akq
                    vkq = s * akp + c * akq
                    a[k][p] = vkp
                    a[p][k] = vkp
                    a[k][q] = vkq
                    a[q][k] = vkq
        if max_off <= eps:
            break
    return min(a[i][i] for i in range(6))


def _validate_voigt21_psd(entries: Sequence[float], field_name: str) -> tuple[float, ...]:
    if isinstance(entries, (str, bytes)) or len(entries) != 21:
        raise ValueError(f"{field_name} must contain exactly 21 upper-triangular Voigt entries")
    resolved = tuple(_require_finite_scalar(v, f"{field_name}[{idx}]") for idx, v in enumerate(entries))
    for diag_idx in VOIGT21_DIAGONAL_INDICES:
        if resolved[diag_idx] < 0.0:
            raise ValueError(f"{field_name} diagonal entry at index {diag_idx} must be >= 0")
    scale = max(abs(value) for value in resolved)
    if scale == 0.0:
        return resolved
    normalized = tuple(value / scale for value in resolved)
    mat = _matrix6_from_upper21(normalized, field_name)
    frob = math.sqrt(sum(value * value for row in mat for value in row))
    min_eig = _sym_min_eigenvalue_6x6(mat)
    if min_eig < -1e-12 * frob:
        raise ValueError(
            f"{field_name}: 6x6 Voigt viscosity tensor is not positive semi-definite "
            f"(lambda_min / Frobenius norm = {min_eig / frob:.6e})"
        )
    return resolved


def _time_envelope_to_ir(envelope: TimeEnvelope | Mapping[str, object]) -> dict[str, object]:
    if isinstance(
        envelope,
        (
            ConstantEnvelope,
            SinusoidalEnvelope,
            PulseEnvelope,
            PiecewiseLinearEnvelope,
            SincEnvelope,
            TabulatedEnvelope,
        ),
    ):
        return envelope.to_ir()
    if isinstance(envelope, Mapping):
        return time_envelope_from_ir(envelope).to_ir()
    raise TypeError(
        "envelope must be a canonical TimeEnvelope (ConstantEnvelope, SinusoidalEnvelope, "
        "PulseEnvelope, PiecewiseLinearEnvelope, SincEnvelope, or TabulatedEnvelope)"
    )


def time_envelope_from_ir(raw: Mapping[str, object]) -> TimeEnvelope:
    if not isinstance(raw, Mapping):
        raise ValueError("time envelope payload must be a mapping")
    kind = str(raw.get("kind") or "").strip().lower()
    if kind == "constant":
        return ConstantEnvelope(value=float(raw["value"]))  # type: ignore[arg-type]
    if kind == "sinusoidal":
        return SinusoidalEnvelope(
            amplitude=float(raw["amplitude"]),  # type: ignore[arg-type]
            frequency_hz=float(raw["frequency_hz"]),  # type: ignore[arg-type]
            phase_rad=float(raw.get("phase_rad", 0.0)),  # type: ignore[arg-type]
            offset=float(raw.get("offset", 0.0)),  # type: ignore[arg-type]
        )
    if kind == "pulse":
        return PulseEnvelope(
            amplitude=float(raw["amplitude"]),  # type: ignore[arg-type]
            t_on_s=float(raw["t_on_s"]),  # type: ignore[arg-type]
            t_off_s=float(raw["t_off_s"]),  # type: ignore[arg-type]
        )
    if kind == "piecewise_linear":
        raw_points = raw.get("points")
        if not isinstance(raw_points, Sequence):
            raise ValueError("piecewise_linear envelope requires a list of points")
        return PiecewiseLinearEnvelope(
            tuple(
                TimeEnvelopePoint(time_s=float(pt["time_s"]), value=float(pt["value"]))
                for pt in raw_points
            )
        )
    if kind == "sinc":
        return SincEnvelope(
            amplitude=float(raw["amplitude"]),  # type: ignore[arg-type]
            center_s=float(raw.get("center_s", 0.0)),  # type: ignore[arg-type]
            bandwidth_hz=float(raw["bandwidth_hz"]),  # type: ignore[arg-type]
            offset=float(raw.get("offset", 0.0)),  # type: ignore[arg-type]
        )
    if kind == "tabulated":
        bw = raw.get("bandwidth_hz")
        return TabulatedEnvelope(
            artifact_ref=str(raw["artifact_ref"]),
            interpolation=str(raw.get("interpolation", "linear")),
            extrapolation=str(raw.get("extrapolation", "error")),
            bandwidth_hz=float(bw) if bw is not None else None,  # type: ignore[arg-type]
        )
    raise ValueError(f"unsupported time envelope kind {kind!r}")


# ── Crystal orientation SO(3) ─────────────────────────────


@dataclass(frozen=True, slots=True)
class CrystalOrientation:
    """Proper rotation ``R in SO(3)`` mapping crystal coordinates to lab coordinates.

    Columns of ``R`` are crystal basis vectors ``[c1, c2, c3]`` expressed in the
    laboratory frame; equivalently, rows of ``R`` are the laboratory unit axes
    ``(x_lab, y_lab, z_lab)`` expressed in the crystal frame, so
    ``v_lab = R @ v_crystal`` with ``R^T R = I`` and ``det(R) = +1``.
    """

    matrix: tuple[
        tuple[float, float, float],
        tuple[float, float, float],
        tuple[float, float, float],
    ]
    miller_x: tuple[int, int, int] | None = None
    miller_z: tuple[int, int, int] | None = None

    def __post_init__(self) -> None:
        if len(self.matrix) != 3 or any(len(row) != 3 for row in self.matrix):
            raise ValueError("CrystalOrientation.matrix must be a 3x3 matrix")
        rows = tuple(
            tuple(_require_finite_scalar(val, f"matrix[{r}][{c}]") for c, val in enumerate(row))
            for r, row in enumerate(self.matrix)
        )
        # Verify R^T R = I within SO3_TOLERANCE
        for i in range(3):
            for j in range(3):
                dot = rows[0][i] * rows[0][j] + rows[1][i] * rows[1][j] + rows[2][i] * rows[2][j]
                expected = 1.0 if i == j else 0.0
                if abs(dot - expected) > SO3_TOLERANCE:
                    raise ValueError(
                        f"CrystalOrientation matrix must be orthonormal within {SO3_TOLERANCE:e} "
                        f"(got (R^T R)[{i},{j}]={dot!r})"
                    )
        det = (
            rows[0][0] * (rows[1][1] * rows[2][2] - rows[1][2] * rows[2][1])
            - rows[0][1] * (rows[1][0] * rows[2][2] - rows[1][2] * rows[2][0])
            + rows[0][2] * (rows[1][0] * rows[2][1] - rows[1][1] * rows[2][0])
        )
        if abs(det - 1.0) > SO3_TOLERANCE:
            raise ValueError(
                f"CrystalOrientation matrix must have det(R) == +1 within {SO3_TOLERANCE:e} "
                f"(got det(R)={det!r})"
            )
        object.__setattr__(self, "matrix", rows)

    @classmethod
    def miller(
        cls,
        *,
        x: tuple[int, int, int],
        z: tuple[int, int, int],
    ) -> CrystalOrientation:
        """Construct a right-handed SO(3) crystal orientation from orthogonal Miller indices."""
        vx = as_vector3(x, "x")
        vz = as_vector3(z, "z")
        nx = math.hypot(*vx)
        nz = math.hypot(*vz)
        if nx <= 1.0e-15:
            raise ValueError("CrystalOrientation.miller: x must be non-zero")
        if nz <= 1.0e-15:
            raise ValueError("CrystalOrientation.miller: z must be non-zero")
        xh = (vx[0] / nx, vx[1] / nx, vx[2] / nx)
        zh = (vz[0] / nz, vz[1] / nz, vz[2] / nz)
        dot_xz = xh[0] * zh[0] + xh[1] * zh[1] + xh[2] * zh[2]
        if abs(dot_xz) > 1.0e-12:
            raise ValueError(
                f"CrystalOrientation.miller requires orthogonal x and z directions (dot={dot_xz:.3e})"
            )
        # Right-handed triad: y_hat = z_hat x x_hat => x_hat x y_hat = z_hat, det(R) = +1
        yr = (
            zh[1] * xh[2] - zh[2] * xh[1],
            zh[2] * xh[0] - zh[0] * xh[2],
            zh[0] * xh[1] - zh[1] * xh[0],
        )
        ny = math.hypot(*yr)
        if ny <= 1.0e-15:
            raise ValueError("CrystalOrientation.miller: x and z must not be collinear")
        yh = (yr[0] / ny, yr[1] / ny, yr[2] / ny)
        # Re-orthogonalize x_hat = y_hat x z_hat to guarantee |det(R) - 1| <= 1e-15
        xr = (
            yh[1] * zh[2] - yh[2] * zh[1],
            yh[2] * zh[0] - yh[0] * zh[2],
            yh[0] * zh[1] - yh[1] * zh[0],
        )
        nx2 = math.hypot(*xr)
        xh = (xr[0] / nx2, xr[1] / nx2, xr[2] / nx2)
        miller_x = (
            tuple(int(v) for v in x)
            if all(isinstance(v, int) and not isinstance(v, bool) for v in x)
            else None
        )
        miller_z = (
            tuple(int(v) for v in z)
            if all(isinstance(v, int) and not isinstance(v, bool) for v in z)
            else None
        )
        return cls(matrix=(xh, yh, zh), miller_x=miller_x, miller_z=miller_z)

    @classmethod
    def from_matrix(cls, matrix: Sequence[Sequence[float]]) -> CrystalOrientation:
        if len(matrix) != 3 or any(len(row) != 3 for row in matrix):
            raise ValueError("CrystalOrientation.from_matrix expects a 3x3 sequence")
        rows = tuple(
            tuple(_require_finite_scalar(v, f"matrix[{r}][{c}]") for c, v in enumerate(row))
            for r, row in enumerate(matrix)
        )
        return cls(matrix=rows)  # type: ignore[arg-type]

    @classmethod
    def from_ir(cls, raw: Sequence[Sequence[float]]) -> CrystalOrientation:
        return cls.from_matrix(raw)

    def determinant(self) -> float:
        r = self.matrix
        return (
            r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1])
            - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0])
            + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0])
        )

    def to_ir(self) -> list[list[float]]:
        return [list(row) for row in self.matrix]


# ── Mechanical damping models ─────────────────────────────


@dataclass(frozen=True, slots=True)
class NoMechanicalDamping:
    """Zero mechanical damping (strict default when damping is omitted)."""

    def to_ir(self, stiffness_voigt_6x6: Sequence[Sequence[float]] | None = None) -> dict[str, object]:
        return {"kind": "none"}


@dataclass(frozen=True, slots=True)
class MassProportionalDamping:
    """Mass-proportional damping ``f_damp = -rho * eta_m * v``."""

    eta_m_per_s: float

    def __post_init__(self) -> None:
        object.__setattr__(
            self, "eta_m_per_s", _require_non_negative_scalar(self.eta_m_per_s, "eta_m_per_s")
        )

    def to_ir(self, stiffness_voigt_6x6: Sequence[Sequence[float]] | None = None) -> dict[str, object]:
        return {"kind": "mass_proportional", "eta_m_per_s": self.eta_m_per_s}


@dataclass(frozen=True, slots=True)
class KelvinVoigtDamping:
    """Kelvin–Voigt viscous stress damping ``sigma_visc = eta_V : eps_dot``.

    Construct either directly with 21 upper-triangular Voigt viscosity entries
    ``[Pa*s]`` or lazily from Akhiezer ``f*Q`` products via
    :meth:`KelvinVoigtDamping.from_fQ`, which resolves against the object's
    6x6 Voigt stiffness tensor via SPD congruence ``eta_V = D C_V D`` with
    ``D = diag(sqrt(tau_L), sqrt(tau_L), sqrt(tau_L), sqrt(tau_T), sqrt(tau_T), sqrt(tau_T))``,
    ``tau = 1 / (2 * pi * fQ)``.
    """

    viscosity_voigt_pa_s: tuple[float, ...] | None = None
    fQ_longitudinal: float | None = None
    fQ_transverse: float | None = None

    def __init__(
        self,
        viscosity_voigt_pa_s: Sequence[float] | None = None,
        *,
        fQ_longitudinal: float | None = None,
        fQ_transverse: float | None = None,
    ) -> None:
        has_voigt = viscosity_voigt_pa_s is not None
        has_fq = fQ_longitudinal is not None or fQ_transverse is not None
        if has_voigt and has_fq:
            raise ValueError(
                "KelvinVoigtDamping accepts either viscosity_voigt_pa_s or (fQ_longitudinal, fQ_transverse), not both"
            )
        if not has_voigt and not has_fq:
            raise ValueError(
                "KelvinVoigtDamping requires viscosity_voigt_pa_s or KelvinVoigtDamping.from_fQ(...)"
            )
        if has_voigt:
            resolved = _validate_voigt21_psd(
                viscosity_voigt_pa_s,  # type: ignore[arg-type]
                "viscosity_voigt_pa_s",
            )
            object.__setattr__(self, "viscosity_voigt_pa_s", resolved)
            object.__setattr__(self, "fQ_longitudinal", None)
            object.__setattr__(self, "fQ_transverse", None)
        else:
            if fQ_longitudinal is None or fQ_transverse is None:
                raise ValueError("KelvinVoigtDamping.from_fQ requires both fQ_longitudinal and fQ_transverse")
            fq_l = _require_positive_scalar(fQ_longitudinal, "fQ_longitudinal")
            fq_t = _require_positive_scalar(fQ_transverse, "fQ_transverse")
            object.__setattr__(self, "viscosity_voigt_pa_s", None)
            object.__setattr__(self, "fQ_longitudinal", fq_l)
            object.__setattr__(self, "fQ_transverse", fq_t)

    @classmethod
    def from_fQ(
        cls,
        *,
        fQ_longitudinal: float,
        fQ_transverse: float,
    ) -> KelvinVoigtDamping:
        return cls(fQ_longitudinal=fQ_longitudinal, fQ_transverse=fQ_transverse)

    def resolve_viscosity_voigt_pa_s(
        self, stiffness_voigt_6x6: Sequence[Sequence[float]] | None = None
    ) -> tuple[float, ...]:
        if self.viscosity_voigt_pa_s is not None:
            return self.viscosity_voigt_pa_s
        if stiffness_voigt_6x6 is None:
            raise ValueError(
                "KelvinVoigtDamping created via from_fQ() requires an Elasticity stiffness tensor to materialize viscosity_voigt_pa_s"
            )
        assert self.fQ_longitudinal is not None and self.fQ_transverse is not None
        tau_l = 1.0 / (2.0 * math.pi * self.fQ_longitudinal)
        tau_t = 1.0 / (2.0 * math.pi * self.fQ_transverse)
        scale = (
            math.sqrt(tau_l),
            math.sqrt(tau_l),
            math.sqrt(tau_l),
            math.sqrt(tau_t),
            math.sqrt(tau_t),
            math.sqrt(tau_t),
        )
        eta_upper: list[float] = []
        for row in range(6):
            for col in range(row, 6):
                eta_upper.append(float(stiffness_voigt_6x6[row][col]) * scale[row] * scale[col])
        return tuple(eta_upper)

    def to_ir(self, stiffness_voigt_6x6: Sequence[Sequence[float]] | None = None) -> dict[str, object]:
        return {
            "kind": "kelvin_voigt",
            "viscosity_voigt_pa_s": list(self.resolve_viscosity_voigt_pa_s(stiffness_voigt_6x6)),
        }


@dataclass(frozen=True, slots=True)
class RayleighDamping:
    """Rayleigh proportional damping ``C = alpha_R M + beta_R K``."""

    alpha_r_per_s: float = 0.0
    beta_r_s: float = 0.0

    def __post_init__(self) -> None:
        object.__setattr__(
            self,
            "alpha_r_per_s",
            _require_non_negative_scalar(self.alpha_r_per_s, "alpha_r_per_s"),
        )
        object.__setattr__(
            self,
            "beta_r_s",
            _require_non_negative_scalar(self.beta_r_s, "beta_r_s"),
        )

    @classmethod
    def from_Q_window(cls, *, f1_hz: float, f2_hz: float, Q: float) -> RayleighDamping:
        f1 = _require_positive_scalar(f1_hz, "f1_hz")
        f2 = _require_positive_scalar(f2_hz, "f2_hz")
        q_val = _require_positive_scalar(Q, "Q")
        w1 = 2.0 * math.pi * f1
        w2 = 2.0 * math.pi * f2
        denom = q_val * (w1 + w2)
        return cls(alpha_r_per_s=(w1 * w2) / denom, beta_r_s=1.0 / denom)

    def to_ir(self, stiffness_voigt_6x6: Sequence[Sequence[float]] | None = None) -> dict[str, object]:
        return {
            "kind": "rayleigh",
            "alpha_r_per_s": self.alpha_r_per_s,
            "beta_r_s": self.beta_r_s,
        }


@dataclass(frozen=True, slots=True)
class CombinedMechanicalDamping:
    """Combined mass-proportional and Kelvin–Voigt mechanical damping."""

    eta_m_per_s: float
    viscosity_voigt_pa_s: tuple[float, ...]

    def __init__(
        self,
        eta_m_per_s: float,
        viscosity_voigt_pa_s: Sequence[float],
    ) -> None:
        object.__setattr__(
            self,
            "eta_m_per_s",
            _require_non_negative_scalar(eta_m_per_s, "eta_m_per_s"),
        )
        object.__setattr__(
            self,
            "viscosity_voigt_pa_s",
            _validate_voigt21_psd(viscosity_voigt_pa_s, "viscosity_voigt_pa_s"),
        )

    def to_ir(self, stiffness_voigt_6x6: Sequence[Sequence[float]] | None = None) -> dict[str, object]:
        return {
            "kind": "combined",
            "eta_m_per_s": self.eta_m_per_s,
            "viscosity_voigt_pa_s": list(self.viscosity_voigt_pa_s),
        }


MechanicalDampingSpec: TypeAlias = (
    NoMechanicalDamping
    | MassProportionalDamping
    | KelvinVoigtDamping
    | RayleighDamping
    | CombinedMechanicalDamping
)


def mechanical_damping_from_ir(raw: Mapping[str, object] | None) -> MechanicalDampingSpec | None:
    if raw is None:
        return None
    if not isinstance(raw, Mapping):
        raise ValueError("mechanical damping payload must be a mapping")
    kind = str(raw.get("kind") or "none").strip().lower()
    if kind == "none":
        return None
    if kind == "mass_proportional":
        return MassProportionalDamping(eta_m_per_s=float(raw["eta_m_per_s"]))  # type: ignore[arg-type]
    if kind == "kelvin_voigt":
        return KelvinVoigtDamping(viscosity_voigt_pa_s=raw["viscosity_voigt_pa_s"])  # type: ignore[arg-type]
    if kind == "rayleigh":
        return RayleighDamping(
            alpha_r_per_s=float(raw["alpha_r_per_s"]),  # type: ignore[arg-type]
            beta_r_s=float(raw["beta_r_s"]),  # type: ignore[arg-type]
        )
    if kind == "combined":
        return CombinedMechanicalDamping(
            eta_m_per_s=float(raw["eta_m_per_s"]),  # type: ignore[arg-type]
            viscosity_voigt_pa_s=raw["viscosity_voigt_pa_s"],  # type: ignore[arg-type]
        )
    raise ValueError(f"unsupported mechanical damping kind {kind!r}")


# ── Multi-domain object elasticity module ─────────────────


_SYMMETRY_ALIASES: dict[str, ElasticSymmetry] = {
    "isotropic": "isotropic",
    "cubic": "cubic",
    "hexagonal": "hexagonal",
    "trigonal_3m": "trigonal_3m",
    "trigonal3m": "trigonal_3m",
    "tetragonal_4mmm": "tetragonal_4mmm",
    "tetragonal4mmm": "tetragonal_4mmm",
    "orthorhombic": "orthorhombic",
    "anisotropic": "anisotropic",
    "general_anisotropic": "anisotropic",
    "anisotropic_voigt21": "anisotropic",
    "anisotropic_voigt_21": "anisotropic",
}


class Elasticity:
    """Multi-domain linear elasticity specification attached to an FM or solid object.

    Validates strict positive definiteness (Born stability) of the full 6x6 Voigt
    stiffness tensor via Cholesky decomposition for all 7 crystal symmetries.
    Default mechanical damping is strictly zero (``MechanicalDampingIR::None``).
    """

    def __init__(
        self,
        *,
        symmetry: ElasticSymmetry,
        rho: float,
        C11: float | None = None,
        C12: float | None = None,
        C13: float | None = None,
        C14: float | None = None,
        C22: float | None = None,
        C23: float | None = None,
        C33: float | None = None,
        C44: float | None = None,
        C55: float | None = None,
        C66: float | None = None,
        E: float | None = None,
        nu: float | None = None,
        voigt_21: Sequence[float] | None = None,
        crystal_axes: CrystalOrientation | None = None,
        damping: MechanicalDampingSpec | None = None,
        thermal_bath: bool = False,
        absorbing_boundary: SpatialAbsorbingLayer | None = None,
        kinematics: ElasticKinematics = "small_strain",
        constitutive_model: FiniteStrainConstitutiveModel = "saint_venant_kirchhoff",
    ) -> None:
        raw_sym = str(symmetry).strip().lower()
        canonical_sym = _SYMMETRY_ALIASES.get(raw_sym)
        if canonical_sym is None:
            raise ValueError(
                f"Elasticity symmetry must be one of isotropic, cubic, hexagonal, "
                f"trigonal_3m, tetragonal_4mmm, orthorhombic, anisotropic; got {symmetry!r}"
            )
        self.symmetry: ElasticSymmetry = canonical_sym
        self.rho: float = _require_positive_scalar(rho, "rho")
        if crystal_axes is not None and not isinstance(crystal_axes, CrystalOrientation):
            raise TypeError("crystal_axes must be a CrystalOrientation or None")
        self.crystal_axes: CrystalOrientation | None = crystal_axes
        if damping is not None and not isinstance(
            damping,
            (
                NoMechanicalDamping,
                MassProportionalDamping,
                KelvinVoigtDamping,
                RayleighDamping,
                CombinedMechanicalDamping,
            ),
        ):
            raise TypeError("damping must be a canonical MechanicalDampingSpec or None")
        self.damping: MechanicalDampingSpec | None = (
            None if isinstance(damping, NoMechanicalDamping) else damping
        )
        if not isinstance(thermal_bath, bool):
            raise TypeError("thermal_bath must be a bool")
        self.thermal_bath: bool = thermal_bath
        if absorbing_boundary is not None and not isinstance(absorbing_boundary, SpatialAbsorbingLayer):
            raise TypeError("absorbing_boundary must be a SpatialAbsorbingLayer or None")
        self._absorbing_boundary: SpatialAbsorbingLayer | None = absorbing_boundary
        self.kinematics: ElasticKinematics = _normalize_elastic_kinematics(kinematics)
        self.constitutive_model: FiniteStrainConstitutiveModel = _normalize_constitutive_model(
            constitutive_model
        )
        if self.constitutive_model == "neo_hookean":
            if self.kinematics != "green_lagrange":
                raise ValueError(
                    "Elasticity constitutive_model='neo_hookean' requires kinematics='green_lagrange'"
                )
            if self.symmetry != "isotropic":
                raise ValueError(
                    "Elasticity constitutive_model='neo_hookean' requires isotropic stiffness symmetry"
                )

        self.C11: float | None = None
        self.C12: float | None = None
        self.C13: float | None = None
        self.C14: float | None = None
        self.C22: float | None = None
        self.C23: float | None = None
        self.C33: float | None = None
        self.C44: float | None = None
        self.C55: float | None = None
        self.C66: float | None = None
        self.E: float | None = None
        self.nu: float | None = None
        self.lambda_pa: float | None = None
        self.mu_pa: float | None = None
        self.voigt_21: tuple[float, ...] | None = None

        self._voigt_6x6: tuple[tuple[float, ...], ...] = self._build_and_validate_stiffness(
            C11=C11,
            C12=C12,
            C13=C13,
            C14=C14,
            C22=C22,
            C23=C23,
            C33=C33,
            C44=C44,
            C55=C55,
            C66=C66,
            E=E,
            nu=nu,
            voigt_21=voigt_21,
        )

    def _build_and_validate_stiffness(
        self,
        *,
        C11: float | None,
        C12: float | None,
        C13: float | None,
        C14: float | None,
        C22: float | None,
        C23: float | None,
        C33: float | None,
        C44: float | None,
        C55: float | None,
        C66: float | None,
        E: float | None,
        nu: float | None,
        voigt_21: Sequence[float] | None,
    ) -> tuple[tuple[float, ...], ...]:
        sym = self.symmetry
        mat = [[0.0] * 6 for _ in range(6)]

        def _req(val: float | None, name: str) -> float:
            if val is None:
                raise ValueError(f"Elasticity(symmetry={sym!r}) requires {name}")
            return _require_finite_scalar(val, name)

        provided = {
            name
            for name, val in (
                ("C11", C11),
                ("C12", C12),
                ("C13", C13),
                ("C14", C14),
                ("C22", C22),
                ("C23", C23),
                ("C33", C33),
                ("C44", C44),
                ("C55", C55),
                ("C66", C66),
                ("E", E),
                ("nu", nu),
                ("voigt_21", voigt_21),
            )
            if val is not None
        }

        def _reject_unexpected(allowed: set[str], label: str | None = None) -> None:
            extra = sorted(provided - allowed)
            if extra:
                ctx = label or f"Elasticity(symmetry={sym!r})"
                raise ValueError(
                    f"{ctx} does not accept incompatible elastic constant(s): {', '.join(extra)}"
                )

        if sym == "isotropic":
            if E is not None or nu is not None:
                _reject_unexpected({"E", "nu"}, "isotropic Elasticity with (E, nu)")
                e_val = _require_positive_scalar(_req(E, "E"), "E")
                nu_val = _req(nu, "nu")
                if nu_val <= -1.0 or nu_val >= 0.5:
                    raise ValueError(
                        f"isotropic Elasticity requires -1 < nu < 0.5 for Born stability, got nu={nu_val!r}"
                    )
                lam = (e_val * nu_val) / ((1.0 + nu_val) * (1.0 - 2.0 * nu_val))
                mu = e_val / (2.0 * (1.0 + nu_val))
                self.E = e_val
                self.nu = nu_val
                self.lambda_pa = lam
                self.mu_pa = mu
            elif C11 is not None:
                _reject_unexpected({"C11", "C12", "C44"}, "isotropic Elasticity with (C11, C12)")
                c11 = _req(C11, "C11")
                c12 = _req(C12, "C12")
                lam = c12
                mu = 0.5 * (c11 - c12)
                if C44 is not None:
                    c44 = _req(C44, "C44")
                    if not math.isclose(c44, mu, rel_tol=1.0e-9, abs_tol=1.0e-6):
                        raise ValueError("isotropic Elasticity requires C44 == (C11 - C12) / 2")
                self.lambda_pa = lam
                self.mu_pa = mu
                if (lam + mu) != 0.0:
                    self.E = (mu * (3.0 * lam + 2.0 * mu)) / (lam + mu)
                    self.nu = lam / (2.0 * (lam + mu))
            elif C12 is not None or C44 is not None:
                _reject_unexpected({"C12", "C44"}, "isotropic Elasticity with Lame (C12, C44)")
                lam = _req(C12, "C12")
                mu = _req(C44, "C44")
                self.lambda_pa = lam
                self.mu_pa = mu
                if (lam + mu) != 0.0:
                    self.E = (mu * (3.0 * lam + 2.0 * mu)) / (lam + mu)
                    self.nu = lam / (2.0 * (lam + mu))
            else:
                _reject_unexpected(set(), "isotropic Elasticity")
                raise ValueError("isotropic Elasticity requires (E, nu), (C11, C12), or (C12, C44)")
            c11 = self.lambda_pa + 2.0 * self.mu_pa  # type: ignore[operator]
            c12 = self.lambda_pa  # type: ignore[assignment]
            c44 = self.mu_pa  # type: ignore[assignment]
            self.C11, self.C12, self.C44 = c11, c12, c44
            for i in range(3):
                mat[i][i] = c11
                for j in range(3):
                    if i != j:
                        mat[i][j] = c12
            for i in range(3, 6):
                mat[i][i] = c44

        elif sym == "cubic":
            _reject_unexpected({"C11", "C12", "C44"})
            c11 = _req(C11, "C11")
            c12 = _req(C12, "C12")
            c44 = _req(C44, "C44")
            self.C11, self.C12, self.C44 = c11, c12, c44
            for i in range(3):
                mat[i][i] = c11
                for j in range(3):
                    if i != j:
                        mat[i][j] = c12
            for i in range(3, 6):
                mat[i][i] = c44

        elif sym == "hexagonal":
            _reject_unexpected({"C11", "C12", "C13", "C33", "C44"})
            c11 = _req(C11, "C11")
            c12 = _req(C12, "C12")
            c13 = _req(C13, "C13")
            c33 = _req(C33, "C33")
            c44 = _req(C44, "C44")
            c66 = 0.5 * (c11 - c12)
            self.C11, self.C12, self.C13, self.C33, self.C44, self.C66 = c11, c12, c13, c33, c44, c66
            mat[0][0] = mat[1][1] = c11
            mat[2][2] = c33
            mat[0][1] = mat[1][0] = c12
            mat[0][2] = mat[2][0] = mat[1][2] = mat[2][1] = c13
            mat[3][3] = mat[4][4] = c44
            mat[5][5] = c66

        elif sym == "trigonal_3m":
            _reject_unexpected({"C11", "C12", "C13", "C14", "C33", "C44"})
            c11 = _req(C11, "C11")
            c12 = _req(C12, "C12")
            c13 = _req(C13, "C13")
            c14 = _req(C14, "C14")
            c33 = _req(C33, "C33")
            c44 = _req(C44, "C44")
            c66 = 0.5 * (c11 - c12)
            self.C11, self.C12, self.C13, self.C14, self.C33, self.C44, self.C66 = (
                c11,
                c12,
                c13,
                c14,
                c33,
                c44,
                c66,
            )
            mat[0][0] = mat[1][1] = c11
            mat[2][2] = c33
            mat[0][1] = mat[1][0] = c12
            mat[0][2] = mat[2][0] = mat[1][2] = mat[2][1] = c13
            mat[0][3] = mat[3][0] = c14
            mat[1][3] = mat[3][1] = -c14
            mat[4][5] = mat[5][4] = c14
            mat[3][3] = mat[4][4] = c44
            mat[5][5] = c66

        elif sym == "tetragonal_4mmm":
            _reject_unexpected({"C11", "C12", "C13", "C33", "C44", "C66"})
            c11 = _req(C11, "C11")
            c12 = _req(C12, "C12")
            c13 = _req(C13, "C13")
            c33 = _req(C33, "C33")
            c44 = _req(C44, "C44")
            c66 = _req(C66, "C66")
            self.C11, self.C12, self.C13, self.C33, self.C44, self.C66 = c11, c12, c13, c33, c44, c66
            mat[0][0] = mat[1][1] = c11
            mat[2][2] = c33
            mat[0][1] = mat[1][0] = c12
            mat[0][2] = mat[2][0] = mat[1][2] = mat[2][1] = c13
            mat[3][3] = mat[4][4] = c44
            mat[5][5] = c66

        elif sym == "orthorhombic":
            _reject_unexpected({"C11", "C12", "C13", "C22", "C23", "C33", "C44", "C55", "C66"})
            c11 = _req(C11, "C11")
            c12 = _req(C12, "C12")
            c13 = _req(C13, "C13")
            c22 = _req(C22, "C22")
            c23 = _req(C23, "C23")
            c33 = _req(C33, "C33")
            c44 = _req(C44, "C44")
            c55 = _req(C55, "C55")
            c66 = _req(C66, "C66")
            self.C11, self.C12, self.C13 = c11, c12, c13
            self.C22, self.C23, self.C33 = c22, c23, c33
            self.C44, self.C55, self.C66 = c44, c55, c66
            mat[0][0] = c11
            mat[1][1] = c22
            mat[2][2] = c33
            mat[0][1] = mat[1][0] = c12
            mat[0][2] = mat[2][0] = c13
            mat[1][2] = mat[2][1] = c23
            mat[3][3] = c44
            mat[4][4] = c55
            mat[5][5] = c66

        elif sym == "anisotropic":
            _reject_unexpected({"voigt_21"})
            if voigt_21 is None:
                raise ValueError("anisotropic Elasticity requires voigt_21 (21 upper-triangular entries)")
            mat = _matrix6_from_upper21(voigt_21, "voigt_21")
            self.voigt_21 = _upper21_from_matrix6(mat)

        # Exact closed-form algebraic Born-stability boundary checks for symmetries with
        # analytical inequalities so exact-zero boundaries cannot slip past FP64 sqrt rounding
        # in Cholesky (mirrors Rust fullmag-authoring/fullmag-ir identically).
        if sym == "isotropic":
            lam_v = float(self.lambda_pa)  # type: ignore[arg-type]
            mu_v = float(self.mu_pa)  # type: ignore[arg-type]
            if not math.isfinite(lam_v) or not math.isfinite(mu_v) or mu_v <= 0.0 or (3.0 * lam_v + 2.0 * mu_v) <= 0.0:
                raise ValueError(
                    "isotropic Elasticity fails Born SPD / Born stability (mu > 0 and 3*lambda + 2*mu > 0)"
                )
        elif sym == "cubic":
            if c11 <= 0.0 or c44 <= 0.0 or c11 <= abs(c12) or (c11 + 2.0 * c12) <= 0.0:
                raise ValueError(
                    "cubic Elasticity fails Born SPD / Born stability (C11 - C12 > 0, C11 + 2*C12 > 0, C44 > 0)"
                )
        elif sym == "hexagonal":
            if c11 <= 0.0 or c33 <= 0.0 or c44 <= 0.0 or c11 <= abs(c12) or (c11 + c12) * c33 <= 2.0 * c13 * c13:
                raise ValueError(
                    "hexagonal Elasticity fails Born SPD / Born stability (C11 > |C12|, (C11 + C12)*C33 > 2*C13^2, C33 > 0, C44 > 0)"
                )
        elif sym == "trigonal_3m":
            if (
                c11 <= 0.0
                or c33 <= 0.0
                or c44 <= 0.0
                or c11 <= abs(c12)
                or (c11 + c12) * c33 <= 2.0 * c13 * c13
                or (c11 - c12) * c44 <= 2.0 * c14 * c14
            ):
                raise ValueError(
                    "trigonal_3m Elasticity fails Born SPD / Born stability (C11 > |C12|, (C11 + C12)*C33 > 2*C13^2, (C11 - C12)*C44 > 2*C14^2, C33 > 0, C44 > 0)"
                )
        elif sym == "tetragonal_4mmm":
            if (
                c11 <= 0.0
                or c33 <= 0.0
                or c44 <= 0.0
                or c66 <= 0.0
                or c11 <= abs(c12)
                or (c11 + c12) * c33 <= 2.0 * c13 * c13
            ):
                raise ValueError(
                    "tetragonal_4mmm Elasticity fails Born SPD / Born stability (C11 > |C12|, (C11 + C12)*C33 > 2*C13^2, C33 > 0, C44 > 0, C66 > 0)"
                )

        _validate_voigt6x6_spd(mat, f"Elasticity({sym})", symmetry=sym)
        return tuple(tuple(row) for row in mat)

    @property
    def absorbing_layer(self) -> SpatialAbsorbingLayer | None:
        return self._absorbing_boundary

    def absorbing_boundary(
        self,
        layer: SpatialAbsorbingLayer | None = None,
        *,
        total_width: float | None = None,
        ramp_width: float | None = None,
        max_damping: float | None = None,
        target_reflection: float | None = None,
        faces: Sequence[str] = ("x+",),
        profile: str = "smootherstep",
        frame: str = "object",
        expression: str | None = None,
        layer_id: str | None = None,
        name: str | None = None,
        region_id: str | None = None,
        enabled: bool = True,
    ) -> SpatialAbsorbingLayer:
        """Attach an acoustic absorbing boundary layer (reusing ``SpatialAbsorbingLayerIR``)."""
        if layer is not None:
            if not isinstance(layer, SpatialAbsorbingLayer):
                raise TypeError("layer must be a SpatialAbsorbingLayer instance")
            self._absorbing_boundary = layer
            return layer
        if total_width is None or ramp_width is None:
            raise TypeError("absorbing_boundary requires total_width and ramp_width")
        if max_damping is not None and target_reflection is not None:
            raise ValueError(
                "absorbing_boundary accepts either max_damping [s^-1] or target_reflection in (0, 1), not both"
            )
        resolved_damping: float
        resolved_reflection: float | None = None
        if max_damping is not None:
            resolved_damping = _require_non_negative_scalar(max_damping, "max_damping")
        elif target_reflection is not None:
            refl = _require_positive_scalar(target_reflection, "target_reflection")
            if refl >= 1.0:
                raise ValueError("target_reflection must be strictly in (0, 1)")
            resolved_damping = 0.0
            resolved_reflection = refl
        else:
            raise TypeError("absorbing_boundary requires max_damping or target_reflection")
        resolved = SpatialAbsorbingLayer(
            layer_id=layer_id or "elastic_abl",
            name=name or "elastic_abl",
            geometry=AbsorbingGeometry.faces(faces),
            total_width_m=float(total_width),
            ramp_width_m=float(ramp_width),
            max_damping=float(resolved_damping),
            target_reflection=resolved_reflection,
            profile=profile,
            frame=frame,
            expression=expression,
            region_id=region_id,
            enabled=enabled,
        )
        self._absorbing_boundary = resolved
        return resolved

    def voigt_matrix_6x6(self) -> list[list[float]]:
        return [list(row) for row in self._voigt_6x6]

    def voigt_upper_triangle_21(self) -> list[float]:
        return list(_upper21_from_matrix6(self._voigt_6x6))

    def stiffness_to_ir(self) -> dict[str, object]:
        sym = self.symmetry
        if sym == "isotropic":
            return {
                "symmetry": "isotropic",
                "lambda_pa": float(self.lambda_pa),  # type: ignore[arg-type]
                "mu_pa": float(self.mu_pa),  # type: ignore[arg-type]
            }
        if sym == "cubic":
            return {
                "symmetry": "cubic",
                "c11_pa": float(self.C11),  # type: ignore[arg-type]
                "c12_pa": float(self.C12),  # type: ignore[arg-type]
                "c44_pa": float(self.C44),  # type: ignore[arg-type]
            }
        if sym == "hexagonal":
            return {
                "symmetry": "hexagonal",
                "c11_pa": float(self.C11),  # type: ignore[arg-type]
                "c12_pa": float(self.C12),  # type: ignore[arg-type]
                "c13_pa": float(self.C13),  # type: ignore[arg-type]
                "c33_pa": float(self.C33),  # type: ignore[arg-type]
                "c44_pa": float(self.C44),  # type: ignore[arg-type]
            }
        if sym == "trigonal_3m":
            return {
                "symmetry": "trigonal3m",
                "c11_pa": float(self.C11),  # type: ignore[arg-type]
                "c12_pa": float(self.C12),  # type: ignore[arg-type]
                "c13_pa": float(self.C13),  # type: ignore[arg-type]
                "c14_pa": float(self.C14),  # type: ignore[arg-type]
                "c33_pa": float(self.C33),  # type: ignore[arg-type]
                "c44_pa": float(self.C44),  # type: ignore[arg-type]
            }
        if sym == "tetragonal_4mmm":
            return {
                "symmetry": "tetragonal4mmm",
                "c11_pa": float(self.C11),  # type: ignore[arg-type]
                "c12_pa": float(self.C12),  # type: ignore[arg-type]
                "c13_pa": float(self.C13),  # type: ignore[arg-type]
                "c33_pa": float(self.C33),  # type: ignore[arg-type]
                "c44_pa": float(self.C44),  # type: ignore[arg-type]
                "c66_pa": float(self.C66),  # type: ignore[arg-type]
            }
        if sym == "orthorhombic":
            return {
                "symmetry": "orthorhombic",
                "c11_pa": float(self.C11),  # type: ignore[arg-type]
                "c12_pa": float(self.C12),  # type: ignore[arg-type]
                "c13_pa": float(self.C13),  # type: ignore[arg-type]
                "c22_pa": float(self.C22),  # type: ignore[arg-type]
                "c23_pa": float(self.C23),  # type: ignore[arg-type]
                "c33_pa": float(self.C33),  # type: ignore[arg-type]
                "c44_pa": float(self.C44),  # type: ignore[arg-type]
                "c55_pa": float(self.C55),  # type: ignore[arg-type]
                "c66_pa": float(self.C66),  # type: ignore[arg-type]
            }
        return {
            "symmetry": "anisotropic_voigt21",
            "upper_triangle_pa": list(self.voigt_21 or ()),
        }

    def damping_to_ir(self) -> dict[str, object]:
        if self.damping is None:
            return {"kind": "none"}
        return self.damping.to_ir(self._voigt_6x6)

    def to_module_ir(self, object_id: str, *, module_id: str | None = None) -> dict[str, object]:
        oid = require_non_empty(object_id, "object_id")
        mid = require_non_empty(module_id, "module_id") if module_id is not None else f"{oid}:elasticity"
        payload: dict[str, object] = {
            "id": mid,
            "object_id": oid,
            "density_kg_m3": self.rho,
            "stiffness": self.stiffness_to_ir(),
            "damping": self.damping_to_ir(),
            "thermal_bath_enabled": self.thermal_bath,
        }
        if self.crystal_axes is not None:
            payload["crystal_rotation_so3"] = self.crystal_axes.to_ir()
        if self._absorbing_boundary is not None:
            payload["absorbing_boundary"] = self._absorbing_boundary.to_ir()
        if self.kinematics != "small_strain":
            payload["kinematics"] = self.kinematics
        if self.constitutive_model != "saint_venant_kirchhoff":
            payload["constitutive_model"] = self.constitutive_model
        return payload

    @classmethod
    def from_module_ir(cls, raw: Mapping[str, object]) -> tuple[str, str, Elasticity]:
        if not isinstance(raw, Mapping):
            raise ValueError("elasticity module payload must be a mapping")
        module_id = require_non_empty(str(raw.get("id") or ""), "elasticity_module.id")
        object_id = require_non_empty(str(raw.get("object_id") or ""), "elasticity_module.object_id")
        rho = float(raw["density_kg_m3"])  # type: ignore[arg-type]
        stiffness = raw.get("stiffness")
        if not isinstance(stiffness, Mapping):
            raise ValueError("elasticity_module.stiffness must be an object")
        raw_sym = str(stiffness.get("symmetry") or "").strip().lower()
        sym = _SYMMETRY_ALIASES.get(raw_sym)
        if sym is None:
            raise ValueError(f"unsupported stiffness symmetry {raw_sym!r}")
        kwargs: dict[str, object] = {"symmetry": sym, "rho": rho}
        if sym == "isotropic":
            # Pass exact Lame constants (C12=lambda_pa, C44=mu_pa) to preserve
            # IEEE-754 bit identity without lossy (E, nu) conversions.
            kwargs["C12"] = float(stiffness["lambda_pa"])  # type: ignore[arg-type]
            kwargs["C44"] = float(stiffness["mu_pa"])  # type: ignore[arg-type]
        elif sym == "cubic":
            kwargs["C11"] = float(stiffness["c11_pa"])  # type: ignore[arg-type]
            kwargs["C12"] = float(stiffness["c12_pa"])  # type: ignore[arg-type]
            kwargs["C44"] = float(stiffness["c44_pa"])  # type: ignore[arg-type]
        elif sym == "hexagonal":
            kwargs["C11"] = float(stiffness["c11_pa"])  # type: ignore[arg-type]
            kwargs["C12"] = float(stiffness["c12_pa"])  # type: ignore[arg-type]
            kwargs["C13"] = float(stiffness["c13_pa"])  # type: ignore[arg-type]
            kwargs["C33"] = float(stiffness["c33_pa"])  # type: ignore[arg-type]
            kwargs["C44"] = float(stiffness["c44_pa"])  # type: ignore[arg-type]
        elif sym == "trigonal_3m":
            kwargs["C11"] = float(stiffness["c11_pa"])  # type: ignore[arg-type]
            kwargs["C12"] = float(stiffness["c12_pa"])  # type: ignore[arg-type]
            kwargs["C13"] = float(stiffness["c13_pa"])  # type: ignore[arg-type]
            kwargs["C14"] = float(stiffness["c14_pa"])  # type: ignore[arg-type]
            kwargs["C33"] = float(stiffness["c33_pa"])  # type: ignore[arg-type]
            kwargs["C44"] = float(stiffness["c44_pa"])  # type: ignore[arg-type]
        elif sym == "tetragonal_4mmm":
            kwargs["C11"] = float(stiffness["c11_pa"])  # type: ignore[arg-type]
            kwargs["C12"] = float(stiffness["c12_pa"])  # type: ignore[arg-type]
            kwargs["C13"] = float(stiffness["c13_pa"])  # type: ignore[arg-type]
            kwargs["C33"] = float(stiffness["c33_pa"])  # type: ignore[arg-type]
            kwargs["C44"] = float(stiffness["c44_pa"])  # type: ignore[arg-type]
            kwargs["C66"] = float(stiffness["c66_pa"])  # type: ignore[arg-type]
        elif sym == "orthorhombic":
            for py_key, ir_key in (
                ("C11", "c11_pa"),
                ("C12", "c12_pa"),
                ("C13", "c13_pa"),
                ("C22", "c22_pa"),
                ("C23", "c23_pa"),
                ("C33", "c33_pa"),
                ("C44", "c44_pa"),
                ("C55", "c55_pa"),
                ("C66", "c66_pa"),
            ):
                kwargs[py_key] = float(stiffness[ir_key])  # type: ignore[arg-type]
        elif sym == "anisotropic":
            kwargs["voigt_21"] = stiffness["upper_triangle_pa"]

        if raw.get("crystal_rotation_so3") is not None:
            kwargs["crystal_axes"] = CrystalOrientation.from_ir(raw["crystal_rotation_so3"])  # type: ignore[arg-type]
        kwargs["damping"] = mechanical_damping_from_ir(raw.get("damping"))  # type: ignore[arg-type]
        kwargs["thermal_bath"] = _ir_bool(raw, "thermal_bath_enabled", False, "elasticity_module")
        if raw.get("absorbing_boundary") is not None:
            kwargs["absorbing_boundary"] = SpatialAbsorbingLayer.from_ir(raw["absorbing_boundary"])  # type: ignore[arg-type]
        if raw.get("kinematics") is not None:
            kwargs["kinematics"] = str(raw["kinematics"])
        if raw.get("constitutive_model") is not None:
            kwargs["constitutive_model"] = str(raw["constitutive_model"])
        return module_id, object_id, cls(**kwargs)  # type: ignore[arg-type]

    @classmethod
    def isotropic(
        cls,
        *,
        rho: float,
        E: float | None = None,
        nu: float | None = None,
        C11: float | None = None,
        C12: float | None = None,
        C44: float | None = None,
        crystal_axes: CrystalOrientation | None = None,
        damping: MechanicalDampingSpec | None = None,
        thermal_bath: bool = False,
        absorbing_boundary: SpatialAbsorbingLayer | None = None,
        kinematics: ElasticKinematics = "small_strain",
        constitutive_model: FiniteStrainConstitutiveModel = "saint_venant_kirchhoff",
    ) -> Elasticity:
        return cls(
            symmetry="isotropic",
            rho=rho,
            E=E,
            nu=nu,
            C11=C11,
            C12=C12,
            C44=C44,
            crystal_axes=crystal_axes,
            damping=damping,
            thermal_bath=thermal_bath,
            absorbing_boundary=absorbing_boundary,
            kinematics=kinematics,
            constitutive_model=constitutive_model,
        )

    @classmethod
    def cubic(
        cls,
        *,
        rho: float,
        C11: float,
        C12: float,
        C44: float,
        crystal_axes: CrystalOrientation | None = None,
        damping: MechanicalDampingSpec | None = None,
        thermal_bath: bool = False,
        absorbing_boundary: SpatialAbsorbingLayer | None = None,
        kinematics: ElasticKinematics = "small_strain",
        constitutive_model: FiniteStrainConstitutiveModel = "saint_venant_kirchhoff",
    ) -> Elasticity:
        return cls(
            symmetry="cubic",
            rho=rho,
            C11=C11,
            C12=C12,
            C44=C44,
            crystal_axes=crystal_axes,
            damping=damping,
            thermal_bath=thermal_bath,
            absorbing_boundary=absorbing_boundary,
            kinematics=kinematics,
            constitutive_model=constitutive_model,
        )

    @classmethod
    def hexagonal(
        cls,
        *,
        rho: float,
        C11: float,
        C12: float,
        C13: float,
        C33: float,
        C44: float,
        crystal_axes: CrystalOrientation | None = None,
        damping: MechanicalDampingSpec | None = None,
        thermal_bath: bool = False,
        absorbing_boundary: SpatialAbsorbingLayer | None = None,
        kinematics: ElasticKinematics = "small_strain",
        constitutive_model: FiniteStrainConstitutiveModel = "saint_venant_kirchhoff",
    ) -> Elasticity:
        return cls(
            symmetry="hexagonal",
            rho=rho,
            C11=C11,
            C12=C12,
            C13=C13,
            C33=C33,
            C44=C44,
            crystal_axes=crystal_axes,
            damping=damping,
            thermal_bath=thermal_bath,
            absorbing_boundary=absorbing_boundary,
            kinematics=kinematics,
            constitutive_model=constitutive_model,
        )

    @classmethod
    def trigonal_3m(
        cls,
        *,
        rho: float,
        C11: float,
        C12: float,
        C13: float,
        C14: float,
        C33: float,
        C44: float,
        crystal_axes: CrystalOrientation | None = None,
        damping: MechanicalDampingSpec | None = None,
        thermal_bath: bool = False,
        absorbing_boundary: SpatialAbsorbingLayer | None = None,
        kinematics: ElasticKinematics = "small_strain",
        constitutive_model: FiniteStrainConstitutiveModel = "saint_venant_kirchhoff",
    ) -> Elasticity:
        return cls(
            symmetry="trigonal_3m",
            rho=rho,
            C11=C11,
            C12=C12,
            C13=C13,
            C14=C14,
            C33=C33,
            C44=C44,
            crystal_axes=crystal_axes,
            damping=damping,
            thermal_bath=thermal_bath,
            absorbing_boundary=absorbing_boundary,
            kinematics=kinematics,
            constitutive_model=constitutive_model,
        )


# ── Magnetoelastic coupling ───────────────────────────────


@dataclass(frozen=True, slots=True, kw_only=True)
class MagnetoelasticCoupling:
    """Magnetoelastic coupling attached to a ferromagnetic object (``Omega_FM``).

    Supports direct stress-coupling constants ``(B1, B2)`` (cubic),
    ``(B1, B2, B3, B4)`` (hexagonal), ``lambda_s`` (isotropic), or lazy cubic
    magnetostriction coefficients ``(lambda_100, lambda_111)`` converted in
    ``to_ir()`` against the same object's ``.elasticity`` module via:

    * ``B1 = -1.5 * lambda_100 * (C11 - C12)``
    * ``B2 = -3.0 * lambda_111 * C44``
    """

    kind: MagnetoelasticKind = "cubic"
    name: str | None = None
    B1: float | None = None
    B2: float | None = None
    B3: float | None = None
    B4: float | None = None
    lambda_100: float | None = None
    lambda_111: float | None = None
    lambda_s: float | None = None
    include_rotation: bool = True
    include_shape_rotation: bool = False
    include_barnett_field: bool = False
    shape_normal: tuple[float, float, float] = (0.0, 0.0, 1.0)
    anisotropy_reference: AnisotropyReference = "stress_free"

    def __init__(
        self,
        *,
        kind: MagnetoelasticKind = "cubic",
        name: str | None = None,
        B1: float | None = None,
        B2: float | None = None,
        B3: float | None = None,
        B4: float | None = None,
        lambda_100: float | None = None,
        lambda_111: float | None = None,
        lambda_s: float | None = None,
        include_rotation: bool = True,
        include_shape_rotation: bool = False,
        include_barnett_field: bool | None = None,
        include_barnett_gyromagnetic: bool | None = None,
        shape_normal: Sequence[float] = (0.0, 0.0, 1.0),
        anisotropy_reference: AnisotropyReference = "stress_free",
    ) -> None:
        if include_barnett_field is not None and not isinstance(include_barnett_field, bool):
            raise TypeError("include_barnett_field must be a bool")
        if include_barnett_gyromagnetic is not None and not isinstance(
            include_barnett_gyromagnetic, bool
        ):
            raise TypeError("include_barnett_gyromagnetic must be a bool")
        if (
            include_barnett_field is not None
            and include_barnett_gyromagnetic is not None
            and include_barnett_field != include_barnett_gyromagnetic
        ):
            raise ValueError(
                "conflicting include_barnett_field and include_barnett_gyromagnetic; "
                "specify only one or pass matching boolean values"
            )
        resolved_barnett = (
            include_barnett_field
            if include_barnett_field is not None
            else (False if include_barnett_gyromagnetic is None else include_barnett_gyromagnetic)
        )

        nx, ny, nz = as_vector3(shape_normal, "shape_normal")
        sn_norm = math.sqrt(nx * nx + ny * ny + nz * nz)
        if not math.isfinite(sn_norm) or sn_norm <= 1.0e-12:
            raise ValueError(
                "shape_normal must be a finite 3D vector with Euclidean norm > 1e-12"
            )
        resolved_shape_normal = (nx / sn_norm, ny / sn_norm, nz / sn_norm)

        object.__setattr__(self, "kind", kind)
        object.__setattr__(self, "name", name)
        object.__setattr__(self, "B1", B1)
        object.__setattr__(self, "B2", B2)
        object.__setattr__(self, "B3", B3)
        object.__setattr__(self, "B4", B4)
        object.__setattr__(self, "lambda_100", lambda_100)
        object.__setattr__(self, "lambda_111", lambda_111)
        object.__setattr__(self, "lambda_s", lambda_s)
        object.__setattr__(self, "include_rotation", include_rotation)
        object.__setattr__(self, "include_shape_rotation", include_shape_rotation)
        object.__setattr__(self, "include_barnett_field", resolved_barnett)
        object.__setattr__(self, "shape_normal", resolved_shape_normal)
        object.__setattr__(self, "anisotropy_reference", anisotropy_reference)
        self.__post_init__()

    @property
    def include_barnett_gyromagnetic(self) -> bool:
        return self.include_barnett_field

    def __post_init__(self) -> None:
        kind = str(self.kind).strip().lower()
        if kind not in ("cubic", "isotropic", "hexagonal"):
            raise ValueError(
                f"MagnetoelasticCoupling kind must be 'cubic', 'isotropic', or 'hexagonal', got {self.kind!r}"
            )
        object.__setattr__(self, "kind", kind)
        if self.name is not None:
            object.__setattr__(self, "name", require_non_empty(self.name, "name"))
        if not isinstance(self.include_rotation, bool):
            raise TypeError("include_rotation must be a bool")
        if not isinstance(self.include_shape_rotation, bool):
            raise TypeError("include_shape_rotation must be a bool")
        if not isinstance(self.include_barnett_field, bool):
            raise TypeError("include_barnett_field must be a bool")
        ref = str(self.anisotropy_reference).strip().lower()
        if ref not in ("stress_free", "clamped"):
            raise ValueError(
                f"anisotropy_reference must be 'stress_free' or 'clamped', got {self.anisotropy_reference!r}"
            )
        object.__setattr__(self, "anisotropy_reference", ref)

        for field_name in ("B1", "B2", "B3", "B4", "lambda_100", "lambda_111", "lambda_s"):
            val = getattr(self, field_name)
            if val is not None:
                object.__setattr__(self, field_name, _require_finite_scalar(val, field_name))

        if kind == "cubic":
            if any(v is not None for v in (self.B3, self.B4, self.lambda_s)):
                raise ValueError("cubic MagnetoelasticCoupling does not accept B3, B4, or lambda_s")
            if self.B1 is not None and self.lambda_100 is not None:
                raise ValueError("cubic MagnetoelasticCoupling cannot specify both B1 and lambda_100")
            if self.B2 is not None and self.lambda_111 is not None:
                raise ValueError("cubic MagnetoelasticCoupling cannot specify both B2 and lambda_111")
            has_axis1 = (self.B1 is not None) != (self.lambda_100 is not None)
            has_axis2 = (self.B2 is not None) != (self.lambda_111 is not None)
            if not has_axis1 and not has_axis2:
                raise ValueError(
                    "cubic MagnetoelasticCoupling requires (B1, B2) or (lambda_100, lambda_111)"
                )
            if not has_axis2:
                raise ValueError(
                    "cubic MagnetoelasticCoupling with B1 or lambda_100 also requires B2 or lambda_111"
                )
            if not has_axis1:
                raise ValueError(
                    "cubic MagnetoelasticCoupling with B2 or lambda_111 also requires B1 or lambda_100"
                )
        elif kind == "isotropic":
            if self.lambda_s is None:
                raise ValueError("isotropic MagnetoelasticCoupling requires lambda_s")
            if any(v is not None for v in (self.B1, self.B2, self.B3, self.B4, self.lambda_100, self.lambda_111)):
                raise ValueError("isotropic MagnetoelasticCoupling only accepts lambda_s")
        elif kind == "hexagonal":
            if any(v is None for v in (self.B1, self.B2, self.B3, self.B4)):
                raise ValueError("hexagonal MagnetoelasticCoupling requires B1, B2, B3, and B4")
            if any(v is not None for v in (self.lambda_100, self.lambda_111, self.lambda_s)):
                raise ValueError("hexagonal MagnetoelasticCoupling does not accept lambda_100, lambda_111, or lambda_s")

    def requires_elasticity_for_conversion(self) -> bool:
        return self.kind == "cubic" and (self.lambda_100 is not None or self.lambda_111 is not None)

    def resolve_law_ir(
        self,
        elasticity: Elasticity | None = None,
        *,
        default_name: str = "magnetoelastic",
    ) -> dict[str, object]:
        resolved_name = self.name or require_non_empty(default_name, "default_name")
        if self.kind == "isotropic":
            return {
                "kind": "isotropic",
                "name": resolved_name,
                "lambda_s": float(self.lambda_s),  # type: ignore[arg-type]
            }
        if self.kind == "hexagonal":
            return {
                "kind": "hexagonal",
                "name": resolved_name,
                "b1_pa": float(self.B1),  # type: ignore[arg-type]
                "b2_pa": float(self.B2),  # type: ignore[arg-type]
                "b3_pa": float(self.B3),  # type: ignore[arg-type]
                "b4_pa": float(self.B4),  # type: ignore[arg-type]
            }
        # Cubic
        if self.requires_elasticity_for_conversion():
            if elasticity is None:
                raise ValueError(
                    f"MagnetoelasticCoupling '{resolved_name}' specifies lambda_100/lambda_111 "
                    "and requires an attached .elasticity module on the same object to convert to (B1, B2)"
                )
            if elasticity.symmetry == "cubic":
                c11 = float(elasticity.C11)  # type: ignore[arg-type]
                c12 = float(elasticity.C12)  # type: ignore[arg-type]
                c44 = float(elasticity.C44)  # type: ignore[arg-type]
            elif elasticity.symmetry == "isotropic":
                mu = float(elasticity.mu_pa)  # type: ignore[arg-type]
                lam = float(elasticity.lambda_pa)  # type: ignore[arg-type]
                c11 = lam + 2.0 * mu
                c12 = lam
                c44 = mu
            else:
                raise ValueError(
                    f"cubic (lambda_100, lambda_111) -> (B1, B2) conversion requires cubic or "
                    f"isotropic elasticity, got symmetry={elasticity.symmetry!r}"
                )
            b1 = (
                -1.5 * self.lambda_100 * (c11 - c12)
                if self.lambda_100 is not None
                else (float(self.B1) if self.B1 is not None else 0.0)
            )
            b2 = (
                -3.0 * self.lambda_111 * c44
                if self.lambda_111 is not None
                else (float(self.B2) if self.B2 is not None else 0.0)
            )
            return {"kind": "cubic", "name": resolved_name, "b1": float(b1), "b2": float(b2)}
        return {
            "kind": "cubic",
            "name": resolved_name,
            "b1": float(self.B1),  # type: ignore[arg-type]
            "b2": float(self.B2),  # type: ignore[arg-type]
        }

    def energy_density(
        self,
        m: Sequence[float],
        strain_voigt: Sequence[float],
        *,
        elasticity: Elasticity | None = None,
    ) -> float:
        """Evaluate crystal-frame magnetoelastic energy density ``e_mel [J/m^3]``.

        ``strain_voigt`` uses engineering Voigt order ``[e11, e22, e33, 2*e23, 2*e13, 2*e12]``.
        """
        m1, m2, m3 = as_vector3(m, "m")
        if len(strain_voigt) != 6:
            raise ValueError("strain_voigt must have 6 entries [e11, e22, e33, 2*e23, 2*e13, 2*e12]")
        e11, e22, e33, g23, g13, g12 = (
            _require_finite_scalar(v, f"strain_voigt[{i}]") for i, v in enumerate(strain_voigt)
        )
        law = self.resolve_law_ir(elasticity, default_name=self.name or "mel")
        if law["kind"] == "hexagonal":
            b1 = float(law["b1_pa"])  # type: ignore[arg-type]
            b2 = float(law["b2_pa"])  # type: ignore[arg-type]
            b3 = float(law["b3_pa"])  # type: ignore[arg-type]
            b4 = float(law["b4_pa"])  # type: ignore[arg-type]
            return (
                b1 * (e11 * m1 * m1 + g12 * m1 * m2 + e22 * m2 * m2 - (e11 + e22) / 3.0)
                + b2 * (e11 + e22) * (m3 * m3 - 1.0 / 3.0)
                + b3 * e33 * (m3 * m3 - 1.0 / 3.0)
                + b4 * (g13 * m1 * m3 + g23 * m2 * m3)
            )
        if law["kind"] == "cubic":
            b1 = float(law["b1"])  # type: ignore[arg-type]
            b2 = float(law["b2"])  # type: ignore[arg-type]
            return (
                b1 * (e11 * m1 * m1 + e22 * m2 * m2 + e33 * m3 * m3 - (e11 + e22 + e33) / 3.0)
                + b2 * (g12 * m1 * m2 + g23 * m2 * m3 + g13 * m1 * m3)
            )
        if elasticity is None:
            raise ValueError("isotropic magnetoelastic energy_density requires an elasticity tensor")
        c = elasticity.voigt_matrix_6x6()
        mu_voigt = (c[0][0] + c[1][1] + c[2][2] - c[0][1] - c[0][2] - c[1][2]
                    + 3.0 * (c[3][3] + c[4][4] + c[5][5])) / 15.0
        b_iso = -3.0 * float(law["lambda_s"]) * mu_voigt  # type: ignore[arg-type]
        return b_iso * (
            e11 * m1 * m1
            + e22 * m2 * m2
            + e33 * m3 * m3
            - (e11 + e22 + e33) / 3.0
            + g12 * m1 * m2
            + g23 * m2 * m3
            + g13 * m1 * m3
        )

    def to_module_ir(
        self,
        object_id: str,
        *,
        elasticity: Elasticity | None = None,
        module_id: str | None = None,
    ) -> dict[str, object]:
        oid = require_non_empty(object_id, "object_id")
        mid = require_non_empty(module_id, "module_id") if module_id is not None else f"{oid}:magnetoelastic"
        return {
            "id": mid,
            "object_id": oid,
            "law": self.resolve_law_ir(elasticity, default_name=f"{oid}_mel"),
            "include_lattice_rotation": self.include_rotation,
            "include_shape_rotation": self.include_shape_rotation,
            "shape_normal": list(self.shape_normal),
            "include_barnett_gyromagnetic": self.include_barnett_field,
            "anisotropy_reference": self.anisotropy_reference,
        }

    @classmethod
    def from_module_ir(cls, raw: Mapping[str, object]) -> tuple[str, str, MagnetoelasticCoupling]:
        if not isinstance(raw, Mapping):
            raise ValueError("magnetoelastic module payload must be a mapping")
        module_id = require_non_empty(str(raw.get("id") or ""), "magnetoelastic_module.id")
        object_id = require_non_empty(str(raw.get("object_id") or ""), "magnetoelastic_module.object_id")
        law = raw.get("law")
        if not isinstance(law, Mapping):
            raise ValueError("magnetoelastic_module.law must be an object")
        kind = str(law.get("kind") or "").strip().lower()
        law_name = str(law.get("name") or f"{object_id}_mel")
        raw_shape_normal = raw.get("shape_normal")
        common: dict[str, object] = {
            "kind": kind,
            "name": law_name,
            "include_rotation": _ir_bool(raw, "include_lattice_rotation", True, "magnetoelastic_module"),
            "include_shape_rotation": _ir_bool(raw, "include_shape_rotation", False, "magnetoelastic_module"),
            "shape_normal": (
                (0.0, 0.0, 1.0) if raw_shape_normal is None else raw_shape_normal
            ),
            "include_barnett_field": _ir_bool(raw, "include_barnett_gyromagnetic", False, "magnetoelastic_module"),
            "anisotropy_reference": str(raw.get("anisotropy_reference", "stress_free")),
        }
        if kind == "cubic":
            common["B1"] = float(law["b1"])  # type: ignore[arg-type]
            common["B2"] = float(law["b2"])  # type: ignore[arg-type]
        elif kind == "isotropic":
            common["lambda_s"] = float(law["lambda_s"])  # type: ignore[arg-type]
        elif kind == "hexagonal":
            common["B1"] = float(law["b1_pa"])  # type: ignore[arg-type]
            common["B2"] = float(law["b2_pa"])  # type: ignore[arg-type]
            common["B3"] = float(law["b3_pa"])  # type: ignore[arg-type]
            common["B4"] = float(law["b4_pa"])  # type: ignore[arg-type]
        else:
            raise ValueError(f"unsupported magnetoelastic law kind {kind!r}")
        return module_id, object_id, cls(**common)  # type: ignore[arg-type]

    @classmethod
    def isotropic(
        cls,
        *,
        lambda_s: float,
        name: str | None = None,
        include_rotation: bool = True,
        include_shape_rotation: bool = False,
        include_barnett_field: bool | None = None,
        include_barnett_gyromagnetic: bool | None = None,
        shape_normal: Sequence[float] = (0.0, 0.0, 1.0),
        anisotropy_reference: AnisotropyReference = "stress_free",
    ) -> MagnetoelasticCoupling:
        return cls(
            kind="isotropic",
            name=name,
            lambda_s=lambda_s,
            include_rotation=include_rotation,
            include_shape_rotation=include_shape_rotation,
            include_barnett_field=include_barnett_field,
            include_barnett_gyromagnetic=include_barnett_gyromagnetic,
            shape_normal=shape_normal,
            anisotropy_reference=anisotropy_reference,
        )

    @classmethod
    def cubic(
        cls,
        *,
        B1: float | None = None,
        B2: float | None = None,
        lambda_100: float | None = None,
        lambda_111: float | None = None,
        name: str | None = None,
        include_rotation: bool = True,
        include_shape_rotation: bool = False,
        include_barnett_field: bool | None = None,
        include_barnett_gyromagnetic: bool | None = None,
        shape_normal: Sequence[float] = (0.0, 0.0, 1.0),
        anisotropy_reference: AnisotropyReference = "stress_free",
    ) -> MagnetoelasticCoupling:
        return cls(
            kind="cubic",
            name=name,
            B1=B1,
            B2=B2,
            lambda_100=lambda_100,
            lambda_111=lambda_111,
            include_rotation=include_rotation,
            include_shape_rotation=include_shape_rotation,
            include_barnett_field=include_barnett_field,
            include_barnett_gyromagnetic=include_barnett_gyromagnetic,
            shape_normal=shape_normal,
            anisotropy_reference=anisotropy_reference,
        )

    @classmethod
    def hexagonal(
        cls,
        *,
        B1: float,
        B2: float,
        B3: float,
        B4: float,
        name: str | None = None,
        include_rotation: bool = True,
        include_shape_rotation: bool = False,
        include_barnett_field: bool | None = None,
        include_barnett_gyromagnetic: bool | None = None,
        shape_normal: Sequence[float] = (0.0, 0.0, 1.0),
        anisotropy_reference: AnisotropyReference = "stress_free",
    ) -> MagnetoelasticCoupling:
        return cls(
            kind="hexagonal",
            name=name,
            B1=B1,
            B2=B2,
            B3=B3,
            B4=B4,
            include_rotation=include_rotation,
            include_shape_rotation=include_shape_rotation,
            include_barnett_field=include_barnett_field,
            include_barnett_gyromagnetic=include_barnett_gyromagnetic,
            shape_normal=shape_normal,
            anisotropy_reference=anisotropy_reference,
        )


# ── Bound Problem-level module records ────────────────────


@dataclass(frozen=True, slots=True)
class ObjectElasticityModule:
    """Elasticity module bound to an explicit object identity in a Problem."""

    id: str
    object_id: str
    elasticity: Elasticity
    _auto_derived_from_material: bool = field(default=False, init=False, repr=False, compare=False)

    def __post_init__(self) -> None:
        object.__setattr__(self, "id", require_non_empty(self.id, "id"))
        object.__setattr__(self, "object_id", require_non_empty(self.object_id, "object_id"))
        if not isinstance(self.elasticity, Elasticity):
            raise TypeError("elasticity must be an Elasticity instance")

    def to_ir(self) -> dict[str, object]:
        return self.elasticity.to_module_ir(self.object_id, module_id=self.id)

    @classmethod
    def from_ir(cls, raw: Mapping[str, object]) -> ObjectElasticityModule:
        mid, oid, elasticity = Elasticity.from_module_ir(raw)
        return cls(id=mid, object_id=oid, elasticity=elasticity)


@dataclass(frozen=True, slots=True)
class ObjectMagnetoelasticModule:
    """Magnetoelastic coupling module bound to a ferromagnetic object in a Problem."""

    id: str
    object_id: str
    coupling: MagnetoelasticCoupling
    resolved_law: Mapping[str, object] | None = None
    _auto_derived_from_material: bool = field(default=False, init=False, repr=False, compare=False)

    def __post_init__(self) -> None:
        object.__setattr__(self, "id", require_non_empty(self.id, "id"))
        object.__setattr__(self, "object_id", require_non_empty(self.object_id, "object_id"))
        if not isinstance(self.coupling, MagnetoelasticCoupling):
            raise TypeError("coupling must be a MagnetoelasticCoupling instance")
        if self.resolved_law is not None:
            object.__setattr__(self, "resolved_law", dict(self.resolved_law))

    def to_ir(self, elasticity: Elasticity | None = None) -> dict[str, object]:
        if self.resolved_law is not None:
            return {
                "id": self.id,
                "object_id": self.object_id,
                "law": dict(self.resolved_law),
                "include_lattice_rotation": self.coupling.include_rotation,
                "include_shape_rotation": self.coupling.include_shape_rotation,
                "shape_normal": list(self.coupling.shape_normal),
                "include_barnett_gyromagnetic": self.coupling.include_barnett_field,
                "anisotropy_reference": self.coupling.anisotropy_reference,
            }
        return self.coupling.to_module_ir(self.object_id, elasticity=elasticity, module_id=self.id)

    @classmethod
    def from_ir(cls, raw: Mapping[str, object]) -> ObjectMagnetoelasticModule:
        mid, oid, coupling = MagnetoelasticCoupling.from_module_ir(raw)
        law = raw.get("law")
        return cls(
            id=mid,
            object_id=oid,
            coupling=coupling,
            resolved_law=dict(law) if isinstance(law, Mapping) else None,
        )


# ── Acoustic / optoacoustic drives ────────────────────────


@dataclass(frozen=True, slots=True)
class IdtSurfaceTraction:
    """Interdigital transducer (IDT) surface acoustic traction drive."""

    drive_id: str
    object_id: str
    surface: str
    center_m: tuple[float, float, float]
    direction: tuple[float, float, float]
    pitch_m: float
    finger_pairs: int
    metallization_ratio: float
    aperture_m: float
    traction_amplitude_pa: tuple[float, float, float]
    frequency_hz: float
    phase_rad: float = 0.0
    envelope: TimeEnvelope | None = None

    def __init__(
        self,
        *,
        drive_id: str,
        object_id: str,
        surface: str,
        center_m: Sequence[float],
        direction: Sequence[float],
        pitch_m: float,
        finger_pairs: int,
        metallization_ratio: float = 0.5,
        aperture_m: float,
        traction_amplitude_pa: Sequence[float],
        frequency_hz: float,
        phase_rad: float = 0.0,
        envelope: TimeEnvelope | Mapping[str, object] | None = None,
    ) -> None:
        object.__setattr__(self, "drive_id", require_non_empty(drive_id, "drive_id"))
        object.__setattr__(self, "object_id", require_non_empty(object_id, "object_id"))
        object.__setattr__(self, "surface", require_non_empty(surface, "surface"))
        object.__setattr__(self, "center_m", as_vector3(center_m, "center_m"))
        dir_vec = as_vector3(direction, "direction")
        if math.hypot(*dir_vec) <= 0.0:
            raise ValueError("direction must be non-zero")
        object.__setattr__(self, "direction", dir_vec)
        object.__setattr__(self, "pitch_m", _require_positive_scalar(pitch_m, "pitch_m"))
        if isinstance(finger_pairs, bool) or not isinstance(finger_pairs, int) or finger_pairs < 1:
            raise ValueError("finger_pairs must be an integer >= 1")
        object.__setattr__(self, "finger_pairs", finger_pairs)
        m_ratio = _require_positive_scalar(metallization_ratio, "metallization_ratio")
        if m_ratio >= 1.0:
            raise ValueError("metallization_ratio must be in (0, 1)")
        object.__setattr__(self, "metallization_ratio", m_ratio)
        object.__setattr__(self, "aperture_m", _require_positive_scalar(aperture_m, "aperture_m"))
        object.__setattr__(
            self, "traction_amplitude_pa", as_vector3(traction_amplitude_pa, "traction_amplitude_pa")
        )
        object.__setattr__(
            self, "frequency_hz", _require_non_negative_scalar(frequency_hz, "frequency_hz")
        )
        object.__setattr__(self, "phase_rad", _require_finite_scalar(phase_rad, "phase_rad"))
        if envelope is None:
            object.__setattr__(self, "envelope", None)
        elif isinstance(envelope, Mapping):
            object.__setattr__(self, "envelope", time_envelope_from_ir(envelope))
        else:
            _time_envelope_to_ir(envelope)
            object.__setattr__(self, "envelope", envelope)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "idt_surface_traction",
            "drive_id": self.drive_id,
            "object_id": self.object_id,
            "surface": self.surface,
            "center_m": list(self.center_m),
            "direction": list(self.direction),
            "pitch_m": self.pitch_m,
            "finger_pairs": self.finger_pairs,
            "metallization_ratio": self.metallization_ratio,
            "aperture_m": self.aperture_m,
            "traction_amplitude_pa": list(self.traction_amplitude_pa),
            "frequency_hz": self.frequency_hz,
            "phase_rad": self.phase_rad,
        }
        if self.envelope is not None:
            payload["envelope"] = _time_envelope_to_ir(self.envelope)
        return payload


@dataclass(frozen=True, slots=True)
class PicosecondLaserStrain:
    """Picosecond optoacoustic thermoelastic strain pulse drive."""

    drive_id: str
    object_id: str
    surface: str
    sigma_peak_pa: float
    absorption_depth_m: float
    spot_radius_m: float | None
    t0_s: float
    tau_rise_s: float
    tau_cool_s: float

    def __init__(
        self,
        *,
        drive_id: str,
        object_id: str,
        surface: str,
        sigma_peak_pa: float,
        absorption_depth_m: float,
        spot_radius_m: float | None = None,
        t0_s: float,
        tau_rise_s: float,
        tau_cool_s: float,
    ) -> None:
        object.__setattr__(self, "drive_id", require_non_empty(drive_id, "drive_id"))
        object.__setattr__(self, "object_id", require_non_empty(object_id, "object_id"))
        object.__setattr__(self, "surface", require_non_empty(surface, "surface"))
        object.__setattr__(self, "sigma_peak_pa", _require_finite_scalar(sigma_peak_pa, "sigma_peak_pa"))
        object.__setattr__(
            self,
            "absorption_depth_m",
            _require_positive_scalar(absorption_depth_m, "absorption_depth_m"),
        )
        object.__setattr__(
            self,
            "spot_radius_m",
            _require_positive_scalar(spot_radius_m, "spot_radius_m")
            if spot_radius_m is not None
            else None,
        )
        object.__setattr__(self, "t0_s", _require_finite_scalar(t0_s, "t0_s"))
        object.__setattr__(self, "tau_rise_s", _require_positive_scalar(tau_rise_s, "tau_rise_s"))
        object.__setattr__(self, "tau_cool_s", _require_positive_scalar(tau_cool_s, "tau_cool_s"))

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "picosecond_laser_strain",
            "drive_id": self.drive_id,
            "object_id": self.object_id,
            "surface": self.surface,
            "sigma_peak_pa": self.sigma_peak_pa,
            "absorption_depth_m": self.absorption_depth_m,
            "t0_s": self.t0_s,
            "tau_rise_s": self.tau_rise_s,
            "tau_cool_s": self.tau_cool_s,
        }
        if self.spot_radius_m is not None:
            payload["spot_radius_m"] = self.spot_radius_m
        return payload


@dataclass(frozen=True, slots=True)
class HarmonicSurfaceTraction:
    """Frequency-domain harmonic surface traction phasor ``[[re, im]; 3]`` [Pa]."""

    drive_id: str
    object_id: str
    surface: str
    traction_phasor_pa: tuple[tuple[float, float], tuple[float, float], tuple[float, float]]

    def __init__(
        self,
        *,
        drive_id: str,
        object_id: str,
        surface: str,
        traction_phasor_pa: Sequence[Sequence[float]],
    ) -> None:
        object.__setattr__(self, "drive_id", require_non_empty(drive_id, "drive_id"))
        object.__setattr__(self, "object_id", require_non_empty(object_id, "object_id"))
        object.__setattr__(self, "surface", require_non_empty(surface, "surface"))
        if len(traction_phasor_pa) != 3 or any(len(c) != 2 for c in traction_phasor_pa):
            raise ValueError("traction_phasor_pa must have shape (3, 2) of finite [re, im] pairs")
        phasor = tuple(
            (
                _require_finite_scalar(comp[0], f"traction_phasor_pa[{i}][0]"),
                _require_finite_scalar(comp[1], f"traction_phasor_pa[{i}][1]"),
            )
            for i, comp in enumerate(traction_phasor_pa)
        )
        object.__setattr__(self, "traction_phasor_pa", phasor)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "harmonic_surface_traction",
            "drive_id": self.drive_id,
            "object_id": self.object_id,
            "surface": self.surface,
            "traction_phasor_pa": [list(comp) for comp in self.traction_phasor_pa],
        }


AcousticDrive: TypeAlias = IdtSurfaceTraction | PicosecondLaserStrain | HarmonicSurfaceTraction


def acoustic_drive_from_ir(raw: Mapping[str, object]) -> AcousticDrive:
    if not isinstance(raw, Mapping):
        raise ValueError("acoustic drive payload must be a mapping")
    kind = str(raw.get("kind") or "").strip().lower()
    if kind == "idt_surface_traction":
        return IdtSurfaceTraction(
            drive_id=str(raw["drive_id"]),
            object_id=str(raw["object_id"]),
            surface=str(raw["surface"]),
            center_m=raw["center_m"],  # type: ignore[arg-type]
            direction=raw["direction"],  # type: ignore[arg-type]
            pitch_m=float(raw["pitch_m"]),  # type: ignore[arg-type]
            finger_pairs=int(raw["finger_pairs"]),  # type: ignore[arg-type]
            metallization_ratio=float(raw.get("metallization_ratio", 0.5)),  # type: ignore[arg-type]
            aperture_m=float(raw["aperture_m"]),  # type: ignore[arg-type]
            traction_amplitude_pa=raw["traction_amplitude_pa"],  # type: ignore[arg-type]
            frequency_hz=float(raw["frequency_hz"]),  # type: ignore[arg-type]
            phase_rad=float(raw.get("phase_rad", 0.0)),  # type: ignore[arg-type]
            envelope=raw.get("envelope"),  # type: ignore[arg-type]
        )
    if kind == "picosecond_laser_strain":
        spot = raw.get("spot_radius_m")
        return PicosecondLaserStrain(
            drive_id=str(raw["drive_id"]),
            object_id=str(raw["object_id"]),
            surface=str(raw["surface"]),
            sigma_peak_pa=float(raw["sigma_peak_pa"]),  # type: ignore[arg-type]
            absorption_depth_m=float(raw["absorption_depth_m"]),  # type: ignore[arg-type]
            spot_radius_m=float(spot) if spot is not None else None,  # type: ignore[arg-type]
            t0_s=float(raw["t0_s"]),  # type: ignore[arg-type]
            tau_rise_s=float(raw["tau_rise_s"]),  # type: ignore[arg-type]
            tau_cool_s=float(raw["tau_cool_s"]),  # type: ignore[arg-type]
        )
    if kind == "harmonic_surface_traction":
        return HarmonicSurfaceTraction(
            drive_id=str(raw["drive_id"]),
            object_id=str(raw["object_id"]),
            surface=str(raw["surface"]),
            traction_phasor_pa=raw["traction_phasor_pa"],  # type: ignore[arg-type]
        )
    raise ValueError(f"unsupported acoustic drive kind {kind!r}")


# ── Certified equilibrium mechanical state handoff ────────


@dataclass(frozen=True, slots=True)
class EquilibriumMechanicalState:
    """Equilibrium displacement for spectral linearization.

    Independent files require an explicitly supplied elastic residual. The
    previous-relax handoff takes the residual from the solver. An optional
    SHA-256 pin identifies the exact displacement file for either source.
    """

    u0_tensor_id: str
    eps0_tensor_id: str | None = None
    elastic_residual_norm: float | None = None
    u0_sha256: str | None = None

    def __post_init__(self) -> None:
        if not isinstance(self.u0_tensor_id, str):
            raise TypeError("u0_tensor_id must be a string")
        object.__setattr__(self, "u0_tensor_id", require_non_empty(self.u0_tensor_id, "u0_tensor_id"))
        if self.eps0_tensor_id is not None:
            if not isinstance(self.eps0_tensor_id, str):
                raise TypeError("eps0_tensor_id must be a string")
            object.__setattr__(
                self, "eps0_tensor_id", require_non_empty(self.eps0_tensor_id, "eps0_tensor_id")
            )
        residual = self.elastic_residual_norm
        if isinstance(residual, (str, bytes)):
            raise TypeError("elastic_residual_norm must be a number")
        if residual is None:
            if self.u0_tensor_id.casefold() != "stage_handoff:previous_relax":
                raise ValueError("elastic_residual_norm is required for an independent displacement file")
            # The orchestrator replaces this placeholder with the measured residual.
            residual = 0.0
        object.__setattr__(self, "elastic_residual_norm", _require_non_negative_scalar(residual, "elastic_residual_norm"))
        if self.u0_sha256 is not None:
            pin = self.u0_sha256
            if not isinstance(pin, str) or len(pin) != 64 or any(c not in "0123456789abcdefABCDEF" for c in pin):
                raise ValueError("u0_sha256 must contain 64 hexadecimal digits")
            object.__setattr__(self, "u0_sha256", pin.lower())

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "u0_tensor_id": self.u0_tensor_id,
            "elastic_residual_norm": self.elastic_residual_norm,
        }
        if self.eps0_tensor_id is not None:
            payload["eps0_tensor_id"] = self.eps0_tensor_id
        if self.u0_sha256 is not None:
            payload["u0_sha256"] = self.u0_sha256
        return payload

    @classmethod
    def from_ir(cls, raw: Mapping[str, object]) -> EquilibriumMechanicalState:
        if not isinstance(raw, Mapping):
            raise ValueError("equilibrium_mechanical_state payload must be a mapping")
        allowed = {"u0_tensor_id", "eps0_tensor_id", "elastic_residual_norm", "u0_sha256"}
        for key in raw:
            if key not in allowed:
                raise ValueError(f"unsupported equilibrium_mechanical_state field {key!r}")
        if "u0_tensor_id" not in raw:
            raise ValueError("equilibrium_mechanical_state requires u0_tensor_id")
        # Pass JSON values through the constructor without coercion. In
        # particular, float(False) would certify a missing residual as zero.
        return cls(**raw)  # type: ignore[arg-type]


# ── Catalog property conversion helpers ───────────────────

_CATALOG_ELASTIC_SYMMETRIES = frozenset({
    "isotropic",
    "cubic",
    "hexagonal",
    "trigonal_3m",
    "tetragonal_4mmm",
    "orthorhombic",
    "anisotropic",
})
_CATALOG_MAGNETIC_KEYS = ("Ms", "Aex", "alpha", "Dind", "Dbulk")
_CATALOG_MECHANICAL_STIFFNESS_KEYS = (
    "youngs_modulus_pa",
    "poissons_ratio",
    "c11_pa",
    "c12_pa",
    "c44_pa",
    "c13_pa",
    "c33_pa",
    "c14_pa",
    "c22_pa",
    "c23_pa",
    "c55_pa",
    "c66_pa",
    "voigt_21_pa",
)
_CATALOG_MAGNETOELASTIC_KEYS = (
    "magnetoelastic_kind",
    "b1_j_m3",
    "b2_j_m3",
    "b3_j_m3",
    "b4_j_m3",
    "lambda_s",
    "lambda_100",
    "lambda_111",
    "anisotropy_reference",
    "include_lattice_rotation",
)


def _infer_elastic_symmetry(
    *,
    symmetry: str | None,
    E: float | None,
    nu: float | None,
    C13: float | None,
    C33: float | None,
    C14: float | None,
    C22: float | None,
    C23: float | None,
    C55: float | None,
    C66: float | None,
    voigt_21: Sequence[float] | None,
) -> ElasticSymmetry:
    if symmetry is not None:
        raw = str(symmetry).strip().lower()
        resolved = _SYMMETRY_ALIASES.get(raw)
        if resolved is None:
            raise ValueError(
                f"Elasticity symmetry must be one of isotropic, cubic, hexagonal, "
                f"trigonal_3m, tetragonal_4mmm, orthorhombic, general_anisotropic; got {symmetry!r}"
            )
        return resolved
    if E is not None or nu is not None:
        return "isotropic"
    if C14 is not None:
        return "trigonal_3m"
    if C22 is not None or C23 is not None or C55 is not None:
        return "orthorhombic"
    if C66 is not None:
        return "tetragonal_4mmm"
    if C13 is not None or C33 is not None:
        return "hexagonal"
    if voigt_21 is not None:
        return "anisotropic"
    return "cubic"


def mechanical_damping_to_catalog_properties(
    damping: MechanicalDampingSpec | None,
) -> dict[str, Any]:
    """Serialize a ``MechanicalDampingSpec`` into canonical v2.1 catalog property keys."""
    if damping is None or isinstance(damping, NoMechanicalDamping):
        return {}
    if isinstance(damping, MassProportionalDamping):
        return {"mechanical_damping_eta_m_per_s": float(damping.eta_m_per_s)}
    if isinstance(damping, KelvinVoigtDamping):
        if damping.viscosity_voigt_pa_s is not None:
            return {
                "mechanical_damping": {
                    "kind": "kelvin_voigt",
                    "viscosity_voigt_pa_s": [float(v) for v in damping.viscosity_voigt_pa_s],
                }
            }
        assert damping.fQ_longitudinal is not None and damping.fQ_transverse is not None
        return {
            "mechanical_damping": {
                "kind": "kelvin_voigt",
                "fq_longitudinal_hz": float(damping.fQ_longitudinal),
                "fq_transverse_hz": float(damping.fQ_transverse),
            }
        }
    if isinstance(damping, RayleighDamping):
        return {
            "mechanical_damping": {
                "kind": "rayleigh",
                "alpha_r_per_s": float(damping.alpha_r_per_s),
                "beta_r_s": float(damping.beta_r_s),
            }
        }
    if isinstance(damping, CombinedMechanicalDamping):
        return {
            "mechanical_damping": {
                "kind": "combined",
                "eta_m_per_s": float(damping.eta_m_per_s),
                "viscosity_voigt_pa_s": [float(v) for v in damping.viscosity_voigt_pa_s],
            }
        }
    raise TypeError(f"unsupported mechanical damping spec {type(damping).__name__}")


def mechanical_damping_from_catalog_properties(
    properties: Mapping[str, Any],
) -> MechanicalDampingSpec | None:
    """Parse and validate mechanical damping from catalog properties (enforcing legacy coexistence)."""
    if not isinstance(properties, Mapping):
        raise ValueError("catalog properties must be a mapping")
    raw_eta = properties.get("mechanical_damping_eta_m_per_s")
    raw_md = properties.get("mechanical_damping")

    eta_val: float | None = None
    if raw_eta is not None:
        eta_val = _require_non_negative_scalar(raw_eta, "mechanical_damping_eta_m_per_s")

    md_kind: str | None = None
    md_spec: MechanicalDampingSpec | None = None
    if raw_md is not None:
        if not isinstance(raw_md, Mapping):
            raise ValueError("mechanical_damping must be a mapping")
        raw_kind = raw_md.get("kind")
        if not isinstance(raw_kind, str) or not raw_kind.strip():
            raise ValueError("mechanical_damping.kind must be a non-empty string")
        md_kind = raw_kind.strip().lower()
        if md_kind == "none":
            extra = sorted(set(raw_md) - {"kind"})
            if extra:
                raise ValueError(f"mechanical_damping kind='none' has unsupported fields: {', '.join(extra)}")
            md_spec = None
        elif md_kind == "mass_proportional":
            extra = sorted(set(raw_md) - {"kind", "eta_m_per_s"})
            if extra:
                raise ValueError(
                    f"mechanical_damping kind='mass_proportional' has unsupported fields: {', '.join(extra)}"
                )
            if raw_md.get("eta_m_per_s") is None:
                raise ValueError("mechanical_damping kind='mass_proportional' requires eta_m_per_s")
            md_spec = MassProportionalDamping(
                eta_m_per_s=_require_non_negative_scalar(
                    raw_md["eta_m_per_s"], "mechanical_damping.eta_m_per_s"
                )
            )
        elif md_kind == "kelvin_voigt":
            extra = sorted(
                set(raw_md) - {"kind", "viscosity_voigt_pa_s", "fq_longitudinal_hz", "fq_transverse_hz"}
            )
            if extra:
                raise ValueError(
                    f"mechanical_damping kind='kelvin_voigt' has unsupported fields: {', '.join(extra)}"
                )
            visc = raw_md.get("viscosity_voigt_pa_s")
            fq_l = raw_md.get("fq_longitudinal_hz")
            fq_t = raw_md.get("fq_transverse_hz")
            has_visc = visc is not None
            has_fq_l = fq_l is not None
            has_fq_t = fq_t is not None
            if has_visc and not has_fq_l and not has_fq_t:
                if not isinstance(visc, Sequence) or isinstance(visc, (str, bytes)):
                    raise ValueError(
                        "mechanical_damping.viscosity_voigt_pa_s must be a sequence of 21 finite numbers"
                    )
                md_spec = KelvinVoigtDamping(viscosity_voigt_pa_s=visc)
            elif not has_visc and has_fq_l and has_fq_t:
                md_spec = KelvinVoigtDamping.from_fQ(
                    fQ_longitudinal=_require_positive_scalar(
                        fq_l, "mechanical_damping.fq_longitudinal_hz"
                    ),
                    fQ_transverse=_require_positive_scalar(
                        fq_t, "mechanical_damping.fq_transverse_hz"
                    ),
                )
            else:
                raise ValueError(
                    "kelvin_voigt mechanical_damping requires either viscosity_voigt_pa_s "
                    "or both fq_longitudinal_hz and fq_transverse_hz, not both"
                )
        elif md_kind == "rayleigh":
            extra = sorted(set(raw_md) - {"kind", "alpha_r_per_s", "beta_r_s"})
            if extra:
                raise ValueError(
                    f"mechanical_damping kind='rayleigh' has unsupported fields: {', '.join(extra)}"
                )
            if raw_md.get("alpha_r_per_s") is None or raw_md.get("beta_r_s") is None:
                raise ValueError("mechanical_damping kind='rayleigh' requires alpha_r_per_s and beta_r_s")
            md_spec = RayleighDamping(
                alpha_r_per_s=_require_non_negative_scalar(
                    raw_md["alpha_r_per_s"], "mechanical_damping.alpha_r_per_s"
                ),
                beta_r_s=_require_non_negative_scalar(
                    raw_md["beta_r_s"], "mechanical_damping.beta_r_s"
                ),
            )
        elif md_kind == "combined":
            extra = sorted(set(raw_md) - {"kind", "eta_m_per_s", "viscosity_voigt_pa_s"})
            if extra:
                raise ValueError(
                    f"mechanical_damping kind='combined' has unsupported fields: {', '.join(extra)}"
                )
            if raw_md.get("eta_m_per_s") is None or raw_md.get("viscosity_voigt_pa_s") is None:
                raise ValueError(
                    "mechanical_damping kind='combined' requires eta_m_per_s and viscosity_voigt_pa_s"
                )
            visc = raw_md["viscosity_voigt_pa_s"]
            if not isinstance(visc, Sequence) or isinstance(visc, (str, bytes)):
                raise ValueError(
                    "mechanical_damping.viscosity_voigt_pa_s must be a sequence of 21 finite numbers"
                )
            md_spec = CombinedMechanicalDamping(
                eta_m_per_s=_require_non_negative_scalar(
                    raw_md["eta_m_per_s"], "mechanical_damping.eta_m_per_s"
                ),
                viscosity_voigt_pa_s=visc,
            )
        else:
            raise ValueError(f"unsupported mechanical_damping kind {md_kind!r}")

    if eta_val is not None and raw_md is not None:
        if md_kind == "none" and eta_val == 0.0:
            return None
        if (
            md_kind == "mass_proportional"
            and isinstance(md_spec, MassProportionalDamping)
            and abs(eta_val - md_spec.eta_m_per_s)
            <= 1.0e-12 * max(abs(eta_val), abs(md_spec.eta_m_per_s)) + 1.0e-15
        ):
            return md_spec
        raise ValueError(
            "conflicting mechanical_damping and mechanical_damping_eta_m_per_s; specify only one"
        )

    if raw_md is not None:
        return md_spec
    if eta_val is not None:
        return MassProportionalDamping(eta_m_per_s=eta_val)
    return None


def elasticity_to_catalog_properties(elasticity: Elasticity) -> dict[str, Any]:
    """Serialize an ``Elasticity`` into Section 2.1–2.3 catalog property keys."""
    if elasticity.symmetry not in _CATALOG_ELASTIC_SYMMETRIES:
        raise ValueError(
            f"Catalog properties only support symmetries {sorted(_CATALOG_ELASTIC_SYMMETRIES)!r}; "
            f"got {elasticity.symmetry!r}"
        )
    props: dict[str, Any] = {
        "density_kg_m3": float(elasticity.rho),
        "elastic_symmetry": elasticity.symmetry,
    }
    if elasticity.symmetry == "isotropic":
        if elasticity.E is None or elasticity.nu is None:
            raise ValueError("isotropic Elasticity must have finite (E, nu) for catalog properties")
        props["youngs_modulus_pa"] = float(elasticity.E)
        props["poissons_ratio"] = float(elasticity.nu)
    elif elasticity.symmetry == "cubic":
        props["c11_pa"] = float(elasticity.C11)  # type: ignore[arg-type]
        props["c12_pa"] = float(elasticity.C12)  # type: ignore[arg-type]
        props["c44_pa"] = float(elasticity.C44)  # type: ignore[arg-type]
    elif elasticity.symmetry == "hexagonal":
        props["c11_pa"] = float(elasticity.C11)  # type: ignore[arg-type]
        props["c12_pa"] = float(elasticity.C12)  # type: ignore[arg-type]
        props["c13_pa"] = float(elasticity.C13)  # type: ignore[arg-type]
        props["c33_pa"] = float(elasticity.C33)  # type: ignore[arg-type]
        props["c44_pa"] = float(elasticity.C44)  # type: ignore[arg-type]
    elif elasticity.symmetry == "trigonal_3m":
        props["c11_pa"] = float(elasticity.C11)  # type: ignore[arg-type]
        props["c12_pa"] = float(elasticity.C12)  # type: ignore[arg-type]
        props["c13_pa"] = float(elasticity.C13)  # type: ignore[arg-type]
        props["c14_pa"] = float(elasticity.C14)  # type: ignore[arg-type]
        props["c33_pa"] = float(elasticity.C33)  # type: ignore[arg-type]
        props["c44_pa"] = float(elasticity.C44)  # type: ignore[arg-type]
    elif elasticity.symmetry == "tetragonal_4mmm":
        props["c11_pa"] = float(elasticity.C11)  # type: ignore[arg-type]
        props["c12_pa"] = float(elasticity.C12)  # type: ignore[arg-type]
        props["c13_pa"] = float(elasticity.C13)  # type: ignore[arg-type]
        props["c33_pa"] = float(elasticity.C33)  # type: ignore[arg-type]
        props["c44_pa"] = float(elasticity.C44)  # type: ignore[arg-type]
        props["c66_pa"] = float(elasticity.C66)  # type: ignore[arg-type]
    elif elasticity.symmetry == "orthorhombic":
        props["c11_pa"] = float(elasticity.C11)  # type: ignore[arg-type]
        props["c12_pa"] = float(elasticity.C12)  # type: ignore[arg-type]
        props["c13_pa"] = float(elasticity.C13)  # type: ignore[arg-type]
        props["c22_pa"] = float(elasticity.C22)  # type: ignore[arg-type]
        props["c23_pa"] = float(elasticity.C23)  # type: ignore[arg-type]
        props["c33_pa"] = float(elasticity.C33)  # type: ignore[arg-type]
        props["c44_pa"] = float(elasticity.C44)  # type: ignore[arg-type]
        props["c55_pa"] = float(elasticity.C55)  # type: ignore[arg-type]
        props["c66_pa"] = float(elasticity.C66)  # type: ignore[arg-type]
    elif elasticity.symmetry == "anisotropic":
        if elasticity.voigt_21 is None:
            raise ValueError("anisotropic Elasticity must have voigt_21 for catalog properties")
        props["voigt_21_pa"] = [float(v) for v in elasticity.voigt_21]

    if elasticity.crystal_axes is not None:
        props["crystal_rotation_so3"] = elasticity.crystal_axes.to_ir()

    props.update(mechanical_damping_to_catalog_properties(elasticity.damping))
    return props


def elasticity_from_catalog_properties(properties: Mapping[str, Any]) -> Elasticity:
    """Build a Born-validated ``Elasticity`` from Section 2.1–2.3 catalog properties."""
    if not isinstance(properties, Mapping):
        raise ValueError("catalog properties must be a mapping")
    rho = properties.get("density_kg_m3")
    if rho is None:
        raise ValueError("catalog properties require density_kg_m3")
    raw_sym = properties.get("elastic_symmetry")
    if not isinstance(raw_sym, str) or not raw_sym.strip():
        raise ValueError("catalog properties require elastic_symmetry")
    normalized_sym = _SYMMETRY_ALIASES.get(raw_sym.strip().lower())
    if normalized_sym not in _CATALOG_ELASTIC_SYMMETRIES:
        raise ValueError(
            "catalog elastic_symmetry must be one of isotropic, cubic, hexagonal, "
            f"trigonal_3m, tetragonal_4mmm, orthorhombic, anisotropic; got {raw_sym!r}"
        )

    expected_by_sym: dict[str, set[str]] = {
        "isotropic": {"youngs_modulus_pa", "poissons_ratio"},
        "cubic": {"c11_pa", "c12_pa", "c44_pa"},
        "hexagonal": {"c11_pa", "c12_pa", "c13_pa", "c33_pa", "c44_pa"},
        "trigonal_3m": {"c11_pa", "c12_pa", "c13_pa", "c14_pa", "c33_pa", "c44_pa"},
        "tetragonal_4mmm": {"c11_pa", "c12_pa", "c13_pa", "c33_pa", "c44_pa", "c66_pa"},
        "orthorhombic": {
            "c11_pa",
            "c12_pa",
            "c13_pa",
            "c22_pa",
            "c23_pa",
            "c33_pa",
            "c44_pa",
            "c55_pa",
            "c66_pa",
        },
        "anisotropic": {"voigt_21_pa"},
    }
    allowed_stiffness = expected_by_sym[normalized_sym]
    for key in _CATALOG_MECHANICAL_STIFFNESS_KEYS:
        if key not in allowed_stiffness and properties.get(key) is not None:
            raise ValueError(
                f"elastic_symmetry={normalized_sym!r} forbids stiffness constant {key!r}"
            )

    raw_rot = properties.get("crystal_rotation_so3")
    crystal_axes: CrystalOrientation | None = None
    if raw_rot is not None:
        if (
            not isinstance(raw_rot, Sequence)
            or isinstance(raw_rot, (str, bytes))
            or any(not isinstance(row, Sequence) or isinstance(row, (str, bytes)) for row in raw_rot)
        ):
            raise ValueError("crystal_rotation_so3 must be a 3x3 sequence")
        crystal_axes = CrystalOrientation.from_matrix(raw_rot)

    damping = mechanical_damping_from_catalog_properties(properties)

    if normalized_sym == "isotropic":
        return Elasticity(
            symmetry="isotropic",
            rho=rho,  # type: ignore[arg-type]
            E=properties.get("youngs_modulus_pa"),  # type: ignore[arg-type]
            nu=properties.get("poissons_ratio"),  # type: ignore[arg-type]
            crystal_axes=crystal_axes,
            damping=damping,
        )
    if normalized_sym == "cubic":
        return Elasticity(
            symmetry="cubic",
            rho=rho,  # type: ignore[arg-type]
            C11=properties.get("c11_pa"),  # type: ignore[arg-type]
            C12=properties.get("c12_pa"),  # type: ignore[arg-type]
            C44=properties.get("c44_pa"),  # type: ignore[arg-type]
            crystal_axes=crystal_axes,
            damping=damping,
        )
    if normalized_sym == "hexagonal":
        return Elasticity(
            symmetry="hexagonal",
            rho=rho,  # type: ignore[arg-type]
            C11=properties.get("c11_pa"),  # type: ignore[arg-type]
            C12=properties.get("c12_pa"),  # type: ignore[arg-type]
            C13=properties.get("c13_pa"),  # type: ignore[arg-type]
            C33=properties.get("c33_pa"),  # type: ignore[arg-type]
            C44=properties.get("c44_pa"),  # type: ignore[arg-type]
            crystal_axes=crystal_axes,
            damping=damping,
        )
    if normalized_sym == "trigonal_3m":
        return Elasticity(
            symmetry="trigonal_3m",
            rho=rho,  # type: ignore[arg-type]
            C11=properties.get("c11_pa"),  # type: ignore[arg-type]
            C12=properties.get("c12_pa"),  # type: ignore[arg-type]
            C13=properties.get("c13_pa"),  # type: ignore[arg-type]
            C14=properties.get("c14_pa"),  # type: ignore[arg-type]
            C33=properties.get("c33_pa"),  # type: ignore[arg-type]
            C44=properties.get("c44_pa"),  # type: ignore[arg-type]
            crystal_axes=crystal_axes,
            damping=damping,
        )
    if normalized_sym == "tetragonal_4mmm":
        return Elasticity(
            symmetry="tetragonal_4mmm",
            rho=rho,  # type: ignore[arg-type]
            C11=properties.get("c11_pa"),  # type: ignore[arg-type]
            C12=properties.get("c12_pa"),  # type: ignore[arg-type]
            C13=properties.get("c13_pa"),  # type: ignore[arg-type]
            C33=properties.get("c33_pa"),  # type: ignore[arg-type]
            C44=properties.get("c44_pa"),  # type: ignore[arg-type]
            C66=properties.get("c66_pa"),  # type: ignore[arg-type]
            crystal_axes=crystal_axes,
            damping=damping,
        )
    if normalized_sym == "orthorhombic":
        return Elasticity(
            symmetry="orthorhombic",
            rho=rho,  # type: ignore[arg-type]
            C11=properties.get("c11_pa"),  # type: ignore[arg-type]
            C12=properties.get("c12_pa"),  # type: ignore[arg-type]
            C13=properties.get("c13_pa"),  # type: ignore[arg-type]
            C22=properties.get("c22_pa"),  # type: ignore[arg-type]
            C23=properties.get("c23_pa"),  # type: ignore[arg-type]
            C33=properties.get("c33_pa"),  # type: ignore[arg-type]
            C44=properties.get("c44_pa"),  # type: ignore[arg-type]
            C55=properties.get("c55_pa"),  # type: ignore[arg-type]
            C66=properties.get("c66_pa"),  # type: ignore[arg-type]
            crystal_axes=crystal_axes,
            damping=damping,
        )
    raw_voigt_21 = properties.get("voigt_21_pa")
    if raw_voigt_21 is not None and (
        not isinstance(raw_voigt_21, Sequence) or isinstance(raw_voigt_21, (str, bytes))
    ):
        raise ValueError("voigt_21_pa must be a sequence of 21 finite numbers")
    return Elasticity(
        symmetry="anisotropic",
        rho=rho,  # type: ignore[arg-type]
        voigt_21=raw_voigt_21,  # type: ignore[arg-type]
        crystal_axes=crystal_axes,
        damping=damping,
    )


def coupling_to_catalog_properties(coupling: MagnetoelasticCoupling) -> dict[str, Any]:
    """Serialize a ``MagnetoelasticCoupling`` into Section 2.2 catalog property keys."""
    props: dict[str, Any] = {"magnetoelastic_kind": coupling.kind}
    if coupling.kind == "isotropic":
        props["lambda_s"] = float(coupling.lambda_s)  # type: ignore[arg-type]
    elif coupling.kind == "cubic":
        if coupling.B1 is not None:
            props["b1_j_m3"] = float(coupling.B1)
        if coupling.lambda_100 is not None:
            props["lambda_100"] = float(coupling.lambda_100)
        if coupling.B2 is not None:
            props["b2_j_m3"] = float(coupling.B2)
        if coupling.lambda_111 is not None:
            props["lambda_111"] = float(coupling.lambda_111)
    elif coupling.kind == "hexagonal":
        props["b1_j_m3"] = float(coupling.B1)  # type: ignore[arg-type]
        props["b2_j_m3"] = float(coupling.B2)  # type: ignore[arg-type]
        props["b3_j_m3"] = float(coupling.B3)  # type: ignore[arg-type]
        props["b4_j_m3"] = float(coupling.B4)  # type: ignore[arg-type]
    props["anisotropy_reference"] = coupling.anisotropy_reference
    props["include_lattice_rotation"] = bool(coupling.include_rotation)
    return props


def coupling_from_catalog_properties(
    name: str,
    properties: Mapping[str, Any],
) -> MagnetoelasticCoupling:
    """Build a validated ``MagnetoelasticCoupling`` from Section 2.2 catalog properties."""
    if not isinstance(properties, Mapping):
        raise ValueError("catalog properties must be a mapping")
    raw_kind = properties.get("magnetoelastic_kind")
    if not isinstance(raw_kind, str) or not raw_kind.strip():
        raise ValueError("catalog properties require magnetoelastic_kind")
    kind = raw_kind.strip().lower()
    raw_ref = properties.get("anisotropy_reference")
    anisotropy_reference = "stress_free" if raw_ref is None else str(raw_ref).strip().lower()
    raw_rot = properties.get("include_lattice_rotation")
    if raw_rot is None:
        include_rotation = True
    elif isinstance(raw_rot, bool):
        include_rotation = raw_rot
    else:
        raise ValueError("include_lattice_rotation must be a bool")

    if kind == "cubic":
        has_b1 = properties.get("b1_j_m3") is not None
        has_l100 = properties.get("lambda_100") is not None
        has_b2 = properties.get("b2_j_m3") is not None
        has_l111 = properties.get("lambda_111") is not None
        if has_b1 == has_l100:
            raise ValueError(
                "cubic magnetoelastic coupling requires exactly one of b1_j_m3 or lambda_100"
            )
        if has_b2 == has_l111:
            raise ValueError(
                "cubic magnetoelastic coupling requires exactly one of b2_j_m3 or lambda_111"
            )

    return MagnetoelasticCoupling(
        kind=kind,  # type: ignore[arg-type]
        name=f"{require_non_empty(name, 'name')}_mel",
        B1=properties.get("b1_j_m3"),  # type: ignore[arg-type]
        B2=properties.get("b2_j_m3"),  # type: ignore[arg-type]
        B3=properties.get("b3_j_m3"),  # type: ignore[arg-type]
        B4=properties.get("b4_j_m3"),  # type: ignore[arg-type]
        lambda_s=properties.get("lambda_s"),  # type: ignore[arg-type]
        lambda_100=properties.get("lambda_100"),  # type: ignore[arg-type]
        lambda_111=properties.get("lambda_111"),  # type: ignore[arg-type]
        include_rotation=include_rotation,
        anisotropy_reference=anisotropy_reference,  # type: ignore[arg-type]
    )


def _validate_magnetoelastic_compatibility(
    elasticity: Elasticity,
    coupling: MagnetoelasticCoupling,
    *,
    name: str,
) -> None:
    if coupling.kind == "isotropic" and elasticity.symmetry != "isotropic":
        raise ValueError(
            f"MagnetoelasticMaterial {name!r}: isotropic magnetoelastic coupling requires "
            f"isotropic elasticity, got symmetry={elasticity.symmetry!r}"
        )
    if coupling.requires_elasticity_for_conversion():
        coupling.resolve_law_ir(elasticity, default_name=f"{name}_mel")


# ── First-class ElasticMaterial (v1 + v2) & MagnetoelasticMaterial ────


class ElasticMaterial:
    """First-class elastic solid material (``material_class == 'elastic_solid'``).

    Preserves 100% v1 cubic positional/keyword signature compatibility while
    supporting all v2 symmetries (``isotropic``, ``cubic``, ``hexagonal``,
    ``trigonal_3m``, ``tetragonal_4mmm``, ``orthorhombic``, ``general_anisotropic``),
    crystal orientation, mechanical damping, thermal bath, and absorbing boundary,
    or wrapping an existing :class:`Elasticity` instance.
    """

    material_class: Literal["elastic_solid"] = "elastic_solid"

    def __init__(
        self,
        name: str,
        C11: float | None = None,
        C12: float | None = None,
        C44: float | None = None,
        rho: float | None = None,
        eta_mech: float | None = None,
        *,
        symmetry: ElasticSymmetry | Literal["general_anisotropic"] | None = None,
        E: float | None = None,
        nu: float | None = None,
        C13: float | None = None,
        C33: float | None = None,
        C14: float | None = None,
        C22: float | None = None,
        C23: float | None = None,
        C55: float | None = None,
        C66: float | None = None,
        voigt_21: Sequence[float] | None = None,
        crystal_axes: CrystalOrientation | None = None,
        damping: MechanicalDampingSpec | None = None,
        thermal_bath: bool = False,
        absorbing_boundary: SpatialAbsorbingLayer | None = None,
        kinematics: ElasticKinematics | None = None,
        constitutive_model: FiniteStrainConstitutiveModel | None = None,
        elasticity: Elasticity | None = None,
    ) -> None:
        resolved_name = require_non_empty(name, "name")
        if elasticity is not None:
            if not isinstance(elasticity, Elasticity):
                raise TypeError("ElasticMaterial elasticity must be an Elasticity instance")
            conflicting = [
                key
                for key, val in (
                    ("C11", C11),
                    ("C12", C12),
                    ("C44", C44),
                    ("rho", rho),
                    ("eta_mech", eta_mech),
                    ("symmetry", symmetry),
                    ("E", E),
                    ("nu", nu),
                    ("C13", C13),
                    ("C33", C33),
                    ("C14", C14),
                    ("C22", C22),
                    ("C23", C23),
                    ("C55", C55),
                    ("C66", C66),
                    ("voigt_21", voigt_21),
                    ("crystal_axes", crystal_axes),
                    ("damping", damping),
                    ("absorbing_boundary", absorbing_boundary),
                    ("kinematics", kinematics),
                    ("constitutive_model", constitutive_model),
                )
                if val is not None
            ]
            if thermal_bath is not False:
                conflicting.append("thermal_bath")
            if conflicting:
                raise ValueError(
                    "ElasticMaterial cannot combine elasticity=... with stiffness/option kwargs: "
                    + ", ".join(conflicting)
                )
            resolved_elasticity = elasticity
        else:
            if eta_mech is not None and damping is not None:
                raise ValueError("ElasticMaterial accepts either eta_mech or damping, not both")
            if rho is None:
                raise ValueError("ElasticMaterial requires rho")
            resolved_damping: MechanicalDampingSpec | None = (
                MassProportionalDamping(eta_m_per_s=_require_non_negative_scalar(eta_mech, "eta_mech"))
                if eta_mech is not None
                else damping
            )
            resolved_sym = _infer_elastic_symmetry(
                symmetry=symmetry,
                E=E,
                nu=nu,
                C13=C13,
                C33=C33,
                C14=C14,
                C22=C22,
                C23=C23,
                C55=C55,
                C66=C66,
                voigt_21=voigt_21,
            )
            resolved_elasticity = Elasticity(
                symmetry=resolved_sym,
                rho=rho,
                C11=C11,
                C12=C12,
                C13=C13,
                C14=C14,
                C22=C22,
                C23=C23,
                C33=C33,
                C44=C44,
                C55=C55,
                C66=C66,
                E=E,
                nu=nu,
                voigt_21=voigt_21,
                crystal_axes=crystal_axes,
                damping=resolved_damping,
                thermal_bath=thermal_bath,
                absorbing_boundary=absorbing_boundary,
                kinematics="small_strain" if kinematics is None else kinematics,
                constitutive_model=(
                    "saint_venant_kirchhoff" if constitutive_model is None else constitutive_model
                ),
            )

        resolved_eta = (
            resolved_elasticity.damping.eta_m_per_s
            if isinstance(resolved_elasticity.damping, MassProportionalDamping)
            else None
        )
        object.__setattr__(self, "name", resolved_name)
        object.__setattr__(self, "_elasticity", resolved_elasticity)
        object.__setattr__(self, "symmetry", resolved_elasticity.symmetry)
        object.__setattr__(self, "rho", resolved_elasticity.rho)
        object.__setattr__(self, "C11", resolved_elasticity.C11)
        object.__setattr__(self, "C12", resolved_elasticity.C12)
        object.__setattr__(self, "C44", resolved_elasticity.C44)
        object.__setattr__(self, "C13", resolved_elasticity.C13)
        object.__setattr__(self, "C33", resolved_elasticity.C33)
        object.__setattr__(self, "C14", resolved_elasticity.C14)
        object.__setattr__(self, "C22", resolved_elasticity.C22)
        object.__setattr__(self, "C23", resolved_elasticity.C23)
        object.__setattr__(self, "C55", resolved_elasticity.C55)
        object.__setattr__(self, "C66", resolved_elasticity.C66)
        object.__setattr__(self, "E", resolved_elasticity.E)
        object.__setattr__(self, "nu", resolved_elasticity.nu)
        object.__setattr__(self, "voigt_21", resolved_elasticity.voigt_21)
        object.__setattr__(self, "crystal_axes", resolved_elasticity.crystal_axes)
        object.__setattr__(self, "damping", resolved_elasticity.damping)
        object.__setattr__(self, "thermal_bath", resolved_elasticity.thermal_bath)
        object.__setattr__(self, "absorbing_boundary", resolved_elasticity.absorbing_layer)
        object.__setattr__(self, "kinematics", resolved_elasticity.kinematics)
        object.__setattr__(self, "constitutive_model", resolved_elasticity.constitutive_model)
        object.__setattr__(self, "eta_mech", resolved_eta)

    def __setattr__(self, name: str, value: object) -> None:
        raise AttributeError(f"ElasticMaterial is immutable; cannot set attribute {name!r}")

    def __delattr__(self, name: str) -> None:
        raise AttributeError(f"ElasticMaterial is immutable; cannot delete attribute {name!r}")

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, ElasticMaterial):
            return NotImplemented
        return (
            self.name == other.name
            and self._elasticity.to_module_ir("_eq") == other._elasticity.to_module_ir("_eq")
        )

    def __repr__(self) -> str:
        return f"ElasticMaterial({self.name!r}, symmetry={self.symmetry!r}, rho={self.rho!r})"

    def to_elasticity(self) -> Elasticity:
        return self._elasticity

    def to_module_ir(self, object_id: str, *, module_id: str | None = None) -> dict[str, Any]:
        return self._elasticity.to_module_ir(object_id, module_id=module_id)

    def to_ir(self) -> dict[str, Any]:
        voigt = self._elasticity.voigt_matrix_6x6()
        c11 = self.C11 if self.C11 is not None else voigt[0][0]
        c12 = self.C12 if self.C12 is not None else voigt[0][1]
        c44 = self.C44 if self.C44 is not None else voigt[3][3]
        ir: dict[str, Any] = {
            "name": self.name,
            "c11": c11,
            "c12": c12,
            "c44": c44,
            "density": self.rho,
        }
        if self.eta_mech is not None:
            ir["mechanical_damping"] = self.eta_mech
        return ir

    def to_catalog_properties(self) -> dict[str, Any]:
        mech = elasticity_to_catalog_properties(self._elasticity)
        return {
            "Ms": None,
            "Aex": None,
            "Dind": None,
            "Dbulk": None,
            **mech,
        }

    @classmethod
    def from_catalog_properties(
        cls,
        name: str,
        properties: Mapping[str, Any],
    ) -> ElasticMaterial:
        if not isinstance(properties, Mapping):
            raise ValueError("catalog properties must be a mapping")
        for key in (*_CATALOG_MAGNETIC_KEYS, *_CATALOG_MAGNETOELASTIC_KEYS):
            if properties.get(key) is not None:
                raise ValueError(
                    f"ElasticMaterial.from_catalog_properties forbids non-elastic field {key!r}"
                )
        elasticity = elasticity_from_catalog_properties(properties)
        return cls(name=name, elasticity=elasticity)


class MagnetoelasticMaterial:
    """First-class coupled magnetoelastic material (``material_class == 'magnetoelastic'``).

    Supports both structured composition ``(magnetic, elasticity, coupling)`` and
    flat SI keyword arguments with eager Born stability and cross-domain validation.
    """

    material_class: Literal["magnetoelastic"] = "magnetoelastic"

    def __init__(
        self,
        name: str,
        *,
        # Composed form
        magnetic: Material | None = None,
        elasticity: Elasticity | ElasticMaterial | None = None,
        coupling: MagnetoelasticCoupling | None = None,
        # Flat magnetic kwargs
        Ms: float | None = None,
        A: float | None = None,
        Aex: float | None = None,
        alpha: float | None = None,
        Ku1: float | None = None,
        Ku2: float | None = None,
        anisU: tuple[float, float, float] | None = None,
        Kc1: float | None = None,
        Kc2: float | None = None,
        Kc3: float | None = None,
        anisC1: tuple[float, float, float] | None = None,
        anisC2: tuple[float, float, float] | None = None,
        Dind: float | None = None,
        Dbulk: float | None = None,
        # Flat elastic kwargs
        symmetry: ElasticSymmetry | Literal["general_anisotropic"] | None = None,
        rho: float | None = None,
        E: float | None = None,
        nu: float | None = None,
        C11: float | None = None,
        C12: float | None = None,
        C44: float | None = None,
        C13: float | None = None,
        C33: float | None = None,
        C14: float | None = None,
        C22: float | None = None,
        C23: float | None = None,
        C55: float | None = None,
        C66: float | None = None,
        voigt_21: Sequence[float] | None = None,
        eta_mech: float | None = None,
        damping: MechanicalDampingSpec | None = None,
        crystal_axes: CrystalOrientation | None = None,
        thermal_bath: bool | None = None,
        absorbing_boundary: SpatialAbsorbingLayer | None = None,
        kinematics: ElasticKinematics | None = None,
        constitutive_model: FiniteStrainConstitutiveModel | None = None,
        # Flat coupling kwargs
        magnetoelastic_kind: MagnetoelasticKind | None = None,
        B1: float | None = None,
        B2: float | None = None,
        B3: float | None = None,
        B4: float | None = None,
        lambda_s: float | None = None,
        lambda_100: float | None = None,
        lambda_111: float | None = None,
        anisotropy_reference: AnisotropyReference | None = None,
        include_rotation: bool | None = None,
        include_shape_rotation: bool | None = None,
        include_barnett_field: bool | None = None,
        include_barnett_gyromagnetic: bool | None = None,
        shape_normal: Sequence[float] | None = None,
    ) -> None:
        from fullmag.model.structure import Material

        resolved_name = require_non_empty(name, "name")
        has_composed = any(item is not None for item in (magnetic, elasticity, coupling))
        flat_items = (
            ("Ms", Ms),
            ("A", A),
            ("Aex", Aex),
            ("alpha", alpha),
            ("Ku1", Ku1),
            ("Ku2", Ku2),
            ("anisU", anisU),
            ("Kc1", Kc1),
            ("Kc2", Kc2),
            ("Kc3", Kc3),
            ("anisC1", anisC1),
            ("anisC2", anisC2),
            ("Dind", Dind),
            ("Dbulk", Dbulk),
            ("symmetry", symmetry),
            ("rho", rho),
            ("E", E),
            ("nu", nu),
            ("C11", C11),
            ("C12", C12),
            ("C44", C44),
            ("C13", C13),
            ("C33", C33),
            ("C14", C14),
            ("C22", C22),
            ("C23", C23),
            ("C55", C55),
            ("C66", C66),
            ("voigt_21", voigt_21),
            ("eta_mech", eta_mech),
            ("damping", damping),
            ("crystal_axes", crystal_axes),
            ("thermal_bath", thermal_bath),
            ("absorbing_boundary", absorbing_boundary),
            ("kinematics", kinematics),
            ("constitutive_model", constitutive_model),
            ("magnetoelastic_kind", magnetoelastic_kind),
            ("B1", B1),
            ("B2", B2),
            ("B3", B3),
            ("B4", B4),
            ("lambda_s", lambda_s),
            ("lambda_100", lambda_100),
            ("lambda_111", lambda_111),
            ("anisotropy_reference", anisotropy_reference),
            ("include_rotation", include_rotation),
            ("include_shape_rotation", include_shape_rotation),
            ("include_barnett_field", include_barnett_field),
            ("include_barnett_gyromagnetic", include_barnett_gyromagnetic),
            ("shape_normal", shape_normal),
        )
        flat_provided = [k for k, v in flat_items if v is not None]

        if has_composed:
            if flat_provided:
                raise ValueError(
                    "MagnetoelasticMaterial cannot mix composed (magnetic, elasticity, coupling) "
                    "with flat SI kwargs: " + ", ".join(flat_provided)
                )
            if magnetic is None or elasticity is None or coupling is None:
                raise ValueError(
                    "Composed MagnetoelasticMaterial requires all three of magnetic, elasticity, and coupling"
                )
            if not isinstance(magnetic, Material):
                raise TypeError("MagnetoelasticMaterial.magnetic must be a Material instance")
            if isinstance(elasticity, ElasticMaterial):
                resolved_elasticity = elasticity.to_elasticity()
            elif isinstance(elasticity, Elasticity):
                resolved_elasticity = elasticity
            else:
                raise TypeError(
                    "MagnetoelasticMaterial.elasticity must be an Elasticity or ElasticMaterial instance"
                )
            if not isinstance(coupling, MagnetoelasticCoupling):
                raise TypeError(
                    "MagnetoelasticMaterial.coupling must be a MagnetoelasticCoupling instance"
                )
            resolved_magnetic = magnetic
            resolved_coupling = coupling
        else:
            if Ms is None:
                raise ValueError("MagnetoelasticMaterial requires Ms")
            if A is not None and Aex is not None:
                a_f = _require_finite_scalar(A, "A")
                aex_f = _require_finite_scalar(Aex, "Aex")
                if a_f != aex_f:
                    raise ValueError(f"MagnetoelasticMaterial received conflicting A={A!r} and Aex={Aex!r}")
                resolved_a = a_f
            elif A is not None:
                resolved_a = A
            elif Aex is not None:
                resolved_a = Aex
            else:
                raise ValueError("MagnetoelasticMaterial requires A or Aex")
            if alpha is None:
                raise ValueError("MagnetoelasticMaterial requires alpha")
            if rho is None:
                raise ValueError("MagnetoelasticMaterial requires rho")
            if eta_mech is not None and damping is not None:
                raise ValueError("MagnetoelasticMaterial accepts either eta_mech or damping, not both")

            resolved_magnetic = Material(
                name=resolved_name,
                Ms=Ms,
                A=resolved_a,
                alpha=alpha,
                Ku1=Ku1,
                Ku2=Ku2,
                anisU=anisU,
                Kc1=Kc1,
                Kc2=Kc2,
                Kc3=Kc3,
                anisC1=anisC1,
                anisC2=anisC2,
                Dind=Dind,
                Dbulk=Dbulk,
            )
            resolved_damping: MechanicalDampingSpec | None = (
                MassProportionalDamping(eta_m_per_s=_require_non_negative_scalar(eta_mech, "eta_mech"))
                if eta_mech is not None
                else damping
            )
            resolved_sym = _infer_elastic_symmetry(
                symmetry=symmetry,
                E=E,
                nu=nu,
                C13=C13,
                C33=C33,
                C14=C14,
                C22=C22,
                C23=C23,
                C55=C55,
                C66=C66,
                voigt_21=voigt_21,
            )
            resolved_elasticity = Elasticity(
                symmetry=resolved_sym,
                rho=rho,
                C11=C11,
                C12=C12,
                C13=C13,
                C14=C14,
                C22=C22,
                C23=C23,
                C33=C33,
                C44=C44,
                C55=C55,
                C66=C66,
                E=E,
                nu=nu,
                voigt_21=voigt_21,
                crystal_axes=crystal_axes,
                damping=resolved_damping,
                thermal_bath=False if thermal_bath is None else thermal_bath,
                absorbing_boundary=absorbing_boundary,
                kinematics="small_strain" if kinematics is None else kinematics,
                constitutive_model=(
                    "saint_venant_kirchhoff" if constitutive_model is None else constitutive_model
                ),
            )
            if magnetoelastic_kind is not None:
                resolved_mel_kind = magnetoelastic_kind
            elif lambda_s is not None:
                resolved_mel_kind = "isotropic"
            elif B3 is not None or B4 is not None:
                resolved_mel_kind = "hexagonal"
            elif any(v is not None for v in (B1, B2, lambda_100, lambda_111)):
                resolved_mel_kind = "cubic"
            else:
                raise ValueError(
                    "MagnetoelasticMaterial requires magnetoelastic coupling constants "
                    "(lambda_s, B1/B2, lambda_100/lambda_111, or B1..B4)"
                )
            resolved_coupling = MagnetoelasticCoupling(
                kind=resolved_mel_kind,
                name=f"{resolved_name}_mel",
                B1=B1,
                B2=B2,
                B3=B3,
                B4=B4,
                lambda_s=lambda_s,
                lambda_100=lambda_100,
                lambda_111=lambda_111,
                include_rotation=True if include_rotation is None else include_rotation,
                include_shape_rotation=False if include_shape_rotation is None else include_shape_rotation,
                include_barnett_field=include_barnett_field,
                include_barnett_gyromagnetic=include_barnett_gyromagnetic,
                shape_normal=(0.0, 0.0, 1.0) if shape_normal is None else shape_normal,
                anisotropy_reference="stress_free" if anisotropy_reference is None else anisotropy_reference,
            )

        _validate_magnetoelastic_compatibility(
            resolved_elasticity,
            resolved_coupling,
            name=resolved_name,
        )

        object.__setattr__(self, "name", resolved_name)
        object.__setattr__(self, "_magnetic", resolved_magnetic)
        object.__setattr__(self, "_elasticity", resolved_elasticity)
        object.__setattr__(self, "_coupling", resolved_coupling)

    def __setattr__(self, name: str, value: object) -> None:
        raise AttributeError(f"MagnetoelasticMaterial is immutable; cannot set attribute {name!r}")

    def __delattr__(self, name: str) -> None:
        raise AttributeError(f"MagnetoelasticMaterial is immutable; cannot delete attribute {name!r}")

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, MagnetoelasticMaterial):
            return NotImplemented
        return (
            self.name == other.name
            and self._magnetic == other._magnetic
            and self._elasticity.to_module_ir("_eq") == other._elasticity.to_module_ir("_eq")
            and self._coupling == other._coupling
        )

    def __repr__(self) -> str:
        return (
            f"MagnetoelasticMaterial({self.name!r}, Ms={self._magnetic.Ms!r}, "
            f"symmetry={self._elasticity.symmetry!r}, kind={self._coupling.kind!r})"
        )

    # Structured domain accessors
    @property
    def magnetic(self) -> Material:
        return self._magnetic

    @property
    def elasticity(self) -> Elasticity:
        return self._elasticity

    @property
    def coupling(self) -> MagnetoelasticCoupling:
        return self._coupling

    # Delegated magnetic & mechanical attributes
    @property
    def Ms(self) -> float:
        return self._magnetic.Ms

    @property
    def A(self) -> float:
        return self._magnetic.A

    @property
    def Aex(self) -> float:
        return self._magnetic.A

    @property
    def alpha(self) -> float:
        return self._magnetic.alpha

    @property
    def Ku1(self) -> float | None:
        return self._magnetic.Ku1

    @property
    def Ku2(self) -> float | None:
        return self._magnetic.Ku2

    @property
    def anisU(self) -> tuple[float, float, float] | None:
        return self._magnetic.anisU

    @property
    def Kc1(self) -> float | None:
        return self._magnetic.Kc1

    @property
    def Kc2(self) -> float | None:
        return self._magnetic.Kc2

    @property
    def Kc3(self) -> float | None:
        return self._magnetic.Kc3

    @property
    def anisC1(self) -> tuple[float, float, float] | None:
        return self._magnetic.anisC1

    @property
    def anisC2(self) -> tuple[float, float, float] | None:
        return self._magnetic.anisC2

    @property
    def Dind(self) -> float | None:
        return self._magnetic.Dind

    @property
    def Dbulk(self) -> float | None:
        return self._magnetic.Dbulk

    @property
    def rho(self) -> float:
        return self._elasticity.rho

    @property
    def symmetry(self) -> ElasticSymmetry:
        return self._elasticity.symmetry

    @property
    def kinematics(self) -> ElasticKinematics:
        return self._elasticity.kinematics

    @property
    def constitutive_model(self) -> FiniteStrainConstitutiveModel:
        return self._elasticity.constitutive_model

    @property
    def magnetoelastic_kind(self) -> MagnetoelasticKind:
        return self._coupling.kind

    def to_magnetic_material(self) -> Material:
        return self._magnetic

    def to_elasticity(self) -> Elasticity:
        return self._elasticity

    def to_coupling(self) -> MagnetoelasticCoupling:
        return self._coupling

    def to_ir(self) -> dict[str, Any]:
        return self._magnetic.to_ir()

    def to_catalog_properties(self) -> dict[str, Any]:
        mag = self._magnetic.to_catalog_properties()
        mech = elasticity_to_catalog_properties(self._elasticity)
        mel = coupling_to_catalog_properties(self._coupling)
        return {**mag, **mech, **mel}

    @classmethod
    def from_catalog_properties(
        cls,
        name: str,
        properties: Mapping[str, Any],
    ) -> MagnetoelasticMaterial:
        from fullmag.model.structure import Material

        if not isinstance(properties, Mapping):
            raise ValueError("catalog properties must be a mapping")
        ms = properties.get("Ms")
        aex = properties.get("Aex")
        alpha = properties.get("alpha")
        if ms is None or aex is None or alpha is None:
            raise ValueError(
                "MagnetoelasticMaterial.from_catalog_properties requires Ms, Aex, and alpha"
            )
        magnetic = Material(
            name=name,
            Ms=_require_positive_scalar(ms, "Ms"),
            A=_require_positive_scalar(aex, "Aex"),
            alpha=_require_non_negative_scalar(alpha, "alpha"),
            Dind=_require_finite_scalar(properties["Dind"], "Dind")
            if properties.get("Dind") is not None
            else None,
            Dbulk=_require_finite_scalar(properties["Dbulk"], "Dbulk")
            if properties.get("Dbulk") is not None
            else None,
        )
        elasticity = elasticity_from_catalog_properties(properties)
        coupling = coupling_from_catalog_properties(name, properties)
        return cls(
            name=name,
            magnetic=magnetic,
            elasticity=elasticity,
            coupling=coupling,
        )


@dataclass(frozen=True, slots=True)
class ElasticBody:
    """Elastic domain bound to a geometry and an elastic material (v1 compatibility)."""

    name: str
    geometry: object  # fullmag.model.geometry.Geometry
    elastic_material: ElasticMaterial

    def __post_init__(self) -> None:
        object.__setattr__(self, "name", require_non_empty(self.name, "name"))

    def to_ir(self) -> dict[str, object]:
        return {
            "name": self.name,
            "geometry": self.geometry.geometry_name,
            "elastic_material": self.elastic_material.name,
        }


@dataclass(frozen=True, slots=True)
class MagnetostrictionLaw:
    """Magnetostriction coupling law (v1/v2 compatible)."""

    name: str
    kind: str = "cubic"
    B1: float | None = None
    B2: float | None = None
    B3: float | None = None
    B4: float | None = None
    lambda_s: float | None = None

    def __post_init__(self) -> None:
        object.__setattr__(self, "name", require_non_empty(self.name, "name"))
        if self.kind not in ("cubic", "isotropic", "hexagonal"):
            raise ValueError(
                f"MagnetostrictionLaw kind must be 'cubic', 'isotropic', or 'hexagonal', got {self.kind!r}"
            )
        if self.kind == "cubic":
            if self.B1 is None or self.B2 is None:
                raise ValueError("Cubic magnetostriction requires B1 and B2")
        if self.kind == "isotropic":
            if self.lambda_s is None:
                raise ValueError("Isotropic magnetostriction requires lambda_s")
        if self.kind == "hexagonal":
            if any(v is None for v in (self.B1, self.B2, self.B3, self.B4)):
                raise ValueError("Hexagonal magnetostriction requires B1, B2, B3, and B4")

    def to_ir(self) -> dict[str, object]:
        if self.kind == "cubic":
            return {"kind": "cubic", "name": self.name, "b1": self.B1, "b2": self.B2}
        if self.kind == "hexagonal":
            return {
                "kind": "hexagonal",
                "name": self.name,
                "b1_pa": self.B1,
                "b2_pa": self.B2,
                "b3_pa": self.B3,
                "b4_pa": self.B4,
            }
        return {"kind": "isotropic", "name": self.name, "lambda_s": self.lambda_s}


# ── Mechanical boundary conditions ───────────────────────


@dataclass(frozen=True, slots=True)
class MechanicalBoundaryCondition:
    """Mechanical boundary condition (v1 + v2 variants)."""

    kind: str
    surface: str | None = None
    u: tuple[float, float, float] | None = None
    t: tuple[float, float, float] | None = None
    pair_id: str | None = None
    faces: tuple[str, ...] | None = None
    width_m: float | None = None
    target_reflection: float | None = None
    f0_hz: float | None = None

    _ALLOWED_KINDS = (
        "traction_free",
        "clamped",
        "prescribed_displacement",
        "prescribed_traction",
        "roller_symmetry",
        "periodic",
        "lysmer_kuhlemeyer",
        "ade_cfs_pml",
    )

    def __init__(
        self,
        kind: str,
        surface: str | None = None,
        u: Sequence[float] | None = None,
        t: Sequence[float] | None = None,
        *,
        pair_id: str | None = None,
        faces: Sequence[str] | None = None,
        width_m: float | None = None,
        target_reflection: float | None = None,
        f0_hz: float | None = None,
    ) -> None:
        if kind not in self._ALLOWED_KINDS:
            raise ValueError(
                f"MechanicalBoundaryCondition kind must be one of {self._ALLOWED_KINDS!r}, got {kind!r}"
            )
        object.__setattr__(self, "kind", kind)
        object.__setattr__(self, "surface", None)
        object.__setattr__(self, "u", None)
        object.__setattr__(self, "t", None)
        object.__setattr__(self, "pair_id", None)
        object.__setattr__(self, "faces", None)
        object.__setattr__(self, "width_m", None)
        object.__setattr__(self, "target_reflection", None)
        object.__setattr__(self, "f0_hz", None)

        if kind in {
            "traction_free",
            "clamped",
            "prescribed_displacement",
            "prescribed_traction",
            "roller_symmetry",
            "lysmer_kuhlemeyer",
        }:
            object.__setattr__(self, "surface", require_non_empty(surface, "surface"))
            if kind == "prescribed_displacement":
                if u is None:
                    raise ValueError("prescribed_displacement requires u")
                object.__setattr__(self, "u", as_vector3(u, "u"))
            elif kind == "prescribed_traction":
                if t is None:
                    raise ValueError("prescribed_traction requires t")
                object.__setattr__(self, "t", as_vector3(t, "t"))
        elif kind == "periodic":
            object.__setattr__(self, "pair_id", require_non_empty(pair_id, "pair_id"))
        elif kind == "ade_cfs_pml":
            if not faces or isinstance(faces, (str, bytes)):
                raise ValueError("ade_cfs_pml requires a non-empty sequence of face names")
            resolved_faces = tuple(require_non_empty(str(face), "faces[]") for face in faces)
            object.__setattr__(self, "faces", resolved_faces)
            if width_m is None or target_reflection is None or f0_hz is None:
                raise ValueError("ade_cfs_pml requires width_m, target_reflection, and f0_hz")
            object.__setattr__(self, "width_m", _require_positive_scalar(width_m, "width_m"))
            refl = _require_positive_scalar(target_reflection, "target_reflection")
            if refl >= 1.0:
                raise ValueError("target_reflection must be in (0, 1)")
            object.__setattr__(self, "target_reflection", refl)
            object.__setattr__(self, "f0_hz", _require_positive_scalar(f0_hz, "f0_hz"))

    def to_ir(self) -> dict[str, object]:
        if self.kind == "periodic":
            return {"kind": "periodic", "pair_id": self.pair_id}
        if self.kind == "ade_cfs_pml":
            return {
                "kind": "ade_cfs_pml",
                "faces": list(self.faces or ()),
                "width_m": self.width_m,
                "target_reflection": self.target_reflection,
                "f0_hz": self.f0_hz,
            }
        ir: dict[str, object] = {"kind": self.kind, "surface": self.surface}
        if self.u is not None:
            ir["u"] = list(self.u)
        if self.t is not None:
            ir["t"] = list(self.t)
        return ir

    @classmethod
    def from_ir(cls, raw: Mapping[str, object]) -> MechanicalBoundaryCondition:
        if not isinstance(raw, Mapping):
            raise ValueError("mechanical_bc payload must be a mapping")
        kind = str(raw.get("kind") or "").strip().lower()
        if kind == "periodic":
            return cls(kind="periodic", pair_id=str(raw["pair_id"]))
        if kind == "ade_cfs_pml":
            return cls(
                kind="ade_cfs_pml",
                faces=raw["faces"],  # type: ignore[arg-type]
                width_m=float(raw["width_m"]),  # type: ignore[arg-type]
                target_reflection=float(raw["target_reflection"]),  # type: ignore[arg-type]
                f0_hz=float(raw["f0_hz"]),  # type: ignore[arg-type]
            )
        return cls(
            kind=kind,
            surface=str(raw["surface"]),
            u=raw.get("u"),  # type: ignore[arg-type]
            t=raw.get("t"),  # type: ignore[arg-type]
        )


# ── Compliant Schoenberg linear-slip acoustic interfaces ──


def _resolve_interface_object_id(obj: object, field_name: str) -> str:
    if isinstance(obj, str):
        return require_non_empty(obj, field_name)
    for attr in ("_object_id", "object_id", "_name", "name"):
        val = getattr(obj, attr, None)
        if isinstance(val, str) and val.strip():
            return val.strip()
    raise TypeError(
        f"{field_name} must be a non-empty object ID string or a MagnetHandle/SolidHandle"
    )


def _normalize_unit_vec3(vec: Sequence[float], field_name: str) -> tuple[float, float, float]:
    v = as_vector3(vec, field_name)
    norm = math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
    if not math.isfinite(norm) or norm <= 1.0e-15:
        raise ValueError(f"{field_name} must be a finite non-zero 3-vector")
    return (v[0] / norm, v[1] / norm, v[2] / norm)


def _build_interface_triad(
    normal: Sequence[float],
    tangent_axis: Sequence[float] | None = None,
) -> tuple[
    tuple[float, float, float],
    tuple[float, float, float],
    tuple[float, float, float],
]:
    n = _normalize_unit_vec3(normal, "normal")
    if tangent_axis is not None:
        t_raw = as_vector3(tangent_axis, "tangent_axis")
        t_norm = math.sqrt(t_raw[0] ** 2 + t_raw[1] ** 2 + t_raw[2] ** 2)
        if not math.isfinite(t_norm) or t_norm <= 1.0e-15:
            raise ValueError("tangent_axis must be a finite non-zero 3-vector")
        dot = t_raw[0] * n[0] + t_raw[1] * n[1] + t_raw[2] * n[2]
        proj = (t_raw[0] - dot * n[0], t_raw[1] - dot * n[1], t_raw[2] - dot * n[2])
        p_norm = math.sqrt(proj[0] ** 2 + proj[1] ** 2 + proj[2] ** 2)
        if not math.isfinite(p_norm) or p_norm <= 1.0e-12 * t_norm:
            raise ValueError("tangent_axis must not be collinear with normal")
        t1 = (proj[0] / p_norm, proj[1] / p_norm, proj[2] / p_norm)
    else:
        ax = (1.0, 0.0, 0.0) if abs(n[0]) < 0.9 else (0.0, 1.0, 0.0)
        dot = ax[0] * n[0] + ax[1] * n[1] + ax[2] * n[2]
        proj = (ax[0] - dot * n[0], ax[1] - dot * n[1], ax[2] - dot * n[2])
        p_norm = math.sqrt(proj[0] ** 2 + proj[1] ** 2 + proj[2] ** 2)
        t1 = (proj[0] / p_norm, proj[1] / p_norm, proj[2] / p_norm)
    t2 = (
        n[1] * t1[2] - n[2] * t1[1],
        n[2] * t1[0] - n[0] * t1[2],
        n[0] * t1[1] - n[1] * t1[0],
    )
    t2_norm = math.sqrt(t2[0] ** 2 + t2[1] ** 2 + t2[2] ** 2)
    t2 = (t2[0] / t2_norm, t2[1] / t2_norm, t2[2] / t2_norm)
    return n, t1, t2


@dataclass(frozen=True, slots=True)
class SchoenbergInterface:
    """Compliant Schoenberg linear-slip acoustic interface between two elastic bodies.

    Enforces continuous traction ``[[sigma . n]] = 0`` across the internal interface
    ``Gamma_if`` between ``object_a`` and ``object_b`` while allowing a traction-proportional
    displacement jump ``[[u]] = u_b - u_a`` governed by:

        t = K_if [[u]] + D_if [[u_dot]]

    where ``K_if = K_n (n x n) + K_t1 (t1 x t1) + K_t2 (t2 x t2)`` is symmetric positive
    definite (``K_n, K_t1, K_t2 > 0`` in ``N/m^3 = Pa/m``) and ``D_if`` is passive
    positive semi-definite (``D_n, D_t1, D_t2 >= 0`` in ``Pa*s/m``).
    """

    id: str
    object_a: str
    object_b: str
    k_n: float
    k_t1: float
    k_t2: float
    d_n: float = 0.0
    d_t1: float = 0.0
    d_t2: float = 0.0
    normal: tuple[float, float, float] | None = None
    tangent_axis: tuple[float, float, float] | None = None

    def __init__(
        self,
        id: str,
        object_a: object,
        object_b: object,
        *,
        k_n: float,
        k_t: float | None = None,
        k_t1: float | None = None,
        k_t2: float | None = None,
        d_n: float = 0.0,
        d_t: float | None = None,
        d_t1: float | None = None,
        d_t2: float | None = None,
        normal: Sequence[float] | None = None,
        tangent_axis: Sequence[float] | None = None,
    ) -> None:
        resolved_id = require_non_empty(id, "id")
        resolved_a = _resolve_interface_object_id(object_a, "object_a")
        resolved_b = _resolve_interface_object_id(object_b, "object_b")
        if resolved_a == resolved_b:
            raise ValueError(
                f"SchoenbergInterface '{resolved_id}' requires two distinct elastic objects "
                f"(got {resolved_a!r} for both object_a and object_b)"
            )
        if k_t is not None and (k_t1 is not None or k_t2 is not None):
            raise ValueError("SchoenbergInterface accepts either k_t or (k_t1, k_t2), not both")
        if k_t is not None:
            resolved_kt1 = _require_positive_scalar(k_t, "k_t")
            resolved_kt2 = resolved_kt1
        else:
            if k_t1 is None or k_t2 is None:
                raise ValueError(
                    "SchoenbergInterface requires either k_t or both k_t1 and k_t2"
                )
            resolved_kt1 = _require_positive_scalar(k_t1, "k_t1")
            resolved_kt2 = _require_positive_scalar(k_t2, "k_t2")

        if d_t is not None and (d_t1 is not None or d_t2 is not None):
            raise ValueError("SchoenbergInterface accepts either d_t or (d_t1, d_t2), not both")
        if d_t is not None:
            resolved_dt1 = _require_non_negative_scalar(d_t, "d_t")
            resolved_dt2 = resolved_dt1
        else:
            resolved_dt1 = _require_non_negative_scalar(0.0 if d_t1 is None else d_t1, "d_t1")
            resolved_dt2 = _require_non_negative_scalar(0.0 if d_t2 is None else d_t2, "d_t2")

        resolved_kn = _require_positive_scalar(k_n, "k_n")
        resolved_dn = _require_non_negative_scalar(d_n, "d_n")

        resolved_normal: tuple[float, float, float] | None = None
        if normal is not None:
            resolved_normal = _normalize_unit_vec3(normal, "normal")

        resolved_tangent: tuple[float, float, float] | None = None
        if tangent_axis is not None:
            resolved_tangent = _normalize_unit_vec3(tangent_axis, "tangent_axis")
            if resolved_normal is not None:
                _build_interface_triad(resolved_normal, resolved_tangent)

        object.__setattr__(self, "id", resolved_id)
        object.__setattr__(self, "object_a", resolved_a)
        object.__setattr__(self, "object_b", resolved_b)
        object.__setattr__(self, "k_n", resolved_kn)
        object.__setattr__(self, "k_t1", resolved_kt1)
        object.__setattr__(self, "k_t2", resolved_kt2)
        object.__setattr__(self, "d_n", resolved_dn)
        object.__setattr__(self, "d_t1", resolved_dt1)
        object.__setattr__(self, "d_t2", resolved_dt2)
        object.__setattr__(self, "normal", resolved_normal)
        object.__setattr__(self, "tangent_axis", resolved_tangent)

    @classmethod
    def isotropic(
        cls,
        id: str,
        object_a: object,
        object_b: object,
        *,
        k_n: float,
        k_t: float,
        d_n: float = 0.0,
        d_t: float = 0.0,
        normal: Sequence[float] | None = None,
        tangent_axis: Sequence[float] | None = None,
    ) -> SchoenbergInterface:
        return cls(
            id=id,
            object_a=object_a,
            object_b=object_b,
            k_n=k_n,
            k_t=k_t,
            d_n=d_n,
            d_t=d_t,
            normal=normal,
            tangent_axis=tangent_axis,
        )

    @classmethod
    def from_compliance(
        cls,
        id: str,
        object_a: object,
        object_b: object,
        *,
        z_n: float,
        z_t: float | None = None,
        z_t1: float | None = None,
        z_t2: float | None = None,
        d_n: float = 0.0,
        d_t: float | None = None,
        d_t1: float | None = None,
        d_t2: float | None = None,
        normal: Sequence[float] | None = None,
        tangent_axis: Sequence[float] | None = None,
    ) -> SchoenbergInterface:
        """Construct from Schoenberg interface compliances ``Z = K^{-1}`` [m/Pa = m^3/N]."""
        zn = _require_positive_scalar(z_n, "z_n")
        if z_t is not None and (z_t1 is not None or z_t2 is not None):
            raise ValueError("from_compliance accepts either z_t or (z_t1, z_t2), not both")
        if z_t is not None:
            zt = _require_positive_scalar(z_t, "z_t")
            return cls(
                id=id,
                object_a=object_a,
                object_b=object_b,
                k_n=1.0 / zn,
                k_t=1.0 / zt,
                d_n=d_n,
                d_t=d_t,
                d_t1=d_t1,
                d_t2=d_t2,
                normal=normal,
                tangent_axis=tangent_axis,
            )
        if z_t1 is None or z_t2 is None:
            raise ValueError("from_compliance requires either z_t or both z_t1 and z_t2")
        zt1 = _require_positive_scalar(z_t1, "z_t1")
        zt2 = _require_positive_scalar(z_t2, "z_t2")
        return cls(
            id=id,
            object_a=object_a,
            object_b=object_b,
            k_n=1.0 / zn,
            k_t1=1.0 / zt1,
            k_t2=1.0 / zt2,
            d_n=d_n,
            d_t=d_t,
            d_t1=d_t1,
            d_t2=d_t2,
            normal=normal,
            tangent_axis=tangent_axis,
        )

    @classmethod
    def from_thin_layer(
        cls,
        id: str,
        object_a: object,
        object_b: object,
        *,
        thickness_m: float,
        E: float | None = None,
        nu: float | None = None,
        lam: float | None = None,
        mu: float | None = None,
        d_n: float = 0.0,
        d_t: float = 0.0,
        normal: Sequence[float] | None = None,
        tangent_axis: Sequence[float] | None = None,
    ) -> SchoenbergInterface:
        """Exact asymptotic thin-bond-layer limit: ``K_n = (lambda + 2*mu)/h``, ``K_t = mu/h``."""
        h = _require_positive_scalar(thickness_m, "thickness_m")
        has_e_nu = E is not None or nu is not None
        has_lame = lam is not None or mu is not None
        if has_e_nu and has_lame:
            raise ValueError("from_thin_layer accepts either (E, nu) or (lam, mu), not both")
        if has_e_nu:
            if E is None or nu is None:
                raise ValueError("from_thin_layer requires both E and nu")
            e_val = _require_positive_scalar(E, "E")
            nu_val = _require_finite_scalar(nu, "nu")
            if nu_val <= -1.0 or nu_val >= 0.5:
                raise ValueError(f"from_thin_layer requires -1 < nu < 0.5, got nu={nu_val!r}")
            lam_val = (e_val * nu_val) / ((1.0 + nu_val) * (1.0 - 2.0 * nu_val))
            mu_val = e_val / (2.0 * (1.0 + nu_val))
        elif has_lame:
            if lam is None or mu is None:
                raise ValueError("from_thin_layer requires both lam and mu")
            lam_val = _require_finite_scalar(lam, "lam")
            mu_val = _require_positive_scalar(mu, "mu")
            if 3.0 * lam_val + 2.0 * mu_val <= 0.0:
                raise ValueError("from_thin_layer requires positive bulk modulus 3*lam + 2*mu > 0")
        else:
            raise ValueError("from_thin_layer requires either (E, nu) or (lam, mu)")
        p_wave_modulus = lam_val + 2.0 * mu_val
        return cls(
            id=id,
            object_a=object_a,
            object_b=object_b,
            k_n=p_wave_modulus / h,
            k_t=mu_val / h,
            d_n=d_n,
            d_t=d_t,
            normal=normal,
            tangent_axis=tangent_axis,
        )

    def orthonormal_triad(
        self,
        normal: Sequence[float] | None = None,
    ) -> tuple[
        tuple[float, float, float],
        tuple[float, float, float],
        tuple[float, float, float],
    ]:
        eff_normal = normal if normal is not None else self.normal
        if eff_normal is None:
            raise ValueError(
                "orthonormal_triad requires either self.normal or an explicit normal argument"
            )
        return _build_interface_triad(eff_normal, self.tangent_axis)

    def stiffness_matrix_3x3(
        self,
        normal: Sequence[float] | None = None,
    ) -> list[list[float]]:
        """Assemble exact lab-frame SPD 3x3 interface stiffness ``K_if`` [N/m^3]."""
        n, t1, t2 = self.orthonormal_triad(normal)
        return [
            [
                self.k_n * n[i] * n[j]
                + self.k_t1 * t1[i] * t1[j]
                + self.k_t2 * t2[i] * t2[j]
                for j in range(3)
            ]
            for i in range(3)
        ]

    def damping_matrix_3x3(
        self,
        normal: Sequence[float] | None = None,
    ) -> list[list[float]]:
        """Assemble exact lab-frame PSD 3x3 interface damping ``D_if`` [Pa*s/m]."""
        n, t1, t2 = self.orthonormal_triad(normal)
        return [
            [
                self.d_n * n[i] * n[j]
                + self.d_t1 * t1[i] * t1[j]
                + self.d_t2 * t2[i] * t2[j]
                for j in range(3)
            ]
            for i in range(3)
        ]

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "schoenberg_linear_slip",
            "id": self.id,
            "object_a": self.object_a,
            "object_b": self.object_b,
            "k_n_pa_per_m": self.k_n,
            "k_t1_pa_per_m": self.k_t1,
            "k_t2_pa_per_m": self.k_t2,
        }
        if self.d_n != 0.0:
            payload["d_n_pa_s_per_m"] = self.d_n
        if self.d_t1 != 0.0:
            payload["d_t1_pa_s_per_m"] = self.d_t1
        if self.d_t2 != 0.0:
            payload["d_t2_pa_s_per_m"] = self.d_t2
        if self.normal is not None:
            payload["normal"] = list(self.normal)
        if self.tangent_axis is not None:
            payload["tangent_axis"] = list(self.tangent_axis)
        return payload

    @classmethod
    def from_ir(cls, raw: Mapping[str, object]) -> SchoenbergInterface:
        if not isinstance(raw, Mapping):
            raise ValueError("mechanical_interface payload must be a mapping")
        kind = str(raw.get("kind") or "").strip().lower()
        if kind != "schoenberg_linear_slip":
            raise ValueError(f"unsupported mechanical_interface kind {kind!r}")
        return cls(
            id=str(raw["id"]),
            object_a=str(raw["object_a"]),
            object_b=str(raw["object_b"]),
            k_n=float(raw["k_n_pa_per_m"]),  # type: ignore[arg-type]
            k_t1=float(raw["k_t1_pa_per_m"]),  # type: ignore[arg-type]
            k_t2=float(raw["k_t2_pa_per_m"]),  # type: ignore[arg-type]
            d_n=float(raw.get("d_n_pa_s_per_m", 0.0)),  # type: ignore[arg-type]
            d_t1=float(raw.get("d_t1_pa_s_per_m", 0.0)),  # type: ignore[arg-type]
            d_t2=float(raw.get("d_t2_pa_s_per_m", 0.0)),  # type: ignore[arg-type]
            normal=raw.get("normal"),  # type: ignore[arg-type]
            tangent_axis=raw.get("tangent_axis"),  # type: ignore[arg-type]
        )


def mechanical_interface_from_ir(raw: Mapping[str, object]) -> SchoenbergInterface:
    return SchoenbergInterface.from_ir(raw)


# ── Mechanical loads ──────────────────────────────────────


@dataclass(frozen=True, slots=True)
class MechanicalLoad:
    """Uniform load applied to all mechanical domains in global coordinates.

    Add the load before declaring its study stage. Use f in N/m³ of reference
    volume, dimensionless engineering strain or stress in Pa. Both six-vectors
    follow xx, yy, zz, yz, xz, xy. Only strain doubles the shear components.
    """

    kind: str
    f: tuple[float, float, float] | None = None
    strain: tuple[float, ...] | None = None
    stress: tuple[float, ...] | None = None

    _ALLOWED_KINDS = ("body_force", "prescribed_strain", "prescribed_stress")

    def __post_init__(self) -> None:
        if self.kind not in self._ALLOWED_KINDS:
            raise ValueError(
                f"MechanicalLoad kind must be one of {self._ALLOWED_KINDS!r}, got {self.kind!r}"
            )

        field_by_kind = {
            "body_force": "f",
            "prescribed_strain": "strain",
            "prescribed_stress": "stress",
        }
        selected_field = field_by_kind[self.kind]
        values = {"f": self.f, "strain": self.strain, "stress": self.stress}
        if values[selected_field] is None:
            raise ValueError(f"{self.kind} requires {selected_field}")
        unexpected_fields = [
            name for name, value in values.items() if name != selected_field and value is not None
        ]
        if unexpected_fields:
            raise ValueError(
                f"{self.kind} only accepts {selected_field}; got {', '.join(unexpected_fields)}"
            )

        raw_values = values[selected_field]
        if isinstance(raw_values, (str, bytes, Mapping, set, frozenset)):
            raise TypeError(f"{selected_field} must be an ordered numeric sequence")
        if not hasattr(raw_values, "__len__") or not hasattr(raw_values, "__getitem__"):
            raise TypeError(f"{selected_field} must be a numeric sequence")
        expected_length = 3 if selected_field == "f" else 6
        if len(raw_values) != expected_length:
            if selected_field == "f":
                raise ValueError("f must have 3 components (N/m^3 vector)")
            vector_name = "engineering Voigt" if selected_field == "strain" else "Voigt"
            raise ValueError(f"{selected_field} must have 6 components ({vector_name} notation)")
        normalized = tuple(
            _require_finite_scalar(value, f"{selected_field}[{index}]")
            for index, value in enumerate(raw_values)
        )
        object.__setattr__(self, selected_field, normalized)

    @classmethod
    def from_scene(cls, raw: Mapping[str, object]) -> MechanicalLoad:
        """Strip scene annotations while retaining strict payload validation."""
        if not isinstance(raw, Mapping):
            raise TypeError("mechanical_load payload must be a mapping")
        return cls.from_ir({key: value for key, value in raw.items() if key not in {"source", "metadata"}})

    @classmethod
    def from_ir(cls, raw: Mapping[str, object]) -> MechanicalLoad:
        if not isinstance(raw, Mapping):
            raise TypeError("mechanical_load payload must be a mapping")
        kind = raw.get("kind")
        if not isinstance(kind, str) or kind not in cls._ALLOWED_KINDS:
            raise ValueError(f"unsupported mechanical_load kind {kind!r}")
        field_by_kind = {
            "body_force": "f",
            "prescribed_strain": "strain",
            "prescribed_stress": "stress",
        }
        selected_field = field_by_kind[kind]
        unexpected_fields = set(raw) - {"kind", selected_field}
        if unexpected_fields:
            names = ", ".join(sorted(str(name) for name in unexpected_fields))
            raise ValueError(f"mechanical_load has unexpected fields: {names}")
        values = {selected_field: raw[selected_field]} if selected_field in raw else {}
        return cls(kind=kind, **values)

    def to_ir(self) -> dict[str, object]:
        ir: dict[str, object] = {"kind": self.kind}
        if self.kind == "body_force":
            assert self.f is not None
            ir["f"] = list(self.f)
        elif self.kind == "prescribed_strain":
            assert self.strain is not None
            ir["strain"] = list(self.strain)
        else:
            assert self.stress is not None
            ir["stress"] = list(self.stress)
        return ir


# ── Piezoelectricity & Electric Boundary Conditions (Track B1 / G12) ──


def _upper6_from_matrix3(matrix: Sequence[Sequence[float]]) -> tuple[float, ...]:
    """Pack a symmetric 3x3 tensor into row-major upper triangle [11, 12, 13, 22, 23, 33]."""
    return (
        float(matrix[0][0]),
        0.5 * (float(matrix[0][1]) + float(matrix[1][0])),
        0.5 * (float(matrix[0][2]) + float(matrix[2][0])),
        float(matrix[1][1]),
        0.5 * (float(matrix[1][2]) + float(matrix[2][1])),
        float(matrix[2][2]),
    )


def _matrix3_from_upper6(
    upper_6: Sequence[float],
    field_name: str,
) -> tuple[tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]]:
    if isinstance(upper_6, (str, bytes)) or len(upper_6) != 6:
        raise ValueError(
            f"{field_name} must contain 6 upper-triangular entries [11, 12, 13, 22, 23, 33]"
        )
    u = [_require_finite_scalar(v, f"{field_name}[{idx}]") for idx, v in enumerate(upper_6)]
    return (
        (u[0], u[1], u[2]),
        (u[1], u[3], u[4]),
        (u[2], u[4], u[5]),
    )


def _normalize_and_validate_permittivity_3x3_spd(
    raw: Sequence[Sequence[float]] | Sequence[float],
    field_name: str,
    *,
    scale: float = 1.0,
) -> tuple[tuple[tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]], tuple[float, ...]]:
    """Parse a 3x3 matrix, 3-element diagonal, or 6-element upper triangle and enforce strict SPD."""
    if isinstance(raw, (str, bytes)) or not isinstance(raw, Sequence):
        raise ValueError(
            f"{field_name} must be a symmetric 3x3 matrix, 3-element diagonal, or 6-element upper triangle"
        )
    if len(raw) == 3 and not isinstance(raw[0], (Sequence,)):
        d = [_require_finite_scalar(v, f"{field_name}[{i}]") * scale for i, v in enumerate(raw)]
        mat = ((d[0], 0.0, 0.0), (0.0, d[1], 0.0), (0.0, 0.0, d[2]))
    elif len(raw) == 6 and not isinstance(raw[0], (Sequence,)):
        scaled = [_require_finite_scalar(v, f"{field_name}[{i}]") * scale for i, v in enumerate(raw)]
        mat = _matrix3_from_upper6(scaled, field_name)
    elif len(raw) == 3 and all(
        isinstance(row, Sequence) and not isinstance(row, (str, bytes)) and len(row) == 3
        for row in raw
    ):
        rows = [
            [_require_finite_scalar(raw[i][j], f"{field_name}[{i}][{j}]") * scale for j in range(3)]  # type: ignore[index]
            for i in range(3)
        ]
        max_diag = max(abs(rows[0][0]), abs(rows[1][1]), abs(rows[2][2]), 1.0e-30)
        for i in range(3):
            for j in range(i + 1, 3):
                if abs(rows[i][j] - rows[j][i]) > 1.0e-12 * max_diag:
                    raise ValueError(
                        f"{field_name} must be symmetric: entry ({i},{j})={rows[i][j]!r} != ({j},{i})={rows[j][i]!r}"
                    )
        mat = (
            (rows[0][0], 0.5 * (rows[0][1] + rows[1][0]), 0.5 * (rows[0][2] + rows[2][0])),
            (0.5 * (rows[0][1] + rows[1][0]), rows[1][1], 0.5 * (rows[1][2] + rows[2][1])),
            (0.5 * (rows[0][2] + rows[2][0]), 0.5 * (rows[1][2] + rows[2][1]), rows[2][2]),
        )
    else:
        raise ValueError(
            f"{field_name} must be a symmetric 3x3 matrix, 3-element diagonal, or 6-element upper triangle"
        )

    e11, e12, e13 = mat[0]
    _, e22, e23 = mat[1]
    _, _, e33 = mat[2]
    m1 = e11
    m2 = e11 * e22 - e12 * e12
    m3 = e11 * (e22 * e33 - e23 * e23) - e12 * (e12 * e33 - e23 * e13) + e13 * (e12 * e23 - e22 * e13)
    if not (math.isfinite(m1) and math.isfinite(m2) and math.isfinite(m3) and m1 > 0.0 and m2 > 0.0 and m3 > 0.0):
        raise ValueError(
            f"{field_name}: clamped permittivity tensor epsilon^S must be symmetric strictly positive definite "
            f"(Sylvester minors m1={m1:.3e}, m2={m2:.3e}, m3={m3:.3e})"
        )
    return mat, _upper6_from_matrix3(mat)


def _validate_piezo_e_3x6(
    raw: Sequence[Sequence[float]],
    field_name: str,
) -> tuple[tuple[float, float, float, float, float, float], ...]:
    if isinstance(raw, (str, bytes)) or not isinstance(raw, Sequence) or len(raw) != 3:
        raise ValueError(f"{field_name} must be a 3x6 matrix of finite floats [C/m^2]")
    rows: list[tuple[float, float, float, float, float, float]] = []
    for i, row in enumerate(raw):
        if isinstance(row, (str, bytes)) or not isinstance(row, Sequence) or len(row) != 6:
            raise ValueError(f"{field_name}[{i}] must contain exactly 6 Voigt entries [11,22,33,23,13,12]")
        vals = tuple(_require_finite_scalar(v, f"{field_name}[{i}][{j}]") for j, v in enumerate(row))
        rows.append(vals)  # type: ignore[arg-type]
    return tuple(rows)


def _stress_bond_matrix(r: Sequence[Sequence[float]]) -> list[list[float]]:
    """Build the exact 6x6 Voigt stress Bond matrix M_sigma(R) for Voigt [11,22,33,23,13,12]."""
    r00, r01, r02 = float(r[0][0]), float(r[0][1]), float(r[0][2])
    r10, r11, r12 = float(r[1][0]), float(r[1][1]), float(r[1][2])
    r20, r21, r22 = float(r[2][0]), float(r[2][1]), float(r[2][2])
    return [
        [r00 * r00, r01 * r01, r02 * r02, 2.0 * r01 * r02, 2.0 * r00 * r02, 2.0 * r00 * r01],
        [r10 * r10, r11 * r11, r12 * r12, 2.0 * r11 * r12, 2.0 * r10 * r12, 2.0 * r10 * r11],
        [r20 * r20, r21 * r21, r22 * r22, 2.0 * r21 * r22, 2.0 * r20 * r22, 2.0 * r20 * r21],
        [
            r10 * r20,
            r11 * r21,
            r12 * r22,
            r11 * r22 + r12 * r21,
            r10 * r22 + r12 * r20,
            r10 * r21 + r11 * r20,
        ],
        [
            r00 * r20,
            r01 * r21,
            r02 * r22,
            r01 * r22 + r02 * r21,
            r00 * r22 + r02 * r20,
            r00 * r21 + r01 * r20,
        ],
        [
            r00 * r10,
            r01 * r11,
            r02 * r12,
            r01 * r12 + r02 * r11,
            r00 * r12 + r02 * r10,
            r00 * r11 + r01 * r10,
        ],
    ]


def rotate_piezo_e_3x6(
    e_voigt: Sequence[Sequence[float]],
    rotation: CrystalOrientation | Sequence[Sequence[float]],
) -> tuple[tuple[float, float, float, float, float, float], ...]:
    """Rotate 3x6 piezoelectric stress tensor to lab frame: e^{lab}_{kij} = R_{kr} R_{ip} R_{jq} e^{cryst}_{rpq}."""
    e = _validate_piezo_e_3x6(e_voigt, "e_voigt")
    r = rotation.matrix if isinstance(rotation, CrystalOrientation) else CrystalOrientation.from_matrix(rotation).matrix
    m_sig = _stress_bond_matrix(r)
    # First tmp = R * e (3x6), then out = tmp * M_sigma^T (3x6).
    tmp = [[sum(r[k][a] * e[a][p] for a in range(3)) for p in range(6)] for k in range(3)]
    out: list[tuple[float, float, float, float, float, float]] = []
    for k in range(3):
        row = tuple(sum(tmp[k][p] * m_sig[q][p] for p in range(6)) for q in range(6))
        out.append(row)  # type: ignore[arg-type]
    return tuple(out)


def rotate_permittivity_3x3(
    epsilon_s: Sequence[Sequence[float]] | Sequence[float],
    rotation: CrystalOrientation | Sequence[Sequence[float]],
) -> tuple[tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]]:
    """Rotate symmetric SPD 3x3 clamped permittivity to lab frame: eps^{S,lab} = R * eps^{S,cryst} * R^T."""
    eps, _ = _normalize_and_validate_permittivity_3x3_spd(epsilon_s, "epsilon_s")
    r = rotation.matrix if isinstance(rotation, CrystalOrientation) else CrystalOrientation.from_matrix(rotation).matrix
    tmp = [[sum(r[i][a] * eps[a][b] for a in range(3)) for b in range(3)] for i in range(3)]
    out = [[sum(tmp[i][b] * r[j][b] for b in range(3)) for j in range(3)] for i in range(3)]
    # Symmetrize floating-point roundoff.
    return (
        (out[0][0], 0.5 * (out[0][1] + out[1][0]), 0.5 * (out[0][2] + out[2][0])),
        (0.5 * (out[0][1] + out[1][0]), out[1][1], 0.5 * (out[1][2] + out[2][1])),
        (0.5 * (out[0][2] + out[2][0]), 0.5 * (out[1][2] + out[2][1]), out[2][2]),
    )


def piezo_constitutive(
    c_voigt_6x6: Sequence[Sequence[float]],
    e_voigt_3x6: Sequence[Sequence[float]],
    epsilon_s_3x3: Sequence[Sequence[float]] | Sequence[float],
    strain_voigt_6: Sequence[float],
    e_field_3: Sequence[float],
) -> tuple[tuple[float, float, float, float, float, float], tuple[float, float, float]]:
    """Evaluate exact SI piezoelectric constitutive relations (T_V, D) from engineering strain and E-field.

    Voigt strain uses engineering shear ``[e11, e22, e33, 2*e23, 2*e13, 2*e12]``:
      ``T_I = C^E_{IJ} * eps_J - e_{kI} * E_k``  [Pa]
      ``D_i = e_{iJ} * eps_J + eps^S_{ik} * E_k`` [C/m^2]
    """
    if isinstance(strain_voigt_6, (str, bytes)) or len(strain_voigt_6) != 6:
        raise ValueError("strain_voigt_6 must have 6 Voigt components [11,22,33,23,13,12]")
    eps_v = [_require_finite_scalar(v, f"strain_voigt_6[{i}]") for i, v in enumerate(strain_voigt_6)]
    e_vec = as_vector3(e_field_3, "e_field_3")
    e_mat = _validate_piezo_e_3x6(e_voigt_3x6, "e_voigt_3x6")
    eps_s, _ = _normalize_and_validate_permittivity_3x3_spd(epsilon_s_3x3, "epsilon_s_3x3")
    t_out = tuple(
        sum(float(c_voigt_6x6[i][j]) * eps_v[j] for j in range(6))
        - sum(e_mat[k][i] * e_vec[k] for k in range(3))
        for i in range(6)
    )
    d_out = tuple(
        sum(e_mat[i][j] * eps_v[j] for j in range(6))
        + sum(eps_s[i][k] * e_vec[k] for k in range(3))
        for i in range(3)
    )
    return t_out, d_out  # type: ignore[return-value]


def piezo_enthalpy_density(
    c_voigt_6x6: Sequence[Sequence[float]],
    e_voigt_3x6: Sequence[Sequence[float]],
    epsilon_s_3x3: Sequence[Sequence[float]] | Sequence[float],
    strain_voigt_6: Sequence[float],
    e_field_3: Sequence[float],
) -> float:
    """Evaluate exact SI electric enthalpy density H(eps, E) [J/m^3].

    ``H(eps, E) = 0.5 * eps_V^T C^E eps_V - E^T e_V eps_V - 0.5 * E^T eps^S E``,
    satisfying ``dH/deps_V = T_V`` and ``-dH/dE = D``.
    """
    if isinstance(strain_voigt_6, (str, bytes)) or len(strain_voigt_6) != 6:
        raise ValueError("strain_voigt_6 must have 6 Voigt components [11,22,33,23,13,12]")
    eps_v = [_require_finite_scalar(v, f"strain_voigt_6[{i}]") for i, v in enumerate(strain_voigt_6)]
    e_vec = as_vector3(e_field_3, "e_field_3")
    e_mat = _validate_piezo_e_3x6(e_voigt_3x6, "e_voigt_3x6")
    eps_s, _ = _normalize_and_validate_permittivity_3x3_spd(epsilon_s_3x3, "epsilon_s_3x3")
    u_el = 0.5 * sum(
        eps_v[i] * float(c_voigt_6x6[i][j]) * eps_v[j] for i in range(6) for j in range(6)
    )
    u_piezo = sum(e_vec[k] * e_mat[k][j] * eps_v[j] for k in range(3) for j in range(6))
    u_elec = 0.5 * sum(e_vec[i] * eps_s[i][j] * e_vec[j] for i in range(3) for j in range(3))
    return u_el - u_piezo - u_elec


def _rot_yz_linbo3() -> CrystalOrientation:
    # Y-cut (surface normal z_lab = Y_cryst), Z-propagating (x_lab = Z_cryst), det(R) = +1.
    return CrystalOrientation.from_matrix(
        (
            (0.0, 0.0, 1.0),
            (1.0, 0.0, 0.0),
            (0.0, 1.0, 0.0),
        )
    )


def _rot_128yx_linbo3() -> CrystalOrientation:
    # +128 deg rotated Y-cut, X-propagating (x_lab = X_cryst, z_lab = cos(128) Y + sin(128) Z), det(R) = +1.
    theta = math.radians(128.0)
    c, s = math.cos(theta), math.sin(theta)
    return CrystalOrientation.from_matrix(
        (
            (1.0, 0.0, 0.0),
            (0.0, s, -c),
            (0.0, c, s),
        )
    )


def _rot_yx_litao3() -> CrystalOrientation:
    # Y-cut (z_lab = Y_cryst), X-propagating (x_lab = X_cryst, y_lab = -Z_cryst), det(R) = +1.
    return CrystalOrientation.from_matrix(
        (
            (1.0, 0.0, 0.0),
            (0.0, 0.0, -1.0),
            (0.0, 1.0, 0.0),
        )
    )


class Piezoelectricity:
    """Coupled linear piezoelectric constitutive specification (exact SI, IEEE Std 176-1987).

    Attachable to a non-magnetic ``solid`` substrate OR a magnetoelastic ``magnet``
    alongside ``Elasticity``. Validates finite 3x6 stress tensor ``e_{kI}`` [C/m^2]
    and strictly positive-definite symmetric 3x3 clamped permittivity ``epsilon^S`` [F/m].
    """

    def __init__(
        self,
        *,
        e_voigt: Sequence[Sequence[float]],
        epsilon_s: Sequence[Sequence[float]] | Sequence[float] | None = None,
        epsilon_r: Sequence[Sequence[float]] | Sequence[float] | None = None,
        free_charge_density: float = 0.0,
        crystal_axes: CrystalOrientation | None = None,
    ) -> None:
        if (epsilon_s is None) == (epsilon_r is None):
            raise ValueError(
                "Piezoelectricity requires exactly one of epsilon_s [F/m] or epsilon_r (relative permittivity)"
            )
        self._e_voigt = _validate_piezo_e_3x6(e_voigt, "e_voigt")
        if epsilon_s is not None:
            self._epsilon_s, self._epsilon_s_upper = _normalize_and_validate_permittivity_3x3_spd(
                epsilon_s, "epsilon_s", scale=1.0
            )
        else:
            self._epsilon_s, self._epsilon_s_upper = _normalize_and_validate_permittivity_3x3_spd(
                epsilon_r,  # type: ignore[arg-type]
                "epsilon_r",
                scale=EPSILON_0_F_PER_M,
            )
        self._free_charge_density = _require_finite_scalar(
            free_charge_density, "free_charge_density"
        )
        if crystal_axes is not None and not isinstance(crystal_axes, CrystalOrientation):
            raise TypeError("crystal_axes must be a CrystalOrientation or None")
        self._crystal_axes = crystal_axes

    @property
    def e_voigt(self) -> tuple[tuple[float, float, float, float, float, float], ...]:
        """Crystal-frame 3x6 piezoelectric stress tensor e_{kI} [C/m^2]."""
        return self._e_voigt

    @property
    def epsilon_s(
        self,
    ) -> tuple[tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]]:
        """Crystal-frame symmetric SPD 3x3 clamped permittivity epsilon^S [F/m]."""
        return self._epsilon_s

    @property
    def epsilon_s_upper(self) -> tuple[float, ...]:
        """Row-major upper triangle [eps_11, eps_12, eps_13, eps_22, eps_23, eps_33] [F/m]."""
        return self._epsilon_s_upper

    @property
    def epsilon_r(
        self,
    ) -> tuple[tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]]:
        """Crystal-frame relative clamped permittivity epsilon^S / epsilon_0 (dimensionless)."""
        inv = 1.0 / EPSILON_0_F_PER_M
        return tuple(tuple(val * inv for val in row) for row in self._epsilon_s)  # type: ignore[return-value]

    @property
    def free_charge_density(self) -> float:
        """Prescribed free volume charge density rho_free [C/m^3]."""
        return self._free_charge_density

    @property
    def crystal_axes(self) -> CrystalOrientation | None:
        """Optional explicit crystal-to-lab SO(3) orientation."""
        return self._crystal_axes

    def rotated_tensors(
        self,
        crystal_axes: CrystalOrientation | None = None,
    ) -> tuple[
        tuple[tuple[float, float, float, float, float, float], ...],
        tuple[tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]],
    ]:
        """Return lab-frame ``(e_voigt_lab, epsilon_s_lab)`` using ``crystal_axes`` (or ``self.crystal_axes`` or identity)."""
        rot = crystal_axes if crystal_axes is not None else self._crystal_axes
        if rot is None:
            return self._e_voigt, self._epsilon_s
        return (
            rotate_piezo_e_3x6(self._e_voigt, rot),
            rotate_permittivity_3x3(self._epsilon_s, rot),
        )

    def to_module_ir(self, *, module_id: str, object_id: str) -> dict[str, object]:
        payload: dict[str, object] = {
            "id": require_non_empty(module_id, "module_id"),
            "object_id": require_non_empty(object_id, "object_id"),
            "e_voigt_c_per_m2": [list(row) for row in self._e_voigt],
            "epsilon_s_upper_f_per_m": list(self._epsilon_s_upper),
            "free_charge_density_c_per_m3": self._free_charge_density,
        }
        if self._crystal_axes is not None:
            payload["crystal_rotation_so3"] = self._crystal_axes.to_ir()
        return payload

    @classmethod
    def from_module_ir(cls, raw: Mapping[str, object]) -> tuple[str, str, Piezoelectricity]:
        if not isinstance(raw, Mapping):
            raise ValueError("piezoelectric_module payload must be a mapping")
        module_id = require_non_empty(str(raw.get("id") or ""), "piezoelectric_module.id")
        object_id = require_non_empty(
            str(raw.get("object_id") or ""), "piezoelectric_module.object_id"
        )
        rot_raw = raw.get("crystal_rotation_so3")
        crystal_axes = CrystalOrientation.from_ir(rot_raw) if rot_raw is not None else None  # type: ignore[arg-type]
        piezo = cls(
            e_voigt=raw["e_voigt_c_per_m2"],  # type: ignore[arg-type]
            epsilon_s=raw["epsilon_s_upper_f_per_m"],  # type: ignore[arg-type]
            free_charge_density=float(raw.get("free_charge_density_c_per_m3", 0.0)),  # type: ignore[arg-type]
            crystal_axes=crystal_axes,
        )
        return module_id, object_id, piezo

    @classmethod
    def from_trigonal_3m(
        cls,
        *,
        e15: float,
        e22: float,
        e31: float,
        e33: float,
        eps11_r: float | None = None,
        eps33_r: float | None = None,
        eps11_s: float | None = None,
        eps33_s: float | None = None,
        free_charge_density: float = 0.0,
        crystal_axes: CrystalOrientation | None = None,
    ) -> Piezoelectricity:
        """Construct a trigonal ``3m`` piezoelectric tensor (LiNbO3, LiTaO3)."""
        e15_f = _require_finite_scalar(e15, "e15")
        e22_f = _require_finite_scalar(e22, "e22")
        e31_f = _require_finite_scalar(e31, "e31")
        e33_f = _require_finite_scalar(e33, "e33")
        e_voigt = (
            (0.0, 0.0, 0.0, 0.0, e15_f, -e22_f),
            (-e22_f, e22_f, 0.0, e15_f, 0.0, 0.0),
            (e31_f, e31_f, e33_f, 0.0, 0.0, 0.0),
        )
        has_r = eps11_r is not None or eps33_r is not None
        has_s = eps11_s is not None or eps33_s is not None
        if has_r == has_s:
            raise ValueError("Specify either (eps11_r, eps33_r) or (eps11_s, eps33_s)")
        if has_r:
            if eps11_r is None or eps33_r is None:
                raise ValueError("Both eps11_r and eps33_r are required")
            return cls(
                e_voigt=e_voigt,
                epsilon_r=(float(eps11_r), float(eps11_r), float(eps33_r)),
                free_charge_density=free_charge_density,
                crystal_axes=crystal_axes,
            )
        if eps11_s is None or eps33_s is None:
            raise ValueError("Both eps11_s and eps33_s are required")
        return cls(
            e_voigt=e_voigt,
            epsilon_s=(float(eps11_s), float(eps11_s), float(eps33_s)),
            free_charge_density=free_charge_density,
            crystal_axes=crystal_axes,
        )

    @classmethod
    def from_hexagonal_6mm(
        cls,
        *,
        e15: float,
        e31: float,
        e33: float,
        eps11_r: float | None = None,
        eps33_r: float | None = None,
        eps11_s: float | None = None,
        eps33_s: float | None = None,
        free_charge_density: float = 0.0,
        crystal_axes: CrystalOrientation | None = None,
    ) -> Piezoelectricity:
        """Construct a hexagonal ``6mm`` piezoelectric tensor (AlN, ZnO)."""
        e15_f = _require_finite_scalar(e15, "e15")
        e31_f = _require_finite_scalar(e31, "e31")
        e33_f = _require_finite_scalar(e33, "e33")
        e_voigt = (
            (0.0, 0.0, 0.0, 0.0, e15_f, 0.0),
            (0.0, 0.0, 0.0, e15_f, 0.0, 0.0),
            (e31_f, e31_f, e33_f, 0.0, 0.0, 0.0),
        )
        has_r = eps11_r is not None or eps33_r is not None
        has_s = eps11_s is not None or eps33_s is not None
        if has_r == has_s:
            raise ValueError("Specify either (eps11_r, eps33_r) or (eps11_s, eps33_s)")
        if has_r:
            if eps11_r is None or eps33_r is None:
                raise ValueError("Both eps11_r and eps33_r are required")
            return cls(
                e_voigt=e_voigt,
                epsilon_r=(float(eps11_r), float(eps11_r), float(eps33_r)),
                free_charge_density=free_charge_density,
                crystal_axes=crystal_axes,
            )
        if eps11_s is None or eps33_s is None:
            raise ValueError("Both eps11_s and eps33_s are required")
        return cls(
            e_voigt=e_voigt,
            epsilon_s=(float(eps11_s), float(eps11_s), float(eps33_s)),
            free_charge_density=free_charge_density,
            crystal_axes=crystal_axes,
        )

    @classmethod
    def yz_linbo3(cls, *, crystal_axes: CrystalOrientation | None = None) -> Piezoelectricity:
        """Verified SI piezoelectric constants for YZ-cut LiNbO3 (Warner-Onoe-Coquin 1967, trigonal 3m)."""
        return cls.from_trigonal_3m(
            e15=3.70,
            e22=2.50,
            e31=0.20,
            e33=1.30,
            eps11_r=44.0,
            eps33_r=29.0,
            crystal_axes=crystal_axes if crystal_axes is not None else _rot_yz_linbo3(),
        )

    @classmethod
    def linbo3_128yx(cls, *, crystal_axes: CrystalOrientation | None = None) -> Piezoelectricity:
        """Verified SI piezoelectric constants for 128-deg YX-cut LiNbO3 (trigonal 3m)."""
        return cls.from_trigonal_3m(
            e15=3.70,
            e22=2.50,
            e31=0.20,
            e33=1.30,
            eps11_r=44.0,
            eps33_r=29.0,
            crystal_axes=crystal_axes if crystal_axes is not None else _rot_128yx_linbo3(),
        )

    @classmethod
    def yx_litao3(cls, *, crystal_axes: CrystalOrientation | None = None) -> Piezoelectricity:
        """Verified SI piezoelectric constants for YX-cut LiTaO3 (Warner-Onoe-Coquin 1967, trigonal 3m)."""
        return cls.from_trigonal_3m(
            e15=2.60,
            e22=1.60,
            e31=0.0,
            e33=1.90,
            eps11_r=41.0,
            eps33_r=43.0,
            crystal_axes=crystal_axes if crystal_axes is not None else _rot_yx_litao3(),
        )

    @classmethod
    def aln(cls, *, crystal_axes: CrystalOrientation | None = None) -> Piezoelectricity:
        """Verified SI piezoelectric constants for c-axis AlN (Tsubouchi & Mikoshiba 1985, hexagonal 6mm)."""
        return cls.from_hexagonal_6mm(
            e15=-0.48,
            e31=-0.58,
            e33=1.55,
            eps11_r=8.0,
            eps33_r=9.5,
            crystal_axes=crystal_axes,
        )

    @classmethod
    def zno(cls, *, crystal_axes: CrystalOrientation | None = None) -> Piezoelectricity:
        """Verified SI piezoelectric constants for c-axis ZnO (Kobiakov 1980, hexagonal 6mm)."""
        return cls.from_hexagonal_6mm(
            e15=-0.48,
            e31=-0.573,
            e33=1.32,
            eps11_r=8.55,
            eps33_r=10.2,
            crystal_axes=crystal_axes,
        )

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, Piezoelectricity):
            return NotImplemented
        return (
            self._e_voigt == other._e_voigt
            and self._epsilon_s_upper == other._epsilon_s_upper
            and self._free_charge_density == other._free_charge_density
            and self._crystal_axes == other._crystal_axes
        )

    def __repr__(self) -> str:
        return (
            f"Piezoelectricity(e_voigt={self._e_voigt!r}, "
            f"epsilon_s_upper={self._epsilon_s_upper!r}, "
            f"free_charge_density={self._free_charge_density!r})"
        )


@dataclass(frozen=True, slots=True)
class ObjectPiezoelectricModule:
    """Object-scoped piezoelectric module entry for low-level Problem authoring."""

    id: str
    object_id: str
    piezoelectricity: Piezoelectricity
    _auto_derived_from_material: bool = field(default=False, init=False, repr=False, compare=False)

    def __post_init__(self) -> None:
        object.__setattr__(self, "id", require_non_empty(self.id, "id"))
        object.__setattr__(self, "object_id", require_non_empty(self.object_id, "object_id"))
        if not isinstance(self.piezoelectricity, Piezoelectricity):
            raise TypeError("piezoelectricity must be a Piezoelectricity instance")

    def to_ir(self) -> dict[str, object]:
        return self.piezoelectricity.to_module_ir(module_id=self.id, object_id=self.object_id)

    @classmethod
    def from_ir(cls, raw: Mapping[str, object]) -> ObjectPiezoelectricModule:
        module_id, object_id, piezo = Piezoelectricity.from_module_ir(raw)
        return cls(id=module_id, object_id=object_id, piezoelectricity=piezo)


class PiezoelectricMaterial:
    """Immutable coupled piezoelectric solid material composing ``Elasticity`` and ``Piezoelectricity``.

    Attachable to ``NonMagneticSolid`` or ``solid.material = ...``; provides verified SI
    presets for ``YZ-LiNbO3``, ``128YX-LiNbO3``, ``YX-LiTaO3``, ``AlN``, and ``ZnO``.
    """

    material_class: Literal["piezoelectric_solid"] = "piezoelectric_solid"

    def __init__(
        self,
        *,
        name: str,
        elasticity: Elasticity,
        piezoelectricity: Piezoelectricity,
    ) -> None:
        self._name = require_non_empty(name, "name")
        if not isinstance(elasticity, Elasticity):
            raise TypeError("PiezoelectricMaterial requires an Elasticity instance")
        if not isinstance(piezoelectricity, Piezoelectricity):
            raise TypeError("PiezoelectricMaterial requires a Piezoelectricity instance")
        if (
            elasticity.crystal_axes is not None
            and piezoelectricity.crystal_axes is not None
            and elasticity.crystal_axes != piezoelectricity.crystal_axes
        ):
            raise ValueError(
                "PiezoelectricMaterial crystal_axes mismatch between elasticity and piezoelectricity"
            )
        self._elasticity = elasticity
        self._piezoelectricity = piezoelectricity

    @property
    def name(self) -> str:
        return self._name

    @property
    def elasticity(self) -> Elasticity:
        return self._elasticity

    @property
    def piezoelectricity(self) -> Piezoelectricity:
        return self._piezoelectricity

    @property
    def rho(self) -> float:
        return self._elasticity.rho

    @property
    def symmetry(self) -> ElasticSymmetry:
        return self._elasticity.symmetry

    @property
    def e_voigt(self) -> tuple[tuple[float, float, float, float, float, float], ...]:
        return self._piezoelectricity.e_voigt

    @property
    def epsilon_s(
        self,
    ) -> tuple[tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]]:
        return self._piezoelectricity.epsilon_s

    @property
    def epsilon_r(
        self,
    ) -> tuple[tuple[float, float, float], tuple[float, float, float], tuple[float, float, float]]:
        return self._piezoelectricity.epsilon_r

    @property
    def crystal_axes(self) -> CrystalOrientation | None:
        return self._piezoelectricity.crystal_axes or self._elasticity.crystal_axes

    def to_elasticity(self) -> Elasticity:
        return self._elasticity

    def to_piezoelectricity(self) -> Piezoelectricity:
        return self._piezoelectricity

    def to_elastic_material(self) -> ElasticMaterial:
        return ElasticMaterial(name=self._name, elasticity=self._elasticity)

    def constitutive(
        self,
        strain_voigt_6: Sequence[float],
        e_field_3: Sequence[float],
    ) -> tuple[tuple[float, float, float, float, float, float], tuple[float, float, float]]:
        """Evaluate crystal-frame constitutive stress T_V [Pa] and electric displacement D [C/m^2]."""
        return piezo_constitutive(
            self._elasticity._voigt_6x6,
            self._piezoelectricity.e_voigt,
            self._piezoelectricity.epsilon_s,
            strain_voigt_6,
            e_field_3,
        )

    def enthalpy_density(
        self,
        strain_voigt_6: Sequence[float],
        e_field_3: Sequence[float],
    ) -> float:
        """Evaluate crystal-frame electric enthalpy density H(eps, E) [J/m^3]."""
        return piezo_enthalpy_density(
            self._elasticity._voigt_6x6,
            self._piezoelectricity.e_voigt,
            self._piezoelectricity.epsilon_s,
            strain_voigt_6,
            e_field_3,
        )

    @classmethod
    def yz_linbo3(
        cls,
        *,
        name: str = "YZ-LiNbO3",
        crystal_axes: CrystalOrientation | None = None,
        damping: MechanicalDampingSpec | None = None,
    ) -> PiezoelectricMaterial:
        """Verified SI YZ-LiNbO3 preset (Warner, Onoe & Coquin 1967, trigonal 3m)."""
        rot = crystal_axes if crystal_axes is not None else _rot_yz_linbo3()
        return cls(
            name=name,
            elasticity=Elasticity.trigonal_3m(
                rho=4647.0,
                C11=203.0e9,
                C12=53.0e9,
                C13=75.0e9,
                C14=9.0e9,
                C33=245.0e9,
                C44=60.0e9,
                crystal_axes=rot,
                damping=damping,
            ),
            piezoelectricity=Piezoelectricity.yz_linbo3(crystal_axes=rot),
        )

    @classmethod
    def linbo3_128yx(
        cls,
        *,
        name: str = "128YX-LiNbO3",
        crystal_axes: CrystalOrientation | None = None,
        damping: MechanicalDampingSpec | None = None,
    ) -> PiezoelectricMaterial:
        """Verified SI 128-deg YX-LiNbO3 preset (Warner, Onoe & Coquin 1967, trigonal 3m)."""
        rot = crystal_axes if crystal_axes is not None else _rot_128yx_linbo3()
        return cls(
            name=name,
            elasticity=Elasticity.trigonal_3m(
                rho=4647.0,
                C11=203.0e9,
                C12=53.0e9,
                C13=75.0e9,
                C14=9.0e9,
                C33=245.0e9,
                C44=60.0e9,
                crystal_axes=rot,
                damping=damping,
            ),
            piezoelectricity=Piezoelectricity.linbo3_128yx(crystal_axes=rot),
        )

    @classmethod
    def yx_litao3(
        cls,
        *,
        name: str = "YX-LiTaO3",
        crystal_axes: CrystalOrientation | None = None,
        damping: MechanicalDampingSpec | None = None,
    ) -> PiezoelectricMaterial:
        """Verified SI YX-LiTaO3 preset (Warner, Onoe & Coquin 1967, trigonal 3m)."""
        rot = crystal_axes if crystal_axes is not None else _rot_yx_litao3()
        return cls(
            name=name,
            elasticity=Elasticity.trigonal_3m(
                rho=7454.0,
                C11=233.0e9,
                C12=47.0e9,
                C13=80.0e9,
                C14=-11.0e9,
                C33=275.0e9,
                C44=94.0e9,
                crystal_axes=rot,
                damping=damping,
            ),
            piezoelectricity=Piezoelectricity.yx_litao3(crystal_axes=rot),
        )

    @classmethod
    def aln(
        cls,
        *,
        name: str = "AlN",
        crystal_axes: CrystalOrientation | None = None,
        damping: MechanicalDampingSpec | None = None,
    ) -> PiezoelectricMaterial:
        """Verified SI c-axis AlN preset (Tsubouchi & Mikoshiba 1985, hexagonal 6mm)."""
        return cls(
            name=name,
            elasticity=Elasticity.hexagonal(
                rho=3260.0,
                C11=345.0e9,
                C12=125.0e9,
                C13=120.0e9,
                C33=395.0e9,
                C44=118.0e9,
                crystal_axes=crystal_axes,
                damping=damping,
            ),
            piezoelectricity=Piezoelectricity.aln(crystal_axes=crystal_axes),
        )

    @classmethod
    def zno(
        cls,
        *,
        name: str = "ZnO",
        crystal_axes: CrystalOrientation | None = None,
        damping: MechanicalDampingSpec | None = None,
    ) -> PiezoelectricMaterial:
        """Verified SI c-axis ZnO preset (Kobiakov 1980, hexagonal 6mm)."""
        return cls(
            name=name,
            elasticity=Elasticity.hexagonal(
                rho=5680.0,
                C11=209.7e9,
                C12=121.1e9,
                C13=105.1e9,
                C33=210.9e9,
                C44=42.47e9,
                crystal_axes=crystal_axes,
                damping=damping,
            ),
            piezoelectricity=Piezoelectricity.zno(crystal_axes=crystal_axes),
        )

    @classmethod
    def preset(cls, key: str) -> PiezoelectricMaterial:
        """Look up a verified SI piezoelectric preset by name (e.g. ``'YZ-LiNbO3'``, ``'AlN'``)."""
        norm = require_non_empty(str(key), "key").strip().lower().replace("-", "_")
        factories = {
            "yz_linbo3": cls.yz_linbo3,
            "128yx_linbo3": cls.linbo3_128yx,
            "linbo3_128yx": cls.linbo3_128yx,
            "yx_litao3": cls.yx_litao3,
            "aln": cls.aln,
            "zno": cls.zno,
        }
        factory = factories.get(norm)
        if factory is None:
            raise ValueError(
                f"unknown PiezoelectricMaterial preset {key!r}; "
                "supported presets: 'YZ-LiNbO3', '128YX-LiNbO3', 'YX-LiTaO3', 'AlN', 'ZnO'"
            )
        return factory()

    def __repr__(self) -> str:
        return f"PiezoelectricMaterial(name={self._name!r}, symmetry={self._elasticity.symmetry!r})"


@dataclass(frozen=True, slots=True)
class ElectricBoundary:
    """Quasi-electrostatic / piezoelectric boundary condition on ``dOmega_piezo``.

    Supports:
      - ``dirichlet_potential``: prescribed ``phi_e = voltage_v * envelope(t)`` [V] or complex phasor
      - ``grounded``: short-circuit electrode ``phi_e = 0`` [V]
      - ``open_circuit``: insulating boundary ``D · n = 0``
      - ``floating_electrode``: equipotential ``phi_e = V_float`` with ``-int D · n_out dS = Q_0``
      - ``idt_voltage_drive``: alternating-finger IDT electrode voltage drive
    """

    kind: str
    surface: str
    voltage_v: float | None = None
    voltage_phasor_v: tuple[float, float] | None = None
    electrode_id: str | None = None
    total_charge_c: float | None = None
    drive_id: str | None = None
    object_id: str | None = None
    center_m: tuple[float, float, float] | None = None
    direction: tuple[float, float, float] | None = None
    pitch_m: float | None = None
    finger_pairs: int | None = None
    metallization_ratio: float | None = None
    aperture_m: float | None = None
    voltage_amplitude_v: float | None = None
    frequency_hz: float | None = None
    phase_rad: float | None = None
    bipolar: bool | None = None
    envelope: TimeEnvelope | None = None

    _ALLOWED_KINDS = (
        "dirichlet_potential",
        "grounded",
        "open_circuit",
        "floating_electrode",
        "idt_voltage_drive",
    )

    def __init__(
        self,
        kind: str,
        surface: str,
        *,
        voltage_v: float | None = None,
        voltage: float | None = None,
        phi_e: float | None = None,
        voltage_phasor_v: Sequence[float] | None = None,
        electrode_id: str | None = None,
        total_charge_c: float | None = None,
        drive_id: str | None = None,
        object_id: str | None = None,
        center_m: Sequence[float] | None = None,
        direction: Sequence[float] | None = None,
        pitch_m: float | None = None,
        finger_pairs: int | None = None,
        metallization_ratio: float | None = None,
        aperture_m: float | None = None,
        voltage_amplitude_v: float | None = None,
        frequency_hz: float | None = None,
        phase_rad: float | None = None,
        bipolar: bool | None = None,
        envelope: TimeEnvelope | None = None,
    ) -> None:
        raw_kind = str(kind).strip().lower()
        if raw_kind == "short_circuit":
            raw_kind = "grounded"
        if raw_kind not in self._ALLOWED_KINDS:
            raise ValueError(
                f"ElectricBoundary kind must be one of {self._ALLOWED_KINDS!r}, got {kind!r}"
            )
        object.__setattr__(self, "kind", raw_kind)
        object.__setattr__(self, "surface", require_non_empty(surface, "surface"))
        for attr in (
            "voltage_v",
            "voltage_phasor_v",
            "electrode_id",
            "total_charge_c",
            "drive_id",
            "object_id",
            "center_m",
            "direction",
            "pitch_m",
            "finger_pairs",
            "metallization_ratio",
            "aperture_m",
            "voltage_amplitude_v",
            "frequency_hz",
            "phase_rad",
            "bipolar",
            "envelope",
        ):
            object.__setattr__(self, attr, None)

        def _parse_phasor(raw_phasor: Sequence[float] | None) -> tuple[float, float] | None:
            if raw_phasor is None:
                return None
            if isinstance(raw_phasor, (str, bytes)) or len(raw_phasor) != 2:
                raise ValueError("voltage_phasor_v must be a 2-element [Re, Im] pair [V]")
            return (
                _require_finite_scalar(raw_phasor[0], "voltage_phasor_v[0]"),
                _require_finite_scalar(raw_phasor[1], "voltage_phasor_v[1]"),
            )

        if envelope is not None:
            _time_envelope_to_ir(envelope)  # validate envelope type/contents

        if raw_kind == "dirichlet_potential":
            supplied = [v for v in (voltage_v, voltage, phi_e) if v is not None]
            if len(supplied) > 1:
                raise ValueError("Specify only one of voltage_v, voltage, or phi_e")
            v_val = supplied[0] if supplied else (0.0 if voltage_phasor_v is not None else None)
            if v_val is None:
                raise ValueError("dirichlet_potential requires voltage_v (or voltage/phi_e)")
            object.__setattr__(self, "voltage_v", _require_finite_scalar(v_val, "voltage_v"))
            object.__setattr__(self, "voltage_phasor_v", _parse_phasor(voltage_phasor_v))
            object.__setattr__(self, "envelope", envelope)
        elif raw_kind in {"grounded", "open_circuit"}:
            pass
        elif raw_kind == "floating_electrode":
            object.__setattr__(
                self, "electrode_id", require_non_empty(str(electrode_id or ""), "electrode_id")
            )
            q_val = 0.0 if total_charge_c is None else total_charge_c
            object.__setattr__(
                self, "total_charge_c", _require_finite_scalar(q_val, "total_charge_c")
            )
        elif raw_kind == "idt_voltage_drive":
            object.__setattr__(
                self, "drive_id", require_non_empty(str(drive_id or ""), "drive_id")
            )
            object.__setattr__(
                self, "object_id", require_non_empty(str(object_id or ""), "object_id")
            )
            if center_m is None or direction is None:
                raise ValueError("idt_voltage_drive requires center_m and direction")
            object.__setattr__(self, "center_m", as_vector3(center_m, "center_m"))
            dvec = as_vector3(direction, "direction")
            dnorm = math.sqrt(dvec[0] ** 2 + dvec[1] ** 2 + dvec[2] ** 2)
            if dnorm <= 1.0e-12:
                raise ValueError("idt_voltage_drive direction must be non-zero")
            object.__setattr__(self, "direction", (dvec[0] / dnorm, dvec[1] / dnorm, dvec[2] / dnorm))
            if pitch_m is None:
                raise ValueError("idt_voltage_drive requires pitch_m > 0")
            object.__setattr__(self, "pitch_m", _require_positive_scalar(pitch_m, "pitch_m"))
            if finger_pairs is None or isinstance(finger_pairs, bool) or int(finger_pairs) <= 0:
                raise ValueError("idt_voltage_drive requires finger_pairs >= 1")
            object.__setattr__(self, "finger_pairs", int(finger_pairs))
            mr = 0.5 if metallization_ratio is None else _require_positive_scalar(metallization_ratio, "metallization_ratio")
            if mr >= 1.0:
                raise ValueError("idt_voltage_drive metallization_ratio must be in (0, 1)")
            object.__setattr__(self, "metallization_ratio", mr)
            if aperture_m is None:
                raise ValueError("idt_voltage_drive requires aperture_m > 0")
            object.__setattr__(
                self, "aperture_m", _require_positive_scalar(aperture_m, "aperture_m")
            )
            if voltage_amplitude_v is None:
                raise ValueError("idt_voltage_drive requires voltage_amplitude_v")
            object.__setattr__(
                self,
                "voltage_amplitude_v",
                _require_finite_scalar(voltage_amplitude_v, "voltage_amplitude_v"),
            )
            object.__setattr__(self, "voltage_phasor_v", _parse_phasor(voltage_phasor_v))
            if frequency_hz is None:
                raise ValueError("idt_voltage_drive requires frequency_hz >= 0")
            object.__setattr__(
                self, "frequency_hz", _require_non_negative_scalar(frequency_hz, "frequency_hz")
            )
            object.__setattr__(
                self,
                "phase_rad",
                _require_finite_scalar(0.0 if phase_rad is None else phase_rad, "phase_rad"),
            )
            bipolar_flag = True if bipolar is None else bipolar
            if not isinstance(bipolar_flag, bool):
                raise TypeError("idt_voltage_drive bipolar must be a bool")
            object.__setattr__(self, "bipolar", bipolar_flag)
            object.__setattr__(self, "envelope", envelope)

    @classmethod
    def dirichlet(
        cls,
        surface: str,
        *,
        voltage_v: float | None = None,
        voltage: float | None = None,
        phi_e: float | None = None,
        voltage_phasor_v: Sequence[float] | None = None,
        envelope: TimeEnvelope | None = None,
    ) -> ElectricBoundary:
        """Create a Dirichlet electric potential boundary condition ``phi_e = V(t)``."""
        return cls(
            "dirichlet_potential",
            surface,
            voltage_v=voltage_v,
            voltage=voltage,
            phi_e=phi_e,
            voltage_phasor_v=voltage_phasor_v,
            envelope=envelope,
        )

    @classmethod
    def voltage(
        cls,
        surface: str,
        voltage_v: float,
        *,
        voltage_phasor_v: Sequence[float] | None = None,
        envelope: TimeEnvelope | None = None,
    ) -> ElectricBoundary:
        """Shorthand for a Dirichlet electric potential boundary condition ``phi_e = V(t)``."""
        return cls(
            "dirichlet_potential",
            surface,
            voltage_v=voltage_v,
            voltage_phasor_v=voltage_phasor_v,
            envelope=envelope,
        )

    @classmethod
    def grounded(cls, surface: str) -> ElectricBoundary:
        """Create a grounded short-circuit electrode boundary condition ``phi_e = 0``."""
        return cls("grounded", surface)

    @classmethod
    def short_circuit(cls, surface: str) -> ElectricBoundary:
        """Alias for ``ElectricBoundary.grounded(surface)`` (``phi_e = 0``)."""
        return cls("grounded", surface)

    @classmethod
    def open_circuit(cls, surface: str) -> ElectricBoundary:
        """Create an electrically open-circuit insulating boundary condition ``D · n = 0``."""
        return cls("open_circuit", surface)

    @classmethod
    def floating_electrode(
        cls,
        surface: str,
        *,
        electrode_id: str,
        total_charge_c: float = 0.0,
    ) -> ElectricBoundary:
        """Create a floating equipotential electrode with prescribed free charge ``Q_0`` [C]."""
        return cls(
            "floating_electrode",
            surface,
            electrode_id=electrode_id,
            total_charge_c=total_charge_c,
        )

    @classmethod
    def idt_voltage(
        cls,
        *,
        drive_id: str,
        object_id: str,
        surface: str,
        center_m: Sequence[float],
        direction: Sequence[float],
        pitch_m: float,
        finger_pairs: int,
        aperture_m: float,
        voltage_amplitude_v: float,
        frequency_hz: float,
        metallization_ratio: float = 0.5,
        voltage_phasor_v: Sequence[float] | None = None,
        phase_rad: float = 0.0,
        bipolar: bool = True,
        envelope: TimeEnvelope | None = None,
    ) -> ElectricBoundary:
        """Create an alternating-finger interdigital transducer (IDT) voltage boundary drive."""
        return cls(
            "idt_voltage_drive",
            surface,
            drive_id=drive_id,
            object_id=object_id,
            center_m=center_m,
            direction=direction,
            pitch_m=pitch_m,
            finger_pairs=finger_pairs,
            metallization_ratio=metallization_ratio,
            aperture_m=aperture_m,
            voltage_amplitude_v=voltage_amplitude_v,
            voltage_phasor_v=voltage_phasor_v,
            frequency_hz=frequency_hz,
            phase_rad=phase_rad,
            bipolar=bipolar,
            envelope=envelope,
        )

    def to_ir(self) -> dict[str, object]:
        if self.kind == "dirichlet_potential":
            ir: dict[str, object] = {
                "kind": "dirichlet_potential",
                "surface": self.surface,
                "voltage_v": self.voltage_v,
            }
            if self.voltage_phasor_v is not None:
                ir["voltage_phasor_v"] = list(self.voltage_phasor_v)
            if self.envelope is not None:
                ir["envelope"] = _time_envelope_to_ir(self.envelope)
            return ir
        if self.kind in {"grounded", "open_circuit"}:
            return {"kind": self.kind, "surface": self.surface}
        if self.kind == "floating_electrode":
            return {
                "kind": "floating_electrode",
                "electrode_id": self.electrode_id,
                "surface": self.surface,
                "total_charge_c": self.total_charge_c,
            }
        ir = {
            "kind": "idt_voltage_drive",
            "drive_id": self.drive_id,
            "object_id": self.object_id,
            "surface": self.surface,
            "center_m": list(self.center_m or (0.0, 0.0, 0.0)),
            "direction": list(self.direction or (1.0, 0.0, 0.0)),
            "pitch_m": self.pitch_m,
            "finger_pairs": self.finger_pairs,
            "metallization_ratio": self.metallization_ratio,
            "aperture_m": self.aperture_m,
            "voltage_amplitude_v": self.voltage_amplitude_v,
            "frequency_hz": self.frequency_hz,
            "phase_rad": self.phase_rad,
            "bipolar": self.bipolar,
        }
        if self.voltage_phasor_v is not None:
            ir["voltage_phasor_v"] = list(self.voltage_phasor_v)
        if self.envelope is not None:
            ir["envelope"] = _time_envelope_to_ir(self.envelope)
        return ir

    @classmethod
    def from_ir(cls, raw: Mapping[str, object]) -> ElectricBoundary:
        if not isinstance(raw, Mapping):
            raise ValueError("electric_bc payload must be a mapping")
        kind = str(raw.get("kind") or "").strip().lower()
        surface = str(raw.get("surface") or "")
        env_raw = raw.get("envelope")
        env = time_envelope_from_ir(env_raw) if isinstance(env_raw, Mapping) else None
        if kind == "dirichlet_potential":
            return cls(
                "dirichlet_potential",
                surface,
                voltage_v=float(raw["voltage_v"]),  # type: ignore[arg-type]
                voltage_phasor_v=raw.get("voltage_phasor_v"),  # type: ignore[arg-type]
                envelope=env,
            )
        if kind in {"grounded", "open_circuit"}:
            return cls(kind, surface)
        if kind == "floating_electrode":
            return cls(
                "floating_electrode",
                surface,
                electrode_id=str(raw["electrode_id"]),
                total_charge_c=float(raw.get("total_charge_c", 0.0)),  # type: ignore[arg-type]
            )
        if kind == "idt_voltage_drive":
            return cls(
                "idt_voltage_drive",
                surface,
                drive_id=str(raw["drive_id"]),
                object_id=str(raw["object_id"]),
                center_m=raw["center_m"],  # type: ignore[arg-type]
                direction=raw["direction"],  # type: ignore[arg-type]
                pitch_m=float(raw["pitch_m"]),  # type: ignore[arg-type]
                finger_pairs=int(raw["finger_pairs"]),  # type: ignore[arg-type]
                metallization_ratio=float(raw.get("metallization_ratio", 0.5)),  # type: ignore[arg-type]
                aperture_m=float(raw["aperture_m"]),  # type: ignore[arg-type]
                voltage_amplitude_v=float(raw["voltage_amplitude_v"]),  # type: ignore[arg-type]
                voltage_phasor_v=raw.get("voltage_phasor_v"),  # type: ignore[arg-type]
                frequency_hz=float(raw["frequency_hz"]),  # type: ignore[arg-type]
                phase_rad=float(raw.get("phase_rad", 0.0)),  # type: ignore[arg-type]
                bipolar=bool(raw.get("bipolar", True)),
                envelope=env,
            )
        raise ValueError(f"unsupported electric_bc kind {kind!r}")


__all__ = [
    "AcousticDrive",
    "AnisotropyReference",
    "CombinedMechanicalDamping",
    "CrystalOrientation",
    "EPSILON_0_F_PER_M",
    "ElasticBody",
    "ElasticKinematics",
    "ElasticMaterial",
    "ElasticSymmetry",
    "Elasticity",
    "ElectricBoundary",
    "EquilibriumMechanicalState",
    "FiniteStrainConstitutiveModel",
    "HarmonicSurfaceTraction",
    "IdtSurfaceTraction",
    "KelvinVoigtDamping",
    "MagnetoelasticCoupling",
    "MagnetoelasticKind",
    "MagnetoelasticMaterial",
    "MagnetostrictionLaw",
    "MassProportionalDamping",
    "MechanicalBoundaryCondition",
    "MechanicalDampingSpec",
    "MechanicalLoad",
    "NoMechanicalDamping",
    "ObjectElasticityModule",
    "ObjectMagnetoelasticModule",
    "ObjectPiezoelectricModule",
    "PicosecondLaserStrain",
    "PiezoelectricMaterial",
    "Piezoelectricity",
    "RayleighDamping",
    "SO3_TOLERANCE",
    "SchoenbergInterface",
    "VOIGT21_DIAGONAL_INDICES",
    "acoustic_drive_from_ir",
    "coupling_from_catalog_properties",
    "coupling_to_catalog_properties",
    "elasticity_from_catalog_properties",
    "elasticity_to_catalog_properties",
    "mechanical_damping_from_catalog_properties",
    "mechanical_damping_from_ir",
    "mechanical_damping_to_catalog_properties",
    "mechanical_interface_from_ir",
    "piezo_constitutive",
    "piezo_enthalpy_density",
    "rotate_permittivity_3x3",
    "rotate_piezo_e_3x6",
    "time_envelope_from_ir",
]
