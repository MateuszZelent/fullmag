"""Adapt the flat scene fields to the typed BDMM stage arguments."""

from collections.abc import Mapping

from fullmag.model.eigen import BlochBasis


def bloch_basis_from_stage(
    stage: Mapping[str, object], default: BlochBasis | None = None
) -> BlochBasis:
    fallback = default or BlochBasis()

    def parameter(name: str, original: int | None) -> int | None:
        value = stage.get(name, original)
        if value is None or value == "":
            return None
        if isinstance(value, str) and value.isdecimal():
            return int(value)
        if isinstance(value, bool) or not isinstance(value, int):
            raise ValueError(f"{name} must be an integer or null")
        return value

    return BlochBasis(
        harmonics=parameter("bdmm_harmonics", fallback.harmonics),
        thickness_modes=parameter("bdmm_thickness_modes", fallback.thickness_modes),
    )


def render_bloch_basis(
    stage: Mapping[str, object], default: BlochBasis | None = None
) -> str:
    basis = bloch_basis_from_stage(stage, default)
    return f"fm.BlochBasis(harmonics={basis.harmonics!r}, thickness_modes={basis.thickness_modes!r})"
